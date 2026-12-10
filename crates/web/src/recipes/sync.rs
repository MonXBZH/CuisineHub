//! Import des recettes officielles Monsieur Cuisine : un bouton, et l'avancement.
//!
//! Rien n'est livré avec l'application : les fiches arrivent sur l'instance du foyer quand on
//! lance l'import, et une resynchro ne retélécharge que ce qui a changé sur le site. Le serveur
//! fait le travail en tâche de fond ; cet écran le commande et relit son avancement.

use std::time::Duration;

use cuisine_api::SyncView;
use leptos::prelude::*;

use crate::api;
use crate::data::Data;

/// Attente entre deux relectures de l'avancement, pendant une synchro.
const POLL: Duration = Duration::from_secs(2);

/// Bandeau d'import : ce que dit la dernière synchro, et le bouton qui en lance une.
#[component]
pub fn SyncBar(data: Data) -> impl IntoView {
    let state = RwSignal::new(None::<SyncView>);
    // Au premier affichage : une synchro peut déjà tourner (lancée depuis un autre écran, ou
    // avant un rechargement de la page).
    Effect::new(move |seen: Option<()>| {
        if seen.is_none() {
            read(state);
        }
    });
    let running = move || state.with(|view| view.as_ref().is_some_and(|v| v.running));
    let start = move |_| {
        data.feedback.message.set(None);
        leptos::task::spawn_local(async move {
            let result = api::post::<SyncView>("/lidl/sync".to_owned(), ()).await;
            if let Some(view) = data.feedback.check(result) {
                state.set(Some(view));
                later(state);
            }
        });
    };
    let stop = move |_| {
        leptos::task::spawn_local(async move {
            let _ = api::delete("/lidl/sync".to_owned()).await;
            read(state);
        });
    };
    let action = move || {
        if running() {
            view! {
                <button class="btn" type="button" on:click=stop>
                    "Arrêter"
                </button>
            }
            .into_any()
        } else {
            view! {
                <button class="btn" type="button" on:click=start>
                    {move || {
                        if state.with(|view| view.as_ref().is_some_and(|v| v.imported > 0)) {
                            "Resynchroniser"
                        } else {
                            "Importer les recettes Monsieur Cuisine"
                        }
                    }}
                </button>
            }
            .into_any()
        }
    };
    let said = move || state.with(|view| view.as_ref().map(said_about));
    view! {
        <section class="sync" aria-label="Import des recettes Monsieur Cuisine">
            <p class="said" aria-live="polite">
                {said}
            </p>
            {action}
        </section>
    }
}

/// Avancement relu ; sans bandeau d'erreur : c'est une relecture de fond, pas une action.
fn read(state: RwSignal<Option<SyncView>>) {
    leptos::task::spawn_local(async move {
        if let Ok(view) = api::get::<SyncView>("/lidl/sync").await {
            let running = view.running;
            state.set(Some(view));
            if running {
                later(state);
            }
        }
    });
}

/// Relecture suivante, tant qu'une synchro tourne.
fn later(state: RwSignal<Option<SyncView>>) {
    set_timeout(move || read(state), POLL);
}

/// Ce qu'on dit de la synchro, en une phrase.
fn said_about(view: &SyncView) -> String {
    if let Some(error) = &view.error {
        return format!("{} {error}", done_text(view));
    }
    match view.stage.as_str() {
        "listing" => format!(
            "Lecture de la liste du site : {} fiches trouvées…",
            view.listed
        ),
        "fetching" => {
            let left = view.todo.saturating_sub(view.done);
            // Une requête par seconde : les fiches restantes sont aussi les secondes restantes.
            format!(
                "Téléchargement : {} sur {}{}.",
                view.done,
                view.todo,
                remaining(left)
            )
        }
        "done" => done_text(view),
        // « never », ou une étape qu'une version d'après aurait ajoutée.
        _ => "Les recettes du site ne sont pas encore importées.".to_owned(),
    }
}

/// Bilan d'une synchro terminée.
fn done_text(view: &SyncView) -> String {
    if view.imported == 0 && view.failed == 0 && view.removed == 0 {
        return "Rien de neuf sur le site.".to_owned();
    }
    let mut parts = vec![counted(
        view.imported,
        "recette enregistrée",
        "recettes enregistrées",
    )];
    if view.failed > 0 {
        parts.push(counted(
            view.failed,
            "fiche abandonnée",
            "fiches abandonnées",
        ));
    }
    if view.removed > 0 {
        parts.push(counted(view.removed, "retirée du site", "retirées du site"));
    }
    format!("{}.", parts.join(", "))
}

/// « , environ 47 min » quand il reste de quoi attendre.
fn remaining(seconds: usize) -> String {
    match seconds / 60 {
        0 => String::new(),
        1 => ", environ 1 min".to_owned(),
        minutes => format!(", environ {minutes} min"),
    }
}

/// « 1 fiche abandonnée », « 3 fiches abandonnées ».
fn counted(n: usize, one: &str, many: &str) -> String {
    if n <= 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(stage: &str) -> SyncView {
        SyncView {
            running: stage == "listing" || stage == "fetching",
            stage: stage.to_owned(),
            listed: 0,
            todo: 0,
            done: 0,
            imported: 0,
            failed: 0,
            removed: 0,
            error: None,
        }
    }

    #[test]
    fn a_hub_that_never_synced_says_so() {
        assert_eq!(
            said_about(&view("never")),
            "Les recettes du site ne sont pas encore importées."
        );
    }

    #[test]
    fn the_download_says_how_far_and_how_long() {
        let current = SyncView {
            todo: 2_847,
            done: 40,
            ..view("fetching")
        };
        assert_eq!(
            said_about(&current),
            "Téléchargement : 40 sur 2847, environ 46 min."
        );
        // Moins d'une minute : on ne promet pas de durée.
        let nearly = SyncView {
            todo: 10,
            done: 9,
            ..view("fetching")
        };
        assert_eq!(said_about(&nearly), "Téléchargement : 9 sur 10.");
    }

    #[test]
    fn a_resync_with_nothing_new_says_nothing_new() {
        assert_eq!(said_about(&view("done")), "Rien de neuf sur le site.");
    }

    #[test]
    fn the_report_counts_what_happened() {
        let one = SyncView {
            imported: 1,
            failed: 1,
            removed: 1,
            ..view("done")
        };
        assert_eq!(
            said_about(&one),
            "1 recette enregistrée, 1 fiche abandonnée, 1 retirée du site."
        );
        let many = SyncView {
            imported: 2_800,
            failed: 3,
            removed: 0,
            ..view("done")
        };
        assert_eq!(
            said_about(&many),
            "2800 recettes enregistrées, 3 fiches abandonnées."
        );
    }

    #[test]
    fn a_stopped_sync_keeps_its_report_and_says_why() {
        let stopped = SyncView {
            imported: 120,
            error: Some("Synchro arrêtée.".to_owned()),
            ..view("done")
        };
        assert_eq!(
            said_about(&stopped),
            "120 recettes enregistrées. Synchro arrêtée."
        );
    }
}
