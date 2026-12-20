//! Onglet Recettes : liste avec faisabilité, fiche pour N parts, cuisson annulable, saisie.
//! Le serveur recalcule tout ; l'écran envoie les actions et relit.

mod awake;
mod form;
mod guide;
mod input;
mod sheet;
mod sync;
mod toast;

use cuisine_api::{RecipeId, RecipeInput, RecipeSummary, Topic};
use leptos::prelude::*;

use crate::data::{Data, Status};
use form::RecipeForm;
use sheet::{RecipeSheet, badge, parts_label};
use sync::SyncBar;
pub(crate) use toast::{CookToast, Countdown};

/// Écran de l'onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    List,
    Sheet,
    Form,
}

/// Formulaire ouvert : nouvelle recette, ou modification de la saisie enregistrée.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Editing {
    New,
    Edit(RecipeId, RecipeInput),
}

impl Data {
    /// Relit la recette ouverte pour ses parts choisies ; disparue (supprimée ailleurs) : la
    /// fiche se ferme.
    pub(crate) fn fetch_recipe(self) {
        if let Some((id, servings)) = self.open.get_untracked() {
            let path = format!("/recipes/{id}?servings={servings}");
            self.recipe
                .fetch_or(&path, self.feedback, move |_| self.open.set(None));
        }
    }

    /// Ouvre la recette `id` pour `servings` parts (ou change ses parts) et la lit.
    fn show_recipe(self, id: RecipeId, servings: u32) {
        let same = self
            .open
            .with_untracked(|open| open.as_ref().is_some_and(|(open, _)| *open == id));
        if !same {
            self.recipe.value.set(None);
        }
        self.open.set(Some((id, servings)));
        self.fetch_recipe();
    }
}

/// Onglet Recettes.
#[component]
pub fn RecipesTab(data: Data) -> impl IntoView {
    let editing = RwSignal::new(None::<Editing>);
    // Seul l'écran montré compte : changer les parts ne reconstruit pas la fiche, et une
    // recette supprimée ailleurs ne jette pas le formulaire en cours de saisie.
    let screen = Memo::new(move |_| {
        if editing.with(Option::is_some) {
            Screen::Form
        } else if data.open.with(Option::is_some) {
            Screen::Sheet
        } else {
            Screen::List
        }
    });
    move || match screen.get() {
        Screen::Form => editing
            .get_untracked()
            .map(|current| view! { <RecipeForm data current editing /> })
            .into_any(),
        Screen::Sheet => view! { <RecipeSheet data editing /> }.into_any(),
        Screen::List => view! { <RecipeList data editing /> }.into_any(),
    }
}

/// Liste des recettes, par titre, avec leur faisabilité.
#[component]
fn RecipeList(data: Data, editing: RwSignal<Option<Editing>>) -> impl IntoView {
    // La recherche part à chaque frappe, comme celle du Stock : c'est le serveur qui refiltre,
    // parce qu'un catalogue importé compte des milliers de fiches et que l'écran n'en reçoit que
    // les cent premières. Une réponse arrivée dans le désordre serait corrigée à la frappe
    // suivante.
    let search = move |event| {
        data.search.set(event_target_value(&event));
        data.reload(Some(Topic::Recipes));
    };
    let list = move || {
        let unread = data.recipes.status() == Status::Unread;
        let searching = !data.search.with(String::is_empty);
        data.recipes.value.with(|found| match found {
            None if unread => {
                view! { <p class="empty">"Recettes pas encore lues."</p> }.into_any()
            }
            None => view! { <p class="empty">"Chargement…"</p> }.into_any(),
            Some(found) if found.items.is_empty() && searching => {
                view! { <p class="empty">"Aucune recette ne porte ce nom."</p> }.into_any()
            }
            Some(found) if found.items.is_empty() => view! {
                <p class="empty">
                    "Aucune recette : ajoute la première avec « + Nouvelle recette », ou importe celles du site."
                </p>
            }
            .into_any(),
            Some(found) => found
                .items
                .iter()
                .cloned()
                .map(|summary| view! { <RecipeRow data summary /> })
                .collect_view()
                .into_any(),
        })
    };
    // Catalogue plus long que ce que le serveur renvoie : le dire, sinon la liste mentirait par
    // omission.
    let count = move || {
        data.recipes.value.with(|found| {
            found
                .as_ref()
                .filter(|found| found.total > found.items.len())
                .map(|found| {
                    format!(
                        "Les {} premières sur {} : précise ta recherche.",
                        found.items.len(),
                        found.total
                    )
                })
        })
    };
    view! {
        <div class="toolbar">
            <h2>"Recettes"</h2>
            <button
                class="btn primary"
                type="button"
                on:click=move |_| {
                    data.feedback.message.set(None);
                    editing.set(Some(Editing::New));
                }
            >
                "+ Nouvelle recette"
            </button>
        </div>
        <SyncBar data />
        <input
            type="search"
            class="search"
            placeholder="Chercher une recette"
            aria-label="Chercher une recette"
            prop:value=data.search
            on:input=search
        />
        <p class="dim">{count}</p>
        <div class="recipes">{list}</div>
    }
}

/// Ligne de la liste : titre, parts, badge ; touchée, la fiche s'ouvre.
#[component]
fn RecipeRow(data: Data, summary: RecipeSummary) -> impl IntoView {
    let (class, text) = badge(summary.availability);
    let RecipeSummary {
        id,
        title,
        servings,
        ..
    } = summary;
    view! {
        <button
            class="recipe"
            type="button"
            on:click=move |_| {
                data.feedback.message.set(None);
                data.show_recipe(id.clone(), servings);
            }
        >
            <span class="name">{title}</span>
            <span class="dim">{parts_label(servings)}</span>
            <span class=format!("tag {class}")>{text}</span>
        </button>
    }
}
