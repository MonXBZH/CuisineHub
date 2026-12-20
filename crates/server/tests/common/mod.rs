//! Outils partagés des tests d'intégration : hub en base temporaire, requêtes via le proxy,
//! connexion.

// Chaque fichier de test n'utilise qu'une partie des outils.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{HeaderMap, Request, Response, StatusCode, header};
use cuisinehub_server::auth::Secret;
use cuisinehub_server::{Config, Database, app};
use http_body_util::BodyExt;
use tower::ServiceExt;

pub const USER: &str = "famille";
pub const PASSWORD: &str = "pot-au-feu-2026";
pub const COOKIE_NAME: &str = "__Host-cuisinehub_session";
pub const HOST: &str = "hub.example";

/// Compte de test : le hachage argon2 n'est calculé qu'une fois.
pub fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        Config::from_lookup(|key| match key {
            "CUISINEHUB_USER" => Some(USER.to_owned()),
            "CUISINEHUB_PASSWORD" => Some(PASSWORD.to_owned()),
            "CUISINEHUB_TRUSTED_PROXY" => Some("10.0.0.0/24".to_owned()),
            // Jamais d'appel à Internet depuis les tests.
            "CUISINEHUB_OFF_URL" => Some(String::new()),
            _ => None,
        })
        .expect("configuration de test")
    })
}

pub struct Hub {
    pub router: Router,
    pub db: Database,
    pub _dir: tempfile::TempDir,
}

pub fn hub() -> Hub {
    let dir = tempfile::tempdir().expect("dossier temporaire");
    let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base ouverte");
    Hub {
        router: app(db.clone(), config()),
        db,
        _dir: dir,
    }
}

/// Comme [`hub`], avec Open Food Facts pointé sur `off_url` (faux serveur local).
pub fn hub_with_off(off_url: &str) -> Hub {
    let dir = tempfile::tempdir().expect("dossier temporaire");
    let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base ouverte");
    let config = Config {
        off_url: Some(off_url.to_owned()),
        ..config().clone()
    };
    Hub {
        router: app(db.clone(), &config),
        db,
        _dir: dir,
    }
}

/// Clé MCP des tests.
pub const MCP_KEY: &str = "0123456789abcdef0123456789abcdef";

/// Comme [`hub`], avec le MCP ouvert par [`MCP_KEY`].
pub fn hub_with_mcp() -> Hub {
    let dir = tempfile::tempdir().expect("dossier temporaire");
    let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base ouverte");
    let config = Config {
        mcp_key: Some(Secret::new(MCP_KEY)),
        ..config().clone()
    };
    Hub {
        router: app(db.clone(), &config),
        db,
        _dir: dir,
    }
}

pub fn peer(addr: &str) -> SocketAddr {
    addr.parse().expect("adresse")
}

impl Hub {
    pub async fn send(&self, from: &str, req: Request<Body>) -> Response<Body> {
        self.router
            .clone()
            .layer(MockConnectInfo(peer(from)))
            .oneshot(req)
            .await
            .expect("réponse")
    }
}

/// Requête telle que le RP la transmet : pair de confiance, HTTPS, `Host` et `Origin` cohérents.
pub fn via_proxy(method: &str, uri: &str, visitor: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, format!("https://{HOST}"))
        .header("x-forwarded-for", visitor)
        .header("x-forwarded-proto", "https")
}

pub fn login_request(visitor: &str, user: &str, password: &str, next: &str) -> Request<Body> {
    let body = format!("user={user}&password={password}&next={next}");
    via_proxy("POST", "/login", visitor)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .expect("requête")
}

pub const PROXY_PEER: &str = "10.0.0.2:4000";

pub async fn text(response: Response<Body>) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("corps")
        .to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf-8")
}

pub fn header_of<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .unwrap_or_else(|| panic!("en-tête {name} absent"))
        .to_str()
        .expect("ascii")
}

/// « nom=valeur » du cookie de session posé par la réponse.
pub fn session_cookie(response: &Response<Body>) -> String {
    header_of(response.headers(), "set-cookie")
        .split(';')
        .next()
        .expect("cookie")
        .to_owned()
}

pub async fn log_in(hub: &Hub, visitor: &str) -> String {
    let response = hub
        .send(PROXY_PEER, login_request(visitor, USER, PASSWORD, "%2F"))
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    session_cookie(&response)
}

/// GET d'un navigateur passé par le proxy (HTTPS), avec son cookie.
pub fn get_with_cookie(uri: &str, cookie: &str) -> Request<Body> {
    Request::get(uri)
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-forwarded-proto", "https")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("requête")
}

pub fn anonymous_get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).expect("requête")
}

/// Prochain événement `changed` du flux, ou `None` après 5 s.
pub async fn next_change(stream: &mut Response<Body>) -> Option<String> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let frame = stream.body_mut().frame().await?.ok()?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            let chunk = String::from_utf8(data.to_vec()).ok()?;
            if chunk.contains("event: changed") {
                return chunk
                    .lines()
                    .find_map(|l| l.strip_prefix("data: "))
                    .map(str::to_owned);
            }
        }
    })
    .await
    .ok()
    .flatten()
}
