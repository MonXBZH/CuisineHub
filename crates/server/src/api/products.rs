//! Produits : liste, création, modification.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::{NewProduct, ProductPatch, ProductView, Topic};
use cuisine_core::{Catalog, ProductId, Qty, Unit, amount_for, normalize};
use rusqlite::{Connection, Transaction};

use super::error::{ApiError, ApiJson, ApiPath};
use super::{read, write};
use crate::AppState;
use crate::store::products;

/// Ce qu'un produit change à l'écran : sa fiche, sa ligne du stock, le nom de sa carte.
pub(super) const PRODUCT_TOPICS: [Topic; 3] = [Topic::Products, Topic::Stock, Topic::Cards];

/// `GET /api/products`, par nom.
pub(super) async fn list(
    State(state): State<AppState>,
) -> Result<Json<Vec<ProductView>>, ApiError> {
    read(&state, |conn| {
        let catalog = products::catalog(conn)?;
        let minimums = products::minimums(conn)?;
        let mut views: Vec<(String, ProductView)> = catalog
            .iter()
            .filter_map(|(id, product)| {
                let view = view_of(&catalog, id, minimums.get(id).copied())?;
                Some((normalize(&product.name), view))
            })
            .collect();
        views.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Json(views.into_iter().map(|(_, view)| view).collect()))
    })
    .await
}

/// `POST /api/products` : 201 avec le produit, 409 `{ existing }` si le nom est pris.
pub(super) async fn create(
    State(state): State<AppState>,
    ApiJson(new): ApiJson<NewProduct>,
) -> Result<(StatusCode, Json<ProductView>), ApiError> {
    write(&state, &PRODUCT_TOPICS, move |tx| create_in(tx, new))
        .await
        .map(|view| (StatusCode::CREATED, Json(view)))
}

/// Crée le produit `new` et renvoie sa fiche ; partagé avec le MCP.
pub(super) fn create_in(tx: &Transaction<'_>, new: NewProduct) -> Result<ProductView, ApiError> {
    let unit = new.unit;
    let product = products::NewProduct {
        name: new.name,
        unit,
        aisle: new.aisle,
        pack: amount(new.pack.as_deref(), unit)?,
        step: amount(new.step.as_deref(), unit)?,
        shelf_days: new.shelf_days,
        each: amount(new.each.as_deref(), Unit::G)?,
        minimum: amount(new.minimum.as_deref(), unit)?,
    };
    let id = products::create(tx, &product)?;
    tracing::info!(product = %id, "produit créé");
    current_view(tx, &id)
}

/// `PATCH /api/products/{id}` : champ absent = inchangé, `null` = retiré.
pub(super) async fn update(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<ProductId>,
    ApiJson(patch): ApiJson<ProductPatch>,
) -> Result<Json<ProductView>, ApiError> {
    write(&state, &PRODUCT_TOPICS, move |tx| {
        let unit = products::catalog(tx)?
            .get(&id)
            .ok_or(ApiError::NotFound)?
            .unit;
        let optional = |text: Option<Option<String>>, unit| {
            text.map(|t| amount(t.as_deref(), unit)).transpose()
        };
        let store_patch = products::ProductPatch {
            name: patch.name,
            aisle: patch.aisle,
            pack: amount(patch.pack.as_deref(), unit)?,
            step: amount(patch.step.as_deref(), unit)?,
            shelf_days: patch.shelf_days,
            each: optional(patch.each, Unit::G)?,
            minimum: optional(patch.minimum, unit)?,
        };
        products::update(tx, &id, &store_patch)?;
        current_view(tx, &id)
    })
    .await
    .map(Json)
}

/// Quantité saisie facultative, lue dans l'unité `unit`.
fn amount(text: Option<&str>, unit: Unit) -> Result<Option<Qty>, ApiError> {
    Ok(text.map(|t| amount_for(t, unit)).transpose()?)
}

fn current_view(conn: &Connection, id: &ProductId) -> Result<ProductView, ApiError> {
    let catalog = products::catalog(conn)?;
    let minimum = products::minimums(conn)?.get(id).copied();
    view_of(&catalog, id, minimum).ok_or(ApiError::NotFound)
}

fn view_of(catalog: &Catalog, id: &ProductId, minimum: Option<Qty>) -> Option<ProductView> {
    let p = catalog.get(id)?;
    Some(ProductView {
        id: id.clone(),
        name: p.name.clone(),
        unit: p.unit,
        aisle: p.category.clone(),
        pack: p.pack.display(p.unit).to_string(),
        pack_qty: p.pack,
        step: p.step.display(p.unit).to_string(),
        shelf_days: p.shelf_days,
        each: p.each.map(|e| e.display(Unit::G).to_string()),
        minimum: minimum.map(|m| m.display(p.unit).to_string()),
    })
}
