//! Serveur du hub `CuisineHub` : API HTTP (axum) et base SQLite.
//!
//! Squelette de déploiement : configuration, base, santé. Les routes métier (stock, recettes,
//! planning, courses) arrivent en phase 2, sur la logique de `cuisine-core`.

mod config;
mod db;
mod health;

use axum::Router;
use axum::routing::get;

pub use config::{ADDR_VAR, Config, DB_VAR};
pub use db::Database;
pub use health::probe;

/// Application HTTP complète.
pub fn app(db: Database) -> Router {
    Router::new()
        .route("/health", get(health::health))
        .with_state(db)
}
