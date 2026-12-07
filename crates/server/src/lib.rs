//! Serveur du hub `CuisineHub` : API HTTP (axum) et base SQLite.
//!
//! Squelette de déploiement : configuration, base, santé. Les routes métier (stock, recettes,
//! planning, courses) arrivent en phase 2, sur la logique de `cuisine-core`.

pub mod auth;
mod config;
mod db;
mod health;
mod schema;

use axum::Router;
use axum::routing::get;

pub use config::{ADDR_VAR, Config, DB_VAR};
pub use db::Database;
pub use health::probe;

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

/// Application HTTP complète.
pub fn app(db: Database) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .with_state(db)
}
