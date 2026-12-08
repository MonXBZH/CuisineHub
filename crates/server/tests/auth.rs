//! Connexion, sessions et protection des routes, sur l'application axum complète.

use std::net::SocketAddr;
use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{HeaderMap, Request, Response, StatusCode, header};
use cuisinehub_server::{Config, Database, app};
use http_body_util::BodyExt;
use tower::ServiceExt;

const USER: &str = "famille";
const PASSWORD: &str = "pot-au-feu-2026";
const COOKIE_NAME: &str = "__Host-cuisinehub_session";
const HOST: &str = "hub.example";

/// Compte de test : le hachage argon2 n'est calculé qu'une fois.
fn config() -> &'static Config {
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
    db: Database,
    _dir: tempfile::TempDir,
}

fn hub() -> Hub {
    let dir = tempfile::tempdir().expect("dossier temporaire");
    let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base ouverte");
    Hub {
        router: app(db.clone(), config()),
        db,
        _dir: dir,
    }
}

fn peer(addr: &str) -> SocketAddr {
    addr.parse().expect("adresse")
}

impl Hub {
    async fn send(&self, from: &str, req: Request<Body>) -> Response<Body> {
        self.router
            .clone()
            .layer(MockConnectInfo(peer(from)))
            .oneshot(req)
            .await
            .expect("réponse")
    }
}

/// Requête telle que le RP la transmet : pair de confiance, HTTPS, `Host` et `Origin` cohérents.
fn via_proxy(method: &str, uri: &str, visitor: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, format!("https://{HOST}"))
        .header("x-forwarded-for", visitor)
        .header("x-forwarded-proto", "https")
}

fn login_request(visitor: &str, user: &str, password: &str, next: &str) -> Request<Body> {
    let body = format!("user={user}&password={password}&next={next}");
    via_proxy("POST", "/login", visitor)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .expect("requête")
}

const PROXY_PEER: &str = "10.0.0.2:4000";

async fn text(response: Response<Body>) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("corps")
        .to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf-8")
}

fn header_of<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .unwrap_or_else(|| panic!("en-tête {name} absent"))
        .to_str()
        .expect("ascii")
}

/// « nom=valeur » du cookie de session posé par la réponse.
fn session_cookie(response: &Response<Body>) -> String {
    header_of(response.headers(), "set-cookie")
        .split(';')
        .next()
        .expect("cookie")
        .to_owned()
}

async fn log_in(hub: &Hub, visitor: &str) -> String {
    let response = hub
        .send(PROXY_PEER, login_request(visitor, USER, PASSWORD, "%2F"))
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    session_cookie(&response)
}

/// GET d'un navigateur passé par le proxy (HTTPS), avec son cookie.
fn get_with_cookie(uri: &str, cookie: &str) -> Request<Body> {
    Request::get(uri)
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-forwarded-proto", "https")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("requête")
}

fn anonymous_get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).expect("requête")
}

#[tokio::test]
async fn health_stays_public() {
    let hub = hub();
    let response = hub.send("192.168.1.9:1", anonymous_get("/health")).await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn anonymous_page_redirects_to_login() {
    let hub = hub();
    let response = hub.send("192.168.1.9:1", anonymous_get("/stock")).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        header_of(response.headers(), "location"),
        "/login?next=%2Fstock"
    );
}

#[tokio::test]
async fn anonymous_api_gets_401() {
    let hub = hub();
    let response = hub.send("192.168.1.9:1", anonymous_get("/api/x")).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_via_proxy_sets_secure_cookie() {
    let hub = hub();
    let response = hub
        .send(
            PROXY_PEER,
            login_request("203.0.113.7", USER, PASSWORD, "%2Fstock"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_of(response.headers(), "location"), "/stock");
    let cookie = header_of(response.headers(), "set-cookie");
    assert!(cookie.starts_with(COOKIE_NAME), "{cookie}");
    for attribute in [
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=7776000",
    ] {
        assert!(cookie.contains(attribute), "{attribute} absent de {cookie}");
    }
    assert!(!cookie.contains("Domain"), "{cookie}");
}

#[tokio::test]
async fn session_cookie_opens_home() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    let response = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(text(response).await.contains("Se déconnecter"));
}

#[tokio::test]
async fn session_is_refused_outside_https_proxy_and_local() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    // Direct depuis le réseau, sans proxy : le cookie ne vaut rien.
    let direct = Request::get("/")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("requête");
    assert_eq!(
        hub.send("192.168.1.9:1", direct).await.status(),
        StatusCode::FORBIDDEN
    );
    // Via le proxy mais en HTTP clair : refusé aussi.
    let plain = Request::get("/")
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-forwarded-proto", "http")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, plain).await.status(),
        StatusCode::FORBIDDEN
    );
    // En local (boucle locale, sans en-tête de transfert) : accepté.
    let local = Request::get("/")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("requête");
    assert_eq!(
        hub.send("127.0.0.1:1", local).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn wrong_password_shows_generic_error() {
    let hub = hub();
    let response = hub
        .send(
            PROXY_PEER,
            login_request("203.0.113.7", USER, "mauvais", "%2F"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get("set-cookie").is_none());
    assert!(
        text(response)
            .await
            .contains("Identifiant ou mot de passe incorrect")
    );
}

#[tokio::test]
async fn login_refused_outside_proxy() {
    let hub = hub();
    let request = Request::post("/login")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, format!("https://{HOST}"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
            "user={USER}&password={PASSWORD}&next=%2F"
        )))
        .expect("requête");
    let response = hub.send("192.168.1.9:1", request).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(response.headers().get("set-cookie").is_none());
    assert!(
        text(response)
            .await
            .contains("Passe par l&#39;adresse HTTPS du hub")
    );
}

#[tokio::test]
async fn login_refused_without_same_origin() {
    let hub = hub();
    let body = || Body::from(format!("user={USER}&password={PASSWORD}&next=%2F"));
    let foreign = via_proxy("POST", "/login", "203.0.113.7")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body())
        .map(|mut r| {
            r.headers_mut().insert(
                header::ORIGIN,
                "https://evil.example".parse().expect("valeur"),
            );
            r
        })
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, foreign).await.status(),
        StatusCode::FORBIDDEN
    );

    let bare = Request::post("/login")
        .header(header::HOST, HOST)
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-forwarded-proto", "https")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body())
        .expect("requête");
    let response = hub.send(PROXY_PEER, bare).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(response.headers().get("set-cookie").is_none());
}

#[tokio::test]
async fn sixth_failure_is_locked() {
    let hub = hub();
    for _ in 0..5 {
        let response = hub
            .send(
                PROXY_PEER,
                login_request("203.0.113.7", USER, "mauvais", "%2F"),
            )
            .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    // Même avec le bon mot de passe : l'IP est bloquée.
    let locked = hub
        .send(
            PROXY_PEER,
            login_request("203.0.113.7", USER, PASSWORD, "%2F"),
        )
        .await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        text(locked)
            .await
            .contains("Trop d&#39;essais, réessaie dans 15 minutes")
    );

    let other = hub
        .send(
            PROXY_PEER,
            login_request("198.51.100.4", USER, PASSWORD, "%2F"),
        )
        .await;
    assert_eq!(other.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn logout_revokes_session() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    let logout = via_proxy("POST", "/logout", "203.0.113.7")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("requête");
    let response = hub.send(PROXY_PEER, logout).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_of(response.headers(), "location"), "/login");
    assert!(header_of(response.headers(), "set-cookie").contains("Max-Age=0"));

    let after = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
    assert_eq!(after.status(), StatusCode::SEE_OTHER);
}

/// Connexion portant un cookie de session existant.
fn login_with_cookie(visitor: &str, cookie: &str) -> Request<Body> {
    let (mut parts, body) = login_request(visitor, USER, PASSWORD, "%2F").into_parts();
    parts
        .headers
        .insert(header::COOKIE, cookie.parse().expect("cookie"));
    Request::from_parts(parts, body)
}

fn insert_expired_session(hub: &Hub) {
    hub.db
        .with_conn(|conn| {
            Ok(conn.execute(
                "INSERT INTO sessions (token_hash, created_at, last_used_at, expires_at) \
                 VALUES (zeroblob(32), 1, 1, 2)",
                [],
            )?)
        })
        .expect("session expirée insérée");
}

fn session_count(hub: &Hub) -> i64 {
    hub.db
        .with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?))
        .expect("décompte")
}

#[tokio::test]
async fn login_revokes_the_previous_session() {
    let hub = hub();
    let old = log_in(&hub, "203.0.113.7").await;
    let response = hub
        .send(PROXY_PEER, login_with_cookie("203.0.113.7", &old))
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let new = session_cookie(&response);
    assert_ne!(new, old);

    let stale = hub.send(PROXY_PEER, get_with_cookie("/", &old)).await;
    assert_eq!(stale.status(), StatusCode::SEE_OTHER);
    assert!(header_of(stale.headers(), "location").starts_with("/login"));
    let fresh = hub.send(PROXY_PEER, get_with_cookie("/", &new)).await;
    assert_eq!(fresh.status(), StatusCode::OK);
}

#[tokio::test]
async fn failed_session_creation_keeps_the_previous_session() {
    let hub = hub();
    let old = log_in(&hub, "203.0.113.7").await;
    hub.db
        .with_conn(|conn| {
            Ok(conn.execute_batch(
                "CREATE TRIGGER no_insert BEFORE INSERT ON sessions \
                 BEGIN SELECT RAISE(ABORT, 'création interdite'); END",
            )?)
        })
        .expect("déclencheur posé");
    let response = hub
        .send(PROXY_PEER, login_with_cookie("203.0.113.7", &old))
        .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let still = hub.send(PROXY_PEER, get_with_cookie("/", &old)).await;
    assert_eq!(still.status(), StatusCode::OK, "l'ancienne session survit");
}

#[tokio::test]
async fn login_purges_expired_sessions() {
    let hub = hub();
    insert_expired_session(&hub);
    assert_eq!(session_count(&hub), 1);
    log_in(&hub, "203.0.113.7").await;
    assert_eq!(session_count(&hub), 1, "seule la nouvelle session reste");
}

#[tokio::test]
async fn login_survives_a_failing_purge() {
    let hub = hub();
    insert_expired_session(&hub);
    hub.db
        .with_conn(|conn| {
            Ok(conn.execute_batch(
                "CREATE TRIGGER no_delete BEFORE DELETE ON sessions \
                 BEGIN SELECT RAISE(ABORT, 'purge interdite'); END",
            )?)
        })
        .expect("déclencheur posé");
    let cookie = log_in(&hub, "203.0.113.7").await;
    let home = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
    assert_eq!(home.status(), StatusCode::OK);
}

#[tokio::test]
async fn logout_needs_same_origin() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    let forged = Request::post("/logout")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "https://evil.example")
        .header("x-forwarded-for", "203.0.113.7")
        .header("x-forwarded-proto", "https")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, forged).await.status(),
        StatusCode::FORBIDDEN
    );
    let still = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
    assert_eq!(still.status(), StatusCode::OK);
}

#[tokio::test]
async fn guard_blocks_unsafe_methods_from_other_origins() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        let forged = Request::builder()
            .method(method)
            .uri("/inconnue")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, "https://evil.example")
            .header("x-forwarded-for", "203.0.113.7")
            .header("x-forwarded-proto", "https")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("requête");
        let response = hub.send(PROXY_PEER, forged).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method}");
        // Bonne origine : le garde laisse passer (la route n'existe pas : 404).
        let genuine = via_proxy(method, "/inconnue", "203.0.113.7")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("requête");
        let response = hub.send(PROXY_PEER, genuine).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method}");
    }
}

#[tokio::test]
async fn malformed_cookies_are_anonymous() {
    let hub = hub();
    let huge = format!("{COOKIE_NAME}={}", "a".repeat(10 * 1024));
    let cookies = [
        format!("a=b; {COOKIE_NAME}="),
        format!("{COOKIE_NAME}=zz{}", "g".repeat(62)),
        huge,
    ];
    for cookie in cookies {
        let response = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{cookie:.40}");
        assert!(header_of(response.headers(), "location").starts_with("/login"));
    }
}

#[tokio::test]
async fn session_check_fails_closed() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    hub.db
        .with_conn(|conn| Ok(conn.execute_batch("DROP TABLE sessions")?))
        .expect("table supprimée");
    let response = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn oversized_login_body_rejected() {
    let hub = hub();
    let body = format!("user={USER}&password={}&next=%2F", "x".repeat(5 * 1024));
    let request = via_proxy("POST", "/login", "203.0.113.7")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .expect("requête");
    let response = hub.send(PROXY_PEER, request).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn security_headers_present() {
    let hub = hub();
    let cookie = log_in(&hub, "203.0.113.7").await;
    let login = hub.send(PROXY_PEER, anonymous_get("/login")).await;
    let home = hub.send(PROXY_PEER, get_with_cookie("/", &cookie)).await;
    for response in [login, home] {
        assert_eq!(response.status(), StatusCode::OK);
        let h = response.headers();
        assert_eq!(header_of(h, "cache-control"), "no-store");
        assert_eq!(
            header_of(h, "content-security-policy"),
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'"
        );
        assert_eq!(header_of(h, "referrer-policy"), "same-origin");
        assert_eq!(header_of(h, "x-content-type-options"), "nosniff");
    }
}

#[tokio::test]
async fn next_is_sanitized_after_login() {
    let hub = hub();
    let response = hub
        .send(
            PROXY_PEER,
            login_request("203.0.113.7", USER, PASSWORD, "//evil.com"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(header_of(response.headers(), "location"), "/");
}

#[tokio::test]
async fn login_page_escapes_next() {
    let hub = hub();
    let uri = "/login?next=%2F%22%3E%3Cscript%3E";
    let response = hub.send(PROXY_PEER, anonymous_get(uri)).await;
    let html = text(response).await;
    assert!(!html.contains("<script>"), "{html}");
}

#[tokio::test]
async fn successful_login_is_remembered_and_passes_the_global_lock_after_a_restart() {
    let hub = hub();
    log_in(&hub, "203.0.113.9").await;
    let wrong = hub
        .send(
            PROXY_PEER,
            login_request("203.0.113.50", USER, "faux", "%2F"),
        )
        .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let known =
        cuisinehub_server::auth::load_known_clients(&hub.db, cuisinehub_server::auth::unix_now())
            .expect("liste");
    assert_eq!(
        known,
        vec!["203.0.113.9".parse::<std::net::IpAddr>().expect("ip")]
    );

    // « Redémarrage » : nouvelle application sur la même base, compteurs vides.
    let restarted = Hub {
        router: app(hub.db.clone(), config()),
        db: hub.db.clone(),
        _dir: tempfile::tempdir().expect("dossier"),
    };
    for n in 0..50 {
        let visitor = format!("198.51.100.{n}");
        restarted
            .send(PROXY_PEER, login_request(&visitor, USER, "faux", "%2F"))
            .await;
    }
    let stranger = restarted
        .send(
            PROXY_PEER,
            login_request("192.0.2.77", USER, PASSWORD, "%2F"),
        )
        .await;
    assert_eq!(stranger.status(), StatusCode::TOO_MANY_REQUESTS);
    let known = restarted
        .send(
            PROXY_PEER,
            login_request("203.0.113.9", USER, PASSWORD, "%2F"),
        )
        .await;
    assert_eq!(known.status(), StatusCode::SEE_OTHER);
}
