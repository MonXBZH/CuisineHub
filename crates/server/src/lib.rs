//! Serveur du hub `CuisineHub` : API HTTP (axum) et base SQLite.
//!
//! Configuration, base, santé, connexion par compte unique (`auth`), API JSON de l'écran
//! (`/api/…` : produits, stock, cartes rapides, temps réel) et import des recettes officielles
//! Monsieur Cuisine (`sync`), sur la logique de `cuisine-core`.

mod api;
pub mod auth;
mod config;
mod db;
mod health;
mod household;
mod listen;
mod off;
mod schema;
pub mod store;
mod sync;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{FromRef, Request};
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::sync::watch;
use tower::limit::GlobalConcurrencyLimitLayer;

pub use auth::AuthState;
pub use config::{ADDR_VAR, Config, DB_VAR};
pub use db::Database;
pub use health::probe;
pub use household::{Household, TZ_VAR};
pub use listen::serve;

/// Délai de traitement d'une requête (jusqu'aux en-têtes de la réponse : un flux SSE déjà
/// ouvert n'est pas coupé).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Requêtes traitées en même temps, au plus ; les suivantes attendent leur tour.
const CONCURRENT_REQUESTS: usize = 64;

/// Version affichée : celle de `git describe` fournie au build de l'image (`CUISINEHUB_VERSION`,
/// « v1.2.1 » → « 1.2.1 », « v1.2.1-3-gabc1234 » → « 1.2.1-3-gabc1234 »), sinon « dev » : un build
/// local n'a pas de version, et aucun numéro n'est tenu à jour ailleurs qu'en tag.
#[must_use]
pub fn version() -> &'static str {
    const DEV: &str = "dev";
    option_env!("CUISINEHUB_VERSION")
        .map(|v| v.trim().trim_start_matches('v'))
        .filter(|v| !v.is_empty())
        .unwrap_or(DEV)
}

/// État partagé par les routes.
#[derive(Clone)]
pub struct AppState {
    pub(crate) db: Database,
    pub(crate) auth: Arc<AuthState>,
    /// Fichiers de l'écran construits par `trunk` (voir `Config::web_dir`).
    pub(crate) web_dir: Option<Arc<Path>>,
    /// Fuseau du foyer : date du jour des péremptions.
    pub(crate) household: Household,
    /// Diffusion des changements aux écrans (SSE).
    pub(crate) events: api::Events,
    /// Synchro des recettes officielles Monsieur Cuisine : une à la fois, son avancement.
    pub(crate) sync: sync::Sync,
    /// Client Open Food Facts (une requête à la fois, plafonné).
    pub(crate) off: off::Off,
    /// Clé du MCP (absente : MCP fermé).
    pub(crate) mcp_key: Option<auth::Secret>,
}

impl FromRef<AppState> for Database {
    fn from_ref(state: &AppState) -> Self {
        state.db.clone()
    }
}

/// Application HTTP complète : `/health` libre, tout le reste derrière la connexion.
pub fn app(db: Database, config: &Config) -> Router {
    // Expéditeur abandonné : les flux temps réel ne s'arrêtent qu'à la déconnexion du client.
    app_until(db, config, watch::channel(false).1)
}

/// Comme [`app`] ; quand `stop` passe à `true` (arrêt du serveur), les flux temps réel se
/// ferment pour que l'arrêt progressif n'attende pas les écrans connectés.
pub fn app_until(db: Database, config: &Config, stop: watch::Receiver<bool>) -> Router {
    let state = state(db, config, stop);
    // `/health` hors de la limite : la sonde Docker répond même quand le hub est saturé.
    let limited = auth::routes(&state).layer(GlobalConcurrencyLimitLayer::new(CONCURRENT_REQUESTS));
    Router::new()
        .route("/health", get(health::health))
        .merge(limited)
        .with_state(state)
        .layer(from_fn(time_limit))
        // Au plus haut : même une réponse de délai dépassé porte les en-têtes de sécurité.
        .layer(map_response(auth::security_headers))
}

/// Abandonne une requête après [`REQUEST_TIMEOUT`] : 503, en JSON sur `/api`.
async fn time_limit(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let is_api = path == "/api" || path.starts_with("/api/");
    if let Ok(response) = tokio::time::timeout(REQUEST_TIMEOUT, next.run(req)).await {
        return response;
    }
    tracing::warn!("requête abandonnée : délai dépassé");
    if is_api {
        api::unavailable()
    } else {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}

/// État partagé initial.
pub(crate) fn state(db: Database, config: &Config, stop: watch::Receiver<bool>) -> AppState {
    // Liste illisible : on repart vide, ce qui reste le choix prudent (moins d'exemptions).
    let known = auth::load_known_clients(&db, auth::unix_now()).unwrap_or_else(|err| {
        tracing::warn!(error = %err, "clients connus illisibles : liste vide");
        Vec::new()
    });
    AppState {
        db,
        auth: Arc::new(AuthState::new(config, known)),
        web_dir: config.web_dir.as_deref().map(Arc::from),
        household: config.household.clone(),
        sync: sync::Sync::new(stop.clone()),
        events: api::Events::new(stop),
        off: off::Off::new(config.off_url.clone()),
        mcp_key: config.mcp_key.clone(),
    }
}
