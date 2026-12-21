//! API JSON `/api/…` de l'écran : produits, stock, cartes rapides, recettes, courses, scan des codes-barres, import des
//! recettes officielles Monsieur Cuisine et temps réel.
//!
//! Montée derrière `require_session` (401 sans session, contrôle `Origin` des méthodes non
//! sûres). Les types échangés sont ceux de `cuisine-api`. Journaux : identifiants seulement,
//! jamais un nom ou un libellé saisi.

mod cards;
mod error;
mod events;
mod lidl;
mod mcp;
mod products;
mod recipes;
mod scan;
mod shopping;
mod stock;

use std::time::SystemTime;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn_with_state;
use axum::routing::{delete, get, patch, post, put};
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
        .route("/cards/{id}", delete(cards::delete))
        .route("/cards/{id}/use", post(cards::use_card))
        .route("/cards/{id}/step", post(cards::step))
        .route("/recipes", get(recipes::list).post(recipes::create))
        .route(
            "/recipes/{id}",
            get(recipes::get)
                .put(recipes::update)
                .delete(recipes::delete),
        )
        .route("/recipes/{id}/input", get(recipes::input))
        .route("/recipes/{id}/cook", post(recipes::cook))
        .route("/cook/{undo}/undo", post(recipes::undo))
        .route("/recipes/{id}/shopping", post(shopping::add_recipe))
        .route("/shopping", get(shopping::view))
        .route("/shopping/items", post(shopping::add_item))
        .route(
            "/shopping/products/{product}/step",
            post(shopping::step_product),
        )
        .route("/shopping/items/{id}", delete(shopping::delete_item))
        .route("/shopping/items/{id}/check", post(shopping::check_item))
        .route(
            "/shopping/products/{product}/check",
            post(shopping::check_product),
        )
        .route("/shopping/purchases/{id}/uncheck", post(shopping::uncheck))
        .route("/shopping/bought", delete(shopping::clear_bought))
        .route(
            "/lidl/sync",
            get(lidl::progress).post(lidl::start).delete(lidl::stop),
        )
        .route("/scan", post(scan::scan))
        .route("/scan/link", post(scan::link))
        .route("/scan/{undo}/undo", post(scan::undo))
        .route("/events", get(events::stream))
        // Sans repli propre, une adresse inconnue tomberait sur les fichiers de l'écran.
        .fallback(|| async { ApiError::NotFound })
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

/// Route du MCP, à monter hors de la session : elle contrôle sa propre clé.
pub(crate) fn mcp_route(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/mcp", post(mcp::message))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(from_fn_with_state(state.clone(), mcp::require_key))
}

/// Réponse 503 de l'API (`{ "error": … }`), pour une requête abandonnée.
pub(crate) fn unavailable() -> axum::response::Response {
    axum::response::IntoResponse::into_response(ApiError::Unavailable)
}

/// Lecture hors du runtime.
async fn read<T: Send + 'static>(
    state: &AppState,
    f: impl FnOnce(&Connection) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    blocking(state, move |conn| f(conn)).await
}

/// Écriture hors du runtime, dans une seule transaction `BEGIN IMMEDIATE` ; `topics` sont
/// publiés dès la validation, dans la tâche bloquante : même si le client abandonne (délai
/// dépassé), une écriture validée est annoncée ; un échec n'annonce rien.
async fn write<T: Send + 'static>(
    state: &AppState,
    topics: &'static [Topic],
    f: impl FnOnce(&Transaction<'_>) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let events = state.events.clone();
    blocking(state, move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        // Une ligne de courses sortie de la liste oublie son réglage au −/+ : revenue plus
        // tard, elle repart de son calcul.
        let list_may_change = [
            Topic::Shopping,
            Topic::Stock,
            Topic::Products,
            Topic::Recipes,
        ];
        if topics.iter().any(|topic| list_may_change.contains(topic)) {
            crate::store::shopping::forget_stale(&tx)?;
        }
        tx.commit()?;
        for topic in topics {
            events.publish(*topic);
        }
        Ok(value)
    })
    .await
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::sync::watch;

    use super::*;
    use crate::{Config, Database};

    #[tokio::test]
    async fn a_committed_write_publishes_even_if_its_caller_gives_up() {
        let dir = tempfile::tempdir().expect("dossier");
        let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base");
        let config = Config::from_lookup(|key| match key {
            "CUISINEHUB_USER" => Some("marie".to_owned()),
            "CUISINEHUB_PASSWORD" => Some("un-mot-de-passe-long".to_owned()),
            _ => None,
        })
        .expect("configuration");
        let state = crate::state(db.clone(), &config, watch::channel(false).1);
        let mut changes = state.events.subscribe();

        // La base est occupée : l'écriture attend dans sa tâche bloquante.
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (held, is_held) = std::sync::mpsc::channel::<()>();
        let blocker = std::thread::spawn(move || {
            db.with_conn(|_| {
                held.send(()).expect("signal");
                let _ = wait.recv();
                Ok(())
            })
        });
        is_held.recv().expect("base verrouillée");
        let writer = tokio::spawn({
            let state = state.clone();
            async move { write(&state, &[Topic::Stock], |_| Ok(())).await }
        });
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        // Le client abandonne (délai dépassé) ; la tâche bloquante, elle, va jusqu'au bout.
        writer.abort();
        drop(release);
        blocker.join().expect("fil").expect("verrou");
        let heard = tokio::time::timeout(Duration::from_secs(5), changes.recv()).await;
        assert!(
            matches!(heard, Ok(Ok(Topic::Stock))),
            "l'écriture validée doit être annoncée : {heard:?}"
        );
    }
}
