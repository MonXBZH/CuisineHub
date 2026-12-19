//! Cartes rapides : liste, utilisation (ajout au stock), −/+ et suppression (la carte seule).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::{CardView, StepRequest, StockItem, Topic};
use cuisine_core::{CardId, Catalog, QuickCard};
use serde::Deserialize;

use super::error::{ApiError, ApiJson, ApiPath, ApiQuery};
use super::stock::current_item;
use super::{now, read, today, write};
use crate::AppState;
use crate::store::{cards, products, stock};

#[derive(Deserialize)]
pub(super) struct ListQuery {
    /// Nombre de cartes, les plus récemment utilisées d'abord ; absent : toutes.
    limit: Option<usize>,
}

/// `GET /api/cards[?limit=N]`.
pub(super) async fn list(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> Result<Json<Vec<CardView>>, ApiError> {
    read(&state, move |conn| {
        let catalog = products::catalog(conn)?;
        let quick_cards = cards::load(conn)?;
        Ok(Json(
            quick_cards
                .recent(query.limit)
                .into_iter()
                .filter_map(|card| card_view(&catalog, card))
                .collect(),
        ))
    })
    .await
}

/// `POST /api/cards/{id}/use` : ajoute la quantité de la carte au stock.
pub(super) async fn use_card(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<CardId>,
) -> Result<Json<StockItem>, ApiError> {
    let today = today(&state);
    write(&state, &[Topic::Stock, Topic::Cards], move |tx| {
        let catalog = products::catalog(tx)?;
        let mut quick_cards = cards::load(tx)?;
        let card = find(&quick_cards, &id)?.clone();
        stock::add(tx, &catalog, &card.product, card.qty, today)?;
        quick_cards.mark_used(&id, now());
        cards::save(tx, &quick_cards)?;
        current_item(tx, &catalog, &card.product)
    })
    .await
    .map(Json)
}

/// `POST /api/cards/{id}/step` : change la quantité de la carte d'un pas.
pub(super) async fn step(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<CardId>,
    ApiJson(request): ApiJson<StepRequest>,
) -> Result<Json<CardView>, ApiError> {
    write(&state, &[Topic::Cards], move |tx| {
        let catalog = products::catalog(tx)?;
        let mut quick_cards = cards::load(tx)?;
        let product = find(&quick_cards, &id)?.product.clone();
        let unit = catalog.get(&product).ok_or(ApiError::NotFound)?.unit;
        quick_cards.step(&id, request.direction, unit);
        cards::save(tx, &quick_cards)?;
        find(&quick_cards, &id)
            .ok()
            .and_then(|card| card_view(&catalog, card))
            .ok_or(ApiError::NotFound)
    })
    .await
    .map(Json)
}

/// `DELETE /api/cards/{id}` : 204 ; la carte seule, le produit et son stock restent.
pub(super) async fn delete(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<CardId>,
) -> Result<StatusCode, ApiError> {
    write(&state, &[Topic::Cards], move |tx| {
        cards::delete(tx, &id)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

fn find<'a>(
    quick_cards: &'a cuisine_core::QuickCards,
    id: &CardId,
) -> Result<&'a QuickCard, ApiError> {
    quick_cards
        .iter()
        .find(|card| &card.id == id)
        .ok_or(ApiError::NotFound)
}

/// Carte affichable ; `None` si son produit n'est plus au catalogue.
pub(super) fn card_view(catalog: &Catalog, card: &QuickCard) -> Option<CardView> {
    let product = catalog.get(&card.product)?;
    Some(CardView {
        id: card.id.clone(),
        product: card.product.clone(),
        name: product.name.clone(),
        unit: product.unit,
        qty_text: card.qty.display(product.unit).to_string(),
    })
}
