//! Accès aux données métier (produits, stock, cartes) au-dessus de `cuisine-core`.
//!
//! Les écritures prennent une `Transaction` que l'appelant **doit** ouvrir avec
//! `TransactionBehavior::Immediate` (`BEGIN IMMEDIATE`) et où il regroupe tout ce qui doit réussir
//! ou échouer ensemble : les fonctions lisent puis écrivent, et seul ce verrou d'écriture pris
//! d'emblée garantit qu'aucune autre écriture ne se glisse entre les deux. Les lectures prennent
//! une simple `Connection`.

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
    /// Le hasard système (identifiants) ne répond pas.
    #[error("hasard système indisponible : {0}")]
    Random(getrandom::Error),
}

/// Vrai si `err` est la violation de contrainte SQLite `code` (code étendu, ex.
/// `rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE`).
fn is_constraint(err: &rusqlite::Error, code: std::ffi::c_int) -> bool {
    matches!(err, rusqlite::Error::SqliteFailure(e, _) if e.extended_code == code)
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
