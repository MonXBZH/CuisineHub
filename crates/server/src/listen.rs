//! Boucle d'acceptation HTTP (hyper-util) : `axum::serve` ne borne pas la lecture des en-têtes,
//! ce qui laisserait un client lent garder une connexion indéfiniment (slowloris).

use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::Request;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tower::ServiceExt;

/// Délai pour recevoir les en-têtes complets d'une requête ; au-delà, la connexion est fermée.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause après un échec d'acceptation (plus de descripteurs…), pour ne pas tourner à vide.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);

/// Attente maximale des requêtes en cours à l'arrêt (le délai par requête est de 10 s).
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

/// Sert `router` sur `listener` jusqu'à `shutdown`, puis attend la fin des requêtes en cours
/// (au plus [`SHUTDOWN_GRACE`]).
/// Chaque requête porte `ConnectInfo<SocketAddr>` (adresse du pair).
pub async fn serve(listener: TcpListener, router: Router, shutdown: impl Future<Output = ()>) {
    // HTTP/1 seul, comme `axum::serve` par défaut : le proxy (NPM Plus) parle HTTP/1.1 au hub.
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT);
    let graceful = GracefulShutdown::new();
    tokio::pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(connection) => connection,
                Err(err) => {
                    tracing::warn!(error = %err, "connexion non acceptée");
                    tokio::select! {
                        () = tokio::time::sleep(ACCEPT_RETRY) => continue,
                        () = &mut shutdown => break,
                    }
                }
            },
            () = &mut shutdown => break,
        };
        let service = router.clone().map_request(move |mut req: Request<_>| {
            req.extensions_mut().insert(ConnectInfo::<SocketAddr>(peer));
            req
        });
        let connection =
            builder.serve_connection(TokioIo::new(stream), TowerToHyperService::new(service));
        let connection = graceful.watch(connection);
        tokio::spawn(async move {
            if let Err(err) = connection.await {
                tracing::debug!(error = %err, "connexion HTTP interrompue");
            }
        });
    }
    drop(listener);
    if tokio::time::timeout(SHUTDOWN_GRACE, graceful.shutdown())
        .await
        .is_err()
    {
        tracing::warn!("requêtes encore en cours après {SHUTDOWN_GRACE:?} : arrêt quand même");
    }
}
