//! Scan des codes-barres : +1 paquet d'un code connu, fiche d'un code inconnu (pré-remplie par
//! Open Food Facts), rattachement d'un code à un produit et annulation.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::{
    LookupOutcome, ProductId, ScanAdded, ScanLink, ScanRequest, ScanSuggestion, ScanUnknown,
    Scanned, Topic,
};
use cuisine_core::{Barcode, Qty, suggest};
use rusqlite::Transaction;

use super::error::{ApiError, ApiJson, ApiPath};
use super::{read, today, write};
use crate::AppState;
use crate::auth::unix_now;
use crate::off::Lookup;
use crate::store::products;
use crate::store::scan::{self, Cached, UNDO_SECONDS};

const STOCK: [Topic; 1] = [Topic::Stock];
/// Message fixe : la réponse ne renvoie jamais le code reçu.
const INVALID_CODE: &str = "Code-barres invalide.";

/// Ce que la base sait d'un code avant toute question à Open Food Facts.
enum Known {
    Product(ProductId),
    Cached(Option<Cached>),
}

fn parse(code: &str) -> Result<Barcode, ApiError> {
    // Saisie à la main : un UPC-E (8 chiffres) se développe en 13.
    Barcode::parse(code)
        .or_else(|err| Barcode::from_upc_e(code).map_err(|_| err))
        .map_err(|_| ApiError::Invalid(INVALID_CODE.to_owned()))
}

/// Ajoute un paquet de `product` et décrit le résultat.
fn add_pack(
    tx: &Transaction<'_>,
    product: &ProductId,
    today: chrono::NaiveDate,
) -> Result<Scanned, ApiError> {
    let added = scan::add_pack(tx, product, today, unix_now())?;
    let catalog = products::catalog(tx)?;
    let item = catalog.get(product).ok_or(ApiError::NotFound)?;
    tracing::info!(product = %product.as_str(), scan = added.undo, "paquet scanné");
    Ok(Scanned::Added(ScanAdded {
        undo: added.undo,
        seconds: UNDO_SECONDS,
        product: product.clone(),
        name: item.name.clone(),
        added: added.added.display(item.unit).to_string(),
    }))
}

/// Fiche d'un code inconnu ; pré-remplie seulement si Open Food Facts le connaît.
fn unknown(code: &Barcode, answer: Option<&Cached>) -> Scanned {
    let (lookup, suggestion) = match answer {
        None => (LookupOutcome::Unavailable, None),
        Some(a) if !a.found => (LookupOutcome::NotFound, None),
        Some(a) => {
            let hint = suggest(a.quantity.as_deref(), &a.categories);
            let suggestion = a.name.clone().map(|name| ScanSuggestion {
                name,
                brands: a.brands.clone(),
                unit: hint.unit,
                pack: hint.pack.map(Qty::exact_text),
                aisle: hint.aisle.to_owned(),
            });
            (LookupOutcome::Found, suggestion)
        }
    };
    Scanned::Unknown(ScanUnknown {
        code: code.as_str().to_owned(),
        lookup,
        suggestion,
    })
}

/// `POST /api/scan`.
pub(super) async fn scan(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ScanRequest>,
) -> Result<Json<Scanned>, ApiError> {
    let code = parse(&request.code)?;
    let day = today(&state);
    let known = {
        let code = code.clone();
        read(&state, move |conn| {
            Ok(match scan::product_for(conn, &code)? {
                Some(product) => Known::Product(product),
                None => Known::Cached(scan::cached(conn, &code, unix_now())?),
            })
        })
        .await?
    };
    match known {
        Known::Product(product) => write(&state, &STOCK, move |tx| add_pack(tx, &product, day))
            .await
            .map(Json),
        Known::Cached(Some(answer)) => Ok(Json(unknown(&code, Some(&answer)))),
        Known::Cached(None) => {
            // Hors de toute connexion et de tout verrou de la base.
            let Lookup::Answer(answer) = state.off.lookup(&code).await else {
                return Ok(Json(unknown(&code, None)));
            };
            let stored = (code.clone(), answer.clone());
            write(&state, &[], move |tx| {
                scan::remember(tx, &stored.0, &stored.1, unix_now())?;
                Ok(())
            })
            .await?;
            Ok(Json(unknown(&code, Some(&answer))))
        }
    }
}

/// `POST /api/scan/link` : rattache le code au produit, puis ajoute un paquet.
pub(super) async fn link(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ScanLink>,
) -> Result<Json<Scanned>, ApiError> {
    let code = parse(&request.code)?;
    let day = today(&state);
    write(&state, &STOCK, move |tx| {
        scan::link(tx, &code, &request.product, unix_now())?;
        add_pack(tx, &request.product, day)
    })
    .await
    .map(Json)
}

/// `POST /api/scan/{undo}/undo` : 204 ; 409 « Trop tard pour annuler. » ; 404 si inconnu.
pub(super) async fn undo(
    State(state): State<AppState>,
    ApiPath(event): ApiPath<i64>,
) -> Result<StatusCode, ApiError> {
    write(&state, &STOCK, move |tx| {
        scan::undo(tx, event, unix_now())?;
        tracing::info!(scan = event, "scan annulé");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
