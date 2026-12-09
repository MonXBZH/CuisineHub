//! Erreurs de l'API : statut HTTP et corps JSON `{ "error": "<message français>" }`.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use cuisine_api::ErrorBody;
use cuisine_core::AmountError;
use serde::de::DeserializeOwned;

use crate::store::StoreError;

/// Message montré quand la base ou le serveur ne peut pas répondre.
const UNAVAILABLE: &str = "Le serveur ne répond pas, réessaie.";

/// Échec d'une requête d'API.
#[derive(Debug)]
pub(crate) enum ApiError {
    /// 404.
    NotFound,
    /// 409, avec le produit ou la carte en conflit.
    Conflict(Box<ErrorBody>),
    /// 422 : saisie refusée, message lisible.
    Invalid(String),
    /// Corps refusé avant lecture (taille, type, JSON illisible).
    Rejected(StatusCode),
    /// 503 : base indisponible (déjà journalisé).
    Unavailable,
}

/// Corps d'erreur réduit au message.
pub(crate) fn body(message: &str) -> ErrorBody {
    ErrorBody {
        error: message.to_owned(),
        existing: None,
        card: None,
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::Duplicate { existing } => Self::Conflict(Box::new(ErrorBody {
                existing: Some(existing),
                ..body("Un produit porte déjà ce nom.")
            })),
            StoreError::NotFound => Self::NotFound,
            StoreError::Invalid(message) => Self::Invalid(message),
            StoreError::Conflict(message) => Self::Conflict(Box::new(body(&message))),
            // SQLITE_BUSY compris : la base n'a pas pu servir, le client réessaie.
            StoreError::Db(err) => {
                tracing::error!(error = %err, "base de données");
                Self::Unavailable
            }
            StoreError::Random(err) => {
                tracing::error!(error = %err, "hasard système indisponible");
                Self::Unavailable
            }
        }
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(err: rusqlite::Error) -> Self {
        StoreError::Db(err).into()
    }
}

/// Caractères de la saisie repris au plus dans un message d'erreur.
const ECHO_MAX_CHARS: usize = 10;

impl From<AmountError> for ApiError {
    fn from(err: AmountError) -> Self {
        let err = match err {
            // La réponse ne renvoie qu'un début de saisie, jamais un texte arbitraire entier.
            AmountError::UnknownUnit(unit) if unit.chars().count() > ECHO_MAX_CHARS => {
                let mut start: String = unit.chars().take(ECHO_MAX_CHARS).collect();
                start.push('…');
                AmountError::UnknownUnit(start)
            }
            other => other,
        };
        Self::Invalid(err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            Self::NotFound => (StatusCode::NOT_FOUND, body("Élément introuvable.")),
            Self::Conflict(body) => (StatusCode::CONFLICT, *body),
            Self::Invalid(message) => (StatusCode::UNPROCESSABLE_ENTITY, body(&message)),
            Self::Rejected(StatusCode::PAYLOAD_TOO_LARGE) => (
                StatusCode::PAYLOAD_TOO_LARGE,
                body("Requête trop volumineuse."),
            ),
            Self::Rejected(status) => (status, body("Requête illisible.")),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, body(UNAVAILABLE)),
        };
        (status, Json(body)).into_response()
    }
}

/// Requête (`?…`) dont le refus est une [`ApiError`] au format JSON.
pub(crate) struct ApiQuery<T>(pub(crate) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Query::<T>::from_request_parts(parts, state)
            .await
            .map(|Query(value)| Self(value))
            .map_err(|rejection| ApiError::Rejected(rejection.status()))
    }
}

/// Paramètres de chemin dont le refus est une [`ApiError`] au format JSON.
pub(crate) struct ApiPath<T>(pub(crate) T);

impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for ApiPath<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Path::<T>::from_request_parts(parts, state)
            .await
            .map(|Path(value)| Self(value))
            .map_err(|rejection| ApiError::Rejected(rejection.status()))
    }
}

/// Corps JSON dont le refus est une [`ApiError`] (message français, sans écho de la saisie).
pub(crate) struct ApiJson<T>(pub(crate) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for ApiJson<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        Json::<T>::from_request(req, state)
            .await
            .map(|Json(value)| Self(value))
            .map_err(|rejection: JsonRejection| ApiError::Rejected(rejection.status()))
    }
}
