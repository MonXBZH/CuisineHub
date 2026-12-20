//! Routes de connexion, déconnexion et page d'accueil, avec les en-têtes de sécurité.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use axum::Form;
use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{any, get, post};
use serde::Deserialize;
use tokio::sync::Semaphore;
use tower_http::services::ServeDir;
use zeroize::Zeroizing;

use super::client::first_time;
use super::guard::{COOKIE_NAME, blocking_outcome, require_session, session_token, unix_now};
use super::pages::{home_page, login_page, login_sheet};
use super::{
    ClientInfo, Credentials, Limiter, Refusal, SessionToken, TrustedProxy, client_info,
    create_replacing, may_log_in, purge_expired, revoke, safe_next, same_origin,
};
use crate::{AppState, Config};

const LOGIN_BODY_LIMIT: usize = 4096;
const COOKIE_MAX_AGE_SECS: i64 = 7_776_000;
const COOKIE_ATTRIBUTES: &str = "Path=/; Secure; HttpOnly; SameSite=Strict";
const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'";
/// Fichiers à empreinte de `trunk` : leur nom change avec leur contenu. `private` : servis
/// derrière la session, aucun cache partagé ne doit les garder.
const IMMUTABLE: &str = "private, max-age=31536000, immutable";
static WARNED_INDEX_UNREADABLE: AtomicBool = AtomicBool::new(false);
const BAD_LOGIN: &str = "Identifiant ou mot de passe incorrect";

/// État d'authentification partagé par les requêtes.
pub struct AuthState {
    credentials: Credentials,
    limiter: Limiter,
    pub(crate) trusted_proxy: Option<TrustedProxy>,
    /// Une seule vérification argon2 à la fois (mémoire et processeur bornés).
    verify_slots: Arc<Semaphore>,
}

impl AuthState {
    /// État initial d'après la configuration et les clients déjà connus (voir `load_known_clients`).
    #[must_use]
    pub fn new(config: &Config, known_clients: Vec<IpAddr>) -> Self {
        Self {
            credentials: config.credentials.clone(),
            limiter: Limiter::with_known(known_clients),
            trusted_proxy: config.trusted_proxy,
            verify_slots: Arc::new(Semaphore::new(1)),
        }
    }
}

/// Routes d'authentification et pages protégées (tout sauf `/health`).
pub fn routes(state: &AppState) -> Router<AppState> {
    let protected = Router::new()
        .route("/", get(home))
        .route("/logout", post(logout))
        .nest("/api", crate::api::routes());
    let protected = with_screen_files(protected, state.web_dir.as_deref())
        .layer(from_fn_with_state(state.clone(), require_session));
    Router::new()
        .route(
            "/login",
            get(login_form)
                .post(login_submit)
                .layer(DefaultBodyLimit::max(LOGIN_BODY_LIMIT)),
        )
        // Feuille de la page de connexion, publique : la CSP refuse tout style en ligne.
        .route("/login.css", get(login_sheet))
        .merge(crate::api::mcp_route(state))
        // Une IA y cherche OAuth avant de demander une clé : 404, pas la page de connexion.
        .route(
            "/.well-known/{*path}",
            any(|| async { StatusCode::NOT_FOUND }),
        )
        .merge(protected)
}

/// Fichiers de l'écran en repli des routes de `router` (404 sans dossier).
fn with_screen_files<S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    web_dir: Option<&std::path::Path>,
) -> Router<S> {
    match web_dir {
        // Le cache long ne s'applique qu'aux fichiers, jamais aux routes (`/api/…`).
        Some(dir) => router.fallback_service(
            Router::new()
                .fallback_service(ServeDir::new(dir).append_index_html_on_directories(false))
                .layer(from_fn(long_cache_for_hashed)),
        ),
        None => router.fallback(|| async { StatusCode::NOT_FOUND }),
    }
}

/// En-têtes de sécurité de toute réponse (posés au plus haut de l'application, voir `app_until`).
pub(crate) async fn security_headers(mut response: Response) -> Response {
    let h = response.headers_mut();
    // Seuls les fichiers à empreinte posent leur propre cache (voir `long_cache_for_hashed`).
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(self), microphone=(), geolocation=()"),
    );
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

/// L'écran (`index.html` de `trunk`) s'il est installé, sinon la page « Connecté ».
async fn home(State(state): State<AppState>) -> Html<String> {
    if let Some(dir) = &state.web_dir {
        match tokio::fs::read_to_string(dir.join("index.html")).await {
            Ok(index) => return Html(index),
            // Vérifié au démarrage : une disparition ensuite n'est signalée qu'une fois.
            Err(err) if first_time(&WARNED_INDEX_UNREADABLE) => {
                tracing::warn!(error = %err, "index.html de l'écran illisible (les suivantes en debug)");
            }
            Err(err) => tracing::debug!(error = %err, "index.html de l'écran illisible"),
        }
    }
    home_page()
}

/// Nom produit par `trunk` avec empreinte : `nom-<hex>.ext` ou `nom-<hex>_bg.wasm`.
fn is_hashed(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or_default();
    let stem = file.split('.').next().unwrap_or_default();
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    stem.rsplit_once('-').is_some_and(|(name, hash)| {
        !name.is_empty() && hash.len() >= 6 && hash.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// Cache long pour les fichiers à empreinte servis avec succès ; le reste garde `no-store`.
async fn long_cache_for_hashed(req: Request, next: Next) -> Response {
    let hashed = is_hashed(req.uri().path());
    let mut response = next.run(req).await;
    if hashed && response.status() == StatusCode::OK {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    }
    response
}

#[derive(Deserialize)]
struct LoginQuery {
    next: Option<String>,
}

async fn login_form(Query(query): Query<LoginQuery>) -> Html<String> {
    login_page(None, &safe_next(query.next.as_deref()))
}

#[derive(Deserialize)]
struct LoginForm {
    user: String,
    password: String,
    next: Option<String>,
}

fn refuse(status: StatusCode, message: &str, next: &str) -> Response {
    (status, login_page(Some(message), next)).into_response()
}

fn session_cookie(value: &str, max_age: i64) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{COOKIE_NAME}={value}; {COOKIE_ATTRIBUTES}; Max-Age={max_age}"
    ))
    .expect("cookie ASCII")
}

fn minutes_label(wait: Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60).max(1);
    format!(
        "Trop d'essais, réessaie dans {minutes} minute{}",
        if minutes > 1 { "s" } else { "" }
    )
}

fn origin_ok(headers: &HeaderMap, info: &ClientInfo) -> bool {
    let ok = same_origin(headers, info);
    if !ok {
        tracing::warn!(ip = %info.ip, "POST refusé : origine différente ou absente");
    }
    ok
}

async fn login_submit(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    // Dès l'entrée : tous les retours anticipés effacent le mot de passe quand c'est possible.
    let password = Zeroizing::new(form.password);
    let auth = Arc::clone(&state.auth);
    let info = client_info(peer, &headers, auth.trusted_proxy.as_ref());
    let next = safe_next(form.next.as_deref());
    if !may_log_in(&info) {
        tracing::warn!(ip = %info.ip, "connexion refusée : ni proxy HTTPS ni local");
        return refuse(
            StatusCode::FORBIDDEN,
            "Passe par l'adresse HTTPS du hub",
            &next,
        );
    }
    if !origin_ok(&headers, &info) {
        return refuse(StatusCode::FORBIDDEN, "Requête refusée", &next);
    }
    let attempt = match auth.limiter.reserve(info.ip, Instant::now()) {
        Ok(attempt) => attempt,
        Err(Refusal { wait, global }) => {
            tracing::warn!(ip = %info.ip, global, wait_secs = wait.as_secs(), "connexion bloquée");
            return refuse(StatusCode::TOO_MANY_REQUESTS, &minutes_label(wait), &next);
        }
    };
    let verified = verify_blocking(&auth, form.user, password).await;
    let client = attempt.key();
    match verified {
        Ok(true) => attempt.succeed(),
        Ok(false) => {
            attempt.fail(Instant::now());
            tracing::warn!(ip = %info.ip, "échec de connexion");
            return refuse(StatusCode::UNAUTHORIZED, BAD_LOGIN, &next);
        }
        Err(status) => return status.into_response(),
    }
    open_session(state, session_token(&headers), client, &next).await
}

/// Vérifie le couple hors du runtime, une vérification à la fois.
///
/// Le permis voyage dans la tâche bloquante : si le client coupe, le calcul (non annulable)
/// continue et garde sa place jusqu'à sa fin.
async fn verify_blocking(
    auth: &Arc<AuthState>,
    user: String,
    password: Zeroizing<String>,
) -> Result<bool, StatusCode> {
    let Ok(permit) = Arc::clone(&auth.verify_slots).acquire_owned().await else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    let checker = Arc::clone(auth);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        checker.credentials.verify(&user, &password)
    })
    .await
    .map_err(|err| {
        tracing::error!(error = %err, "vérification du mot de passe interrompue");
        StatusCode::SERVICE_UNAVAILABLE
    })
}

async fn open_session(
    state: AppState,
    previous: Option<SessionToken>,
    client: IpAddr,
    next: &str,
) -> Response {
    let db = state.db;
    let created = tokio::task::spawn_blocking(move || {
        let now = unix_now();
        // Le ménage ne doit pas empêcher la connexion.
        if let Err(err) = purge_expired(&db, now) {
            tracing::warn!(error = %err, "purge des sessions expirées impossible");
        }
        // L'ancienne session ne survit pas à une nouvelle connexion, sauf si la création échoue.
        create_replacing(&db, previous.as_ref(), now, Some(client))
    })
    .await;
    match blocking_outcome(created, "création de session") {
        Ok(token) => {
            let mut response = Redirect::to(next).into_response();
            response.headers_mut().insert(
                header::SET_COOKIE,
                session_cookie(token.to_cookie_value(), COOKIE_MAX_AGE_SECS),
            );
            response
        }
        Err(status) => status.into_response(),
    }
}

async fn logout(State(state): State<AppState>, req: Request) -> Response {
    let headers = req.headers();
    // L'origine a déjà été contrôlée par `require_session`.
    if let Some(token) = session_token(headers) {
        let db = state.db.clone();
        let revoked = tokio::task::spawn_blocking(move || revoke(&db, &token)).await;
        if let Err(status) = blocking_outcome(revoked, "révocation de la session") {
            return status.into_response();
        }
    }
    let mut response = Redirect::to("/login").into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, session_cookie("", 0));
    response
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn auth() -> Arc<AuthState> {
        let config = Config::from_lookup(|key| match key {
            "CUISINEHUB_USER" => Some("marie".to_owned()),
            "CUISINEHUB_PASSWORD" => Some("un-mot-de-passe-long".to_owned()),
            _ => None,
        })
        .expect("configuration");
        Arc::new(AuthState::new(&config, Vec::new()))
    }

    #[test]
    fn hashed_names_are_trunk_outputs_only() {
        for hashed in [
            "/app-abc123.wasm",
            "/cuisine-web-9f86d081884c7d65.js",
            "/cuisine-web-9f86d081884c7d65_bg.wasm",
            "/style-0123456789abcdef.css",
        ] {
            assert!(is_hashed(hashed), "{hashed}");
        }
        for plain in [
            "/",
            "/index.html",
            "/start.js",
            "/cuisine-web.js",
            "/-abcdef.js",
            "/app-abc12.wasm",
            "/app-abcxyz.wasm",
        ] {
            assert!(!is_hashed(plain), "{plain}");
        }
    }

    #[tokio::test]
    async fn long_cache_only_for_screen_files() {
        use axum::body::Body;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().expect("dossier");
        std::fs::write(dir.path().join("app-abc123.wasm"), b"\0asm").expect("wasm");
        let router = with_screen_files(
            Router::new().route("/api/export-abc123", get(|| async { "ok" })),
            Some(dir.path()),
        );
        let cache_of = |uri: &'static str| {
            let router = router.clone();
            async move {
                let response = router
                    .oneshot(Request::get(uri).body(Body::empty()).expect("requête"))
                    .await
                    .expect("réponse");
                assert_eq!(response.status(), StatusCode::OK, "{uri}");
                response.headers().get(header::CACHE_CONTROL).cloned()
            }
        };
        assert_eq!(cache_of("/api/export-abc123").await, None);
        assert_eq!(
            cache_of("/app-abc123.wasm").await,
            Some(HeaderValue::from_static(IMMUTABLE))
        );
    }

    #[tokio::test]
    async fn argon2_slot_is_held_until_the_computation_ends_even_if_the_handler_is_dropped() {
        let auth = auth();
        let task = tokio::spawn({
            let auth = Arc::clone(&auth);
            async move {
                verify_blocking(&auth, "marie".to_owned(), Zeroizing::new("faux".to_owned())).await
            }
        });
        while auth.verify_slots.available_permits() > 0 {
            tokio::task::yield_now().await;
        }
        // 0 permis : le calcul est lancé. Le client coupe, le futur du handler disparaît.
        task.abort();
        let _ = task.await;
        assert_eq!(
            auth.verify_slots.available_permits(),
            0,
            "le permis a été rendu avant la fin du calcul"
        );
        tokio::time::timeout(Duration::from_secs(30), async {
            while auth.verify_slots.available_permits() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("le permis doit revenir quand le calcul se termine");
    }
}
