//! Temps réel : `GET /api/events` en SSE. Chaque écriture validée publie la partie qui a changé
//! (`changed` : `stock`, `products`…) ; l'écran relit cette partie. Aucune donnée dans l'événement.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use cuisine_api::Topic;
use futures_util::StreamExt;
use futures_util::stream;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Semaphore, broadcast, watch};

use super::error::ApiError;
use crate::AppState;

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
}

/// Flux SSE des changements, jusqu'à la déconnexion ou l'arrêt du serveur.
pub(crate) async fn stream(State(state): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let events = state.events;
    let Ok(permit) = Arc::clone(&events.streams).try_acquire_owned() else {
        tracing::warn!("flux temps réel refusé : {STREAMS_MAX} déjà ouverts");
        return Err(ApiError::Unavailable);
    };
    let mut stop = events.stop;
    let stopped = async move {
        // Expéditeur disparu (application sans arrêt piloté) : le flux ne s'arrête jamais ainsi.
        if stop.wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    // Le permis voyage avec le récepteur : il est rendu quand le flux disparaît.
    let changes = stream::unfold(
        (events.sender.subscribe(), permit),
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
    .take_until(stopped);
    Ok((
        // nginx (NPM Plus) retiendrait les événements dans son tampon.
        [("x-accel-buffering", "no")],
        Sse::new(changes).keep_alive(KeepAlive::new().interval(KEEP_ALIVE)),
    ))
}
