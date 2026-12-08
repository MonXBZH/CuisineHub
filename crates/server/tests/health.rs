//! Route de santé et sonde `healthcheck` utilisée par Docker.

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use cuisinehub_server::{Config, Database, app, probe};
use http_body_util::BodyExt;
use tower::ServiceExt;

fn test_config() -> Config {
    Config::from_lookup(|key| match key {
        "CUISINEHUB_USER" => Some("famille".to_owned()),
        "CUISINEHUB_PASSWORD" => Some("pot-au-feu-2026".to_owned()),
        _ => None,
    })
    .expect("configuration de test")
}

fn temp_db() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().expect("dossier temporaire");
    let db = Database::open(&dir.path().join("cuisinehub.db")).expect("base ouverte");
    (dir, db)
}

#[tokio::test]
async fn health_reports_ok_with_working_database() {
    let (_dir, db) = temp_db();
    let response = app(db, &test_config())
        .oneshot(
            Request::get("/health")
                .body(Body::empty())
                .expect("requête"),
        )
        .await
        .expect("réponse");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("corps")
        .to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["status"], "ok");
    assert_eq!(json["database"], "ok");
    assert!(
        json.get("version").is_none(),
        "la version ne sort pas en public"
    );
}

#[tokio::test]
async fn unknown_route_requires_login_first() {
    let (_dir, db) = temp_db();
    let peer: std::net::SocketAddr = "192.168.1.9:1".parse().expect("adresse");
    let response = app(db, &test_config())
        .layer(MockConnectInfo(peer))
        .oneshot(Request::get("/nope").body(Body::empty()).expect("requête"))
        .await
        .expect("réponse");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
}

#[test]
fn database_file_is_created_in_wal_mode() {
    let (dir, db) = temp_db();
    assert!(dir.path().join("cuisinehub.db").exists());
    assert_eq!(db.journal_mode().expect("pragma"), "wal");
}

#[tokio::test]
async fn probe_succeeds_against_running_server() {
    let (_dir, db) = temp_db();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port libre");
    let addr = listener.local_addr().expect("adresse");
    tokio::spawn(async move { axum::serve(listener, app(db, &test_config())).await });

    let result = tokio::task::spawn_blocking(move || probe(addr))
        .await
        .expect("tâche");
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn probe_fails_when_nothing_listens() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port libre");
    let addr = listener.local_addr().expect("adresse");
    drop(listener);

    let result = tokio::task::spawn_blocking(move || probe(addr))
        .await
        .expect("tâche");
    assert!(result.is_err());
}
