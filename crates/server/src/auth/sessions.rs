//! Magasin de sessions SQLite : seul le hachage du jeton est stocké.

use std::fmt::Write as _;
use std::net::IpAddr;

use anyhow::{Context, Result, anyhow};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::known_clients;
use super::secret::Secret;
use crate::db::Database;

/// Inactivité maximale avant expiration (30 jours glissants).
pub const SLIDING_SECS: i64 = 30 * 86_400;
/// Durée de vie maximale d'une session, quelle que soit l'activité (90 jours).
pub const ABSOLUTE_SECS: i64 = 90 * 86_400;
/// Intervalle minimal entre deux écritures de prolongation.
pub const TOUCH_EVERY_SECS: i64 = 3_600;

/// Clé de `auth_meta` où l'on garde l'empreinte des identifiants (marqueur d'invalidation seulement).
const FINGERPRINT_KEY: &str = "credentials_fingerprint";
const TOKEN_BYTES: usize = 32;

/// Jeton de session présenté dans le cookie (64 caractères hexadécimaux minuscules).
#[derive(Clone, Debug)]
pub struct SessionToken(Secret);

impl SessionToken {
    /// Valeur à placer dans le cookie.
    #[must_use]
    pub fn to_cookie_value(&self) -> &str {
        self.0.expose()
    }

    /// Valide la forme d'un jeton reçu : exactement 64 hexadécimaux minuscules.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let ok = raw.len() == TOKEN_BYTES * 2
            && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        ok.then(|| Self(Secret::new(raw)))
    }

    fn key(&self) -> Vec<u8> {
        Sha256::digest(self.0.expose().as_bytes()).to_vec()
    }
}

/// Crée une session et renvoie son jeton.
///
/// # Errors
/// Si le hasard système ou la base échoue.
pub fn create(db: &Database, now: i64) -> Result<SessionToken> {
    create_replacing(db, None, now, None)
}

/// Crée une session et supprime `previous` dans la même transaction : si la création échoue,
/// l'ancienne session survit. `client` (clé du limiteur) est mémorisé dans la même transaction.
///
/// # Errors
/// Si le hasard système ou la base échoue.
pub fn create_replacing(
    db: &Database,
    previous: Option<&SessionToken>,
    now: i64,
    client: Option<IpAddr>,
) -> Result<SessionToken> {
    let mut bytes = [0_u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("hasard système indisponible : {e}"))?;
    let hex = bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    let token = SessionToken(Secret::new(hex));
    db.with_conn(|conn| {
        let tx = conn.transaction().context("ouverture de la transaction")?;
        if let Some(old) = previous {
            tx.execute("DELETE FROM sessions WHERE token_hash = ?1", [old.key()])
                .context("révocation de l'ancienne session")?;
        }
        tx.execute(
            "INSERT INTO sessions (token_hash, created_at, last_used_at, expires_at) VALUES (?1, ?2, ?2, ?3)",
            params![token.key(), now, now + SLIDING_SECS],
        )
        .context("création de la session")?;
        if let Some(key) = client {
            known_clients::remember(&tx, key, now)?;
        }
        tx.commit().context("validation de la transaction")
    })?;
    Ok(token)
}

/// Dit si la session est valide à `now` ; la prolonge au plus une fois par heure.
///
/// # Errors
/// Si la base échoue.
pub fn validate(db: &Database, token: &SessionToken, now: i64) -> Result<bool> {
    db.with_conn(|conn| {
        let key = token.key();
        let row = conn
            .query_row(
                "SELECT created_at, last_used_at, expires_at FROM sessions WHERE token_hash = ?1",
                [&key],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .context("lecture de la session")?;
        let Some((created, last_used, expires)) = row else {
            return Ok(false);
        };
        if now > expires {
            return Ok(false);
        }
        if now - last_used >= TOUCH_EVERY_SECS {
            let new_expires = (now + SLIDING_SECS).min(created + ABSOLUTE_SECS);
            conn.execute(
                "UPDATE sessions SET last_used_at = ?2, expires_at = ?3 WHERE token_hash = ?1",
                params![key, now, new_expires],
            )
            .context("prolongation de la session")?;
        }
        Ok(true)
    })
}

/// Supprime la session (déconnexion).
///
/// # Errors
/// Si la base échoue.
pub fn revoke(db: &Database, token: &SessionToken) -> Result<()> {
    db.with_conn(|conn| {
        conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [token.key()])
            .context("révocation de la session")?;
        Ok(())
    })
}

/// Supprime les sessions expirées ; renvoie leur nombre.
///
/// # Errors
/// Si la base échoue.
pub fn purge_expired(db: &Database, now: i64) -> Result<usize> {
    db.with_conn(|conn| {
        conn.execute("DELETE FROM sessions WHERE expires_at < ?1", [now])
            .context("purge des sessions expirées")
    })
}

/// Efface toutes les sessions si l'empreinte des identifiants a changé, puis la mémorise.
/// Renvoie `true` si elles ont été effacées. L'empreinte ne sert que de marqueur : jamais de clé ni de cookie.
///
/// # Errors
/// Si la base échoue.
pub fn reset_if_credentials_changed(db: &Database, fingerprint: [u8; 32]) -> Result<bool> {
    db.with_conn(|conn| {
        let tx = conn.transaction().context("ouverture de la transaction")?;
        let stored: Option<Vec<u8>> = tx
            .query_row("SELECT value FROM auth_meta WHERE key = ?1", [FINGERPRINT_KEY], |r| r.get(0))
            .optional()
            .context("lecture de l'empreinte")?;
        let changed = stored.as_deref() != Some(&fingerprint[..]);
        if changed {
            tx.execute("DELETE FROM sessions", []).context("effacement des sessions")?;
            tx.execute(
                "INSERT INTO auth_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![FINGERPRINT_KEY, &fingerprint[..]],
            )
            .context("écriture de l'empreinte")?;
        }
        tx.commit().context("validation de la transaction")?;
        Ok(changed)
    })
}

/// Prépare les sessions au démarrage : un changement de compte efface tout, puis les expirées partent.
/// Renvoie (comptes changés, sessions expirées effacées).
///
/// # Errors
/// Si la base échoue.
pub fn prepare_sessions(db: &Database, fingerprint: [u8; 32], now: i64) -> Result<(bool, usize)> {
    let reset = reset_if_credentials_changed(db, fingerprint)?;
    Ok((reset, purge_expired(db, now)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    fn last_used(db: &Database) -> i64 {
        db.with_conn(|c| Ok(c.query_row("SELECT last_used_at FROM sessions", [], |r| r.get(0))?))
            .unwrap()
    }

    fn count(db: &Database) -> i64 {
        db.with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn created_session_validates() {
        let (_d, db) = db();
        let t = create(&db, T0).unwrap();
        assert_eq!(t.to_cookie_value().len(), 64);
        assert!(validate(&db, &t, T0 + 1).unwrap());
    }

    #[test]
    fn unknown_token_is_invalid() {
        let (_d, db) = db();
        let t = SessionToken::parse(&"a".repeat(64)).unwrap();
        assert!(!validate(&db, &t, T0).unwrap());
    }

    #[test]
    fn revoked_session_is_invalid() {
        let (_d, db) = db();
        let t = create(&db, T0).unwrap();
        revoke(&db, &t).unwrap();
        assert!(!validate(&db, &t, T0 + 1).unwrap());
    }

    #[test]
    fn session_slides_but_not_past_absolute() {
        let (_d, db) = db();
        let t = create(&db, T0).unwrap();
        assert!(validate(&db, &t, T0 + 29 * DAY).unwrap());
        assert!(validate(&db, &t, T0 + 58 * DAY).unwrap());
        assert!(validate(&db, &t, T0 + 87 * DAY).unwrap());
        assert!(!validate(&db, &t, T0 + 90 * DAY + 1).unwrap());
    }

    #[test]
    fn idle_session_expires_after_30_days() {
        let (_d, db) = db();
        let t = create(&db, T0).unwrap();
        assert!(!validate(&db, &t, T0 + 30 * DAY + 1).unwrap());
    }

    #[test]
    fn touch_written_at_most_hourly() {
        let (_d, db) = db();
        let t = create(&db, T0).unwrap();
        assert!(validate(&db, &t, T0 + 600).unwrap());
        assert_eq!(last_used(&db), T0);
        assert!(validate(&db, &t, T0 + 61 * 60).unwrap());
        assert_eq!(last_used(&db), T0 + 61 * 60);
    }

    #[test]
    fn database_stores_only_token_hash() {
        let (_d, db) = db();
        let t = create(&db, T0).unwrap();
        let stored: Vec<u8> = db
            .with_conn(|c| Ok(c.query_row("SELECT token_hash FROM sessions", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(stored.len(), 32);
        assert_ne!(stored, t.to_cookie_value().as_bytes());
        assert_ne!(stored, hex_to_bytes(t.to_cookie_value()));
    }

    fn hex_to_bytes(h: &str) -> Vec<u8> {
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn credentials_change_wipes_sessions() {
        let (_d, db) = db();
        assert!(reset_if_credentials_changed(&db, [1; 32]).unwrap());
        create(&db, T0).unwrap();
        assert!(!reset_if_credentials_changed(&db, [1; 32]).unwrap());
        assert_eq!(count(&db), 1);
        assert!(reset_if_credentials_changed(&db, [2; 32]).unwrap());
        assert_eq!(count(&db), 0);
    }

    #[test]
    fn purge_removes_only_expired() {
        let (_d, db) = db();
        create(&db, T0).unwrap();
        create(&db, T0 + 20 * DAY).unwrap();
        assert_eq!(purge_expired(&db, T0 + 31 * DAY).unwrap(), 1);
        assert_eq!(count(&db), 1);
    }

    #[test]
    fn prepare_sessions_wipes_everything_when_the_account_changes() {
        let (_d, db) = db();
        assert!(prepare_sessions(&db, [1; 32], T0).unwrap().0);
        create(&db, T0).unwrap();
        assert_eq!(prepare_sessions(&db, [1; 32], T0 + 1).unwrap(), (false, 0));
        assert_eq!(count(&db), 1);
        assert_eq!(prepare_sessions(&db, [2; 32], T0 + 2).unwrap(), (true, 0));
        assert_eq!(count(&db), 0);
    }

    #[test]
    fn prepare_sessions_purges_expired_and_keeps_valid() {
        let (_d, db) = db();
        prepare_sessions(&db, [1; 32], T0).unwrap();
        create(&db, T0).unwrap();
        create(&db, T0 + 20 * DAY).unwrap();
        assert_eq!(
            prepare_sessions(&db, [1; 32], T0 + 31 * DAY).unwrap(),
            (false, 1)
        );
        assert_eq!(count(&db), 1);
    }

    #[test]
    fn parse_rejects_bad_tokens() {
        let ok = "0123456789abcdef".repeat(4);
        assert!(SessionToken::parse(&ok).is_some());
        for bad in [
            String::new(),
            ok[..63].to_string(),
            format!("{ok}a"),
            "g".repeat(64),
            ok.to_uppercase(),
        ] {
            assert!(SessionToken::parse(&bad).is_none(), "{bad}");
        }
    }
}
