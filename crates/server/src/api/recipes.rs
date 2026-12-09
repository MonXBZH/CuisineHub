//! Recettes : liste, une recette pour N parts, saisie, suppression, cuisson et annulation.

use std::num::NonZeroU32;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::{
    Availability, CookRequest, Cooked, IngredientInput, IngredientView, RecipeId, RecipeInput,
    RecipeSummary, RecipeView, Topic,
};
use cuisine_core::{
    Catalog, Ingredient, Qty, Recipe, Stock, TrackedAmount, Unit, amount_for, normalize,
};
use rusqlite::Connection;
use serde::Deserialize;

use super::error::{ApiError, ApiJson, ApiPath, ApiQuery};
use super::{read, today, write};
use crate::AppState;
use crate::auth::unix_now;
use crate::store::recipes::{self, NewRecipe, UNDO_SECONDS, checked_counts, checked_servings};
use crate::store::{products, stock};

/// Une cuisson change le stock et donc ce qui reste à acheter (et parfois le lot retiré).
const COOK_TOPICS: [Topic; 2] = [Topic::Stock, Topic::Shopping];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServingsQuery {
    /// Parts voulues ; absent : celles de la recette.
    servings: Option<u32>,
}

/// `GET /api/recipes`, par titre, disponibilité pour les parts de chaque recette.
pub(super) async fn list(
    State(state): State<AppState>,
) -> Result<Json<Vec<RecipeSummary>>, ApiError> {
    read(&state, |conn| {
        let stock = stock::load(conn)?;
        let mut list: Vec<(String, RecipeSummary)> = recipes::load_all(conn)?
            .into_iter()
            .map(|recipe| {
                let summary = RecipeSummary {
                    availability: Availability::of(&recipe, recipe.servings, &stock),
                    servings: recipe.servings.get(),
                    id: recipe.id,
                    title: recipe.title,
                };
                (normalize(&summary.title), summary)
            })
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Json(list.into_iter().map(|(_, s)| s).collect()))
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
    let (units, hundredths) = (qty.hundredths() / 100, qty.hundredths() % 100);
    match hundredths {
        0 => format!("{units} {suffix}"),
        h if h % 10 == 0 => format!("{units},{} {suffix}", h / 10),
        h => format!("{units},{h:02} {suffix}"),
    }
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
    write(&state, &[Topic::Recipes], move |tx| {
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
    write(&state, &[Topic::Recipes, Topic::Shopping], move |tx| {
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
fn new_recipe(catalog: &Catalog, input: RecipeInput) -> Result<NewRecipe, ApiError> {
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
        _ => {
            return Err(ApiError::Invalid(
                "Un ingrédient suivi a un produit et une quantité.".to_owned(),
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
        steps: recipe.steps.iter().map(|s| s.text.clone()).collect(),
        availability: Availability::of(&recipe, servings, &stock),
    })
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
