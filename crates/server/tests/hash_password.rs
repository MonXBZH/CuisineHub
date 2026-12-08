//! Sous-commande `hash-password` : fonctionne sans aucune configuration, entrée par un tube.

use std::io::Write;
use std::process::{Command, Output, Stdio};

/// Lance le binaire avec un environnement vidé (seul `PATH` reste) et `input` sur stdin.
fn hash_password(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cuisinehub-server"))
        .arg("hash-password")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("binaire lancé");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("saisie envoyée");
    child.wait_with_output().expect("fin du binaire")
}

#[test]
fn prints_an_argon2id_hash_without_any_configuration() {
    let out = hash_password("essai-de-cuisine-42\nessai-de-cuisine-42\n");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("$argon2id$"));
}

#[test]
fn refuses_two_different_entries() {
    let out = hash_password("essai-de-cuisine-42\nautre-mot-de-passe\n");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("différentes"));
    assert!(out.stdout.is_empty(), "aucune empreinte sur stdout");
}

#[test]
fn refuses_a_password_shorter_than_12_characters() {
    let out = hash_password("onze-chars1\nonze-chars1\n");
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "aucune empreinte sur stdout");
    assert!(String::from_utf8_lossy(&out.stderr).contains("12 caractères"));
}
