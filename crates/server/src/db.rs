//! Accès à la base SQLite.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::schema;

/// Attente maximale quand la base est verrouillée par une autre écriture.
const BUSY_TIMEOUT_MS: u32 = 5_000;

/// Base, `-wal` et `-shm` (s'ils existent) en 0600 : seul le propriétaire les lit.
#[cfg(unix)]
fn restrict_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        // `set_permissions` suivrait le lien et changerait les droits d'un autre fichier.
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink()) {
            anyhow::bail!(
                "{} est un lien symbolique : refusé",
                Path::new(&file).display()
            );
        }
        match std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
            Err(err) if suffix.is_empty() || err.kind() != std::io::ErrorKind::NotFound => {
                return Err(err)
                    .with_context(|| format!("droits de {}", Path::new(&file).display()));
            }
            _ => {}
        }
    }
    Ok(())
}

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
        // SQLite suivrait le lien (et créerait sa cible) : refus avant toute ouverture.
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            anyhow::bail!("{} est un lien symbolique : refusé", path.display());
        }
        let mut conn = Connection::open(path)
            .with_context(|| format!("ouverture de la base {}", path.display()))?;
        // Avant le mode WAL : les nouveaux -wal et -shm reprennent les droits de la base ; ceux d'un
        // arrêt brutal précédent sont corrigés ici.
        #[cfg(unix)]
        restrict_permissions(path)?;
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
        self.lock()
            .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
            .context("la base ne répond pas")?;
        Ok(())
    }

    /// Mode de journalisation courant (« wal » attendu).
    ///
    /// # Errors
    /// Si la requête échoue.
    pub fn journal_mode(&self) -> Result<String> {
        self.lock()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .context("lecture du mode de journalisation")
    }

    /// Exécute `f` avec la connexion verrouillée.
    ///
    /// # Errors
    /// Si `f` échoue.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        f(&mut self.lock())
    }

    /// Connexion verrouillée. Un verrou empoisonné (panique pendant un accès) est repris : la
    /// `Transaction` en cours a été annulée en se détruisant, et une transaction restée ouverte
    /// autrement est annulée ici.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| {
            tracing::warn!("connexion à la base reprise après une panique");
            self.conn.clear_poison();
            let conn = poisoned.into_inner();
            if !conn.is_autocommit()
                && let Err(err) = conn.execute_batch("ROLLBACK")
            {
                tracing::error!(error = %err, "annulation de la transaction interrompue impossible");
            }
            conn
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use rusqlite::Connection;

    use super::*;

    #[test]
    fn a_panic_holding_the_connection_does_not_disable_the_database() {
        let dir = tempfile::tempdir().expect("dossier");
        let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base");
        let poisoner = db.clone();
        let panicked = std::thread::spawn(move || {
            poisoner.with_conn(|conn| -> Result<()> {
                let tx = conn.transaction()?;
                tx.execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1);")?;
                panic!("panique au milieu d'une transaction");
            })
        })
        .join();
        assert!(panicked.is_err(), "le fil a paniqué");
        db.ping().expect("la base répond encore");
        let missing = db.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 't'",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        });
        assert_eq!(missing.expect("lecture"), 0, "la transaction a été annulée");
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path)
            .expect("fichier")
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn symlinked_database_refuses_before_opening() {
        let dir = tempfile::tempdir().expect("dossier");
        let path = dir.path().join("cuisinehub.db");
        let target = dir.path().join("cible.db");
        std::os::unix::fs::symlink(&target, &path).expect("lien");
        let err = Database::open(&path).err().expect("refus");
        assert!(format!("{err:#}").contains("lien symbolique"), "{err:#}");
        assert!(!target.exists(), "SQLite n'a pas créé la cible du lien");
    }

    #[test]
    fn symlinked_side_file_refuses_to_open() {
        let dir = tempfile::tempdir().expect("dossier");
        let path = dir.path().join("cuisinehub.db");
        let target = dir.path().join("ailleurs");
        std::fs::write(&target, b"").expect("cible");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        std::os::unix::fs::symlink(&target, dir.path().join("cuisinehub.db-wal")).expect("lien");
        let err = Database::open(&path).err().expect("refus");
        assert!(format!("{err:#}").contains("lien symbolique"), "{err:#}");
        assert_eq!(mode(&target), 0o644, "la cible du lien n'est pas modifiée");
    }

    #[test]
    fn database_and_side_files_are_private_to_the_owner() {
        let dir = tempfile::tempdir().expect("dossier");
        let path = dir.path().join("cuisinehub.db");
        // Restes d'un arrêt brutal : copie, base encore ouverte, d'une base avec un -wal non vide, en 0644.
        let source_dir = tempfile::tempdir().expect("dossier");
        let source = source_dir.path().join("cuisinehub.db");
        let crashed = Connection::open(&source).expect("source");
        crashed
            .execute_batch(
                "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
                 CREATE TABLE t (x); INSERT INTO t VALUES (1);",
            )
            .expect("écriture");
        for suffix in ["", "-wal", "-shm"] {
            let side = dir.path().join(format!("cuisinehub.db{suffix}"));
            std::fs::copy(
                source_dir.path().join(format!("cuisinehub.db{suffix}")),
                &side,
            )
            .expect("copie");
            std::fs::set_permissions(&side, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        }
        drop(crashed);
        // La base reste ouverte : SQLite ne supprime pas -wal et -shm.
        let db = Database::open(&path).expect("base");
        db.with_conn(|c| {
            Ok(c.execute("INSERT INTO auth_meta (key, value) VALUES ('k', x'01')", [])?)
        })
        .expect("écriture");
        for suffix in ["", "-wal", "-shm"] {
            let side = dir.path().join(format!("cuisinehub.db{suffix}"));
            assert!(
                side.exists(),
                "{suffix} doit exister pour que le test vérifie quelque chose"
            );
            assert_eq!(mode(&side), 0o600, "{suffix}");
        }
    }
}
