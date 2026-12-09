//! Temps réel : `EventSource("/api/events")`. Chaque événement `changed` nomme la partie à
//! relire ; après une coupure, des événements ont pu se perdre : la reconnexion relit tout.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use cuisine_api::Topic;
use leptos::prelude::set_timeout;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{EventSource, MessageEvent};

const URL: &str = "/api/events";
/// Attente avant de rouvrir un flux que le serveur a fermé (session, trop de flux, arrêt).
const RETRY: Duration = Duration::from_secs(10);
const TOPICS: [Topic; 5] = [
    Topic::Stock,
    Topic::Products,
    Topic::Cards,
    Topic::Recipes,
    Topic::Shopping,
];

/// Partie nommée par la donnée d'un événement `changed`.
fn topic(data: &str) -> Option<Topic> {
    TOPICS.into_iter().find(|topic| topic.as_str() == data)
}

/// Relire tout à cette ouverture du flux ? Oui pour un flux recréé après une fermeture
/// définitive (`recreated`) et pour toute reconnexion du navigateur (`seen_before`) ; non pour
/// la toute première ouverture, l'écran venant de tout lire.
fn reload_on_open(recreated: bool, seen_before: bool) -> bool {
    recreated || seen_before
}

/// Appelle `on_change` à chaque changement : `Some(partie)`, ou `None` pour tout relire.
pub fn listen(on_change: Rc<dyn Fn(Option<Topic>)>) {
    open(on_change, false);
}

/// `recreated` : flux recréé après une fermeture définitive.
fn open(on_change: Rc<dyn Fn(Option<Topic>)>, recreated: bool) {
    let Ok(source) = EventSource::new(URL) else {
        retry(on_change);
        return;
    };
    let changed = Closure::<dyn Fn(MessageEvent)>::new({
        let on_change = Rc::clone(&on_change);
        move |event: MessageEvent| {
            if let Some(topic) = event.data().as_string().as_deref().and_then(topic) {
                on_change(Some(topic));
            }
        }
    });
    let seen = Cell::new(false);
    let reopened = Closure::<dyn Fn()>::new({
        let on_change = Rc::clone(&on_change);
        move || {
            if reload_on_open(recreated, seen.replace(true)) {
                on_change(None);
            }
        }
    });
    // Fermé pour de bon (le navigateur ne réessaie plus) : tout relire montre la cause (401 →
    // connexion, 5xx → bandeau), puis rouvrir plus tard.
    let failed = Closure::<dyn Fn()>::new({
        let source = source.clone();
        move || {
            if source.ready_state() == EventSource::CLOSED {
                on_change(None);
                retry(Rc::clone(&on_change));
            }
        }
    });
    let _ = source.add_event_listener_with_callback("changed", changed.as_ref().unchecked_ref());
    source.set_onopen(Some(reopened.as_ref().unchecked_ref()));
    source.set_onerror(Some(failed.as_ref().unchecked_ref()));
    // Les écouteurs vivent autant que le flux, qui vit autant que la page (ou jusqu'à sa
    // fermeture) : jamais libérés.
    changed.forget();
    reopened.forget();
    failed.forget();
}

fn retry(on_change: Rc<dyn Fn(Option<Topic>)>) {
    set_timeout(move || open(on_change, true), RETRY);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_data_names_a_topic() {
        for t in TOPICS {
            assert_eq!(topic(t.as_str()), Some(t));
        }
        assert_eq!(topic("stock"), Some(Topic::Stock));
        assert_eq!(topic("Stock"), None);
        assert_eq!(topic(""), None);
    }

    #[test]
    fn only_a_reconnection_reloads_on_open() {
        // Flux ouvert au chargement : l'écran vient de tout lire.
        assert!(!reload_on_open(false, false));
        // Le navigateur a rouvert le même flux après une coupure.
        assert!(reload_on_open(false, true));
        // Flux recréé après une fermeture définitive : dès sa première ouverture.
        assert!(reload_on_open(true, false));
        assert!(reload_on_open(true, true));
    }
}
