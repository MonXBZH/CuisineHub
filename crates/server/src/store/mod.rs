//! Accès aux données métier (produits, stock, cartes) au-dessus de `cuisine-core`.
//!
//! Les écritures prennent une `Transaction` : l'appelant l'ouvre (`BEGIN IMMEDIATE`) et y regroupe
//! tout ce qui doit réussir ou échouer ensemble. Les lectures prennent une simple `Connection`.

pub mod cards;
pub mod products;
pub mod stock;

use cuisine_core::ProductId;
use rusqlite::types::Type;
use thiserror::Error;

/// Échec d'une opération de stockage.
#[derive(Debug, Error)]
pub enum StoreError {
    /// Un produit porte déjà ce nom (une fois normalisé).
    #[error("un produit porte déjà ce nom")]
    Duplicate {
        /// Le produit existant.
        existing: ProductId,
    },
    /// L'élément demandé n'existe pas.
    #[error("élément introuvable")]
    NotFound,
    /// Saisie refusée ; le message, en français, peut être montré tel quel.
    #[error("{0}")]
    Invalid(String),
    /// Erreur de la base.
    #[error("base de données : {0}")]
    Db(#[from] rusqlite::Error),
}

/// Erreur de conversion d'une colonne texte relue en base.
fn text_conversion_error(
    column: usize,
    err: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(err))
}

/// Base en mémoire migrée, clés étrangères actives, comme `Database::open`.
#[cfg(test)]
pub(crate) fn memory_db() -> rusqlite::Connection {
    let mut conn = rusqlite::Connection::open_in_memory().expect("base en mémoire");
    conn.pragma_update(None, "foreign_keys", true)
        .expect("clés étrangères");
    crate::schema::migrate(&mut conn).expect("migration");
    conn
}
