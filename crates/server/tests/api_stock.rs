//! API JSON du stock, des produits et des cartes, temps réel (SSE) et garde-fous HTTP.

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use common::{HOST, Hub, PROXY_PEER, anonymous_get, hub, log_in, next_change, text, via_proxy};
use http_body_util::BodyExt;
use serde_json::{Value, json};

const VISITOR: &str = "203.0.113.7";

/// Requête d'API passée par le proxy, avec cookie et corps JSON facultatif.
fn api(method: &str, uri: &str, cookie: &str, body: Option<&Value>) -> Request<Body> {
    let builder = via_proxy(method, uri, VISITOR).header(header::COOKIE, cookie);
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
) -> (StatusCode, Value) {
    let response = hub
        .send(PROXY_PEER, api(method, uri, cookie, body.as_ref()))
        .await;
    let status = response.status();
    let raw = text(response).await;
    let value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&raw).unwrap_or_else(|_| panic!("JSON attendu : {raw}"))
    };
    (status, value)
}

async fn create(hub: &Hub, cookie: &str, name: &str, unit: &str) -> String {
    let (status, body) = call(
        hub,
        cookie,
        "POST",
        "/api/products",
        Some(json!({ "name": name, "unit": unit, "aisle": "Épicerie" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("id").to_owned()
}

async fn add(
    hub: &Hub,
    cookie: &str,
    product: &str,
    amount: &str,
    mode: &str,
) -> (StatusCode, Value) {
    call(
        hub,
        cookie,
        "POST",
        "/api/stock/add",
        Some(json!({ "product": product, "amount": amount, "on_duplicate_card": mode })),
    )
    .await
}

/// Ligne du stock d'un produit.
async fn line(hub: &Hub, cookie: &str, product: &str) -> Value {
    let (status, stock) = call(hub, cookie, "GET", "/api/stock", None).await;
    assert_eq!(status, StatusCode::OK);
    stock["aisles"]
        .as_array()
        .expect("rayons")
        .iter()
        .flat_map(|a| a["items"].as_array().expect("lignes").iter())
        .find(|item| item["product"] == product)
        .cloned()
        .unwrap_or_else(|| panic!("{product} absent du stock : {stock}"))
}

async fn qty_text(hub: &Hub, cookie: &str, product: &str) -> String {
    line(hub, cookie, product).await["qty_text"]
        .as_str()
        .expect("texte")
        .to_owned()
}

#[tokio::test]
async fn every_api_route_needs_a_session() {
    let hub = hub();
    for (method, uri) in [
        ("GET", "/api/products"),
        ("POST", "/api/products"),
        ("PATCH", "/api/products/p-00000001"),
        ("GET", "/api/stock"),
        ("POST", "/api/stock/add"),
        ("POST", "/api/stock/p-00000001/step"),
        ("PUT", "/api/stock/p-00000001"),
        ("PUT", "/api/stock/p-00000001/expiry"),
        ("GET", "/api/cards"),
        ("POST", "/api/cards/c-1/use"),
        ("POST", "/api/cards/c-1/step"),
        ("DELETE", "/api/cards/c-1"),
        ("GET", "/api/events"),
    ] {
        let request = via_proxy(method, uri, VISITOR)
            .body(Body::empty())
            .expect("requête");
        let response = hub.send(PROXY_PEER, request).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {uri}"
        );
    }
    let response = hub.send("192.168.1.9:1", anonymous_get("/api/stock")).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn post_from_a_foreign_origin_is_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let forged = Request::post("/api/products")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "https://evil.example")
        .header("x-forwarded-for", VISITOR)
        .header("x-forwarded-proto", "https")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "Riz", "unit": "g", "aisle": "Épicerie" }).to_string(),
        ))
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, forged).await.status(),
        StatusCode::FORBIDDEN
    );
    let (_, products) = call(&hub, &cookie, "GET", "/api/products", None).await;
    assert_eq!(products, json!([]), "rien n'a été créé");
}

#[tokio::test]
async fn created_product_then_two_kilos_shows_two_kilos() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potato = create(&hub, &cookie, "Pommes de terre", "g").await;
    let item = line(&hub, &cookie, &potato).await;
    assert_eq!(item["qty_text"], "0 g");
    assert_eq!(item["depleted"], true);

    let (status, body) = add(&hub, &cookie, &potato, "2 kg", "report").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = line(&hub, &cookie, &potato).await;
    assert_eq!(item["qty_text"], "2 kg");
    assert_eq!(item["name"], "Pommes de terre");
    assert_eq!(item["depleted"], false);

    let (status, products) = call(&hub, &cookie, "GET", "/api/products", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(products[0]["id"], potato.as_str());
    assert_eq!(products[0]["pack"], "1 kg");
    assert_eq!(products[0]["step"], "100 g");
}

#[tokio::test]
async fn product_view_gives_the_exact_pack_beside_its_rounded_text() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let body = json!({ "name": "Beurre", "unit": "g", "aisle": "Crèmerie", "pack": "1250 g" });
    let (status, created) = call(&hub, &cookie, "POST", "/api/products", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["pack"], "1,3 kg");
    assert_eq!(created["pack_qty"], json!(1250.0));
}

#[tokio::test]
async fn kilos_on_a_millilitre_product_is_refused_and_stock_unchanged() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = create(&hub, &cookie, "Lait", "ml").await;
    add(&hub, &cookie, &milk, "1 L", "report").await;
    let (status, body) = add(&hub, &cookie, &milk, "2 kg", "replace").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["error"]
            .as_str()
            .expect("message")
            .contains("millilitres"),
        "{body}"
    );
    assert_eq!(qty_text(&hub, &cookie, &milk).await, "1 L");
}

#[tokio::test]
async fn two_simultaneous_step_downs_remove_two_steps() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create(&hub, &cookie, "Riz", "g").await;
    add(&hub, &cookie, &rice, "1 kg", "report").await;
    let uri = format!("/api/stock/{rice}/step");
    let down = || {
        call(
            &hub,
            &cookie,
            "POST",
            &uri,
            Some(json!({ "direction": "down" })),
        )
    };
    let (a, b) = tokio::join!(down(), down());
    assert_eq!((a.0, b.0), (StatusCode::OK, StatusCode::OK));
    assert_eq!(qty_text(&hub, &cookie, &rice).await, "800 g");
    let (status, _) = call(
        &hub,
        &cookie,
        "POST",
        &uri,
        Some(json!({ "direction": "up" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(qty_text(&hub, &cookie, &rice).await, "900 g");
}

#[tokio::test]
async fn existing_card_is_reported_or_replaced() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let flour = create(&hub, &cookie, "Farine", "g").await;
    add(&hub, &cookie, &flour, "1 kg", "report").await;
    let (_, cards) = call(&hub, &cookie, "GET", "/api/cards", None).await;
    let card = cards[0].clone();
    assert_eq!(card["qty_text"], "1 kg");
    assert_eq!(card["name"], "Farine");

    let (status, body) = add(&hub, &cookie, &flour, "500 g", "report").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["card"], card, "la carte existante est renvoyée");
    assert!(body["error"].is_string());
    assert_eq!(qty_text(&hub, &cookie, &flour).await, "1 kg", "rien ajouté");

    let (status, _) = add(&hub, &cookie, &flour, "500 g", "replace").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(qty_text(&hub, &cookie, &flour).await, "1,5 kg");
    let (_, cards) = call(&hub, &cookie, "GET", "/api/cards", None).await;
    assert_eq!(cards.as_array().expect("cartes").len(), 1);
    assert_eq!(cards[0]["id"], card["id"], "même carte");
    assert_eq!(cards[0]["qty_text"], "500 g");
}

#[tokio::test]
async fn cards_are_used_stepped_and_limited() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create(&hub, &cookie, "Riz", "g").await;
    let eggs = create(&hub, &cookie, "Œufs", "pc").await;
    add(&hub, &cookie, &rice, "500 g", "report").await;
    add(&hub, &cookie, &eggs, "6", "report").await;
    let (_, cards) = call(&hub, &cookie, "GET", "/api/cards", None).await;
    assert_eq!(cards.as_array().expect("cartes").len(), 2);
    let (_, recent) = call(&hub, &cookie, "GET", "/api/cards?limit=1", None).await;
    assert_eq!(recent.as_array().expect("cartes").len(), 1);
    let rice_card = cards
        .as_array()
        .expect("cartes")
        .iter()
        .find(|c| c["product"] == rice.as_str())
        .expect("carte du riz")["id"]
        .as_str()
        .expect("id")
        .to_owned();

    let (status, card) = call(
        &hub,
        &cookie,
        "POST",
        &format!("/api/cards/{rice_card}/step"),
        Some(json!({ "direction": "up" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(card["qty_text"], "1 kg");
    assert_eq!(
        qty_text(&hub, &cookie, &rice).await,
        "500 g",
        "−/+ ne touchent que la carte"
    );

    let (status, _) = call(
        &hub,
        &cookie,
        "POST",
        &format!("/api/cards/{rice_card}/use"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(qty_text(&hub, &cookie, &rice).await, "1,5 kg");
    let (_, recent) = call(&hub, &cookie, "GET", "/api/cards?limit=1", None).await;
    assert_eq!(
        recent[0]["id"],
        rice_card.as_str(),
        "la carte utilisée passe en tête"
    );

    let (status, body) = call(&hub, &cookie, "POST", "/api/cards/inconnue/use", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string());
}

#[tokio::test]
async fn deleted_card_leaves_the_product_and_its_stock() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create(&hub, &cookie, "Riz", "g").await;
    let eggs = create(&hub, &cookie, "Œufs", "pc").await;
    add(&hub, &cookie, &rice, "500 g", "report").await;
    add(&hub, &cookie, &eggs, "6", "report").await;
    let stock_before = qty_text(&hub, &cookie, &rice).await;
    let (_, cards) = call(&hub, &cookie, "GET", "/api/cards", None).await;
    let rice_card = cards
        .as_array()
        .expect("cartes")
        .iter()
        .find(|card| card["product"] == rice.as_str())
        .expect("carte du riz")["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let uri = format!("/api/cards/{rice_card}");

    let (status, _) = call(&hub, &cookie, "DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, cards) = call(&hub, &cookie, "GET", "/api/cards", None).await;
    assert_eq!(cards.as_array().expect("cartes").len(), 1);
    assert_eq!(cards[0]["product"], eggs.as_str());
    assert_eq!(qty_text(&hub, &cookie, &rice).await, stock_before);
    let (status, _) = call(&hub, &cookie, "DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "déjà supprimée");

    // Un nouvel ajout recrée la carte, sans conflit.
    add(&hub, &cookie, &rice, "500 g", "report").await;
    let (_, cards) = call(&hub, &cookie, "GET", "/api/cards", None).await;
    assert_eq!(cards.as_array().expect("cartes").len(), 2);
}

#[tokio::test]
async fn stock_can_be_set_and_dated() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let butter = create(&hub, &cookie, "Beurre", "g").await;
    let uri = format!("/api/stock/{butter}");
    let (status, _) = call(
        &hub,
        &cookie,
        "PUT",
        &uri,
        Some(json!({ "amount": "250 g" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &hub,
        &cookie,
        "PUT",
        &format!("{uri}/expiry"),
        Some(json!({ "date": "2026-12-14" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let item = line(&hub, &cookie, &butter).await;
    assert_eq!(
        (item["qty_text"].as_str(), item["expires"].as_str()),
        (Some("250 g"), Some("2026-12-14"))
    );

    let (status, _) = call(&hub, &cookie, "PUT", &uri, Some(json!({ "amount": "0" }))).await;
    assert_eq!(status, StatusCode::OK, "zéro = épuisé");
    let item = line(&hub, &cookie, &butter).await;
    assert_eq!(item["depleted"], true);

    let (status, _) = call(
        &hub,
        &cookie,
        "PUT",
        "/api/stock/p-00000000",
        Some(json!({ "amount": "1" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &hub,
        &cookie,
        "PUT",
        &uri,
        Some(json!({ "amount": "beaucoup" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn minimum_flags_the_line_and_can_be_removed() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = create(&hub, &cookie, "Lait", "ml").await;
    add(&hub, &cookie, &milk, "1 L", "report").await;
    let uri = format!("/api/products/{milk}");
    let (status, product) = call(
        &hub,
        &cookie,
        "PATCH",
        &uri,
        Some(json!({ "minimum": "2 L" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{product}");
    assert_eq!(product["minimum"], "2 L");
    let item = line(&hub, &cookie, &milk).await;
    assert_eq!(
        (
            item["minimum_text"].as_str(),
            item["below_minimum"].as_bool()
        ),
        (Some("2 L"), Some(true))
    );

    let (status, product) = call(
        &hub,
        &cookie,
        "PATCH",
        &uri,
        Some(json!({ "minimum": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(product["minimum"], Value::Null);
    assert_eq!(line(&hub, &cookie, &milk).await["below_minimum"], false);
}

#[tokio::test]
async fn duplicate_names_are_conflicts() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potato = create(&hub, &cookie, "Pomme de terre", "g").await;
    let apple = create(&hub, &cookie, "Pomme", "g").await;
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/products",
        Some(json!({ "name": "pommes de terre", "unit": "g", "aisle": "Épicerie" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["existing"], potato.as_str());

    let (status, body) = call(
        &hub,
        &cookie,
        "PATCH",
        &format!("/api/products/{apple}"),
        Some(json!({ "name": "Pommes de terre" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["existing"], potato.as_str());

    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/products",
        Some(json!({ "name": "", "unit": "g", "aisle": "Épicerie" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"].is_string());
}

#[tokio::test]
async fn oversized_api_body_is_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let body = json!({ "name": "a".repeat(65 * 1024), "unit": "g", "aisle": "Autre" });
    let response = hub
        .send(
            PROXY_PEER,
            api("POST", "/api/products", &cookie, Some(&body)),
        )
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn subscriber_hears_stock_after_an_add() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create(&hub, &cookie, "Riz", "g").await;
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(stream.headers()[header::CONTENT_TYPE], "text/event-stream");
    add(&hub, &cookie, &rice, "1 kg", "report").await;
    let mut heard = Vec::new();
    while let Some(topic) = next_change(&mut stream).await {
        heard.push(topic);
        if heard.len() == 2 {
            break;
        }
    }
    heard.sort();
    assert_eq!(heard, ["cards", "stock"]);
}

#[tokio::test]
async fn refused_write_publishes_nothing() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = create(&hub, &cookie, "Lait", "ml").await;
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    let (status, _) = add(&hub, &cookie, &milk, "2 kg", "report").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    create(&hub, &cookie, "Riz", "g").await;
    assert_eq!(next_change(&mut stream).await.as_deref(), Some("products"));
}

#[tokio::test]
async fn sixty_fifth_stream_is_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let mut open = Vec::new();
    for _ in 0..64 {
        let stream = hub
            .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
            .await;
        assert_eq!(stream.status(), StatusCode::OK);
        open.push(stream);
    }
    let extra = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    assert_eq!(extra.status(), StatusCode::SERVICE_UNAVAILABLE);
    open.pop();
    let again = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    assert_eq!(
        again.status(),
        StatusCode::OK,
        "un flux fermé libère sa place"
    );
}

#[tokio::test]
async fn streams_close_when_the_server_stops() {
    let base = hub();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let hub = Hub {
        router: cuisinehub_server::app_until(base.db.clone(), common::config(), stopped),
        db: base.db.clone(),
        _dir: tempfile::tempdir().expect("dossier"),
    };
    let cookie = log_in(&hub, VISITOR).await;
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    stop.send(true).expect("arrêt");
    let end = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(frame) = stream.body_mut().frame().await {
            frame.expect("trame");
        }
    })
    .await;
    assert!(end.is_ok(), "le flux doit se terminer à l'arrêt");
}

#[tokio::test(start_paused = true)]
async fn stream_outlives_the_request_timeout() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create(&hub, &cookie, "Riz", "g").await;
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    tokio::time::sleep(Duration::from_secs(11)).await;
    add(&hub, &cookie, &rice, "1 kg", "report").await;
    assert!(next_change(&mut stream).await.is_some(), "flux coupé");
}

#[tokio::test]
async fn unknown_api_route_is_a_json_404() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let (status, body) = call(&hub, &cookie, "GET", "/api/inconnue", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string(), "{body}");
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/stock/add",
        Some(json!({ "product": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "Requête illisible.");
}

/// Verrouille la base depuis un autre fil, jusqu'à ce que le `Sender` rendu soit lâché.
fn hold_db(db: &cuisinehub_server::Database) -> std::sync::mpsc::Sender<()> {
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (held, is_held) = std::sync::mpsc::channel::<()>();
    let db = db.clone();
    std::thread::spawn(move || {
        db.with_conn(|_| {
            held.send(()).expect("signal");
            let _ = wait.recv();
            Ok(())
        })
    });
    is_held.recv().expect("base verrouillée");
    release
}

/// Envoie `request` pendant que la base est bloquée et avance l'horloge (arrêtée) de 11 s.
async fn send_past_the_timeout(hub: &Hub, request: Request<Body>) -> Response<Body> {
    use axum::extract::connect_info::MockConnectInfo;
    use tower::ServiceExt;
    let release = hold_db(&hub.db);
    let router = hub
        .router
        .clone()
        .layer(MockConnectInfo(common::peer(PROXY_PEER)));
    let pending = tokio::spawn(router.oneshot(request));
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(11)).await;
    let response = pending.await.expect("tâche").expect("réponse");
    drop(release);
    response
}

#[tokio::test(start_paused = true)]
async fn timed_out_request_keeps_security_headers_and_json_on_the_api() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let response = send_past_the_timeout(&hub, api("GET", "/api/stock", &cookie, None)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        response
            .headers()
            .contains_key(header::CONTENT_SECURITY_POLICY)
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert!(body["error"].is_string(), "{body}");

    let page = send_past_the_timeout(&hub, api("GET", "/", &cookie, None)).await;
    assert_eq!(page.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(page.headers().contains_key(header::CONTENT_SECURITY_POLICY));
}

#[tokio::test(start_paused = true)]
async fn stream_ends_when_its_session_is_revoked() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    let logout = hub
        .send(PROXY_PEER, api("POST", "/logout", &cookie, None))
        .await;
    assert_eq!(logout.status(), StatusCode::SEE_OTHER);
    let end = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(frame) = stream.body_mut().frame().await {
            frame.expect("trame");
        }
    })
    .await;
    assert!(end.is_ok(), "le flux doit se fermer avec sa session");
}

#[tokio::test]
async fn unknown_unit_is_not_echoed() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create(&hub, &cookie, "Riz", "g").await;
    let (status, body) = add(
        &hub,
        &cookie,
        &rice,
        "2 abcdefghijklmnopqrstuvwxyz",
        "report",
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let message = body["error"].as_str().expect("message");
    assert_eq!(
        message,
        "Unité inconnue. Unités acceptées : g, kg, ml, cl, L, pièces."
    );
}

#[tokio::test]
async fn unknown_fields_are_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/products",
        Some(json!({ "name": "Riz", "unit": "g", "aisle": "Épicerie", "minimun": "1 kg" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"].is_string(), "{body}");
    let rice = create(&hub, &cookie, "Riz", "g").await;
    for (method, uri, request) in [
        (
            "PATCH",
            format!("/api/products/{rice}"),
            json!({ "nom": "Riz rond" }),
        ),
        (
            "POST",
            "/api/stock/add".to_owned(),
            json!({ "product": rice, "amount": "1 kg", "on_duplicate_card": "report", "x": 1 }),
        ),
        (
            "POST",
            format!("/api/stock/{rice}/step"),
            json!({ "direction": "up", "x": 1 }),
        ),
        (
            "PUT",
            format!("/api/stock/{rice}"),
            json!({ "amount": "1 kg", "x": 1 }),
        ),
        (
            "PUT",
            format!("/api/stock/{rice}/expiry"),
            json!({ "date": null, "x": 1 }),
        ),
    ] {
        let (status, body) = call(&hub, &cookie, method, &uri, Some(request)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{method} {uri}");
        assert!(body["error"].is_string(), "{body}");
    }
    assert_eq!(qty_text(&hub, &cookie, &rice).await, "0 g");
}

#[tokio::test]
async fn bad_query_or_path_is_answered_in_json() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let (status, body) = call(&hub, &cookie, "GET", "/api/cards?limit=abc", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].is_string(), "{body}");
    let (status, body) = call(
        &hub,
        &cookie,
        "PUT",
        "/api/stock/%FF",
        Some(json!({ "amount": "1" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].is_string(), "{body}");
}

#[tokio::test]
async fn products_are_capped_at_2000() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    hub.db
        .with_conn(|conn| {
            conn.execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
                 INSERT INTO products (id, name, normalized, unit, aisle, pack, step, created_at)
                 SELECT printf('p-%08x', i), 'x' || i, 'x' || i, 'g', 'Épicerie', 100, 100, 0
                 FROM n",
            )?;
            Ok(())
        })
        .expect("SQL");
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/products",
        Some(json!({ "name": "Riz", "unit": "g", "aisle": "Épicerie" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "Trop de produits (2000 au plus).");
}
