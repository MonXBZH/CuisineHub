//! Schéma versionné de la base (`PRAGMA user_version`).

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, TransactionBehavior};

/// Étapes de migration : l'élément `i` fait passer la base de la version `i` à `i + 1`.
const MIGRATIONS: &[&str] = &[
    "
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
",
    "
    CREATE TABLE known_clients (
        key          TEXT PRIMARY KEY,
        last_success INTEGER NOT NULL
    );
",
];

/// Amène la base à la dernière version du schéma, en une seule transaction.
///
/// # Errors
/// Si la base a été créée par une version plus récente, ou si une étape échoue.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let latest = i64::try_from(MIGRATIONS.len())?;
    // Verrou d'écriture pris avant de lire la version : deux démarrages ne migrent pas en double.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > latest {
        bail!("base créée par une version plus récente (schéma {current}, connu jusqu'à {latest})");
    }
    if current == latest {
        return Ok(());
    }
    for (i, step) in MIGRATIONS
        .iter()
        .enumerate()
        .skip(usize::try_from(current)?)
    {
        tx.execute_batch(step)
            .with_context(|| format!("migration vers la version {}", i + 1))?;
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
    fn fresh_database_gets_the_latest_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 2);
        assert!(has_table(&conn, "sessions"));
        assert!(has_table(&conn, "auth_meta"));
        assert!(has_table(&conn, "known_clients"));
    }

    #[test]
    fn version_1_database_is_upgraded_and_keeps_its_data() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute("INSERT INTO auth_meta (key, value) VALUES ('k', x'01')", [])
            .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 2);
        assert!(has_table(&conn, "known_clients"));
        let kept: i64 = conn
            .query_row("SELECT COUNT(*) FROM auth_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[test]
    fn migrate_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 2);
    }

    #[test]
    fn database_open_migrates_a_new_file_then_leaves_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neuve.db");
        let db = crate::Database::open(&path).unwrap();
        db.with_conn(|c| {
            assert_eq!(version(c), 2);
            assert!(has_table(c, "sessions"));
            c.execute("INSERT INTO auth_meta (key, value) VALUES ('k', x'01')", [])?;
            Ok(())
        })
        .unwrap();
        drop(db);
        let again = crate::Database::open(&path).unwrap();
        again
            .with_conn(|c| {
                assert_eq!(version(c), 2);
                let kept: i64 = c.query_row("SELECT COUNT(*) FROM auth_meta", [], |r| r.get(0))?;
                assert_eq!(kept, 1, "la réouverture ne refait aucune migration");
                Ok(())
            })
            .unwrap();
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
