//! Courses : liste calculée, ajout d'une recette, lignes à la main, cochage et décochage.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::{
    Bought, CheckProduct, DetailLine, FreeItem, NewShoppingItem, ProductId, RecipeAdded, RecipeId,
    RecipeShopping, ShoppingView, StepRequest, ToBuy, Topic,
};
use cuisine_core::{
    ListEntry, NeedSource, Qty, StepDirection, Unit, amount_for, shopping_list_adjusted,
};
use rusqlite::Connection;

use super::error::{ApiError, ApiJson, ApiPath};
use super::{read, today, write};
use crate::AppState;
use crate::auth::unix_now;
use crate::store::recipes::checked_servings;
use crate::store::shopping::{self, NewItem, PendingLine};
use crate::store::{products, stock};

/// Un cochage ou un décochage change la liste et le stock.
const STOCK_TOPICS: [Topic; 2] = [Topic::Shopping, Topic::Stock];

/// `GET /api/shopping` : purge les achats de plus de 7 jours (s'il y en a), puis calcule la
/// liste. Une purge ratée est journalisée sans empêcher la lecture. Écriture silencieuse :
/// annoncer la purge ferait relire la liste à chaque écran, qui la relirait…
pub(super) async fn view(State(state): State<AppState>) -> Result<Json<ShoppingView>, ApiError> {
    let now = unix_now();
    let expired = read(&state, move |conn| Ok(shopping::has_expired(conn, now)?)).await;
    if matches!(expired, Ok(true)) {
        let purged = write(&state, &[], move |tx| Ok(shopping::purge(tx, now)?)).await;
        match purged {
            Ok(purged) => tracing::info!(purged, "achats anciens effacés"),
            Err(err) => tracing::warn!(error = ?err, "purge des achats anciens impossible"),
        }
    }
    read(&state, list).await.map(Json)
}

/// `POST /api/recipes/{id}/shopping` : `{ added }` ; les besoins de la recette pour `servings`
/// parts.
pub(super) async fn add_recipe(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<RecipeId>,
    ApiJson(request): ApiJson<RecipeShopping>,
) -> Result<Json<RecipeAdded>, ApiError> {
    let servings = checked_servings(request.servings)?;
    write(&state, &[Topic::Shopping], move |tx| {
        let added = shopping::add_recipe(tx, &id, servings, unix_now())?;
        tracing::info!(recipe = %id.as_str(), added, "recette ajoutée aux courses");
        Ok(Json(RecipeAdded { added }))
    })
    .await
}

/// `POST /api/shopping/items` : 204 ; produit et quantité, ou libellé libre.
pub(super) async fn add_item(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<NewShoppingItem>,
) -> Result<StatusCode, ApiError> {
    write(&state, &[Topic::Shopping], move |tx| {
        let item = match request {
            NewShoppingItem {
                product: Some(product),
                amount: Some(amount),
                label: None,
            } => {
                let unit = products::catalog(tx)?
                    .get(&product)
                    .ok_or_else(|| ApiError::Invalid("Ce produit est inconnu.".to_owned()))?
                    .unit;
                NewItem::Product(product, amount_for(&amount, unit)?)
            }
            NewShoppingItem {
                product: None,
                amount: None,
                label: Some(label),
            } => NewItem::Free(label),
            _ => {
                return Err(ApiError::Invalid(
                    "Un article a un produit et une quantité, ou un libellé seul.".to_owned(),
                ));
            }
        };
        let id = shopping::add_item(tx, &item, unix_now())?;
        tracing::info!(item = id, "article ajouté aux courses");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /api/shopping/items/{id}` : 204 ; une ligne en attente.
pub(super) async fn delete_item(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> Result<StatusCode, ApiError> {
    write(&state, &[Topic::Shopping], move |tx| {
        shopping::delete_item(tx, id)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /api/shopping/products/{product}/check` : 204 ; 409 « Déjà coché. » s'il n'y a plus
/// rien à acheter.
pub(super) async fn check_product(
    State(state): State<AppState>,
    ApiPath(product): ApiPath<ProductId>,
    ApiJson(request): ApiJson<CheckProduct>,
) -> Result<StatusCode, ApiError> {
    let today = today(&state);
    write(&state, &STOCK_TOPICS, move |tx| {
        let amount = match request.amount {
            Some(amount) => {
                let unit = products::catalog(tx)?
                    .get(&product)
                    .ok_or(ApiError::NotFound)?
                    .unit;
                Some(amount_for(&amount, unit)?)
            }
            None => None,
        };
        let purchase = shopping::check_product(tx, &product, amount, unix_now(), today)?;
        tracing::info!(product = %product.as_str(), purchase, "produit coché");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /api/shopping/items/{id}/check` : 204 ; article libre, sans stock.
pub(super) async fn check_item(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<i64>,
) -> Result<StatusCode, ApiError> {
    write(&state, &[Topic::Shopping], move |tx| {
        shopping::check_item(tx, id, unix_now())?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /api/shopping/products/{id}/step` : 204 ; −/+ d'un pas du produit sur sa ligne.
pub(super) async fn step_product(
    State(state): State<AppState>,
    ApiPath(product): ApiPath<ProductId>,
    ApiJson(request): ApiJson<StepRequest>,
) -> Result<StatusCode, ApiError> {
    write(&state, &[Topic::Shopping], move |tx| {
        let up = request.direction == StepDirection::Up;
        shopping::step_product(tx, &product, up)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /api/shopping/purchases/{id}/uncheck` : 204 ; défait l'achat, stock compris.
pub(super) async fn uncheck(
    State(state): State<AppState>,
    ApiPath(purchase): ApiPath<i64>,
) -> Result<StatusCode, ApiError> {
    write(&state, &STOCK_TOPICS, move |tx| {
        shopping::uncheck(tx, purchase)?;
        tracing::info!(purchase, "achat décoché");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `DELETE /api/shopping/bought` : 204 ; vide « Acheté », le stock ne bouge pas.
pub(super) async fn clear_bought(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    write(&state, &[Topic::Shopping], |tx| {
        shopping::clear_bought(tx)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// La liste telle que l'affiche l'écran (calcul : `shopping_list`).
fn list(conn: &Connection) -> Result<ShoppingView, ApiError> {
    let catalog = products::catalog(conn)?;
    let lines = shopping::pending(conn)?;
    let needs: Vec<_> = lines.iter().map(|l| l.need.clone()).collect();
    let entries = shopping_list_adjusted(
        &stock::load(conn)?,
        &catalog,
        &products::minimums(conn)?,
        &needs,
        &shopping::adjustments(conn)?,
    );
    let to_buy = entries
        .into_iter()
        .filter_map(|entry| {
            let product = catalog.get(&entry.product)?;
            let fmt = |q: Qty| q.display(product.unit).to_string();
            Some(ToBuy {
                name: product.name.clone(),
                qty_text: fmt(entry.to_buy),
                packs: entry.packs,
                buy_text: fmt(entry.buy_qty),
                detail: detail(&entry, product.unit, &lines),
                product: entry.product,
            })
        })
        .collect::<Vec<ToBuy>>();
    let covered = lines
        .iter()
        .filter(|line| !to_buy.iter().any(|t| t.product == line.need.product))
        .filter_map(|line| {
            let NeedSource::Recipe {
                title, servings, ..
            } = &line.need.source
            else {
                return None;
            };
            let product = catalog.get(&line.need.product)?;
            Some(DetailLine {
                label: format!("{} — {}", product.name, recipe_label(title, *servings)),
                qty_text: line.need.qty.display(product.unit).to_string(),
                item: Some(line.id),
                product: Some(line.need.product.clone()),
            })
        })
        .collect();
    let free = shopping::free(conn)?
        .into_iter()
        .map(|(id, label)| FreeItem { id, label })
        .collect();
    let bought = shopping::bought(conn)?
        .into_iter()
        .map(|row| {
            let product = row.product.as_ref().and_then(|p| catalog.get(p));
            Bought {
                purchase: row.purchase,
                name: product
                    .map(|p| p.name.clone())
                    .or(row.label)
                    .unwrap_or_default(),
                qty_text: product.map(|p| row.added.display(p.unit).to_string()),
            }
        })
        .collect();
    Ok(ShoppingView {
        to_buy,
        covered,
        free,
        bought,
    })
}

/// Recettes, minimum, stock déduit puis ajouts à la main : la somme donne `to_buy`.
fn detail(entry: &ListEntry, unit: Unit, lines: &[PendingLine]) -> Vec<DetailLine> {
    let fmt = |q: Qty| q.display(unit).to_string();
    // `entry.needs` garde l'ordre des lignes en attente de ce produit : on retrouve leurs ids.
    let ids: Vec<i64> = lines
        .iter()
        .filter(|l| l.need.product == entry.product)
        .map(|l| l.id)
        .collect();
    debug_assert_eq!(
        entry.needs.len(),
        ids.len(),
        "une ligne en attente par besoin"
    );
    let mut detail = Vec::new();
    let mut manual = Vec::new();
    let mut recipes = Qty::ZERO;
    for (need, &id) in entry.needs.iter().zip(&ids) {
        match &need.source {
            NeedSource::Recipe {
                title, servings, ..
            } => {
                recipes += need.qty;
                detail.push(DetailLine {
                    label: recipe_label(title, *servings),
                    qty_text: fmt(need.qty),
                    item: Some(id),
                    product: None,
                });
            }
            NeedSource::Manual => manual.push(DetailLine {
                label: "Ajouté à la main".to_owned(),
                qty_text: fmt(need.qty),
                item: Some(id),
                product: None,
            }),
        }
    }
    if let Some(minimum) = entry.minimum {
        detail.push(DetailLine {
            label: "Minimum à garder".to_owned(),
            qty_text: fmt(minimum),
            item: None,
            product: None,
        });
    }
    let deducted = entry.have.min(recipes + entry.minimum.unwrap_or(Qty::ZERO));
    if !deducted.is_zero() {
        detail.push(DetailLine {
            label: "Déjà en stock".to_owned(),
            qty_text: format!("−{}", fmt(deducted)),
            item: None,
            product: None,
        });
    }
    detail.extend(manual);
    if entry.adjust != 0 {
        let sign = if entry.adjust > 0 { "+" } else { "−" };
        let size = Qty::from_hundredths(entry.adjust.unsigned_abs());
        detail.push(DetailLine {
            label: "Réglé au −/+".to_owned(),
            qty_text: format!("{sign}{}", fmt(size)),
            item: None,
            product: None,
        });
    }
    detail
}

/// « Gratin dauphinois, 6 parts ».
fn recipe_label(title: &str, servings: std::num::NonZeroU32) -> String {
    let parts = if servings.get() == 1 { "part" } else { "parts" };
    format!("{title}, {servings} {parts}")
}
