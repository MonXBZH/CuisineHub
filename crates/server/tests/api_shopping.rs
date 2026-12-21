//! API JSON des courses : liste calculée, cochage, décochage, articles libres, purge.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{Hub, PROXY_PEER, hub, log_in, text, via_proxy};
use serde_json::{Value, json};

const VISITOR: &str = "203.0.113.7";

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

async fn ok(hub: &Hub, cookie: &str, method: &str, uri: &str, body: Option<Value>) -> Value {
    let (status, value) = call(hub, cookie, method, uri, body).await;
    assert!(status.is_success(), "{method} {uri} : {status} {value}");
    value
}

/// Lait (ml, conditionnement 1 L par défaut) avec un minimum de 2 L.
async fn milk(hub: &Hub, cookie: &str) -> String {
    let body = json!({ "name": "Lait", "unit": "ml", "aisle": "Crèmerie", "minimum": "2 L" });
    ok(hub, cookie, "POST", "/api/products", Some(body)).await["id"]
        .as_str()
        .expect("id")
        .to_owned()
}

async fn set_stock(hub: &Hub, cookie: &str, product: &str, amount: &str) {
    let uri = format!("/api/stock/{product}");
    ok(hub, cookie, "PUT", &uri, Some(json!({ "amount": amount }))).await;
}

async fn stock_text(hub: &Hub, cookie: &str, product: &str) -> String {
    let stock = ok(hub, cookie, "GET", "/api/stock", None).await;
    stock["aisles"]
        .as_array()
        .expect("rayons")
        .iter()
        .flat_map(|a| a["items"].as_array().expect("lignes").iter())
        .find(|item| item["product"] == product)
        .and_then(|item| item["qty_text"].as_str())
        .unwrap_or_else(|| panic!("{product} absent : {stock}"))
        .to_owned()
}

/// Gratin dauphinois pour 6 parts : 1 L de lait.
async fn gratin(hub: &Hub, cookie: &str, milk: &str) -> String {
    let recipe = json!({
        "title": "Gratin dauphinois",
        "servings": 6,
        "minutes": 60,
        "ingredients": [{ "product": milk, "amount": "1 L" }, { "label": "Sel" }],
        "steps": ["Cuire."]
    });
    ok(hub, cookie, "POST", "/api/recipes", Some(recipe)).await["id"]
        .as_str()
        .expect("id")
        .to_owned()
}

async fn add_recipe(hub: &Hub, cookie: &str, recipe: &str) {
    let uri = format!("/api/recipes/{recipe}/shopping");
    ok(hub, cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;
}

async fn shopping(hub: &Hub, cookie: &str) -> Value {
    ok(hub, cookie, "GET", "/api/shopping", None).await
}

/// Stock 1 L, minimum 2 L, gratin (1 L) ajouté aux courses.
async fn spec_example(hub: &Hub) -> (String, String, String) {
    let cookie = log_in(hub, VISITOR).await;
    let milk = milk(hub, &cookie).await;
    set_stock(hub, &cookie, &milk, "1 L").await;
    let recipe = gratin(hub, &cookie, &milk).await;
    add_recipe(hub, &cookie, &recipe).await;
    (cookie, milk, recipe)
}

async fn check(hub: &Hub, cookie: &str, product: &str) -> (StatusCode, Value) {
    let uri = format!("/api/shopping/products/{product}/check");
    call(hub, cookie, "POST", &uri, Some(json!({}))).await
}

fn count(hub: &Hub, sql: &str) -> i64 {
    hub.db
        .with_conn(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
        .expect("SQL")
}

#[tokio::test]
async fn shopping_routes_need_a_session() {
    let hub = hub();
    for (method, uri) in [
        ("GET", "/api/shopping"),
        ("POST", "/api/recipes/r-00000001/shopping"),
        ("POST", "/api/shopping/items"),
        ("DELETE", "/api/shopping/items/1"),
        ("POST", "/api/shopping/items/1/check"),
        ("POST", "/api/shopping/products/p-00000001/check"),
        ("POST", "/api/shopping/purchases/1/uncheck"),
        ("DELETE", "/api/shopping/bought"),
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
}

#[tokio::test]
async fn spec_example_buys_two_litres_in_two_packs_with_three_detail_lines() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;

    let list = shopping(&hub, &cookie).await;

    let to_buy = list["to_buy"].as_array().expect("à acheter");
    assert_eq!(to_buy.len(), 1, "{list}");
    let line = &to_buy[0];
    assert_eq!(line["product"], milk.as_str());
    assert_eq!(line["name"], "Lait");
    assert_eq!(line["qty_text"], "2 L");
    assert_eq!(line["packs"], 2);
    assert_eq!(line["buy_text"], "2 L");
    let detail: Vec<(&str, &str)> = line["detail"]
        .as_array()
        .expect("détail")
        .iter()
        .map(|d| {
            (
                d["label"].as_str().expect("libellé"),
                d["qty_text"].as_str().expect("quantité"),
            )
        })
        .collect();
    assert_eq!(
        detail,
        [
            ("Gratin dauphinois, 6 parts", "1 L"),
            ("Minimum à garder", "2 L"),
            ("Déjà en stock", "−1 L"),
        ]
    );
    assert_eq!(list["free"], json!([]));
    assert_eq!(list["bought"], json!([]));
}

#[tokio::test]
async fn check_then_uncheck_restores_list_and_stock() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;

    let (status, body) = check(&hub, &cookie, &milk).await;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(stock_text(&hub, &cookie, &milk).await, "3 L");
    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["to_buy"], json!([]));
    let bought = list["bought"].as_array().expect("acheté");
    assert_eq!(bought.len(), 1, "{list}");
    assert_eq!(bought[0]["name"], "Lait");
    assert_eq!(bought[0]["qty_text"], "2 L");
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM shopping_items WHERE origin = 'minimum'"
        ),
        1
    );

    let uri = format!("/api/shopping/purchases/{}/uncheck", bought[0]["purchase"]);
    ok(&hub, &cookie, "POST", &uri, None).await;

    assert_eq!(stock_text(&hub, &cookie, &milk).await, "1 L");
    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["bought"], json!([]));
    assert_eq!(list["to_buy"][0]["qty_text"], "2 L");
    assert_eq!(
        list["to_buy"][0]["detail"][0]["label"],
        "Gratin dauphinois, 6 parts"
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_items"), 1);
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM purchases"), 0);
}

#[tokio::test]
async fn uncheck_after_using_the_milk_never_goes_below_zero() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;
    check(&hub, &cookie, &milk).await;
    set_stock(&hub, &cookie, &milk, "0,5 L").await;

    let purchase = shopping(&hub, &cookie).await["bought"][0]["purchase"].clone();
    let uri = format!("/api/shopping/purchases/{purchase}/uncheck");
    ok(&hub, &cookie, "POST", &uri, None).await;

    assert_eq!(stock_text(&hub, &cookie, &milk).await, "0 ml");
}

#[tokio::test]
async fn two_simultaneous_checks_make_one_purchase() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;

    let (first, second) = tokio::join!(check(&hub, &cookie, &milk), check(&hub, &cookie, &milk));

    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
    let refused = if first.0 == StatusCode::CONFLICT {
        first.1
    } else {
        second.1
    };
    assert_eq!(refused["error"], "Déjà coché.");
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM purchases"), 1);
    assert_eq!(stock_text(&hub, &cookie, &milk).await, "3 L");
}

#[tokio::test]
async fn check_refuses_a_zero_amount() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;

    let uri = format!("/api/shopping/products/{milk}/check");
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        &uri,
        Some(json!({ "amount": "0 L" })),
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM purchases"), 0);
    assert_eq!(stock_text(&hub, &cookie, &milk).await, "1 L");
}

#[tokio::test]
async fn pending_lines_are_capped_at_500() {
    let hub = hub();
    let (cookie, _, recipe) = spec_example(&hub).await;
    hub.db
        .with_conn(|conn| {
            conn.execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 499)
                 INSERT INTO shopping_items (label, origin, created_at)
                 SELECT 'x' || i, 'manual', 0 FROM n",
            )?;
            Ok(())
        })
        .expect("SQL");
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM shopping_items WHERE purchase_id IS NULL"
        ),
        500
    );

    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/shopping/items",
        Some(json!({ "label": "Éponges" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "Liste de courses pleine.");
    let uri = format!("/api/recipes/{recipe}/shopping");
    let (status, body) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "Liste de courses pleine.");
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_items"), 500);
}

#[tokio::test]
async fn check_accepts_an_adjusted_amount() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;

    let uri = format!("/api/shopping/products/{milk}/check");
    let body = json!({ "amount": "3 L" });
    ok(&hub, &cookie, "POST", &uri, Some(body)).await;

    assert_eq!(stock_text(&hub, &cookie, &milk).await, "4 L");
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        &uri,
        Some(json!({ "amount": "1 kg" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn adding_a_recipe_twice_adds_up_and_cooking_removes_one_batch() {
    let hub = hub();
    let (cookie, milk, recipe) = spec_example(&hub).await;
    add_recipe(&hub, &cookie, &recipe).await;

    let list = shopping(&hub, &cookie).await;
    // 1 L + 1 L de recettes + 2 L de minimum − 1 L de stock.
    assert_eq!(list["to_buy"][0]["qty_text"], "3 L");
    assert_eq!(
        list["to_buy"][0]["detail"]
            .as_array()
            .expect("détail")
            .len(),
        4
    );

    let uri = format!("/api/recipes/{recipe}/cook");
    ok(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;

    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM shopping_items WHERE purchase_id IS NULL"
        ),
        1
    );
    assert!(stock_text(&hub, &cookie, &milk).await.starts_with('0'));
}

#[tokio::test]
async fn recipe_shopping_refuses_bad_servings_and_unknown_recipes() {
    let hub = hub();
    let (cookie, _, recipe) = spec_example(&hub).await;
    let uri = format!("/api/recipes/{recipe}/shopping");
    let (status, _) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 0 }))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = call(
        &hub,
        &cookie,
        "POST",
        &uri,
        Some(json!({ "servings": 2, "extra": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = call(
        &hub,
        &cookie,
        "POST",
        "/api/recipes/r-00000001/shopping",
        Some(json!({ "servings": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn manual_line_is_added_on_top_of_the_minimum() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = milk(&hub, &cookie).await;
    set_stock(&hub, &cookie, &milk, "5 L").await;
    let body = json!({ "product": milk, "amount": "1 L" });
    ok(&hub, &cookie, "POST", "/api/shopping/items", Some(body)).await;

    let list = shopping(&hub, &cookie).await;

    // Le minimum (2 L) est couvert par le stock (5 L) : seul l'ajout à la main reste.
    let line = &list["to_buy"][0];
    assert_eq!(line["qty_text"], "1 L", "{list}");
    let manual = line["detail"]
        .as_array()
        .expect("détail")
        .iter()
        .find(|d| d["label"] == "Ajouté à la main")
        .expect("ligne à la main");
    assert_eq!(manual["qty_text"], "1 L");
    let item = manual["item"].clone();
    let uri = format!("/api/shopping/items/{item}");
    let (status, _) = call(&hub, &cookie, "DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(shopping(&hub, &cookie).await["to_buy"], json!([]));
}

#[tokio::test]
async fn free_item_checks_alone_and_leaves_stock_alone() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;
    let body = json!({ "label": "  Éponges  " });
    ok(&hub, &cookie, "POST", "/api/shopping/items", Some(body)).await;
    let list = shopping(&hub, &cookie).await;
    let free = list["free"].as_array().expect("libres");
    assert_eq!(free.len(), 1);
    assert_eq!(free[0]["label"], "Éponges");

    let uri = format!("/api/shopping/items/{}/check", free[0]["id"]);
    ok(&hub, &cookie, "POST", &uri, None).await;

    assert_eq!(stock_text(&hub, &cookie, &milk).await, "1 L");
    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["free"], json!([]));
    assert_eq!(list["to_buy"][0]["qty_text"], "2 L");
    assert_eq!(list["bought"][0]["name"], "Éponges");
    assert_eq!(list["bought"][0]["qty_text"], Value::Null);
    let (status, body) = call(&hub, &cookie, "POST", &uri, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "Déjà coché.");
}

#[tokio::test]
async fn items_refuse_bad_input_without_echoing_it() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = milk(&hub, &cookie).await;
    for body in [
        json!({ "label": "" }),
        json!({ "label": "a\u{7}b" }),
        json!({ "label": "x".repeat(81) }),
        json!({ "product": milk }),
        json!({ "product": milk, "amount": "1 L", "label": "Lait" }),
        json!({ "product": milk, "amount": "2 secret-kg" }),
        json!({ "product": "p-00000001", "amount": "1 L" }),
        json!({}),
    ] {
        let (status, error) = call(
            &hub,
            &cookie,
            "POST",
            "/api/shopping/items",
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(!error["error"].as_str().expect("message").contains("secret"));
    }
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_items"), 0);
}

#[tokio::test]
async fn clearing_bought_keeps_stock_and_old_purchases_disappear() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;
    check(&hub, &cookie, &milk).await;
    hub.db
        .with_conn(|conn| {
            conn.execute_batch("UPDATE purchases SET checked_at = checked_at - 8 * 86400")?;
            Ok(())
        })
        .expect("SQL");

    let list = shopping(&hub, &cookie).await;

    assert_eq!(list["bought"], json!([]));
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM purchases"), 0);
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_items"), 0);
    assert_eq!(stock_text(&hub, &cookie, &milk).await, "3 L");

    let body = json!({ "label": "Éponges" });
    ok(&hub, &cookie, "POST", "/api/shopping/items", Some(body)).await;
    let id = shopping(&hub, &cookie).await["free"][0]["id"].clone();
    ok(
        &hub,
        &cookie,
        "POST",
        &format!("/api/shopping/items/{id}/check"),
        None,
    )
    .await;
    let (status, _) = call(&hub, &cookie, "DELETE", "/api/shopping/bought", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(shopping(&hub, &cookie).await["bought"], json!([]));
    assert_eq!(stock_text(&hub, &cookie, &milk).await, "3 L");
}

#[tokio::test]
async fn unknown_targets_are_not_found() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    for (method, uri) in [
        ("POST", "/api/shopping/purchases/999/uncheck"),
        ("POST", "/api/shopping/items/999/check"),
        ("DELETE", "/api/shopping/items/999"),
    ] {
        let (status, _) = call(&hub, &cookie, method, uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
    }
    let (status, _) = check(&hub, &cookie, "p-00000001").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn adding_a_recipe_tells_how_many_lines_were_added() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = milk(&hub, &cookie).await;
    let recipe = gratin(&hub, &cookie, &milk).await;
    let uri = format!("/api/recipes/{recipe}/shopping");
    let (status, body) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "added": 1 }));

    let untracked = json!({
        "title": "Salade",
        "servings": 2,
        "minutes": 5,
        "ingredients": [{ "label": "Sel" }],
        "steps": []
    });
    let salad = ok(&hub, &cookie, "POST", "/api/recipes", Some(untracked)).await;
    let uri = format!(
        "/api/recipes/{}/shopping",
        salad["id"].as_str().expect("id")
    );
    let (status, body) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 2 }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "added": 0 }));
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_items"), 1);
}

#[tokio::test]
async fn recipe_lines_covered_by_stock_stay_visible_and_removable() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let milk = milk(&hub, &cookie).await;
    set_stock(&hub, &cookie, &milk, "5 L").await;
    let recipe = gratin(&hub, &cookie, &milk).await;
    add_recipe(&hub, &cookie, &recipe).await;

    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["to_buy"], json!([]), "{list}");
    let covered = list["covered"].as_array().expect("couvert");
    assert_eq!(covered.len(), 1, "{list}");
    assert_eq!(covered[0]["label"], "Lait — Gratin dauphinois, 6 parts");
    assert_eq!(covered[0]["qty_text"], "1 L");
    let item = covered[0]["item"].as_i64().expect("ligne");

    ok(
        &hub,
        &cookie,
        "DELETE",
        &format!("/api/shopping/items/{item}"),
        None,
    )
    .await;
    assert_eq!(shopping(&hub, &cookie).await["covered"], json!([]));
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_items"), 0);
}

async fn step(hub: &Hub, cookie: &str, product: &str, direction: &str) -> StatusCode {
    let uri = format!("/api/shopping/products/{product}/step");
    call(
        hub,
        cookie,
        "POST",
        &uri,
        Some(json!({ "direction": direction })),
    )
    .await
    .0
}

#[tokio::test]
async fn plus_and_minus_adjust_a_line_until_it_is_bought() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;

    assert_eq!(
        step(&hub, &cookie, &milk, "up").await,
        StatusCode::NO_CONTENT
    );
    let line = shopping(&hub, &cookie).await["to_buy"][0].clone();
    assert_eq!(
        (line["qty_text"].as_str(), line["packs"].as_u64()),
        (Some("2,1 L"), Some(3))
    );
    let last = line["detail"].as_array().expect("détail").last().cloned();
    assert_eq!(
        last.map(|d| (d["label"].clone(), d["qty_text"].clone())),
        Some((json!("Réglé au −/+"), json!("+10 cl")))
    );

    for _ in 0..3 {
        assert_eq!(
            step(&hub, &cookie, &milk, "down").await,
            StatusCode::NO_CONTENT
        );
    }
    let line = shopping(&hub, &cookie).await["to_buy"][0].clone();
    assert_eq!(
        (line["qty_text"].as_str(), line["packs"].as_u64()),
        (Some("1,8 L"), Some(2))
    );

    assert_eq!(check(&hub, &cookie, &milk).await.0, StatusCode::NO_CONTENT);
    assert_eq!(stock_text(&hub, &cookie, &milk).await, "3 L");
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_adjust"), 0);
    assert_eq!(step(&hub, &cookie, &milk, "up").await, StatusCode::CONFLICT);
    assert_eq!(
        step(&hub, &cookie, "p-inconnu", "up").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        step(&hub, &cookie, &milk, "sideways").await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn minus_never_goes_below_one_step_and_back_to_zero_forgets_the_adjustment() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;
    for _ in 0..25 {
        step(&hub, &cookie, &milk, "down").await;
    }
    assert_eq!(
        shopping(&hub, &cookie).await["to_buy"][0]["qty_text"],
        "10 cl"
    );
    for _ in 0..19 {
        step(&hub, &cookie, &milk, "up").await;
    }
    assert_eq!(
        shopping(&hub, &cookie).await["to_buy"][0]["qty_text"],
        "2 L"
    );
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_adjust"), 0);
}

#[tokio::test]
async fn a_line_that_leaves_the_list_forgets_its_adjustment() {
    let hub = hub();
    let (cookie, milk, _) = spec_example(&hub).await;
    for _ in 0..5 {
        step(&hub, &cookie, &milk, "down").await;
    }
    assert_eq!(
        shopping(&hub, &cookie).await["to_buy"][0]["qty_text"],
        "1,5 L"
    );
    set_stock(&hub, &cookie, &milk, "5 L").await;
    assert_eq!(shopping(&hub, &cookie).await["to_buy"], json!([]));
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_adjust"), 0);
    set_stock(&hub, &cookie, &milk, "1 L").await;
    assert_eq!(
        shopping(&hub, &cookie).await["to_buy"][0]["qty_text"],
        "2 L"
    );
}

#[tokio::test]
async fn plus_on_a_covered_line_buys_some_more_until_minus_puts_it_back() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let body = json!({ "name": "Lait", "unit": "ml", "aisle": "Crèmerie" });
    let milk = ok(&hub, &cookie, "POST", "/api/products", Some(body)).await["id"]
        .as_str()
        .expect("id")
        .to_owned();
    set_stock(&hub, &cookie, &milk, "5 L").await;
    let recipe = gratin(&hub, &cookie, &milk).await;
    add_recipe(&hub, &cookie, &recipe).await;
    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["to_buy"], json!([]));
    assert_eq!(list["covered"][0]["product"], milk.as_str());

    assert_eq!(
        step(&hub, &cookie, &milk, "up").await,
        StatusCode::NO_CONTENT
    );
    set_stock(&hub, &cookie, &milk, "6 L").await;
    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["covered"], json!([]));
    let line = &list["to_buy"][0];
    assert_eq!(
        (line["qty_text"].as_str(), line["packs"].as_u64()),
        (Some("10 cl"), Some(1))
    );
    let shown = line["detail"].as_array().expect("détail").last().cloned();
    assert_eq!(shown.map(|d| d["qty_text"].clone()), Some(json!("+10 cl")));

    assert_eq!(
        step(&hub, &cookie, &milk, "down").await,
        StatusCode::NO_CONTENT
    );
    let list = shopping(&hub, &cookie).await;
    assert_eq!(list["to_buy"], json!([]));
    assert_eq!(list["covered"][0]["product"], milk.as_str());
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM shopping_adjust"), 0);

    let body = json!({ "name": "Sel", "unit": "g", "aisle": "Épicerie" });
    let salt = ok(&hub, &cookie, "POST", "/api/products", Some(body)).await["id"]
        .as_str()
        .expect("id")
        .to_owned();
    assert_eq!(step(&hub, &cookie, &salt, "up").await, StatusCode::CONFLICT);
}
