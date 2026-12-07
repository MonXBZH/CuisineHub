//! Accès à la base SQLite.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, anyhow};
use rusqlite::Connection;

use crate::schema;

/// Attente maximale quand la base est verrouillée par une autre écriture.
const BUSY_TIMEOUT_MS: u32 = 5_000;

/// Connexion partagée à la base. Une seule connexion suffit pour le foyer ; les appels
/// bloquants passent par `spawn_blocking` côté HTTP.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Ouvre (ou crée) la base, en mode WAL avec clés étrangères actives.
    ///
    /// # Errors
    /// Si le fichier ne peut être ouvert ou configuré.
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)
            .with_context(|| format!("ouverture de la base {}", path.display()))?;
        // Avant le mode WAL : les fichiers -wal et -shm reprennent les droits de la base.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("droits de la base {}", path.display()))?;
        }
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = {BUSY_TIMEOUT_MS};"
        ))
        .context("configuration de la base")?;
        schema::migrate(&mut conn).context("migration de la base")?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Vérifie que la base répond.
    ///
    /// # Errors
    /// Si la requête échoue.
    pub fn ping(&self) -> Result<()> {
        self.lock()?
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
            .context("la base ne répond pas")?;
        Ok(())
    }

    /// Mode de journalisation courant (« wal » attendu).
    ///
    /// # Errors
    /// Si la requête échoue.
    pub fn journal_mode(&self) -> Result<String> {
        self.lock()?
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .context("lecture du mode de journalisation")
    }

    /// Exécute `f` avec la connexion verrouillée.
    ///
    /// # Errors
    /// Si le verrou est empoisonné ou si `f` échoue.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        f(&mut *self.lock()?)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| anyhow!("connexion à la base inutilisable (verrou empoisonné)"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn database_file_is_private_to_the_owner() {
        let dir = tempfile::tempdir().expect("dossier");
        let path = dir.path().join("cuisinehub.db");
        Database::open(&path).expect("base");
        let mode = std::fs::metadata(&path)
            .expect("fichier")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        for suffix in ["-wal", "-shm"] {
            let side = dir.path().join(format!("cuisinehub.db{suffix}"));
            if let Ok(meta) = std::fs::metadata(&side) {
                assert_eq!(meta.permissions().mode() & 0o777, 0o600, "{suffix}");
            }
        }
    }
}
