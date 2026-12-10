//! API JSON des recettes : saisie, parts recalculées, cuisson et annulation.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{Hub, PROXY_PEER, hub, log_in, next_change, text, via_proxy};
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

async fn product(hub: &Hub, cookie: &str, name: &str, unit: &str) -> String {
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

async fn set_stock(hub: &Hub, cookie: &str, product: &str, amount: &str) {
    let uri = format!("/api/stock/{product}");
    let (status, body) = call(hub, cookie, "PUT", &uri, Some(json!({ "amount": amount }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn stock_text(hub: &Hub, cookie: &str, product: &str) -> String {
    let (_, stock) = call(hub, cookie, "GET", "/api/stock", None).await;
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

/// Gratin pour 6 parts : 600 g de pommes de terre (suivies) et du sel (non suivi).
fn gratin(potatoes: &str) -> Value {
    json!({
        "title": "Gratin",
        "servings": 6,
        "minutes": 60,
        "ingredients": [
            { "product": potatoes, "amount": "600 g" },
            { "label": "1 pincée de sel" }
        ],
        "steps": ["Éplucher.", "Cuire 1 h."]
    })
}

async fn create_recipe(hub: &Hub, cookie: &str, recipe: Value) -> String {
    let (status, body) = call(hub, cookie, "POST", "/api/recipes", Some(recipe)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("id").to_owned()
}

fn exec(hub: &Hub, sql: &str) {
    hub.db
        .with_conn(|conn| {
            conn.execute_batch(sql)?;
            Ok(())
        })
        .expect("SQL");
}

fn count(hub: &Hub, sql: &str) -> i64 {
    hub.db
        .with_conn(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
        .expect("SQL")
}

#[tokio::test]
async fn recipe_routes_need_a_session() {
    let hub = hub();
    for (method, uri) in [
        ("GET", "/api/recipes"),
        ("POST", "/api/recipes"),
        ("GET", "/api/recipes/r-00000001"),
        ("GET", "/api/recipes/r-00000001/input"),
        ("PUT", "/api/recipes/r-00000001"),
        ("DELETE", "/api/recipes/r-00000001"),
        ("POST", "/api/recipes/r-00000001/cook"),
        ("POST", "/api/cook/1/undo"),
        ("GET", "/api/lidl/sync"),
        ("POST", "/api/lidl/sync"),
        ("DELETE", "/api/lidl/sync"),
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
async fn six_servings_of_600_g_scaled_to_four_shows_400_g() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    assert!(id.starts_with("r-") && id.len() == 10, "{id}");

    let uri = format!("/api/recipes/{id}?servings=4");
    let (status, view) = call(&hub, &cookie, "GET", &uri, None).await;

    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["servings"], 4);
    assert_eq!(view["title"], "Gratin");
    assert_eq!(view["ingredients"][0]["text"], "Pommes de terre");
    assert_eq!(view["ingredients"][0]["qty_text"], "400 g");
    assert_eq!(view["ingredients"][0]["missing_text"], "400 g");
    assert_eq!(view["ingredients"][1]["text"], "1 pincée de sel");
    assert!(
        view["ingredients"][1]
            .get("qty_text")
            .is_none_or(Value::is_null)
    );
    assert_eq!(
        view["steps"],
        json!([{ "text": "Éplucher." }, { "text": "Cuire 1 h." }])
    );
    assert_eq!(view["availability"]["status"], "missing");

    // La recette enregistrée garde ses 6 parts.
    let (_, base) = call(&hub, &cookie, "GET", &format!("/api/recipes/{id}"), None).await;
    assert_eq!(base["servings"], 6);
    assert_eq!(base["ingredients"][0]["qty_text"], "600 g");
    set_stock(&hub, &cookie, &potatoes, "1 kg").await;
    let (_, list) = call(&hub, &cookie, "GET", "/api/recipes", None).await;
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["id"], id.as_str());
    assert_eq!(list["items"][0]["servings"], 6);
    assert_eq!(list["items"][0]["availability"]["status"], "probable");

    // La recherche ignore accents et casse, et ne garde que ce qui correspond.
    let (_, found) = call(&hub, &cookie, "GET", "/api/recipes?q=GRATIN", None).await;
    assert_eq!(found["total"], 1, "{found}");
    let (_, none) = call(&hub, &cookie, "GET", "/api/recipes?q=couscous", None).await;
    assert_eq!(none["total"], 0, "{none}");
    assert_eq!(none["items"], json!([]));
}

/// La synchro se commande et se raconte. Rien ici ne la lance : elle sortirait sur le site.
#[tokio::test]
async fn the_sync_says_it_never_ran_and_refuses_a_stop_when_nothing_runs() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let (status, view) = call(&hub, &cookie, "GET", "/api/lidl/sync", None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["running"], false);
    assert_eq!(view["stage"], "never");
    assert_eq!(view["listed"], 0);
    assert_eq!(view["imported"], 0);
    assert!(view.get("error").is_none_or(Value::is_null), "{view}");

    let (status, body) = call(&hub, &cookie, "DELETE", "/api/lidl/sync", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "Aucune synchro en cours.");
}

#[tokio::test]
async fn servings_outside_1_to_100_are_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    for servings in [0, 101] {
        let uri = format!("/api/recipes/{id}?servings={servings}");
        let (status, body) = call(&hub, &cookie, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{servings}");
        assert!(body["error"].as_str().expect("message").contains("parts"));
        let mut recipe = gratin(&potatoes);
        recipe["servings"] = json!(servings);
        let (status, _) = call(&hub, &cookie, "POST", "/api/recipes", Some(recipe)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{servings}");
        let uri = format!("/api/recipes/{id}/cook");
        let (status, _) = call(
            &hub,
            &cookie,
            "POST",
            &uri,
            Some(json!({ "servings": servings })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{servings}");
    }
}

#[tokio::test]
async fn unknown_product_or_bad_input_is_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    for (name, recipe) in [
        ("produit inexistant", gratin("p-deadbeef")),
        (
            "titre vide",
            json!({ "title": " ", "servings": 2, "minutes": 0, "ingredients": [], "steps": [] }),
        ),
        (
            "durée",
            json!({ "title": "A", "servings": 2, "minutes": 1441, "ingredients": [], "steps": [] }),
        ),
        (
            "ingrédient vide",
            json!({ "title": "A", "servings": 2, "minutes": 0, "ingredients": [{}], "steps": [] }),
        ),
        (
            "produit sans quantité",
            json!({ "title": "A", "servings": 2, "minutes": 0, "ingredients": [{ "product": potatoes }], "steps": [] }),
        ),
        (
            "mauvaise unité",
            json!({ "title": "A", "servings": 2, "minutes": 0, "ingredients": [{ "product": potatoes, "amount": "1 L" }], "steps": [] }),
        ),
        (
            "étape trop longue",
            json!({ "title": "A", "servings": 2, "minutes": 0, "ingredients": [], "steps": ["x".repeat(2001)] }),
        ),
        (
            "51 étapes",
            json!({ "title": "A", "servings": 2, "minutes": 0, "ingredients": [], "steps": vec!["x"; 51] }),
        ),
    ] {
        let (status, body) = call(&hub, &cookie, "POST", "/api/recipes", Some(recipe)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name} : {body}");
        assert!(body["error"].is_string(), "{name}");
    }
    let (status, _) = call(
        &hub,
        &cookie,
        "POST",
        "/api/recipes",
        Some(json!({ "title": "A", "servings": 2, "minutes": 0, "ingredients": [], "steps": [], "x": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "champ inconnu");
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM recipes"), 0);
}

#[tokio::test]
async fn put_replaces_the_recipe() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    let uri = format!("/api/recipes/{id}");
    let changed = json!({
        "title": "Gratin léger",
        "servings": 2,
        "minutes": 30,
        "ingredients": [{ "label": "Pommes", "product": potatoes, "amount": "1 kg" }],
        "steps": ["Cuire."]
    });
    let (status, view) = call(&hub, &cookie, "PUT", &uri, Some(changed)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (_, view) = call(&hub, &cookie, "GET", &uri, None).await;
    assert_eq!(view["title"], "Gratin léger");
    assert_eq!(view["servings"], 2);
    assert_eq!(view["ingredients"].as_array().expect("liste").len(), 1);
    assert_eq!(view["ingredients"][0]["text"], "Pommes");
    assert_eq!(view["ingredients"][0]["qty_text"], "1 kg");
    assert_eq!(view["steps"], json!([{ "text": "Cuire." }]));
    let (status, _) = call(
        &hub,
        &cookie,
        "PUT",
        "/api/recipes/r-00000000",
        Some(gratin(&potatoes)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cooking_beyond_stock_stops_at_zero_and_undo_restores_what_was_removed() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    set_stock(&hub, &cookie, &potatoes, "250 g").await;

    let uri = format!("/api/recipes/{id}/cook");
    let (status, cooked) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;

    assert_eq!(status, StatusCode::OK, "{cooked}");
    assert_eq!(cooked["seconds"], 30);
    assert_eq!(stock_text(&hub, &cookie, &potatoes).await, "0 g");
    // Entre-temps, on rachète : l'annulation remet ce qui a été retiré, comme un ajout.
    set_stock(&hub, &cookie, &potatoes, "100 g").await;
    let undo = format!("/api/cook/{}/undo", cooked["undo"]);
    let (status, body) = call(&hub, &cookie, "POST", &undo, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(stock_text(&hub, &cookie, &potatoes).await, "350 g");

    let (status, body) = call(&hub, &cookie, "POST", &undo, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "double annulation");
    assert_eq!(body["error"], "Trop tard pour annuler.");
    assert_eq!(stock_text(&hub, &cookie, &potatoes).await, "350 g");
}

#[tokio::test]
async fn undo_after_31_seconds_is_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    set_stock(&hub, &cookie, &potatoes, "1 kg").await;
    let uri = format!("/api/recipes/{id}/cook");
    let (_, cooked) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 3 }))).await;
    assert_eq!(stock_text(&hub, &cookie, &potatoes).await, "700 g");
    exec(&hub, "UPDATE cook_events SET created_at = created_at - 31");

    let undo = format!("/api/cook/{}/undo", cooked["undo"]);
    let (status, body) = call(&hub, &cookie, "POST", &undo, None).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "Trop tard pour annuler.");
    assert_eq!(stock_text(&hub, &cookie, &potatoes).await, "700 g");
    let (status, _) = call(&hub, &cookie, "POST", "/api/cook/999/undo", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Deux lots de la recette en attente (1 puis 2) et un lot déjà acheté (3).
fn add_shopping_batches(hub: &Hub, recipe: &str, product: &str) {
    exec(
        hub,
        &format!(
            "INSERT INTO purchases (id, product_id, added_qty, checked_at) VALUES (1, '{product}', 0, 0);
             INSERT INTO shopping_items (product_id, qty, origin, recipe_id, servings, batch, created_at, purchase_id)
             VALUES ('{product}', 60000, 'recipe', '{recipe}', 6, 1, 10, NULL),
                    ('{product}', 40000, 'recipe', '{recipe}', 4, 2, 20, NULL),
                    ('{product}', 20000, 'recipe', '{recipe}', 2, 3, 5, 1);"
        ),
    );
}

#[tokio::test]
async fn cooking_removes_the_oldest_pending_batch_and_undo_puts_it_back() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    add_shopping_batches(&hub, &id, &potatoes);

    let uri = format!("/api/recipes/{id}/cook");
    let (status, cooked) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;

    assert_eq!(status, StatusCode::OK, "{cooked}");
    let pending = "SELECT COUNT(*) FROM shopping_items WHERE purchase_id IS NULL";
    assert_eq!(count(&hub, pending), 1);
    assert_eq!(
        count(
            &hub,
            "SELECT batch FROM shopping_items WHERE purchase_id IS NULL"
        ),
        2
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM shopping_items WHERE purchase_id = 1"
        ),
        1,
        "l'acheté n'est pas touché"
    );
    let undo = format!("/api/cook/{}/undo", cooked["undo"]);
    let (status, _) = call(&hub, &cookie, "POST", &undo, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(count(&hub, pending), 2);
    assert_eq!(
        count(
            &hub,
            "SELECT qty FROM shopping_items WHERE purchase_id IS NULL AND batch = 1 AND created_at = 10 AND servings = 6"
        ),
        60000
    );
}

#[tokio::test]
async fn deleting_a_recipe_removes_its_pending_lines_and_keeps_bought_ones() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    add_shopping_batches(&hub, &id, &potatoes);

    let uri = format!("/api/recipes/{id}");
    let (status, _) = call(&hub, &cookie, "DELETE", &uri, None).await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM shopping_items WHERE purchase_id IS NULL"
        ),
        0
    );
    assert_eq!(
        count(
            &hub,
            "SELECT COUNT(*) FROM shopping_items
             WHERE purchase_id = 1 AND origin = 'manual' AND recipe_id IS NULL AND qty = 20000"
        ),
        1,
        "la ligne achetée reste, détachée de la recette"
    );
    let (status, _) = call(&hub, &cookie, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&hub, &cookie, "DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn input_round_trips_exactly_what_was_entered() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let eggs = product(&hub, &cookie, "Œufs", "pc").await;
    let entered = json!({
        "title": "Gratin",
        "servings": 6,
        "minutes": 60,
        "ingredients": [
            { "product": potatoes, "amount": "1,25 kg" },
            { "label": "Un demi-œuf", "product": eggs, "amount": "0,25" },
            { "label": "1 pincée de sel" }
        ],
        "steps": ["Éplucher."]
    });
    let id = create_recipe(&hub, &cookie, entered).await;
    let stored = |hub: &Hub| {
        hub.db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT label, product_id, qty FROM recipe_ingredients ORDER BY position",
                )?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .expect("SQL")
    };
    let before = stored(&hub);

    let uri = format!("/api/recipes/{id}/input");
    let (status, input) = call(&hub, &cookie, "GET", &uri, None).await;

    assert_eq!(status, StatusCode::OK, "{input}");
    assert_eq!(input["title"], "Gratin");
    assert_eq!(input["servings"], 6);
    assert_eq!(input["minutes"], 60);
    assert_eq!(input["steps"], json!(["Éplucher."]));
    assert_eq!(
        input["ingredients"][0],
        json!({ "product": potatoes, "amount": "1250 g" })
    );
    assert_eq!(
        input["ingredients"][1],
        json!({ "label": "Un demi-œuf", "product": eggs, "amount": "0,25 pc" })
    );
    assert_eq!(
        input["ingredients"][2],
        json!({ "label": "1 pincée de sel" })
    );
    let (status, body) = call(
        &hub,
        &cookie,
        "PUT",
        &format!("/api/recipes/{id}"),
        Some(input),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        stored(&hub),
        before,
        "rien ne change en repassant la saisie"
    );
    assert_eq!(before[0].0, None, "produit seul : pas de libellé");
    assert_eq!(before[0].2, Some(125_000));
}

#[tokio::test]
async fn undo_of_a_cook_dated_in_the_future_is_refused() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    set_stock(&hub, &cookie, &potatoes, "1 kg").await;
    let uri = format!("/api/recipes/{id}/cook");
    let (_, cooked) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;
    // L'horloge a reculé depuis la cuisson : l'écart négatif n'ouvre pas une annulation tardive.
    exec(
        &hub,
        "UPDATE cook_events SET created_at = created_at + 3600",
    );

    let undo = format!("/api/cook/{}/undo", cooked["undo"]);
    let (status, body) = call(&hub, &cookie, "POST", &undo, None).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(stock_text(&hub, &cookie, &potatoes).await, "400 g");
}

#[tokio::test]
async fn cooking_purges_cook_events_older_than_a_day() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    let uri = format!("/api/recipes/{id}/cook");
    let (_, old) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;
    let (_, recent) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;
    exec(
        &hub,
        &format!(
            "UPDATE cook_events SET created_at = created_at - 86401 WHERE id = {};
             UPDATE cook_events SET created_at = created_at - 3600 WHERE id = {};",
            old["undo"], recent["undo"]
        ),
    );

    let (status, _) = call(&hub, &cookie, "POST", &uri, Some(json!({ "servings": 6 }))).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM cook_events"), 2);
    let late = format!("/api/cook/{}/undo", recent["undo"]);
    let (status, body) = call(&hub, &cookie, "POST", &late, None).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "dans la journée : toujours 409"
    );
    assert_eq!(body["error"], "Trop tard pour annuler.");
}

#[tokio::test]
async fn updating_a_recipe_announces_recipes_and_shopping() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let id = create_recipe(&hub, &cookie, gratin(&potatoes)).await;
    let mut stream = hub
        .send(PROXY_PEER, api("GET", "/api/events", &cookie, None))
        .await;
    let uri = format!("/api/recipes/{id}");
    let (status, body) = call(&hub, &cookie, "PUT", &uri, Some(gratin(&potatoes))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut heard = vec![
        next_change(&mut stream).await.expect("1er"),
        next_change(&mut stream).await.expect("2e"),
    ];
    heard.sort();
    assert_eq!(heard, ["recipes", "shopping"]);
}

#[tokio::test]
async fn recipes_are_capped_at_500() {
    let hub = hub();
    let cookie = log_in(&hub, VISITOR).await;
    hub.db
        .with_conn(|conn| {
            conn.execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
                 INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
                 SELECT printf('r-%08x', i), 'x' || i, 1, 0, 0, 0 FROM n",
            )?;
            Ok(())
        })
        .expect("SQL");
    let potatoes = product(&hub, &cookie, "Pommes de terre", "g").await;
    let (status, body) = call(
        &hub,
        &cookie,
        "POST",
        "/api/recipes",
        Some(gratin(&potatoes)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "Trop de recettes à la main (500 au plus).");
    assert_eq!(count(&hub, "SELECT COUNT(*) FROM recipes"), 500);
}
