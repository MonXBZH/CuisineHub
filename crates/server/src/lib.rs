//! Serveur du hub `CuisineHub` : API HTTP (axum) et base SQLite.
//!
//! Configuration, base, santé et connexion par compte unique (`auth`). Les routes métier (stock,
//! recettes, planning, courses) arrivent en phase 2, sur la logique de `cuisine-core`.

pub mod auth;
mod config;
mod db;
mod health;
mod household;
mod schema;
pub mod store;

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::FromRef;
use axum::routing::get;

pub use auth::AuthState;
pub use config::{ADDR_VAR, Config, DB_VAR};
pub use db::Database;
pub use health::probe;
pub use household::{Household, TZ_VAR};

/// Version affichée : celle de `git describe` fournie au build de l'image (`CUISINEHUB_VERSION`,
/// « v1.2.1 » → « 1.2.1 », « v1.2.1-3-gabc1234 » → « 1.2.1-3-gabc1234 »), sinon la version Cargo
/// suivie de « -dev » pour un build local.
#[must_use]
pub fn version() -> &'static str {
    const DEV: &str = concat!(env!("CARGO_PKG_VERSION"), "-dev");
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
}

impl FromRef<AppState> for Database {
    fn from_ref(state: &AppState) -> Self {
        state.db.clone()
    }
}

/// Application HTTP complète : `/health` libre, tout le reste derrière la connexion.
pub fn app(db: Database, config: &Config) -> Router {
    // Liste illisible : on repart vide, ce qui reste le choix prudent (moins d'exemptions).
    let known = auth::load_known_clients(&db, auth::unix_now()).unwrap_or_else(|err| {
        tracing::warn!(error = %err, "clients connus illisibles : liste vide");
        Vec::new()
    });
    let state = AppState {
        db,
        auth: Arc::new(AuthState::new(config, known)),
        web_dir: config.web_dir.as_deref().map(Arc::from),
    };
    Router::new()
        .route("/health", get(health::health))
        .merge(auth::routes(&state))
        .with_state(state)
}
