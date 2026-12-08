//! Clés de clients (IPv4 ou /64) ayant déjà réussi une connexion, gardées d'un démarrage à l'autre.
//!
//! La table n'est jamais effacée au changement de compte : elle désigne des lieux, pas des identifiants.

use std::net::IpAddr;

use anyhow::{Context, Result};
use rusqlite::{Transaction, params};

use super::limiter::KNOWN_KEYS_MAX;
use crate::db::Database;

/// Un client sans connexion réussie depuis 90 jours perd son exemption du verrou global.
pub const KNOWN_CLIENT_MAX_AGE_SECS: i64 = 90 * 24 * 3600;

/// Enregistre ou rafraîchit `key`, puis ne garde que les `KNOWN_KEYS_MAX` plus récentes.
pub(super) fn remember(tx: &Transaction, key: IpAddr, now: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO known_clients (key, last_success) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET last_success = excluded.last_success",
        params![key.to_string(), now],
    )
    .context("enregistrement du client connu")?;
    tx.execute(
        "DELETE FROM known_clients WHERE last_success < ?1",
        [now - KNOWN_CLIENT_MAX_AGE_SECS],
    )
    .context("purge des clients connus anciens")?;
    tx.execute(
        "DELETE FROM known_clients WHERE key NOT IN
         (SELECT key FROM known_clients ORDER BY last_success DESC, rowid DESC LIMIT ?1)",
        [i64::try_from(KNOWN_KEYS_MAX)?],
    )
    .context("taille de la liste des clients connus")?;
    Ok(())
}

/// Clés connues depuis moins de 90 jours à `now`, la plus ancienne en tête.
///
/// # Errors
/// Si la base échoue.
pub fn load_known_clients(db: &Database, now: i64) -> Result<Vec<IpAddr>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT key FROM known_clients WHERE last_success >= ?1 \
                 ORDER BY last_success, rowid",
            )
            .context("lecture des clients connus")?;
        let keys = stmt
            .query_map([now - KNOWN_CLIENT_MAX_AGE_SECS], |r| r.get::<_, String>(0))
            .context("lecture des clients connus")?
            .collect::<Result<Vec<_>, _>>()
            .context("lecture des clients connus")?;
        Ok(keys.iter().filter_map(|k| k.parse().ok()).collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::create_replacing;

    fn ip(n: u32) -> IpAddr {
        IpAddr::from(n.to_be_bytes())
    }

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn known_client_survives_a_restart() {
        let (dir, db) = db();
        create_replacing(&db, None, 100, Some(ip(1))).unwrap();
        drop(db);
        let reopened = Database::open(&dir.path().join("t.db")).unwrap();
        assert_eq!(load_known_clients(&reopened, 300).unwrap(), vec![ip(1)]);
    }

    #[test]
    fn refreshing_a_key_moves_it_to_the_newest_end() {
        let (_d, db) = db();
        create_replacing(&db, None, 100, Some(ip(1))).unwrap();
        create_replacing(&db, None, 200, Some(ip(2))).unwrap();
        create_replacing(&db, None, 300, Some(ip(1))).unwrap();
        assert_eq!(load_known_clients(&db, 300).unwrap(), vec![ip(2), ip(1)]);
    }

    #[test]
    fn only_the_32_most_recent_keys_are_kept() {
        let (_d, db) = db();
        for n in 0..40 {
            create_replacing(&db, None, 100 + i64::from(n), Some(ip(n))).unwrap();
        }
        let kept = load_known_clients(&db, 300).unwrap();
        assert_eq!(kept.len(), KNOWN_KEYS_MAX);
        assert_eq!(kept.first(), Some(&ip(8)));
        assert_eq!(kept.last(), Some(&ip(39)));
    }

    #[test]
    fn a_session_without_client_key_records_nothing() {
        let (_d, db) = db();
        create_replacing(&db, None, 100, None).unwrap();
        assert_eq!(load_known_clients(&db, 300).unwrap().len(), 0);
    }

    #[test]
    fn keys_older_than_90_days_are_ignored() {
        let (_d, db) = db();
        let now = 100 + KNOWN_CLIENT_MAX_AGE_SECS + 1;
        create_replacing(&db, None, 100, Some(ip(1))).unwrap();
        create_replacing(&db, None, now - 10, Some(ip(2))).unwrap();
        assert_eq!(load_known_clients(&db, now).unwrap(), vec![ip(2)]);
    }

    #[test]
    fn remembering_purges_rows_older_than_90_days() {
        let (_d, db) = db();
        let now = 100 + KNOWN_CLIENT_MAX_AGE_SECS + 1;
        create_replacing(&db, None, 100, Some(ip(1))).unwrap();
        create_replacing(&db, None, now, Some(ip(2))).unwrap();
        let rows: i64 = db
            .with_conn(|c| Ok(c.query_row("SELECT count(*) FROM known_clients", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn account_change_keeps_the_known_clients() {
        let (_d, db) = db();
        create_replacing(&db, None, 100, Some(ip(1))).unwrap();
        crate::auth::prepare_sessions(&db, [1; 32], 100).unwrap();
        crate::auth::prepare_sessions(&db, [2; 32], 100).unwrap();
        assert_eq!(load_known_clients(&db, 300).unwrap(), vec![ip(1)]);
    }

    #[tokio::test]
    async fn restarted_limiter_lets_a_known_client_through_the_global_lock() {
        use crate::auth::Limiter;
        use std::time::Instant;
        let (_d, db) = db();
        create_replacing(&db, None, 100, Some(ip(1))).unwrap();
        let limiter = Limiter::with_known(load_known_clients(&db, 300).unwrap());
        let t = Instant::now();
        for n in 0..50 {
            limiter.reserve(ip(10_000 + n), t).unwrap().fail(t);
        }
        assert!(limiter.reserve(ip(1), t).is_ok());
        assert!(limiter.reserve(ip(2), t).is_err());
    }
}
