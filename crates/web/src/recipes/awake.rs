//! Écran gardé allumé pendant qu'on suit une recette (`navigator.wakeLock`).

use js_sys::{Promise, Reflect};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    /// `WakeLock` du navigateur.
    type WakeLock;
    /// Verrou obtenu ; le navigateur le rend seul quand la page passe en arrière-plan.
    type Sentinel;

    #[wasm_bindgen(method)]
    fn request(this: &WakeLock, kind: &str) -> Promise;

    #[wasm_bindgen(method)]
    fn release(this: &Sentinel) -> Promise;
}

/// Garde l'écran allumé tant que le composant appelant vit. Sans cette fonction dans le
/// navigateur, ou s'il refuse (batterie faible), la recette se suit quand même.
pub fn keep_awake() {
    let held = StoredValue::new_local(None::<Sentinel>);
    ask(held);
    let visibility = window_event_listener_untyped("visibilitychange", move |_| {
        if document().visibility_state() == web_sys::VisibilityState::Visible {
            ask(held);
        }
    });
    on_cleanup(move || {
        visibility.remove();
        if let Some(lock) = held.try_update_value(Option::take).flatten() {
            let _ = lock.release();
        }
    });
}

fn ask(held: StoredValue<Option<Sentinel>, LocalStorage>) {
    // Absent hors HTTPS et sur les navigateurs anciens.
    let Some(wake_lock) = Reflect::get(&window().navigator(), &"wakeLock".into())
        .ok()
        .filter(|value| !value.is_undefined())
    else {
        return;
    };
    let request = wake_lock.unchecked_into::<WakeLock>().request("screen");
    spawn_local(async move {
        let Ok(lock) = JsFuture::from(request).await else {
            return;
        };
        let lock: Sentinel = lock.unchecked_into();
        // Recette quittée entre-temps : le verrou est rendu aussitôt. Sinon, un verrou plus
        // ancien laissé en place est remplacé, et rendu lui aussi.
        let spare = match held.try_update_value(Option::take) {
            Some(old) => {
                held.set_value(Some(lock));
                old
            }
            None => Some(lock),
        };
        if let Some(spare) = spare {
            let _ = spare.release();
        }
    });
}
