//! Sous-commande `reset-password` : n'a besoin que de `CUISINEHUB_DB`.

use std::process::{Command, Output};

use cuisinehub_server::Database;
use cuisinehub_server::auth::{Credentials, clear_generated_password};

fn reset(db: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cuisinehub-server"))
        .arg("reset-password")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("CUISINEHUB_DB", db)
        .output()
        .expect("binaire lancé")
}

#[test]
fn erases_the_generated_password_and_is_idempotent() {
    let dir = tempfile::tempdir().expect("dossier");
    let path = dir.path().join("cuisinehub.db");
    {
        let db = Database::open(&path).expect("base");
        let (mut c, _) = Credentials::from_lookup(|_| None).expect("mode généré");
        assert!(c.resolve_generated(&db).expect("généré").is_some());
    }

    let first = reset(&path);
    assert!(first.status.success());
    assert!(String::from_utf8_lossy(&first.stdout).contains("mot de passe généré effacé"));
    let db = Database::open(&path).expect("base");
    assert!(!clear_generated_password(&db).expect("déjà vide"));

    let second = reset(&path);
    assert!(second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("aucun mot de passe généré"));
}

#[test]
fn refuses_a_missing_database_without_creating_one() {
    let dir = tempfile::tempdir().expect("dossier");
    let path = dir.path().join("absente.db");

    let out = reset(&path);

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("base introuvable") && stderr.contains("absente.db"),
        "{stderr}"
    );
    assert!(!path.exists());
}

#[test]
fn says_it_has_no_effect_while_a_password_variable_is_set() {
    let dir = tempfile::tempdir().expect("dossier");
    let path = dir.path().join("cuisinehub.db");
    drop(Database::open(&path).expect("base"));

    let out = reset(&path);

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("CUISINEHUB_PASSWORD_HASH")
            && stdout.contains("CUISINEHUB_PASSWORD est posé"),
        "{stdout}"
    );
}
