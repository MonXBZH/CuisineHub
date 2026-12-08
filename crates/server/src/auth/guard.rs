//! Middleware : toute route protégée exige une session valable (échec = fermé).

use std::fmt::Write;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};

use super::client::first_time;
use super::{ClientInfo, SessionToken, client_info, may_log_in, same_origin, validate};
use crate::AppState;

/// Nom du cookie de session (`__Host-` : `Secure`, `Path=/`, sans `Domain`).
pub const COOKIE_NAME: &str = "__Host-cuisinehub_session";

/// Le refus de session hors proxy n'est signalé en `warn` qu'une fois par processus (inondation).
static WARNED_SESSION_REFUSED: AtomicBool = AtomicBool::new(false);

/// Secondes Unix actuelles (l'horloge n'est lue que dans la couche HTTP).
#[must_use]
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// Jeton de session du cookie, s'il est présent et bien formé.
pub fn session_token(headers: &HeaderMap) -> Option<SessionToken> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .and_then(|(_, value)| SessionToken::parse(value))
}

/// Encodage pourcent de tout sauf les caractères non réservés.
fn encode(raw: &str) -> String {
    raw.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

fn anonymous(req: &Request) -> Response {
    let path = req.uri().path();
    if path == "/api" || path.starts_with("/api/") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Seul un GET peut être rejoué après la connexion.
    let back = if req.method() == Method::GET {
        req.uri().path_and_query().map_or(path, |pq| pq.as_str())
    } else {
        "/"
    };
    Redirect::to(&format!("/login?next={}", encode(back))).into_response()
}

/// Protection CSRF : toute méthode non sûre doit venir de ce site.
fn origin_allowed(info: &ClientInfo, req: &Request) -> bool {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    let ok = same_origin(req.headers(), info);
    if !ok {
        tracing::warn!(ip = %info.ip, "requête refusée : origine différente ou absente");
    }
    ok
}

/// Résultat d'une tâche bloquante sur la base ; en cas d'échec ou d'interruption : journal, puis 503.
pub(super) fn blocking_outcome<T>(
    joined: Result<anyhow::Result<T>, tokio::task::JoinError>,
    what: &str,
) -> Result<T, StatusCode> {
    match joined {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => {
            tracing::error!(error = %err, "{what} impossible");
            Err(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(err) => {
            tracing::error!(error = %err, "{what} interrompu");
            Err(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

/// Laisse passer une session valable ; sinon 401 (API), 303 vers la connexion, ou 503 si la
/// base ne peut pas répondre (jamais d'accès accordé par défaut).
pub async fn require_session(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let Some(token) = session_token(req.headers()) else {
        return anonymous(&req);
    };
    // Même règle que `/login` : une session ne se présente ni en HTTP clair ni hors du proxy.
    let info = client_info(peer, req.headers(), state.auth.trusted_proxy.as_ref());
    if !may_log_in(&info) {
        if first_time(&WARNED_SESSION_REFUSED) {
            tracing::warn!(ip = %info.ip, "session refusée : ni proxy HTTPS ni local (les suivantes en debug)");
        } else {
            tracing::debug!(ip = %info.ip, "session refusée : ni proxy HTTPS ni local");
        }
        return StatusCode::FORBIDDEN.into_response();
    }
    let db = state.db.clone();
    let checked = tokio::task::spawn_blocking(move || validate(&db, &token, unix_now())).await;
    match blocking_outcome(checked, "vérification de session") {
        Ok(true) => {
            if !origin_allowed(&info, &req) {
                return StatusCode::FORBIDDEN.into_response();
            }
            next.run(req).await
        }
        Ok(false) => anonymous(&req),
        Err(status) => status.into_response(),
    }
}
