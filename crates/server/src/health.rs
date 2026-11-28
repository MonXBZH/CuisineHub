//! Santé du service : route `GET /health` et sonde en ligne de commande pour Docker.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;

use crate::db::Database;

/// Délai de la sonde : au-delà, le conteneur est jugé malade.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Taille lue de la réponse : la ligne de statut suffit.
const PROBE_READ_LIMIT: u64 = 1024;

/// Corps de la réponse de santé.
#[derive(Debug, Serialize)]
pub struct Health {
    status: &'static str,
    database: &'static str,
    version: &'static str,
}

/// `GET /health` : 200 si le service et la base répondent, 503 sinon (sans détail interne).
pub async fn health(State(db): State<Database>) -> (StatusCode, Json<Health>) {
    let ping = tokio::task::spawn_blocking(move || db.ping()).await;
    let database_ok = match ping {
        Ok(Ok(())) => true,
        Ok(Err(err)) => {
            tracing::error!(error = %err, "base indisponible");
            false
        }
        Err(err) => {
            tracing::error!(error = %err, "vérification de la base interrompue");
            false
        }
    };
    let (code, status, database) = if database_ok {
        (StatusCode::OK, "ok", "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "error", "unavailable")
    };
    (
        code,
        Json(Health {
            status,
            database,
            version: env!("CARGO_PKG_VERSION"),
        }),
    )
}

/// Interroge `GET /health` sur `addr` : `Ok` seulement pour un statut 200.
/// Sert au `HEALTHCHECK` de l'image (pas de shell ni de curl dans l'image distroless).
///
/// # Errors
/// Connexion impossible, délai dépassé ou statut différent de 200.
pub fn probe(addr: SocketAddr) -> Result<()> {
    let mut stream = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT)
        .with_context(|| format!("connexion à {addr}"))?;
    stream.set_read_timeout(Some(PROBE_TIMEOUT))?;
    stream.set_write_timeout(Some(PROBE_TIMEOUT))?;
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .context("envoi de la requête")?;

    let mut response = String::new();
    stream
        .take(PROBE_READ_LIMIT)
        .read_to_string(&mut response)
        .context("lecture de la réponse")?;
    let status = response.split_whitespace().nth(1).unwrap_or_default();
    if status != "200" {
        bail!("service en mauvaise santé (statut « {status} »)");
    }
    Ok(())
}
