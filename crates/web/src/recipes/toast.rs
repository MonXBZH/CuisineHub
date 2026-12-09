//! « Annuler » après « J'ai cuisiné » : affiché 10 s (le serveur accepte 30 s), compte à rebours
//! à la seconde.

use std::time::Duration;

use cuisine_api::Cooked;
use leptos::prelude::*;

use super::sheet::COOK_TOPICS;
use crate::api::{self, Failure};
use crate::data::Data;

const SECOND: Duration = Duration::from_secs(1);

/// Durée d'affichage du bouton « Annuler ».
pub const TOAST_SECONDS: u32 = 10;

/// Toast d'annulation : cuisson à annuler, secondes restantes (au moins 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Countdown {
    /// Identifiant de la cuisson (`POST /api/cook/{undo}/undo`).
    pub undo: i64,
    /// Secondes restantes.
    pub left: u32,
}

impl Countdown {
    /// Toast d'une cuisson ; aucun si le serveur n'accorde aucun délai.
    pub fn new(cooked: Cooked) -> Option<Self> {
        let left = cooked.seconds.min(TOAST_SECONDS);
        (left > 0).then_some(Self {
            undo: cooked.undo,
            left,
        })
    }

    /// Une seconde plus tard ; `None` : le toast disparaît.
    pub fn tick(self) -> Option<Self> {
        (self.left > 1).then_some(Self {
            left: self.left - 1,
            ..self
        })
    }
}

/// Le toast disparaît-il après cette réponse à « Annuler » ? Oui si c'est fait ou refusé (409
/// trop tard : le message du serveur le dit) ; non si le serveur n'a pas répondu (réseau, 5xx) :
/// l'utilisateur peut réessayer tant que le compte à rebours dure.
fn ends_toast(result: &Result<(), Failure>) -> bool {
    matches!(result, Ok(()) | Err(Failure::Refused(_)))
}

/// Montre le toast d'une cuisson, à la place du précédent.
pub fn show_toast(data: Data, cooked: Cooked) {
    let toast = Countdown::new(cooked);
    data.toast.set(toast);
    if let Some(toast) = toast {
        tick_later(data.toast, toast.undo);
    }
}

/// Une seconde de moins, tant que le toast montré est celui de `undo`.
fn tick_later(toast: RwSignal<Option<Countdown>>, undo: i64) {
    set_timeout(
        move || {
            let Some(current) = toast.get_untracked().filter(|t| t.undo == undo) else {
                return;
            };
            let next = current.tick();
            toast.set(next);
            if next.is_some() {
                tick_later(toast, undo);
            }
        },
        SECOND,
    );
}

/// Toast « Annuler », sur tous les onglets ; trop tard (409) : le message du serveur.
#[component]
pub fn CookToast(data: Data) -> impl IntoView {
    let busy = RwSignal::new(false);
    let shown = Memo::new(move |_| data.toast.with(Option::is_some));
    let undo = move |_| {
        let Some(toast) = data.toast.get_untracked() else {
            return;
        };
        busy.set(true);
        let request = async move {
            let result = api::post_done(format!("/cook/{}/undo", toast.undo), None::<()>).await;
            if ends_toast(&result) {
                // Seulement s'il s'agit encore de cette cuisson.
                data.toast.update(|shown| {
                    if shown.is_some_and(|shown| shown.undo == toast.undo) {
                        *shown = None;
                    }
                });
            }
            result
        };
        data.act_with(request, COOK_TOPICS, move |_| busy.set(false));
    };
    move || {
        shown.get().then(|| {
            view! {
                <div class="toast" role="status">
                    <span>"Recette cuisinée : stock mis à jour."</span>
                    <button class="btn" type="button" disabled=move || busy.get() on:click=undo>
                        {move || {
                            data.toast.get().map(|t| format!("Annuler ({} s)", t.left))
                        }}
                    </button>
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_lasts_ten_seconds_at_most_then_disappears() {
        let toast = Countdown::new(Cooked {
            undo: 7,
            seconds: 30,
        })
        .expect("toast");
        assert_eq!(toast, Countdown { undo: 7, left: 10 });
        let mut shown = vec![toast.left];
        let mut current = toast;
        while let Some(next) = current.tick() {
            shown.push(next.left);
            current = next;
        }
        assert_eq!(shown, [10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
    }

    #[test]
    fn undo_keeps_the_toast_only_when_the_server_did_not_answer() {
        assert!(ends_toast(&Ok(())));
        let late = cuisine_api::ErrorBody {
            error: "Trop tard pour annuler.".to_owned(),
            existing: None,
            card: None,
        };
        assert!(ends_toast(&Err(Failure::Refused(Box::new(late)))));
        assert!(!ends_toast(&Err(Failure::Unavailable)));
        // La page part déjà vers la connexion.
        assert!(!ends_toast(&Err(Failure::LoggedOut)));
    }

    #[test]
    fn toast_never_outlives_the_server_delay() {
        assert_eq!(
            Countdown::new(Cooked {
                undo: 1,
                seconds: 4
            }),
            Some(Countdown { undo: 1, left: 4 })
        );
        assert_eq!(
            Countdown::new(Cooked {
                undo: 1,
                seconds: 0
            }),
            None
        );
    }
}
