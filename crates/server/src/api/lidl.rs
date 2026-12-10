//! Synchro des recettes officielles Monsieur Cuisine : la lancer, la suivre, l'arrêter.
//!
//! Le téléchargement tourne dans une tâche de fond (`crate::sync`) : ces routes ne font que la
//! commander et rendre son avancement.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use cuisine_api::SyncView;

use super::error::{ApiError, body};
use crate::AppState;
use crate::sync::Progress;

/// `GET /api/lidl/sync` : où en est la synchro (ou la dernière qui a tourné).
pub(super) async fn progress(State(state): State<AppState>) -> Json<SyncView> {
    Json(view(state.sync.progress()))
}

/// `POST /api/lidl/sync` : lance une synchro et rend son état de départ ; 409 si une tourne
/// déjà.
pub(super) async fn start(State(state): State<AppState>) -> Result<Json<SyncView>, ApiError> {
    if !state.sync.start(state.db.clone(), state.events.clone()) {
        return Err(ApiError::Conflict(Box::new(body(
            "Une synchro est déjà en cours.",
        ))));
    }
    tracing::info!("synchro des recettes lancée");
    Ok(Json(view(state.sync.progress())))
}

/// `DELETE /api/lidl/sync` : demande l'arrêt de la synchro en cours ; 409 si aucune ne tourne.
/// Les fiches déjà enregistrées restent, la synchro suivante reprend le reste.
pub(super) async fn stop(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    if !state.sync.stop() {
        return Err(ApiError::Conflict(Box::new(body(
            "Aucune synchro en cours.",
        ))));
    }
    tracing::info!("arrêt de la synchro des recettes demandé");
    Ok(StatusCode::ACCEPTED)
}

/// Avancement interne → ce que lit l'écran.
fn view(progress: Progress) -> SyncView {
    SyncView {
        running: progress.running,
        stage: progress.stage.as_str().to_owned(),
        listed: progress.listed,
        todo: progress.todo,
        done: progress.done,
        imported: progress.imported,
        failed: progress.failed,
        removed: progress.removed,
        error: progress.error,
    }
}
