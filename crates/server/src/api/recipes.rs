//! Recettes : liste, une recette pour N parts, saisie, suppression, cuisson et annulation.

use std::num::NonZeroU32;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::{
    Availability, CookRequest, Cooked, IngredientInput, IngredientView, RecipeId, RecipeInput,
    RecipeSummary, RecipeView, RecipesView, SourceView, StepView, Topic,
};
use cuisine_core::{
    Catalog, Ingredient, MachineSetting, Qty, Recipe, Step, Stock, TrackedAmount, Unit, amount_for,
    check_machine, normalize,
};
use rusqlite::Connection;
use serde::Deserialize;

use super::error::{ApiError, ApiJson, ApiPath, ApiQuery, body};
use super::{read, today, write};
use crate::AppState;
use crate::auth::unix_now;
use crate::store::recipes::{self, NewRecipe, UNDO_SECONDS, checked_counts, checked_servings};
use crate::store::{products, stock};

/// Une cuisson change le stock et donc ce qui reste à acheter (et parfois le lot retiré).
const COOK_TOPICS: [Topic; 2] = [Topic::Stock, Topic::Shopping];
/// Modifier ou supprimer une recette change aussi ses lignes de courses (titre, lot retiré).
const RECIPE_TOPICS: [Topic; 2] = [Topic::Recipes, Topic::Shopping];
/// Recettes renvoyées par la liste, au plus : un catalogue importé en compte des milliers et
/// l'écran relit la liste à chaque changement de stock. `total` dit combien répondent vraiment.
const SHOWN_MAX: usize = 100;
/// Refus de modifier une recette qui vient d'ailleurs.
const NOT_OURS: &str = "Cette recette vient d'une source extérieure : elle ne se modifie pas ici.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServingsQuery {
    /// Parts voulues ; absent : celles de la recette.
    servings: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchQuery {
    /// Recherche sur le titre, accents et casse ignorés ; absente : tout le catalogue.
    q: Option<String>,
}

/// `GET /api/recipes[?q=…]`, par titre, disponibilité pour les parts de chaque recette.
pub(super) async fn list(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<SearchQuery>,
) -> Result<Json<RecipesView>, ApiError> {
    let needle = normalize(query.q.as_deref().unwrap_or_default());
    read(&state, move |conn| {
        let stock = stock::load(conn)?;
        // shortcut: le catalogue entier est lu, filtré et trié en mémoire (sans les étapes) ;
        // quelques millisecondes à quelques milliers de recettes. Si ça se sent un jour, une
        // colonne de titre normalisé indexée ferait le tri et la recherche en SQL.
        let mut list: Vec<(String, RecipeSummary)> = recipes::load_summaries(conn)?
            .into_iter()
            .filter_map(|recipe| {
                let sort = normalize(&recipe.title);
                if !needle.is_empty() && !sort.contains(&needle) {
                    return None;
                }
                Some((
                    sort,
                    RecipeSummary {
                        availability: Availability::of(&recipe, recipe.servings, &stock),
                        servings: recipe.servings.get(),
                        id: recipe.id,
                        title: recipe.title,
                    },
                ))
            })
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        let total = list.len();
        list.truncate(SHOWN_MAX);
        Ok(Json(RecipesView {
            items: list.into_iter().map(|(_, summary)| summary).collect(),
            total,
        }))
    })
    .await
}

/// `GET /api/recipes/{id}[?servings=N]` : quantités recalculées, rien n'est enregistré.
pub(super) async fn get(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<RecipeId>,
    ApiQuery(query): ApiQuery<ServingsQuery>,
) -> Result<Json<RecipeView>, ApiError> {
    let servings = query.servings.map(checked_servings).transpose()?;
    read(&state, move |conn| view(conn, &id, servings))
        .await
        .map(Json)
}

/// `GET /api/recipes/{id}/input` : la saisie telle qu'enregistrée, pour la modifier ; la
/// renvoyer telle quelle à `PUT` ne change rien (quantités exactes dans l'unité du produit).
pub(super) async fn input(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<RecipeId>,
) -> Result<Json<RecipeInput>, ApiError> {
    read(&state, move |conn| {
        let recipe = recipes::load(conn, &id)?;
        if recipe.provenance.source().is_some() {
            return Err(ApiError::Conflict(Box::new(body(NOT_OURS))));
        }
        let catalog = products::catalog(conn)?;
        let ingredients = recipe
            .ingredients
            .into_iter()
            .map(|ingredient| {
                let (product, amount) = match ingredient.tracked {
                    Some(t) => {
                        let unit = catalog.get(&t.product).ok_or(ApiError::NotFound)?.unit;
                        (Some(t.product), Some(exact_amount(t.qty, unit)))
                    }
                    None => (None, None),
                };
                Ok(IngredientInput {
                    label: ingredient.label,
                    product,
                    amount,
                })
            })
            .collect::<Result<_, ApiError>>()?;
        Ok(Json(RecipeInput {
            title: recipe.title,
            servings: recipe.servings.get(),
            minutes: recipe.minutes,
            ingredients,
            steps: recipe.steps.into_iter().map(|s| s.text).collect(),
        }))
    })
    .await
}

/// Quantité exacte dans l'unité de base (« 1250 g », « 0,25 pc »), relue à l'identique par
/// `amount_for` ; l'affichage (`Qty::display`), lui, arrondit.
fn exact_amount(qty: Qty, unit: Unit) -> String {
    let suffix = match unit {
        Unit::G => "g",
        Unit::Ml => "ml",
        Unit::Pc => "pc",
    };
    format!("{} {suffix}", qty.exact_text())
}

/// `POST /api/recipes` : 201 avec la recette.
pub(super) async fn create(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<RecipeInput>,
) -> Result<(StatusCode, Json<RecipeView>), ApiError> {
    write(&state, &[Topic::Recipes], move |tx| {
        let new = new_recipe(&products::catalog(tx)?, input)?;
        let id = recipes::create(tx, &new, unix_now())?;
        tracing::info!(recipe = %id.as_str(), "recette créée");
        view(tx, &id, None)
    })
    .await
    .map(|view| (StatusCode::CREATED, Json(view)))
}

/// `PUT /api/recipes/{id}` : remplace la recette entière.
pub(super) async fn update(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<RecipeId>,
    ApiJson(input): ApiJson<RecipeInput>,
) -> Result<Json<RecipeView>, ApiError> {
    write(&state, &RECIPE_TOPICS, move |tx| {
        let new = new_recipe(&products::catalog(tx)?, input)?;
        recipes::update(tx, &id, &new, unix_now())?;
        view(tx, &id, None)
    })
    .await
    .map(Json)
}

/// `DELETE /api/recipes/{id}` : 204 ; ses lignes de courses en attente partent avec elle.
pub(super) async fn delete(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<RecipeId>,
) -> Result<StatusCode, ApiError> {
    write(&state, &RECIPE_TOPICS, move |tx| {
        recipes::delete(tx, &id)?;
        tracing::info!(recipe = %id.as_str(), "recette supprimée");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /api/recipes/{id}/cook` : retire du stock, annulable pendant [`UNDO_SECONDS`].
pub(super) async fn cook(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<RecipeId>,
    ApiJson(request): ApiJson<CookRequest>,
) -> Result<Json<Cooked>, ApiError> {
    let servings = checked_servings(request.servings)?;
    write(&state, &COOK_TOPICS, move |tx| {
        let undo = recipes::cook(tx, &id, servings, unix_now())?;
        tracing::info!(recipe = %id.as_str(), cook = undo, "recette cuisinée");
        Ok(Json(Cooked {
            undo,
            seconds: UNDO_SECONDS,
        }))
    })
    .await
}

/// `POST /api/cook/{undo}/undo` : 204 ; 409 « Trop tard pour annuler. » au-delà du délai ou
/// déjà annulée.
pub(super) async fn undo(
    State(state): State<AppState>,
    ApiPath(event): ApiPath<i64>,
) -> Result<StatusCode, ApiError> {
    let today = today(&state);
    write(&state, &COOK_TOPICS, move |tx| {
        recipes::undo(tx, event, unix_now(), today)?;
        tracing::info!(cook = event, "cuisson annulée");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// Saisie lue : quantités des ingrédients suivis dans l'unité de leur produit.
pub(super) fn new_recipe(catalog: &Catalog, input: RecipeInput) -> Result<NewRecipe, ApiError> {
    checked_counts(input.ingredients.len(), input.steps.len())?;
    let ingredients = input
        .ingredients
        .into_iter()
        .map(|i| ingredient(catalog, i))
        .collect::<Result<_, _>>()?;
    Ok(NewRecipe {
        title: input.title,
        servings: input.servings,
        minutes: input.minutes,
        ingredients,
        steps: input.steps,
    })
}

fn ingredient(catalog: &Catalog, input: IngredientInput) -> Result<Ingredient, ApiError> {
    let tracked = match (input.product, input.amount) {
        (None, None) => None,
        (Some(product), Some(amount)) => {
            let unit = catalog
                .get(&product)
                .ok_or_else(|| {
                    ApiError::Invalid("Un ingrédient vise un produit inconnu.".to_owned())
                })?
                .unit;
            Some(TrackedAmount {
                qty: amount_for(&amount, unit)?,
                product,
            })
        }
        (Some(_), None) => {
            return Err(ApiError::Invalid(
                "Un ingrédient relié à un produit a besoin d'une quantité (« 200 g »).".to_owned(),
            ));
        }
        (None, Some(_)) => {
            return Err(ApiError::Invalid(
                "Une quantité à part demande un produit ; sinon, elle va dans le libellé."
                    .to_owned(),
            ));
        }
    };
    Ok(Ingredient {
        label: input.label,
        tracked,
    })
}

/// La recette `id` pour `servings` parts (les siennes si `None`), face au stock.
fn view(
    conn: &Connection,
    id: &RecipeId,
    servings: Option<NonZeroU32>,
) -> Result<RecipeView, ApiError> {
    let recipe = recipes::load(conn, id)?;
    let catalog = products::catalog(conn)?;
    let stock = stock::load(conn)?;
    let servings = servings.unwrap_or(recipe.servings);
    Ok(RecipeView {
        id: recipe.id.clone(),
        title: recipe.title.clone(),
        servings: servings.get(),
        minutes: recipe.minutes,
        ingredients: ingredient_views(&recipe, servings, &catalog, &stock),
        steps: recipe.steps.iter().map(step_view).collect(),
        availability: Availability::of(&recipe, servings, &stock),
        source: recipe.provenance.source().map(|source| SourceView {
            note: source.note.clone(),
            url: source.url.clone(),
        }),
        editable: recipe.provenance.source().is_none(),
    })
}

/// Étape affichée : son réglage du robot en une ligne, et ce qui sort des règles connues de la
/// machine (un réglage importé n'a été vérifié par personne).
fn step_view(step: &Step) -> StepView {
    StepView {
        text: step.text.clone(),
        machine: step.machine.as_ref().map(MachineSetting::label),
        review: step.review,
        warnings: step.machine.as_ref().map_or_else(Vec::new, |machine| {
            check_machine(machine)
                .iter()
                .map(ToString::to_string)
                .collect()
        }),
    }
}

fn ingredient_views(
    recipe: &Recipe,
    servings: NonZeroU32,
    catalog: &Catalog,
    stock: &Stock,
) -> Vec<IngredientView> {
    // `needs` donne un besoin par ingrédient suivi, dans l'ordre (quantités jamais nulles en base).
    let mut needs = recipe.needs(servings).into_iter();
    recipe
        .ingredients
        .iter()
        .map(|ingredient| {
            let tracked = ingredient.tracked.as_ref().and_then(|t| {
                let need = needs.next()?;
                Some((catalog.get(&t.product)?, need))
            });
            let Some((product, need)) = tracked else {
                return IngredientView {
                    text: ingredient.label.clone().unwrap_or_default(),
                    product: None,
                    qty_text: None,
                    have_text: None,
                    missing_text: None,
                };
            };
            let have = stock.qty(&need.product);
            let lack = need.qty.saturating_sub(have);
            IngredientView {
                text: ingredient
                    .label
                    .clone()
                    .unwrap_or_else(|| product.name.clone()),
                qty_text: Some(need.qty.display(product.unit).to_string()),
                have_text: Some(have.display(product.unit).to_string()),
                missing_text: (!lack.is_zero()).then(|| lack.display(product.unit).to_string()),
                product: Some(need.product),
            }
        })
        .collect()
}
