//! Stock : vue par rayon, ajout (avec sa carte rapide), −/+, correction, péremption.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use cuisine_api::{
    AddStock, AisleView, ErrorBody, OnDuplicateCard, SetExpiry, SetStock, StepRequest, StockItem,
    StockView, Topic,
};
use cuisine_core::{
    AISLES, AmountError, Catalog, OnDuplicate, Product, ProductId, Qty, StepDirection, StockEntry,
    amount_for, normalize,
};
use rusqlite::Connection;

use super::cards::card_view;
use super::error::{ApiError, ApiJson, ApiPath, body};
use super::{now, read, today, write};
use crate::AppState;
use crate::store::{cards, products, stock};

/// `GET /api/stock` : tous les produits (même épuisés), par rayon dans l'ordre du magasin.
pub(super) async fn view(State(state): State<AppState>) -> Result<Json<StockView>, ApiError> {
    read(&state, |conn| {
        let catalog = products::catalog(conn)?;
        let stock = stock::load(conn)?;
        let minimums = products::minimums(conn)?;
        let mut by_aisle: BTreeMap<&str, Vec<(String, StockItem)>> = BTreeMap::new();
        for (id, product) in catalog.iter() {
            let item = item(id, product, stock.get(id), minimums.get(id).copied());
            by_aisle
                .entry(product.category.as_str())
                .or_default()
                .push((normalize(&product.name), item));
        }
        let aisles = AISLES
            .iter()
            .filter_map(|aisle| {
                let mut items = by_aisle.remove(aisle)?;
                items.sort_by(|a, b| a.0.cmp(&b.0));
                Some(AisleView {
                    aisle: (*aisle).to_owned(),
                    items: items.into_iter().map(|(_, item)| item).collect(),
                })
            })
            .collect();
        Ok(Json(StockView { aisles }))
    })
    .await
}

/// `POST /api/stock/add` : ajoute au stock et enregistre la carte rapide du produit, ensemble.
/// Carte existante et `report` : 409 avec la carte, rien n'est écrit.
pub(super) async fn add(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<AddStock>,
) -> Result<Json<StockItem>, ApiError> {
    let today = today(&state);
    write(&state, &[Topic::Stock, Topic::Cards], move |tx| {
        let catalog = products::catalog(tx)?;
        let product = catalog.get(&request.product).ok_or(ApiError::NotFound)?;
        let qty = amount_for(&request.amount, product.unit)?;
        let mode = match request.on_duplicate_card {
            OnDuplicateCard::Report => OnDuplicate::Report,
            OnDuplicateCard::Replace => OnDuplicate::Replace,
        };
        let mut quick_cards = cards::load(tx)?;
        if let Err(duplicate) = quick_cards.save(&request.product, qty, now(), mode) {
            return Err(ApiError::Conflict(Box::new(ErrorBody {
                card: card_view(&catalog, &duplicate.existing),
                ..body("Une carte existe déjà pour ce produit.")
            })));
        }
        cards::save(tx, &quick_cards)?;
        stock::add(tx, &catalog, &request.product, qty, today)?;
        current_item(tx, &catalog, &request.product)
    })
    .await
    .map(Json)
}

/// `POST /api/stock/{product}/step` : écart d'un pas du produit (`up` ajoute, `down` retire).
pub(super) async fn step(
    State(state): State<AppState>,
    ApiPath(product): ApiPath<ProductId>,
    ApiJson(request): ApiJson<StepRequest>,
) -> Result<Json<StockItem>, ApiError> {
    let today = today(&state);
    write(&state, &[Topic::Stock], move |tx| {
        let catalog = products::catalog(tx)?;
        let step = catalog.get(&product).ok_or(ApiError::NotFound)?.step;
        match request.direction {
            StepDirection::Up => stock::add(tx, &catalog, &product, step, today)?,
            StepDirection::Down => {
                stock::remove(tx, &product, step)?;
            }
        }
        current_item(tx, &catalog, &product)
    })
    .await
    .map(Json)
}

/// `PUT /api/stock/{product}` : fixe la quantité (« 0 » : épuisé).
pub(super) async fn set(
    State(state): State<AppState>,
    ApiPath(product): ApiPath<ProductId>,
    ApiJson(request): ApiJson<SetStock>,
) -> Result<Json<StockItem>, ApiError> {
    let today = today(&state);
    write(&state, &[Topic::Stock], move |tx| {
        let catalog = products::catalog(tx)?;
        let unit = catalog.get(&product).ok_or(ApiError::NotFound)?.unit;
        let qty = match amount_for(&request.amount, unit) {
            // Une saisie refuse zéro ; ici, zéro veut dire « plus rien ».
            Err(AmountError::Zero) => Qty::ZERO,
            other => other?,
        };
        stock::set(tx, &catalog, &product, qty, today)?;
        current_item(tx, &catalog, &product)
    })
    .await
    .map(Json)
}

/// `PUT /api/stock/{product}/expiry` : fixe ou efface la péremption.
pub(super) async fn expiry(
    State(state): State<AppState>,
    ApiPath(product): ApiPath<ProductId>,
    ApiJson(request): ApiJson<SetExpiry>,
) -> Result<Json<StockItem>, ApiError> {
    write(&state, &[Topic::Stock], move |tx| {
        let catalog = products::catalog(tx)?;
        if catalog.get(&product).is_none() {
            return Err(ApiError::NotFound);
        }
        stock::set_expiry(tx, &product, request.date)?;
        current_item(tx, &catalog, &product)
    })
    .await
    .map(Json)
}

/// Ligne du stock d'un produit du catalogue, relue en base.
pub(super) fn current_item(
    conn: &Connection,
    catalog: &Catalog,
    id: &ProductId,
) -> Result<StockItem, ApiError> {
    let product = catalog.get(id).ok_or(ApiError::NotFound)?;
    let stock = stock::load(conn)?;
    let minimum = products::minimums(conn)?.get(id).copied();
    Ok(item(id, product, stock.get(id), minimum))
}

fn item(
    id: &ProductId,
    product: &Product,
    entry: Option<&StockEntry>,
    minimum: Option<Qty>,
) -> StockItem {
    let qty = entry.map_or(Qty::ZERO, |e| e.qty);
    StockItem {
        product: id.clone(),
        name: product.name.clone(),
        unit: product.unit,
        qty_text: qty.display(product.unit).to_string(),
        expires: entry.and_then(|e| e.expires),
        minimum_text: minimum.map(|m| m.display(product.unit).to_string()),
        below_minimum: minimum.is_some_and(|m| qty < m),
        depleted: qty.is_zero(),
    }
}
