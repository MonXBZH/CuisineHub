//! Accès aux données métier (produits, stock, cartes) au-dessus de `cuisine-core`.
//!
//! Les écritures prennent une `Transaction` que l'appelant **doit** ouvrir avec
//! `TransactionBehavior::Immediate` (`BEGIN IMMEDIATE`) et où il regroupe tout ce qui doit réussir
//! ou échouer ensemble : les fonctions lisent puis écrivent, et seul ce verrou d'écriture pris
//! d'emblée garantit qu'aucune autre écriture ne se glisse entre les deux. Les lectures prennent
//! une simple `Connection`.

pub mod cards;
pub mod products;
pub mod recipes;
pub mod scan;
pub mod shopping;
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
    /// Action refusée dans l'état présent (409) ; le message, en français, peut être montré tel
    /// quel.
    #[error("{0}")]
    Conflict(String),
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

/// Longueur maximale d'un nom, d'un titre ou d'un libellé, en caractères.
const LABEL_MAX_CHARS: usize = 80;

/// Tentatives de tirage d'un identifiant libre (2³² possibilités : une suffit en pratique).
const ID_ATTEMPTS: usize = 8;

/// Texte saisi sans espaces autour : 1 à `max_chars` caractères, sans caractère de contrôle ni
/// invisible ; `what` commence le message de refus (« Le nom »).
fn checked_text<'a>(text: &'a str, what: &str, max_chars: usize) -> Result<&'a str, StoreError> {
    let text = text.trim();
    let chars = text.chars().count();
    if chars == 0 || chars > max_chars {
        return Err(StoreError::Invalid(format!(
            "{what} doit faire entre 1 et {max_chars} caractères."
        )));
    }
    if text.chars().any(|c| c.is_control() || is_invisible(c)) {
        return Err(StoreError::Invalid(format!(
            "{what} contient un caractère non autorisé."
        )));
    }
    Ok(text)
}

/// Caractères invisibles ou de contrôle du sens d'écriture : un nom qui s'affiche pareil qu'un
/// autre sans être égal tromperait l'unicité et l'écran.
pub(crate) fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Refuse une ligne de plus dans `table` si elle en a déjà `max` ; `refusal` est le message
/// français montré tel quel. `table` est toujours une constante du code (un nom de table, suivi
/// au besoin d'un `WHERE` pour ne compter qu'une partie des lignes), jamais une saisie.
fn check_cap(
    conn: &rusqlite::Connection,
    table: &str,
    max: i64,
    refusal: &str,
) -> Result<(), StoreError> {
    let rows: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })?;
    if rows >= max {
        return Err(StoreError::Invalid(refusal.to_owned()));
    }
    Ok(())
}

/// Identifiant libre de `table` : `prefix`, un tiret et 8 chiffres hexadécimaux aléatoires.
fn free_id(conn: &rusqlite::Connection, table: &str, prefix: char) -> Result<String, StoreError> {
    for _ in 0..ID_ATTEMPTS {
        let mut bytes = [0_u8; 4];
        getrandom::fill(&mut bytes).map_err(StoreError::Random)?;
        let id = format!("{prefix}-{:08x}", u32::from_be_bytes(bytes));
        // `table` est toujours une constante du code, jamais une saisie.
        let taken: bool = conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?1)"),
            [&id],
            |row| row.get(0),
        )?;
        if !taken {
            return Ok(id);
        }
    }
    Err(StoreError::Invalid(
        "Aucun identifiant libre, réessaie.".to_owned(),
    ))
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
