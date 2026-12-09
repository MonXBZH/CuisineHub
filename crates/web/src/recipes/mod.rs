//! Onglet Recettes : liste avec faisabilité, fiche pour N parts, cuisson annulable, saisie.
//! Le serveur recalcule tout ; l'écran envoie les actions et relit.

mod form;
mod input;
mod sheet;
mod toast;

use cuisine_api::{RecipeId, RecipeInput, RecipeSummary};
use leptos::prelude::*;

use crate::data::{Data, Status};
use form::RecipeForm;
use sheet::{RecipeSheet, badge, parts_label};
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
    let list = move || {
        let unread = data.recipes.status() == Status::Unread;
        data.recipes.value.with(|list| match list.as_deref() {
            None if unread => {
                view! { <p class="empty">"Recettes pas encore lues."</p> }.into_any()
            }
            None => view! { <p class="empty">"Chargement…"</p> }.into_any(),
            Some([]) => view! {
                <p class="empty">"Aucune recette : ajoute la première avec « + Nouvelle recette »."</p>
            }
            .into_any(),
            Some(list) => list
                .iter()
                .cloned()
                .map(|summary| view! { <RecipeRow data summary /> })
                .collect_view()
                .into_any(),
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
