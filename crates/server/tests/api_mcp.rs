//! Serveur MCP : accès par clé, dialogue, ajout de recettes.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{
    HOST, Hub, MCP_KEY, PROXY_PEER, get_with_cookie, hub, hub_with_mcp, log_in, next_change, text,
    via_proxy,
};
use serde_json::{Value, json};

const VISITOR: &str = "203.0.113.7";

/// Requête d'une IA : HTTPS par le proxy, sans `Origin` ni cookie.
fn mcp(method: &str, key: Option<&str>) -> axum::http::request::Builder {
    let builder = Request::builder()
        .method(method)
        .uri("/mcp")
        .header(header::HOST, HOST)
        .header("x-forwarded-for", VISITOR)
        .header("x-forwarded-proto", "https")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    match key {
        Some(key) => builder.header(header::AUTHORIZATION, format!("Bearer {key}")),
        None => builder,
    }
}

fn ping() -> Body {
    Body::from(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string())
}

async fn rpc(hub: &Hub, message: &str) -> (StatusCode, Value) {
    let request = mcp("POST", Some(MCP_KEY))
        .body(Body::from(message.to_owned()))
        .expect("requête");
    let response = hub.send(PROXY_PEER, request).await;
    let status = response.status();
    let raw = text(response).await;
    let value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&raw).expect("JSON")
    };
    (status, value)
}

/// Appel d'outil : (`isError`, texte).
async fn tool(hub: &Hub, name: &str, arguments: Value) -> (bool, String) {
    let message = json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    });
    let (status, reply) = rpc(hub, &message.to_string()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["id"], 7);
    let result = &reply["result"];
    (
        result["isError"].as_bool().expect("isError"),
        result["content"][0]["text"]
            .as_str()
            .expect("texte")
            .to_owned(),
    )
}

async fn get(hub: &Hub, uri: &str, cookie: &str) -> Value {
    let response = hub.send(PROXY_PEER, get_with_cookie(uri, cookie)).await;
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    serde_json::from_str(&text(response).await).expect("JSON")
}

async fn create_rice(hub: &Hub, cookie: &str) -> String {
    let request = via_proxy("POST", "/api/products", VISITOR)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "Riz rond", "unit": "g", "aisle": "Épicerie" }).to_string(),
        ))
        .expect("requête");
    let response = hub.send(PROXY_PEER, request).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body: Value = serde_json::from_str(&text(response).await).expect("JSON");
    body["id"].as_str().expect("id").to_owned()
}

fn rice_pudding(product: &str) -> Value {
    json!({
        "title": "Riz au lait", "servings": 4, "minutes": 40,
        "ingredients": [
            { "product": product, "amount": "200 g" },
            { "label": "1 pincée de sel" }
        ],
        "steps": ["Rincer le riz.", "Cuire\n\n30 min,  puis laisser tiédir."]
    })
}

#[tokio::test]
async fn without_a_configured_key_there_is_no_mcp() {
    let hub = hub();
    let request = mcp("POST", Some(MCP_KEY)).body(ping()).expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, request).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn only_the_right_key_opens_the_mcp() {
    let hub = hub_with_mcp();
    for key in [
        None,
        Some("fausse"),
        Some("0123456789abcdef0123456789abcdeF"),
    ] {
        let response = hub
            .send(PROXY_PEER, mcp("POST", key).body(ping()).expect("requête"))
            .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{key:?}");
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
    let response = hub
        .send(
            PROXY_PEER,
            mcp("POST", Some(MCP_KEY)).body(ping()).expect("requête"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn clear_text_and_foreign_origins_are_refused() {
    let hub = hub_with_mcp();
    // Hors du proxy de confiance : la clé circulerait en clair.
    let direct = mcp("POST", Some(MCP_KEY)).body(ping()).expect("requête");
    assert_eq!(
        hub.send("192.168.1.9:1", direct).await.status(),
        StatusCode::FORBIDDEN
    );
    let foreign = mcp("POST", Some(MCP_KEY))
        .header(header::ORIGIN, "https://evil.example")
        .body(ping())
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, foreign).await.status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn key_and_session_do_not_open_each_other_s_doors() {
    let hub = hub_with_mcp();
    let api = Request::get("/api/stock")
        .header("x-forwarded-for", VISITOR)
        .header("x-forwarded-proto", "https")
        .header(header::AUTHORIZATION, format!("Bearer {MCP_KEY}"))
        .body(Body::empty())
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, api).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let cookie = log_in(&hub, VISITOR).await;
    let with_session = mcp("POST", None)
        .header(header::COOKIE, cookie)
        .body(ping())
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, with_session).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn oauth_discovery_gets_a_404_and_not_the_login_page() {
    let hub = hub_with_mcp();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
    ] {
        let request = via_proxy("GET", path, VISITOR)
            .body(Body::empty())
            .expect("requête");
        assert_eq!(
            hub.send(PROXY_PEER, request).await.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn an_assistant_can_open_the_dialogue() {
    let hub = hub_with_mcp();
    let hello = |version: &str| {
        json!({
            "jsonrpc": "2.0", "id": "a", "method": "initialize",
            "params": { "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }
        })
        .to_string()
    };
    let (_, reply) = rpc(&hub, &hello("2025-06-18")).await;
    assert_eq!(reply["id"], "a");
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    let (_, reply) = rpc(&hub, &hello("1999-01-01")).await;
    assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");

    let (status, body) = rpc(
        &hub,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await;
    assert_eq!((status, body), (StatusCode::ACCEPTED, Value::Null));

    let (_, reply) = rpc(&hub, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).await;
    let names: Vec<_> = reply["result"]["tools"]
        .as_array()
        .expect("outils")
        .iter()
        .map(|t| {
            assert_eq!(t["inputSchema"]["type"], "object");
            t["name"].as_str().expect("nom")
        })
        .collect();
    assert_eq!(names, ["search_products", "create_product", "add_recipe"]);
}

#[tokio::test]
async fn protocol_mistakes_get_json_rpc_errors() {
    let hub = hub_with_mcp();
    for (message, code) in [
        ("{", -32700),
        ("[]", -32600),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#,
            -32601,
        ),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"delete_all"}}"#,
            -32602,
        ),
    ] {
        let (_, reply) = rpc(&hub, message).await;
        assert_eq!(reply["error"]["code"], code, "{message}");
    }
    let get = mcp("GET", Some(MCP_KEY))
        .body(Body::empty())
        .expect("requête");
    assert_eq!(
        hub.send(PROXY_PEER, get).await.status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
}

#[tokio::test]
async fn a_sent_recipe_is_a_household_recipe_like_any_other() {
    let hub = hub_with_mcp();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create_rice(&hub, &cookie).await;
    let (failed, found) = tool(&hub, "search_products", json!({ "query": "RIZ" })).await;
    assert!(!failed);
    let found: Value = serde_json::from_str(&found).expect("JSON");
    assert_eq!(
        found["products"],
        json!([{ "id": rice, "name": "Riz rond", "unit": "g" }])
    );
    let mut screen = hub
        .send(PROXY_PEER, get_with_cookie("/api/events", &cookie))
        .await;

    let (failed, said) = tool(&hub, "add_recipe", rice_pudding(&rice)).await;
    assert!(!failed, "{said}");
    assert!(
        next_change(&mut screen)
            .await
            .expect("événement")
            .contains("recipes")
    );

    let list = get(&hub, "/api/recipes", &cookie).await;
    assert_eq!(list["total"], 1);
    let id = list["items"][0]["id"].as_str().expect("id");
    let recipe = get(&hub, &format!("/api/recipes/{id}"), &cookie).await;
    assert_eq!(recipe["editable"], true);
    assert_eq!(recipe["ingredients"][0]["qty_text"], "200 g");
    assert_eq!(
        recipe["steps"][1]["text"],
        "Cuire 30 min, puis laisser tiédir."
    );
}

#[tokio::test]
async fn a_refused_recipe_writes_nothing_and_says_why() {
    let hub = hub_with_mcp();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create_rice(&hub, &cookie).await;
    let mut no_servings = rice_pudding(&rice);
    no_servings["servings"] = json!(0);
    let mut extra_field = rice_pudding(&rice);
    extra_field["temperature"] = json!(90);
    for (recipe, reason) in [
        (rice_pudding("p-deadbeef"), "produit inconnu"),
        (no_servings, "parts"),
        (extra_field, "temperature"),
        (json!({}), "title"),
    ] {
        let (failed, said) = tool(&hub, "add_recipe", recipe).await;
        assert!(failed);
        assert!(said.contains(reason), "{said}");
    }
    assert_eq!(get(&hub, "/api/recipes", &cookie).await["total"], 0);

    assert!(!tool(&hub, "add_recipe", rice_pudding(&rice)).await.0);
    let mut again = rice_pudding(&rice);
    again["title"] = json!("RIZ AU LAIT");
    let (failed, said) = tool(&hub, "add_recipe", again).await;
    assert!(failed && said.contains("déjà"), "{said}");
    assert_eq!(get(&hub, "/api/recipes", &cookie).await["total"], 1);
}

#[tokio::test]
async fn an_assistant_creates_the_missing_products_of_a_recipe() {
    let hub = hub_with_mcp();
    let cookie = log_in(&hub, VISITOR).await;
    let mut screen = hub
        .send(PROXY_PEER, get_with_cookie("/api/events", &cookie))
        .await;
    let mascarpone = json!({ "name": "Mascarpone", "unit": "g", "aisle": "Crèmerie" });
    let (failed, said) = tool(&hub, "create_product", mascarpone).await;
    assert!(!failed, "{said}");
    assert!(
        next_change(&mut screen)
            .await
            .expect("événement")
            .contains("products")
    );
    let made: Value = serde_json::from_str(&said).expect("JSON");
    assert_eq!(
        (made["name"].as_str(), made["unit"].as_str()),
        (Some("Mascarpone"), Some("g"))
    );
    let id = made["id"].as_str().expect("id");
    let products = get(&hub, "/api/products", &cookie).await;
    assert_eq!(products[0]["id"], id);
    assert_eq!(products[0]["aisle"], "Crèmerie");

    for (product, reason) in [
        (
            json!({ "name": "MASCARPONE", "unit": "g", "aisle": "Crèmerie" }),
            "déjà",
        ),
        (
            json!({ "name": "Cacao", "unit": "g", "aisle": "Rayon magique" }),
            "ayon",
        ),
        (
            json!({ "name": "Cacao", "unit": "kg", "aisle": "Épicerie" }),
            "kg",
        ),
        (json!({ "name": "Cacao", "aisle": "Épicerie" }), "unit"),
    ] {
        let (failed, said) = tool(&hub, "create_product", product).await;
        assert!(failed);
        assert!(said.contains(reason), "{said}");
    }
    assert_eq!(
        get(&hub, "/api/products", &cookie)
            .await
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    let tiramisu = json!({
        "title": "Tiramisu", "servings": 6, "minutes": 30,
        "ingredients": [{ "label": "Mascarpone", "product": id, "amount": "200 g" }],
        "steps": ["Fouetter le mascarpone."]
    });
    let (failed, said) = tool(&hub, "add_recipe", tiramisu).await;
    assert!(!failed, "{said}");
}

#[tokio::test]
async fn an_amount_without_a_product_goes_into_the_label() {
    let hub = hub_with_mcp();
    let cookie = log_in(&hub, VISITOR).await;
    let rice = create_rice(&hub, &cookie).await;
    let recipe = json!({
        "title": "Tiramisu", "servings": 6, "minutes": 30,
        "ingredients": [
            { "label": "café fort", "amount": "1 tasse" },
            { "amount": "30 biscuits cuillère" },
            { "label": "cacao non sucré" }
        ],
        "steps": ["Tremper les biscuits."]
    });
    let (failed, said) = tool(&hub, "add_recipe", recipe).await;
    assert!(!failed, "{said}");
    let list = get(&hub, "/api/recipes", &cookie).await;
    let id = list["items"][0]["id"].as_str().expect("id");
    let recipe = get(&hub, &format!("/api/recipes/{id}"), &cookie).await;
    let texts: Vec<_> = recipe["ingredients"]
        .as_array()
        .expect("ingrédients")
        .iter()
        .map(|i| {
            assert!(i.get("product").is_none());
            i["text"].as_str().expect("texte")
        })
        .collect();
    assert_eq!(
        texts,
        [
            "1 tasse café fort",
            "30 biscuits cuillère",
            "cacao non sucré"
        ]
    );

    let product_alone = json!({
        "title": "Riz", "servings": 2, "minutes": 20,
        "ingredients": [{ "product": rice }], "steps": ["Cuire."]
    });
    let (failed, said) = tool(&hub, "add_recipe", product_alone).await;
    assert!(failed && said.contains("quantité"), "{said}");
}
