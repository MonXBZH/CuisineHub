//! API JSON `/api/…` de l'écran : produits, stock, cartes rapides et temps réel.
//!
//! Montée derrière `require_session` (401 sans session, contrôle `Origin` des méthodes non
//! sûres). Les types échangés sont ceux de `cuisine-api`. Journaux : identifiants seulement,
//! jamais un nom ou un libellé saisi.

mod cards;
mod error;
mod events;
mod products;
mod stock;

use std::time::SystemTime;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, patch, post, put};
use chrono::{DateTime, NaiveDate, Utc};
use cuisine_api::Topic;
use rusqlite::{Connection, Transaction, TransactionBehavior};

pub(crate) use events::Events;

use crate::AppState;
use error::ApiError;

/// Taille maximale d'un corps de requête d'API.
const BODY_LIMIT: usize = 64 * 1024;

/// Routes de l'API, à monter sous `/api` derrière la session.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/products", get(products::list).post(products::create))
        .route("/products/{id}", patch(products::update))
        .route("/stock", get(stock::view))
        .route("/stock/add", post(stock::add))
        .route("/stock/{product}", put(stock::set))
        .route("/stock/{product}/step", post(stock::step))
        .route("/stock/{product}/expiry", put(stock::expiry))
        .route("/cards", get(cards::list))
        .route("/cards/{id}/use", post(cards::use_card))
        .route("/cards/{id}/step", post(cards::step))
        .route("/events", get(events::stream))
        // Sans repli propre, une adresse inconnue tomberait sur les fichiers de l'écran.
        .fallback(|| async { ApiError::NotFound })
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

/// Lecture hors du runtime.
async fn read<T: Send + 'static>(
    state: &AppState,
    f: impl FnOnce(&Connection) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    blocking(state, move |conn| f(conn)).await
}

/// Écriture hors du runtime, dans une seule transaction `BEGIN IMMEDIATE` ; `topics` sont
/// publiés une fois la transaction validée, jamais après un échec.
async fn write<T: Send + 'static>(
    state: &AppState,
    topics: &[Topic],
    f: impl FnOnce(&Transaction<'_>) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let value = blocking(state, move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    })
    .await?;
    for topic in topics {
        state.events.publish(*topic);
    }
    Ok(value)
}

async fn blocking<T: Send + 'static>(
    state: &AppState,
    f: impl FnOnce(&mut Connection) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let db = state.db.clone();
    let joined = tokio::task::spawn_blocking(move || db.with_conn(|conn| Ok(f(conn)))).await;
    match joined {
        Ok(Ok(result)) => result,
        Ok(Err(err)) => {
            tracing::error!(error = %err, "base inaccessible");
            Err(ApiError::Unavailable)
        }
        Err(err) => {
            tracing::error!(error = %err, "requête d'API interrompue");
            Err(ApiError::Unavailable)
        }
    }
}

/// Date du jour au foyer (péremptions).
fn today(state: &AppState) -> NaiveDate {
    state.household.today(SystemTime::now())
}

/// Instant présent, à la milliseconde (cartes rapides).
fn now() -> DateTime<Utc> {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    DateTime::from_timestamp_millis(millis).unwrap_or_default()
}
