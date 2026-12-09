//! « Quoi de neuf » : le `CHANGELOG.md` du dépôt, montré une fois après une mise à jour et
//! rouvrable par le bouton de l'en-tête.
//!
//! Le panneau prend sa place dans la page, comme les bandeaux existants : pas de fenêtre modale,
//! donc rien à piéger côté clavier, et le bouton « Fermer » suffit sur l'écran tactile.

use cuisine_core::news::{CHANGELOG, Release, Section, releases};
use leptos::prelude::*;

/// Clé du `localStorage` : la dernière version lue sur CET appareil. Un drapeau d'affichage ne vaut
/// pas une colonne en base ; l'écran de la cuisine et le téléphone la voient donc chacun une fois.
const SEEN: &str = "cuisinehub_news_seen";

/// La version la plus récente du journal, s'il en contient une.
fn latest() -> Option<&'static str> {
    releases(CHANGELOG).first().map(|release| release.version)
}

/// Le `localStorage` du navigateur, absent en navigation privée stricte.
fn store() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

/// Faut-il ouvrir le panneau d'office ? Oui quand la dernière version n'a pas été lue ici.
#[must_use]
pub fn unread() -> bool {
    let Some(version) = latest() else {
        return false;
    };
    store()
        .and_then(|s| s.get_item(SEEN).ok().flatten())
        .as_deref()
        != Some(version)
}

/// Bouton de l'en-tête : rouvre le journal à la demande.
#[component]
pub fn NewsButton(open: RwSignal<bool>) -> impl IntoView {
    view! {
        <button class="btn small" type="button" on:click=move |_| open.set(true)>
            "Quoi de neuf"
        </button>
    }
}

/// Le journal lui-même, de la version la plus récente à la plus ancienne.
#[component]
pub fn NewsPanel(open: RwSignal<bool>) -> impl IntoView {
    let close = move |_| {
        if let Some(version) = latest()
            && let Some(store) = store()
        {
            // Échec (quota, mode privé) : le panneau reviendra au prochain chargement, sans gravité.
            let _ = store.set_item(SEEN, version);
        }
        open.set(false);
    };
    move || {
        open.get().then(|| {
            view! {
                <section class="news" aria-label="Quoi de neuf">
                    <div class="toolbar">
                        <h2>"Quoi de neuf"</h2>
                        <button class="btn" type="button" on:click=close>
                            "Fermer"
                        </button>
                    </div>
                    {releases(CHANGELOG).iter().map(entry).collect_view()}
                </section>
            }
        })
    }
}

/// Une version : son numéro, sa date, et ses rubriques non vides.
fn entry(release: &Release<'static>) -> impl IntoView + use<> {
    let title = if release.date.is_empty() {
        release.version.to_owned()
    } else {
        format!("{} — {}", release.version, release.date)
    };
    let sections = release
        .sections
        .iter()
        .filter(|section| !section.lines.is_empty())
        .map(rubric)
        .collect_view();
    view! {
        <h3>{title}</h3>
        {sections}
    }
}

/// Une rubrique et ses lignes.
fn rubric(section: &Section<'static>) -> impl IntoView + use<> {
    let lines = section
        .lines
        .iter()
        .map(|line| view! { <li>{*line}</li> })
        .collect_view();
    view! {
        <h4>{section.title}</h4>
        <ul>{lines}</ul>
    }
}
