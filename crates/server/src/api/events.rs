//! Temps réel : `GET /api/events` en SSE. Chaque écriture validée publie la partie qui a changé
//! (`changed` : `stock`, `products`…) ; l'écran relit cette partie. Aucune donnée dans l'événement.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use cuisine_api::Topic;
use futures_util::StreamExt;
use futures_util::stream;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Semaphore, broadcast, watch};

use super::error::ApiError;
use crate::auth::{SessionToken, session_token, unix_now, validate};
use crate::{AppState, Database};

/// Flux ouverts en même temps, au plus (au-delà : 503).
const STREAMS_MAX: usize = 16;
/// Commentaire envoyé sur un flux silencieux, pour que proxy et navigateur le gardent ouvert.
const KEEP_ALIVE: Duration = Duration::from_secs(15);
/// Événements en attente par abonné ; un abonné en retard reçoit tout (voir `changes`).
const BACKLOG: usize = 64;
/// Toutes les parties : ce que relit un abonné qui a perdu des événements.
const ALL: [Topic; 5] = [
    Topic::Stock,
    Topic::Products,
    Topic::Cards,
    Topic::Recipes,
    Topic::Shopping,
];

/// Diffusion des changements aux écrans connectés.
#[derive(Clone)]
pub(crate) struct Events {
    sender: broadcast::Sender<Topic>,
    streams: Arc<Semaphore>,
    /// Passe à `true` à l'arrêt du serveur : les flux se ferment pour ne pas le retenir.
    stop: watch::Receiver<bool>,
}

impl Events {
    pub(crate) fn new(stop: watch::Receiver<bool>) -> Self {
        Self {
            sender: broadcast::channel(BACKLOG).0,
            streams: Arc::new(Semaphore::new(STREAMS_MAX)),
            stop,
        }
    }

    /// Annonce un changement ; à n'appeler qu'après validation de la transaction.
    pub(crate) fn publish(&self, topic: Topic) {
        // Erreur = aucun abonné : rien à faire.
        let _ = self.sender.send(topic);
    }

    /// Nouvel abonné aux changements.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Topic> {
        self.sender.subscribe()
    }
}

/// Se termine quand la session du flux n'est plus valable (déconnexion, expiration) ou ne peut
/// plus être vérifiée : contrôle toutes les [`KEEP_ALIVE`].
async fn session_lost(db: Database, token: Option<SessionToken>) {
    // `require_session` a laissé passer : le jeton est là ; sans lui, fermé par prudence.
    let Some(token) = token else { return };
    loop {
        tokio::time::sleep(KEEP_ALIVE).await;
        let (db, token) = (db.clone(), token.clone());
        let checked = tokio::task::spawn_blocking(move || validate(&db, &token, unix_now())).await;
        match checked {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => return,
            Ok(Err(err)) => {
                tracing::error!(error = %err, "vérification de session du flux impossible");
                return;
            }
            Err(err) => {
                tracing::error!(error = %err, "vérification de session du flux interrompue");
                return;
            }
        }
    }
}

/// Flux SSE des changements, jusqu'à la déconnexion, la fin de la session ou l'arrêt du serveur.
pub(crate) async fn stream(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let events = state.events;
    let Ok(permit) = Arc::clone(&events.streams).try_acquire_owned() else {
        tracing::warn!("flux temps réel refusé : {STREAMS_MAX} déjà ouverts");
        return Err(ApiError::Unavailable);
    };
    let mut stop = events.stop.clone();
    let stopped = async move {
        // Expéditeur disparu (application sans arrêt piloté) : le flux ne s'arrête jamais ainsi.
        if stop.wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    let session_lost = session_lost(state.db, session_token(&headers));
    let end = async move {
        tokio::select! {
            () = stopped => {}
            () = session_lost => {}
        }
    };
    // Le permis voyage avec le récepteur : il est rendu quand le flux disparaît.
    let changes = stream::unfold(
        (events.subscribe(), permit),
        |(mut receiver, permit)| async move {
            let topics = match receiver.recv().await {
                Ok(topic) => vec![topic],
                Err(RecvError::Lagged(_)) => ALL.to_vec(),
                Err(RecvError::Closed) => return None,
            };
            Some((topics, (receiver, permit)))
        },
    )
    .flat_map(|topics| {
        stream::iter(topics.into_iter().map(|topic| {
            Ok::<_, Infallible>(Event::default().event("changed").data(topic.as_str()))
        }))
    })
    .take_until(end);
    Ok((
        // nginx (NPM Plus) retiendrait les événements dans son tampon.
        [("x-accel-buffering", "no")],
        Sse::new(changes).keep_alive(KeepAlive::new().interval(KEEP_ALIVE)),
    ))
}
