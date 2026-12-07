//! Schéma versionné de la base (`PRAGMA user_version`).

use anyhow::{Result, bail};
use rusqlite::Connection;

/// Étapes de migration : l'élément `i` fait passer la base de la version `i` à `i + 1`.
const MIGRATIONS: &[&str] = &["
    CREATE TABLE sessions (
        token_hash   BLOB PRIMARY KEY,
        created_at   INTEGER NOT NULL,
        last_used_at INTEGER NOT NULL,
        expires_at   INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE auth_meta (
        key   TEXT PRIMARY KEY,
        value BLOB NOT NULL
    );
"];

/// Amène la base à la dernière version du schéma, en une seule transaction.
///
/// # Errors
/// Si la base a été créée par une version plus récente, ou si une étape échoue.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let latest = i64::try_from(MIGRATIONS.len())?;
    let current: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > latest {
        bail!("base créée par une version plus récente (schéma {current}, connu jusqu'à {latest})");
    }
    if current == latest {
        return Ok(());
    }
    let tx = conn.transaction()?;
    for step in &MIGRATIONS[usize::try_from(current)?..] {
        tx.execute_batch(step)?;
    }
    tx.pragma_update(None, "user_version", latest)?;
    Ok(tx.commit()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn has_table(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    }

    #[test]
    fn fresh_database_gets_version_1() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 1);
        assert!(has_table(&conn, "sessions"));
        assert!(has_table(&conn, "auth_meta"));
    }

    #[test]
    fn migrate_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 1);
    }

    #[test]
    fn newer_schema_is_refused() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        let err = migrate(&mut conn).unwrap_err();
        assert!(err.to_string().contains("version plus récente"), "{err}");
        assert_eq!(version(&conn), 99);
    }
}
