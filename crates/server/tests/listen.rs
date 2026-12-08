//! Boucle d'acceptation : délai de lecture des en-têtes, adresse du pair, arrêt progressif.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use cuisinehub_server::serve;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Serveur de test : `/` renvoie l'adresse IP du pair.
async fn start() -> (SocketAddr, oneshot::Sender<()>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("écoute");
    let addr = listener.local_addr().expect("adresse");
    let router = Router::new().route(
        "/",
        get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }),
    );
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(serve(listener, router, async {
        let _ = stopped.await;
    }));
    (addr, stop, server)
}

async fn read_all(stream: &mut TcpStream) -> String {
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(60), stream.read_to_end(&mut out))
        .await
        .expect("la connexion doit se fermer")
        .expect("lecture");
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn answers_with_the_peer_address() {
    let (addr, _stop, _server) = start().await;
    let mut stream = TcpStream::connect(addr).await.expect("connexion");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: hub\r\nConnection: close\r\n\r\n")
        .await
        .expect("écriture");
    let response = read_all(&mut stream).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.ends_with("127.0.0.1"), "{response}");
}

#[tokio::test(start_paused = true)]
async fn slow_headers_are_cut_after_ten_seconds() {
    let (addr, _stop, _server) = start().await;
    let mut stream = TcpStream::connect(addr).await.expect("connexion");
    let started = tokio::time::Instant::now();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: hub\r\n")
        .await
        .expect("écriture");
    let response = read_all(&mut stream).await;
    assert!(!response.contains("200"), "{response}");
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(10)..Duration::from_secs(12)).contains(&waited),
        "{waited:?}"
    );
}

#[tokio::test]
async fn shutdown_returns_with_an_idle_connection_open() {
    let (addr, stop, server) = start().await;
    let mut idle = TcpStream::connect(addr).await.expect("connexion");
    idle.write_all(b"GET / HTTP/1.1\r\nHost: hub\r\n\r\n")
        .await
        .expect("écriture");
    let mut buffer = [0_u8; 256];
    let read = idle.read(&mut buffer).await.expect("réponse");
    assert!(buffer[..read].starts_with(b"HTTP/1.1 200"));
    stop.send(()).expect("arrêt");
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("l'arrêt n'attend pas une connexion inactive")
        .expect("tâche du serveur");
}

#[tokio::test(start_paused = true)]
async fn shutdown_does_not_wait_forever_for_a_busy_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("écoute");
    let addr = listener.local_addr().expect("adresse");
    let router = Router::new().route("/", get(std::future::pending::<&'static str>));
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(serve(listener, router, async {
        let _ = stopped.await;
    }));
    let mut busy = TcpStream::connect(addr).await.expect("connexion");
    busy.write_all(b"GET / HTTP/1.1\r\nHost: hub\r\n\r\n")
        .await
        .expect("écriture");
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    stop.send(()).expect("arrêt");
    tokio::time::timeout(Duration::from_secs(60), server)
        .await
        .expect("l'arrêt est borné")
        .expect("tâche du serveur");
}
