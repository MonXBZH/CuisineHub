//! Fichiers de l'écran (Leptos) servis derrière la session.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, Response, StatusCode, header};
use cuisinehub_server::{Config, Database, app};
use http_body_util::BodyExt;
use tower::ServiceExt;

const USER: &str = "famille";
const PASSWORD: &str = "pot-au-feu-2026";
const HOST: &str = "hub.example";
const PROXY_PEER: &str = "10.0.0.2:4000";
const INDEX: &str = "<!doctype html><title>écran</title>";
const WASM: &[u8] = b"\0asm\x01\0\0\0";

/// Compte de test : le hachage argon2 n'est calculé qu'une fois.
fn base_config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        Config::from_lookup(|key| match key {
            "CUISINEHUB_USER" => Some(USER.to_owned()),
            "CUISINEHUB_PASSWORD" => Some(PASSWORD.to_owned()),
            "CUISINEHUB_TRUSTED_PROXY" => Some("10.0.0.0/24".to_owned()),
            _ => None,
        })
        .expect("configuration de test")
    })
}

struct Hub {
    router: Router,
    _dir: tempfile::TempDir,
}

/// Hub dont l'écran est un dossier temporaire (`with_web`) ou absent.
fn hub(with_web: bool) -> Hub {
    let dir = tempfile::tempdir().expect("dossier temporaire");
    let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base ouverte");
    let web_dir = with_web.then(|| {
        let web: PathBuf = dir.path().join("web");
        std::fs::create_dir(&web).expect("dossier web");
        std::fs::write(web.join("index.html"), INDEX).expect("index");
        std::fs::write(web.join("app-abc123.wasm"), WASM).expect("wasm");
        web
    });
    let config = Config {
        web_dir,
        ..base_config().clone()
    };
    Hub {
        router: app(db, &config),
        _dir: dir,
    }
}

impl Hub {
    async fn send(&self, req: Request<Body>) -> Response<Body> {
        self.router
            .clone()
            .layer(MockConnectInfo(
                PROXY_PEER.parse::<SocketAddr>().expect("adresse"),
            ))
            .oneshot(req)
            .await
            .expect("réponse")
    }

    async fn log_in(&self) -> String {
        let response = self
            .send(
                Request::post("/login")
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, format!("https://{HOST}"))
                    .header("x-forwarded-for", "203.0.113.7")
                    .header("x-forwarded-proto", "https")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "user={USER}&password={PASSWORD}&next=%2F"
                    )))
                    .expect("requête"),
            )
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        header_of(&response, "set-cookie")
            .split(';')
            .next()
            .expect("cookie")
            .to_owned()
    }
}

fn get(uri: &str, cookie: Option<&str>) -> Request<Body> {
    let builder = Request::get(uri)
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-forwarded-proto", "https");
    match cookie {
        Some(cookie) => builder.header(header::COOKIE, cookie),
        None => builder,
    }
    .body(Body::empty())
    .expect("requête")
}

fn header_of<'a>(response: &'a Response<Body>, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .unwrap_or_else(|| panic!("en-tête {name} absent"))
        .to_str()
        .expect("ascii")
}

async fn bytes(response: Response<Body>) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .expect("corps")
        .to_bytes()
        .to_vec()
}

#[tokio::test]
async fn serves_index_behind_session() {
    let hub = hub(true);
    let anonymous = hub.send(get("/", None)).await;
    assert_eq!(anonymous.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_of(&anonymous, "location"), "/login?next=%2F");

    let cookie = hub.log_in().await;
    let response = hub.send(get("/", Some(&cookie))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_of(&response, "cache-control"), "no-store");
    assert!(header_of(&response, "content-type").starts_with("text/html"));
    assert_eq!(
        String::from_utf8(bytes(response).await).expect("utf-8"),
        INDEX
    );
}

#[tokio::test]
async fn serves_hashed_asset_with_long_cache() {
    let hub = hub(true);
    let anonymous = hub.send(get("/app-abc123.wasm", None)).await;
    assert_eq!(anonymous.status(), StatusCode::SEE_OTHER);

    let cookie = hub.log_in().await;
    let response = hub.send(get("/app-abc123.wasm", Some(&cookie))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_of(&response, "cache-control"),
        "private, max-age=31536000, immutable"
    );
    assert_eq!(header_of(&response, "content-type"), "application/wasm");
    assert_eq!(bytes(response).await, WASM);

    let missing = hub.send(get("/absent-abc123.wasm", Some(&cookie))).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(header_of(&missing, "cache-control"), "no-store");
}

#[tokio::test]
async fn web_dir_does_not_leak_outside_files() {
    let hub = hub(true);
    let cookie = hub.log_in().await;
    for uri in [
        "/../cuisinehub.db",
        "/%2e%2e/cuisinehub.db",
        "/..%2fcuisinehub.db",
    ] {
        let response = hub.send(get(uri, Some(&cookie))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn wasm_csp_allows_wasm_but_no_inline_script() {
    let hub = hub(true);
    let cookie = hub.log_in().await;
    let response = hub.send(get("/", Some(&cookie))).await;
    let csp = header_of(&response, "content-security-policy");
    assert!(csp.contains("default-src 'self'"), "{csp}");
    let script_src = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("script-src "))
        .unwrap_or_else(|| panic!("script-src absent : {csp}"));
    assert_eq!(script_src, "script-src 'self' 'wasm-unsafe-eval'");
    assert!(!script_src.contains("'unsafe-inline'"));
}

#[tokio::test]
async fn no_web_dir_keeps_connected_page() {
    let hub = hub(false);
    let cookie = hub.log_in().await;
    let response = hub.send(get("/", Some(&cookie))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = String::from_utf8(bytes(response).await).expect("utf-8");
    assert!(body.contains("Connecté"));
    let asset = hub.send(get("/app-abc123.wasm", Some(&cookie))).await;
    assert_eq!(asset.status(), StatusCode::NOT_FOUND);
}
