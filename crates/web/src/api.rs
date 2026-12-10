//! Client de l'API `/api/…`, typé par `cuisine-api`. Session expirée (401) : la page part vers
//! la connexion ; serveur absent (réseau, 5xx) : bandeau ; refus (4xx) : message du serveur.

use cuisine_api::ErrorBody;
use gloo_net::http::{Method, RequestBuilder, Response};
use leptos::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Bandeau montré quand le serveur ne répond pas.
pub const UNAVAILABLE: &str = "Le serveur ne répond pas, réessaie";
/// Connexion, puis retour à l'écran.
const LOGIN: &str = "/login?next=/";
/// Refus dont le corps est illisible.
const REFUSED: &str = "Le serveur a refusé la demande.";

/// Échec d'une requête.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Session expirée : la page part déjà vers la connexion.
    LoggedOut,
    /// Erreur réseau ou 5xx.
    Unavailable,
    /// Refus du serveur, avec son message en français.
    Refused(Box<ErrorBody>),
}

/// Suite à donner à un statut HTTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Success,
    Login,
    Banner,
    Refused,
}

fn outcome(status: u16) -> Outcome {
    match status {
        200..=299 => Outcome::Success,
        401 => Outcome::Login,
        500.. => Outcome::Banner,
        _ => Outcome::Refused,
    }
}

/// `GET /api{path}`.
pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, Failure> {
    send(Method::GET, path, None::<()>).await
}

/// Valeur mise dans une adresse : tout ce qui n'est pas une lettre ou un chiffre ASCII part en
/// `%XX`, octet par octet (le serveur relit de l'UTF-8).
pub fn in_url(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

/// `POST /api{path}` avec un corps JSON.
pub async fn post<T: DeserializeOwned>(path: String, body: impl Serialize) -> Result<T, Failure> {
    send(Method::POST, &path, Some(body)).await
}

/// `POST /api{path}` sans corps.
pub async fn post_empty<T: DeserializeOwned>(path: String) -> Result<T, Failure> {
    send(Method::POST, &path, None::<()>).await
}

/// `PUT /api{path}` avec un corps JSON.
pub async fn put<T: DeserializeOwned>(path: String, body: impl Serialize) -> Result<T, Failure> {
    send(Method::PUT, &path, Some(body)).await
}

/// `PATCH /api{path}` avec un corps JSON.
pub async fn patch<T: DeserializeOwned>(path: String, body: impl Serialize) -> Result<T, Failure> {
    send(Method::PATCH, &path, Some(body)).await
}

/// `POST /api{path}` dont seul le succès compte (204, ou corps ignoré).
pub async fn post_done(path: String, body: Option<impl Serialize>) -> Result<(), Failure> {
    accept(Method::POST, &path, body).await.map(drop)
}

/// `DELETE /api{path}`.
pub async fn delete(path: String) -> Result<(), Failure> {
    accept(Method::DELETE, &path, None::<()>).await.map(drop)
}

async fn send<T: DeserializeOwned>(
    method: Method,
    path: &str,
    body: Option<impl Serialize>,
) -> Result<T, Failure> {
    let response = accept(method, path, body).await?;
    // Un corps illisible ici est une panne du serveur, pas une saisie à corriger.
    response.json().await.map_err(|_| Failure::Unavailable)
}

/// Réponse en succès (2xx), sinon l'échec.
async fn accept(
    method: Method,
    path: &str,
    body: Option<impl Serialize>,
) -> Result<Response, Failure> {
    let builder = RequestBuilder::new(&format!("/api{path}")).method(method);
    let request = match body {
        Some(body) => builder.json(&body),
        None => builder.build(),
    };
    let Ok(request) = request else {
        return Err(Failure::Unavailable);
    };
    match request.send().await {
        Ok(response) => read(response).await,
        Err(_) => Err(Failure::Unavailable),
    }
}

async fn read(response: Response) -> Result<Response, Failure> {
    match outcome(response.status()) {
        Outcome::Success => Ok(response),
        Outcome::Login => {
            let _ = window().location().set_href(LOGIN);
            Err(Failure::LoggedOut)
        }
        Outcome::Banner => Err(Failure::Unavailable),
        Outcome::Refused => Err(Failure::Refused(Box::new(
            response.json().await.unwrap_or_else(|_| ErrorBody {
                error: REFUSED.to_owned(),
                existing: None,
                card: None,
            }),
        ))),
    }
}

/// Retour à l'utilisateur, partagé par les onglets : bandeau « serveur absent » et message du
/// dernier refus.
#[derive(Debug, Clone, Copy, Default)]
pub struct Feedback {
    /// Vrai tant que le serveur n'a pas répondu de nouveau.
    pub banner: RwSignal<bool>,
    /// Message du dernier refus.
    pub message: RwSignal<Option<String>>,
}

impl Feedback {
    /// Montre l'échec, s'il y en a un ; une réponse du serveur retire le bandeau.
    pub fn check<T>(self, result: Result<T, Failure>) -> Option<T> {
        match result {
            Ok(value) => {
                self.banner.set(false);
                Some(value)
            }
            Err(failure) => {
                self.show(failure);
                None
            }
        }
    }

    /// Montre un échec.
    pub fn show(self, failure: Failure) {
        match failure {
            Failure::LoggedOut => {}
            Failure::Unavailable => self.banner.set(true),
            Failure::Refused(body) => {
                self.banner.set(false);
                self.message.set(Some(body.error));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_search_survives_spaces_accents_and_separators() {
        assert_eq!(super::in_url("tarte"), "tarte");
        assert_eq!(super::in_url("tarte aux pommes"), "tarte%20aux%20pommes");
        assert_eq!(super::in_url("crème"), "cr%C3%A8me");
        assert_eq!(super::in_url("sel & poivre"), "sel%20%26%20poivre");
        assert_eq!(super::in_url("a=b?c#d"), "a%3Db%3Fc%23d");
    }

    use super::*;

    #[test]
    fn status_maps_to_what_the_screen_does() {
        assert_eq!(outcome(200), Outcome::Success);
        assert_eq!(outcome(201), Outcome::Success);
        assert_eq!(outcome(401), Outcome::Login);
        assert_eq!(outcome(500), Outcome::Banner);
        assert_eq!(outcome(502), Outcome::Banner);
        assert_eq!(outcome(503), Outcome::Banner);
        assert_eq!(outcome(404), Outcome::Refused);
        assert_eq!(outcome(409), Outcome::Refused);
        assert_eq!(outcome(422), Outcome::Refused);
        assert_eq!(outcome(413), Outcome::Refused);
        // Redirection non suivie (connexion) ou statut inattendu : refus lisible, pas un succès.
        assert_eq!(outcome(303), Outcome::Refused);
    }
}
