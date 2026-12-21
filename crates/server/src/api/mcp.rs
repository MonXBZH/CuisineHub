//! Serveur MCP (`POST /mcp`) : une IA cherche ou crée un produit et ajoute une recette, rien
//! d'autre.
//!
//! Transport « Streamable HTTP » sans état : chaque message JSON-RPC reçoit une réponse JSON.
//! Accès par clé dédiée (`CUISINEHUB_MCP_KEY`), hors session : la clé n'ouvre que cette route.

use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use cuisine_api::{IngredientInput, NewProduct, RecipeInput, Topic};
use cuisine_core::{Provenance, normalize};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::error::{ApiError, body};
use super::products::{PRODUCT_TOPICS, create_in};
use super::recipes::new_recipe;
use super::{read, write};
use crate::AppState;
use crate::auth::{client_info, first_time, may_log_in, same_origin, unix_now};
use crate::store::{products, recipes};

/// Versions du protocole parlées, la plus récente en dernier.
const VERSIONS: [&str; 3] = ["2025-03-26", "2025-06-18", "2025-11-25"];
/// Produits renvoyés par une recherche, au plus ; `total` dit s'il faut préciser.
const PRODUCTS_MAX: usize = 200;

/// Un accès refusé n'est signalé en `warn` qu'une fois par processus (inondation).
static WARNED_REFUSED: AtomicBool = AtomicBool::new(false);

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;

/// Ne laisse passer que la bonne clé, avant de lire le corps.
pub(super) async fn require_key(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    match refusal(&state, peer, request.headers()) {
        Some(refusal) => refusal,
        None => next.run(request).await,
    }
}

/// `POST /mcp`.
pub(super) async fn message(State(state): State<AppState>, raw: Bytes) -> Response {
    let Ok(message) = serde_json::from_slice::<Value>(&raw) else {
        return error(&Value::Null, PARSE_ERROR, "JSON illisible");
    };
    if !message.is_object() {
        return error(&Value::Null, INVALID_REQUEST, "Un message à la fois");
    }
    // Sans `id` ou sans `method` : notification ou réponse, qui n'attend rien.
    let (Some(id), Some(method)) = (message.get("id"), message["method"].as_str()) else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = &message["params"];
    match method {
        "initialize" => result(id, &hello(params)),
        "ping" => result(id, &json!({})),
        "tools/list" => result(id, &tools()),
        "tools/call" => match call(&state, params).await {
            Some(outcome) => result(id, &outcome),
            None => error(id, INVALID_PARAMS, "Outil inconnu"),
        },
        _ => error(id, METHOD_NOT_FOUND, "Méthode inconnue"),
    }
}

/// Pourquoi la requête n'a pas accès au MCP ; `None` : elle l'a.
fn refusal(state: &AppState, peer: SocketAddr, headers: &HeaderMap) -> Option<Response> {
    let Some(key) = &state.mcp_key else {
        return Some(StatusCode::NOT_FOUND.into_response());
    };
    let info = client_info(peer, headers, state.auth.trusted_proxy.as_ref());
    // Une IA n'envoie pas d'`Origin` ; une page d'un autre site, si.
    let foreign = headers.contains_key(header::ORIGIN) && !same_origin(headers, &info);
    if !may_log_in(&info) || foreign {
        report(&info.ip, "ni proxy HTTPS ni local, ou origine étrangère");
        return Some(StatusCode::FORBIDDEN.into_response());
    }
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map_or("", |(_, given)| given.trim());
    // Hachés avant comparaison : longueur constante, rien ne fuit sur la clé.
    let good = Sha256::digest(given).ct_eq(&Sha256::digest(key.expose()));
    if bool::from(good) {
        return None;
    }
    // Sans clé, c'est le premier contact normal d'une IA : rien à signaler.
    if !given.is_empty() {
        report(&info.ip, "clé fausse");
    }
    let challenge = [(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"))];
    Some((StatusCode::UNAUTHORIZED, challenge).into_response())
}

fn report(ip: &std::net::IpAddr, why: &str) {
    if first_time(&WARNED_REFUSED) {
        tracing::warn!(%ip, "MCP refusé : {why} (les suivants en debug)");
    } else {
        tracing::debug!(%ip, "MCP refusé : {why}");
    }
}

fn result(id: &Value, result: &Value) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn error(id: &Value, code: i32, message: &str) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
        .into_response()
}

fn hello(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str();
    let version = VERSIONS
        .into_iter()
        .rev()
        .find(|known| Some(*known) == asked)
        .unwrap_or(VERSIONS[VERSIONS.len() - 1]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "CuisineHub", "version": crate::version() },
    })
}

fn tools() -> Value {
    json!({ "tools": [
        {
            "name": "search_products",
            "description": "Produits suivis dans le stock du foyer : identifiant, nom, unité \
                (g, ml ou pc). À appeler avant add_recipe pour relier les ingrédients au stock ; \
                un ingrédient absent se crée avec create_product.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Partie du nom ; vide ou absente : tous les produits."
                    }
                },
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "create_product",
            "description": "Crée la fiche d'un ingrédient absent du stock du foyer (stock vide), \
                pour le relier à une recette avec l'identifiant renvoyé. Cherche d'abord avec \
                search_products : un nom déjà pris est refusé. Ne crée pas de fiche pour ce \
                qu'on ne suit pas (sel, poivre, eau).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string",
                        "description": "Nom générique au singulier, 1 à 80 caractères : \
                            « Mascarpone », « Crème liquide entière »." },
                    "unit": { "type": "string", "enum": ["g", "ml", "pc"],
                        "description": "Unité des quantités, fixée pour toujours : g pour \
                            ce qui se pèse, ml pour un liquide, pc pour ce qui se compte." },
                    "aisle": { "type": "string", "enum": cuisine_core::AISLES,
                        "description": "Rayon du magasin." }
                },
                "required": ["name", "unit", "aisle"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        },
        {
            "name": "add_recipe",
            "description": "Ajoute une recette au hub de cuisine du foyer, en français et en \
                unités métriques. Reprends fidèlement la recette fournie, sans rien inventer ; \
                s'il manque les parts ou la durée, demande-les ou annonce ton estimation. \
                Chaque étape est affichée seule à l'écran pendant la cuisson : une action par \
                étape, avec ses quantités, températures et durées. Cherche d'abord les produits \
                avec search_products, crée ceux qui manquent avec create_product : un ingrédient \
                relié à un produit, avec sa quantité, sera retiré du stock une fois la recette \
                cuisinée et peut partir aux courses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "1 à 80 caractères." },
                    "servings": { "type": "integer", "minimum": 1, "maximum": 100,
                        "description": "Nombre de parts." },
                    "minutes": { "type": "integer", "minimum": 0, "maximum": 1440,
                        "description": "Durée totale en minutes ; 0 si inconnue." },
                    "ingredients": {
                        "type": "array", "maxItems": 50,
                        "items": {
                            "type": "object",
                            "description": "Soit product et amount (produit du hub), soit label \
                                seul, quantité comprise (« 1 pincée de sel »). Un amount sans \
                                product est ajouté devant le label.",
                            "properties": {
                                "label": { "type": "string",
                                    "description": "Texte affiché, 1 à 80 caractères." },
                                "product": { "type": "string",
                                    "description": "Identifiant donné par search_products." },
                                "amount": { "type": "string",
                                    "description": "Quantité dans l'unité du produit : « 600 g », \
                                        « 25 cl », « 2 pc »." }
                            },
                            "additionalProperties": false
                        }
                    },
                    "steps": {
                        "type": "array", "maxItems": 50,
                        "items": { "type": "string",
                            "description": "Une étape, sans numéro, 2000 caractères au plus." }
                    }
                },
                "required": ["title", "servings", "minutes", "ingredients", "steps"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false }
        }
    ] })
}

/// Appelle un outil ; `None` s'il n'existe pas. Un refus est un résultat `isError` : l'IA en
/// lit la raison et peut corriger.
async fn call(state: &AppState, params: &Value) -> Option<Value> {
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    let outcome = match params["name"].as_str()? {
        "search_products" => search_products(state, arguments).await,
        "create_product" => create_product(state, arguments).await,
        "add_recipe" => add_recipe(state, arguments).await,
        _ => return None,
    };
    let failed = outcome.is_err();
    let text = outcome.unwrap_or_else(|err| err.into_parts().1.error);
    Some(json!({ "content": [{ "type": "text", "text": text }], "isError": failed }))
}

fn arguments<T: DeserializeOwned>(value: Value) -> Result<T, ApiError> {
    serde_json::from_value(value)
        .map_err(|err| ApiError::Invalid(format!("Arguments refusés : {err}")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    #[serde(default)]
    query: String,
}

async fn search_products(state: &AppState, value: Value) -> Result<String, ApiError> {
    let needle = normalize(&arguments::<Search>(value)?.query);
    read(state, move |conn| {
        let catalog = products::catalog(conn)?;
        let mut found: Vec<_> = catalog
            .iter()
            .map(|(id, product)| (normalize(&product.name), id, product))
            .filter(|(name, ..)| name.contains(&needle))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let shown: Vec<Value> = found
            .iter()
            .take(PRODUCTS_MAX)
            .map(|(_, id, p)| json!({ "id": id, "name": p.name, "unit": p.unit }))
            .collect();
        Ok(json!({ "total": found.len(), "products": shown }).to_string())
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Creation {
    name: String,
    unit: cuisine_core::Unit,
    aisle: String,
}

async fn create_product(state: &AppState, value: Value) -> Result<String, ApiError> {
    let Creation { name, unit, aisle } = arguments(value)?;
    let new = NewProduct {
        name: one_line(&name),
        unit,
        aisle,
        pack: None,
        step: None,
        shelf_days: None,
        each: None,
        minimum: None,
    };
    write(state, &PRODUCT_TOPICS, move |tx| {
        let view = create_in(tx, new)?;
        Ok(json!({ "id": view.id, "name": view.name, "unit": view.unit }).to_string())
    })
    .await
}

async fn add_recipe(state: &AppState, value: Value) -> Result<String, ApiError> {
    let input: RecipeInput = arguments(value)?;
    let input = RecipeInput {
        title: one_line(&input.title),
        ingredients: input.ingredients.into_iter().map(amount_in_label).collect(),
        steps: input.steps.iter().map(|step| one_line(step)).collect(),
        ..input
    };
    write(state, &[Topic::Recipes], move |tx| {
        let title = normalize(&input.title);
        // Une IA renvoie volontiers deux fois la même demande.
        let known = recipes::load_summaries(tx)?.iter().any(|r| {
            !title.is_empty() && r.provenance == Provenance::Own && normalize(&r.title) == title
        });
        if known {
            return Err(ApiError::Conflict(Box::new(body(
                "Une recette du foyer porte déjà ce titre : rien n'a été ajouté.",
            ))));
        }
        let new = new_recipe(&products::catalog(tx)?, input)?;
        let id = recipes::create(tx, &new, unix_now())?;
        tracing::info!(recipe = %id.as_str(), "recette créée par MCP");
        Ok(format!(
            "Recette « {} » ajoutée : elle est dans l'onglet Recettes du hub.",
            new.title
        ))
    })
    .await
}

/// Une quantité sans produit ne se suit pas : elle rejoint le libellé (« 1 tasse café »).
fn amount_in_label(ingredient: IngredientInput) -> IngredientInput {
    match ingredient {
        IngredientInput {
            product: None,
            amount: Some(amount),
            label,
        } => IngredientInput {
            label: Some(one_line(&format!("{amount} {}", label.unwrap_or_default()))),
            product: None,
            amount: None,
        },
        other => other,
    }
}

/// Texte sur une ligne : la base refuse les caractères de contrôle, les IA en mettent.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
