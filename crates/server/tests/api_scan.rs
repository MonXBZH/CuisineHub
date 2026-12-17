//! API JSON du scan : +1 paquet d'un code connu, fiche d'un code inconnu, rattachement, annulation.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use common::{Hub, PROXY_PEER, hub, hub_with_off, log_in, next_change, text};
use serde_json::{Value, json};

const VISITOR: &str = "203.0.113.7";
/// Code valide (EAN-13) et son écriture UPC-A (12 chiffres).
const EAN: &str = "3017620422003";
const UPC_A: &str = "036000291452";
const UPC_A_AS_EAN: &str = "0036000291452";
const FOUND: &str = r#"{"status":1,"product":{"product_name":"Pâte à tartiner","brands":"Nutella","quantity":"400 g","categories_tags":["en:spreads"]}}"#;

struct Fake {
    calls: AtomicUsize,
    status: u16,
    body: &'static str,
}

async fn answer(State(fake): State<Arc<Fake>>) -> (StatusCode, &'static str) {
    fake.calls.fetch_add(1, Ordering::SeqCst);
    (
        StatusCode::from_u16(fake.status).expect("statut"),
        fake.body,
    )
}

/// Faux Open Food Facts local ; `None` : une adresse où rien n'écoute (panne).
async fn serve(status: u16, body: &'static str) -> (String, Arc<Fake>) {
    let fake = Arc::new(Fake {
        calls: AtomicUsize::new(0),
        status,
        body,
    });
    let app = Router::new().fallback(get(answer)).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let base = format!("http://{}", listener.local_addr().expect("adresse"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (base, fake)
}

fn api(method: &str, uri: &str, cookie: &str, body: Option<&Value>) -> Request<Body> {
    let builder = common::via_proxy(method, uri, VISITOR).header(header::COOKIE, cookie);
    match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("requête")
}

async fn call(
    hub: &Hub,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let response = hub
        .send(PROXY_PEER, api(method, uri, cookie, body.as_ref()))
        .await;
    let status = response.status();
    (status, text(response).await)
}

async fn json_call(
    hub: &Hub,
    cookie: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, raw) = call(hub, cookie, method, uri, body).await;
    let value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&raw).unwrap_or_else(|_| panic!("JSON attendu : {raw}"))
    };
    (status, value)
}

/// Produit en grammes, paquet de 400 g.
async fn product(hub: &Hub, cookie: &str, name: &str) -> String {
    let (status, body) = json_call(
        hub,
        cookie,
        "POST",
        "/api/products",
        Some(json!({"name": name, "unit": "g", "aisle": "Épicerie", "pack": "400 g"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("id").to_owned()
}

async fn link(hub: &Hub, cookie: &str, code: &str, product: &str) -> (StatusCode, Value) {
    json_call(
        hub,
        cookie,
        "POST",
        "/api/scan/link",
        Some(json!({"code": code, "product": product})),
    )
    .await
}

async fn scan(hub: &Hub, cookie: &str, code: &str) -> (StatusCode, Value) {
    json_call(
        hub,
        cookie,
        "POST",
        "/api/scan",
        Some(json!({"code": code})),
    )
    .await
}

#[tokio::test]
async fn scan_known_code_adds_one_pack_and_publishes_stock() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let id = product(&hub, &cookie, "Pâte à tartiner").await;
    let (status, body) = link(&hub, &cookie, EAN, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    assert_eq!(stream.status(), StatusCode::OK);

    let (status, body) = scan(&hub, &cookie, EAN).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "added");
    assert_eq!(body["product"], id);
    assert_eq!(body["name"], "Pâte à tartiner");
    assert_eq!(body["added"], "400 g");
    assert_eq!(body["seconds"], 900);
    assert_eq!(next_change(&mut stream).await.as_deref(), Some("stock"));
}

#[tokio::test]
async fn scan_unknown_found_returns_suggestion_and_caches() {
    let (base, fake) = serve(200, FOUND).await;
    let hub = hub_with_off(&base);
    let cookie = log_in(&hub, VISITOR).await;

    let (status, first) = scan(&hub, &cookie, EAN).await;
    let (_, second) = scan(&hub, &cookie, EAN).await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["outcome"], "unknown");
    assert_eq!(first["code"], EAN);
    assert_eq!(first["lookup"], "found");
    assert_eq!(first["suggestion"]["name"], "Pâte à tartiner");
    assert_eq!(first["suggestion"]["brands"], "Nutella");
    assert_eq!(first["suggestion"]["unit"], "g");
    assert_eq!(first["suggestion"]["pack"], "400");
    assert_eq!(second, first);
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn scan_unknown_not_found_has_no_suggestion() {
    let (base, fake) = serve(404, "").await;
    let hub = hub_with_off(&base);
    let cookie = log_in(&hub, VISITOR).await;

    let (status, first) = scan(&hub, &cookie, EAN).await;
    let (_, second) = scan(&hub, &cookie, EAN).await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["outcome"], "unknown");
    assert_eq!(first["lookup"], "not_found");
    assert!(first["suggestion"].is_null(), "{first}");
    assert_eq!(second, first);
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn scan_with_off_down_is_unknown_unavailable_and_not_cached() {
    // Port fermé : la connexion est refusée.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        format!("http://{}", listener.local_addr().expect("adresse"))
    };
    let hub = hub_with_off(&closed);
    let cookie = log_in(&hub, VISITOR).await;

    let (status, body) = scan(&hub, &cookie, EAN).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lookup"], "unavailable");
    assert!(body["suggestion"].is_null());
    let cached = hub
        .db
        .with_conn(|c| {
            Ok(
                c.query_row("SELECT COUNT(*) FROM off_cache", [], |r| r.get::<_, i64>(0))
                    .expect("compte"),
            )
        })
        .expect("base");
    assert_eq!(cached, 0);
}

#[tokio::test]
async fn scan_upc_a_finds_product_linked_by_ean13() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let id = product(&hub, &cookie, "Soupe").await;
    link(&hub, &cookie, UPC_A_AS_EAN, &id).await;

    let (status, body) = scan(&hub, &cookie, &format!("  {UPC_A} ")).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "added");
    assert_eq!(body["product"], id);
}

#[tokio::test]
async fn scan_typed_upc_e_is_expanded() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;

    // « 00000019 » échoue au contrôle EAN-8 (il faudrait 7) : seul le repli UPC-E l'accepte. Un
    // code valide dans les deux familles reste un EAN-8, faute de format.
    let (status, body) = scan(&hub, &cookie, "00000019").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], "0000100000009");
}

#[tokio::test]
async fn scan_invalid_code_is_422_without_echo() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let sent = "1234567890123";

    let (status, raw) = call(
        &hub,
        &cookie,
        "POST",
        "/api/scan",
        Some(json!({"code": sent})),
    )
    .await;
    let (link_status, link_raw) = call(
        &hub,
        &cookie,
        "POST",
        "/api/scan/link",
        Some(json!({"code": sent, "product": "p-1"})),
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(link_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(raw.contains("Code-barres invalide."), "{raw}");
    assert!(!raw.contains(sent) && !link_raw.contains(sent));
}

#[tokio::test]
async fn link_adds_one_pack_and_next_scan_is_known() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let id = product(&hub, &cookie, "Soupe").await;

    let (status, body) = link(&hub, &cookie, EAN, &id).await;
    let (_, next) = scan(&hub, &cookie, EAN).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "added");
    assert_eq!(body["added"], "400 g");
    assert_eq!(next["outcome"], "added");
    assert_eq!(next["product"], id);
}

#[tokio::test]
async fn link_code_of_other_product_is_409() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let one = product(&hub, &cookie, "Soupe").await;
    let two = product(&hub, &cookie, "Velouté").await;
    link(&hub, &cookie, EAN, &one).await;

    let (status, body) = link(&hub, &cookie, EAN, &two).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn undo_returns_204_then_409() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let id = product(&hub, &cookie, "Soupe").await;
    let (_, added) = link(&hub, &cookie, EAN, &id).await;
    let uri = format!("/api/scan/{}/undo", added["undo"]);

    let (first, _) = call(&hub, &cookie, "POST", &uri, None).await;
    let (second, _) = call(&hub, &cookie, "POST", &uri, None).await;
    let (unknown, _) = call(&hub, &cookie, "POST", "/api/scan/99999/undo", None).await;

    assert_eq!(first, StatusCode::NO_CONTENT);
    assert_eq!(second, StatusCode::CONFLICT);
    assert_eq!(unknown, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn scan_requires_session() {
    let hub = hub();
    let request = common::via_proxy("POST", "/api/scan", VISITOR)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"code": EAN}).to_string()))
        .expect("requête");

    let response = hub.send(PROXY_PEER, request).await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unknown_field_is_422() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;

    let (status, _) = call(
        &hub,
        &cookie,
        "POST",
        "/api/scan",
        Some(json!({"code": EAN, "extra": 1})),
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}
