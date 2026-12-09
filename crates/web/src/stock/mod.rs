//! Onglet Stock : rayons, recherche, cartes rapides, ajout, −/+, correction, péremption.
//! L'écran envoie les actions et relit ce que le serveur renvoie : rien n'est compté ici.
//! [`Data`] garde aussi les parties des autres onglets (recettes).

mod add;
mod cards;
mod forms;
mod lines;
mod search;

use std::future::Future;

use cuisine_api::{CardView, ProductView, RecipeId, RecipeSummary, RecipeView, StockView, Topic};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;

use crate::api::{self, Failure, Feedback};
use crate::recipes::Countdown;
use add::AddForm;
use cards::{AllCards, CardsUi, RecentCards};
use lines::StockList;

pub(crate) use add::{Suggestions, UnitAisle, resolve};
pub(crate) use forms::{UNITS, check_amount, new_product};
pub(crate) use search::find_product;

/// Une partie relue en entier sur le serveur.
pub(crate) struct Part<T: Send + Sync + 'static> {
    pub(crate) value: RwSignal<Option<T>>,
    /// Numéro de la dernière lecture partie : une réponse plus ancienne arrivée après est ignorée.
    sequence: StoredValue<u32>,
}

impl<T: Send + Sync + 'static> Clone for Part<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> Copy for Part<T> {}

impl<T: DeserializeOwned + Send + Sync + 'static> Part<T> {
    fn new() -> Self {
        Self {
            value: RwSignal::new(None),
            sequence: StoredValue::new(0),
        }
    }

    pub(crate) fn fetch(self, path: &str, feedback: Feedback) {
        self.fetch_or(path, feedback, move |failure| feedback.show(failure));
    }

    /// Comme [`Part::fetch`], mais un refus (4xx) va à `refused` au lieu du message.
    pub(crate) fn fetch_or(
        self,
        path: &str,
        feedback: Feedback,
        refused: impl FnOnce(Failure) + 'static,
    ) {
        self.sequence.update_value(|n| *n = n.wrapping_add(1));
        let ticket = self.sequence.get_value();
        let path = path.to_owned();
        spawn_local(async move {
            let result = api::get::<T>(&path).await;
            if self.sequence.get_value() != ticket {
                return;
            }
            match result {
                Err(failure @ Failure::Refused(_)) => refused(failure),
                result => {
                    if let Some(value) = feedback.check(result) {
                        self.value.set(Some(value));
                    }
                }
            }
        });
    }
}

/// Données des onglets, gardées par l'écran entier : un onglet peut être quitté et rouvert.
#[derive(Clone, Copy)]
pub struct Data {
    stock: Part<StockView>,
    /// Toutes les cartes, de la plus récente à la plus ancienne.
    cards: Part<Vec<CardView>>,
    pub(crate) products: Part<Vec<ProductView>>,
    /// Recettes, par titre.
    pub(crate) recipes: Part<Vec<RecipeSummary>>,
    /// Recette ouverte, pour les parts de `open`.
    pub(crate) recipe: Part<RecipeView>,
    /// Recette ouverte et parts choisies.
    pub(crate) open: RwSignal<Option<(RecipeId, u32)>>,
    /// « Annuler » de la dernière cuisson, montré sur tous les onglets.
    pub(crate) toast: RwSignal<Option<Countdown>>,
    pub(crate) feedback: Feedback,
}

impl Data {
    /// Données vides ; [`Data::reload`] les lit.
    pub fn new(feedback: Feedback) -> Self {
        Self {
            stock: Part::new(),
            cards: Part::new(),
            products: Part::new(),
            recipes: Part::new(),
            recipe: Part::new(),
            open: RwSignal::new(None),
            toast: RwSignal::new(None),
            feedback,
        }
    }

    /// Relit ce que `changed` touche (`None` : tout).
    pub fn reload(self, changed: Option<Topic>) {
        if needs(changed, Topic::Stock) {
            self.stock.fetch("/stock", self.feedback);
        }
        if needs(changed, Topic::Cards) {
            self.cards.fetch("/cards", self.feedback);
        }
        if needs(changed, Topic::Products) {
            self.products.fetch("/products", self.feedback);
        }
        if needs(changed, Topic::Recipes) {
            self.recipes.fetch("/recipes", self.feedback);
            self.fetch_recipe();
        }
    }

    /// Action de l'utilisateur : message effacé, requête, puis relecture de ce qu'elle change
    /// (sans attendre le flux temps réel, qui peut être coupé).
    pub(crate) fn act<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
    ) {
        self.act_with(request, changes, |_| {});
    }

    /// Comme [`Data::act`], puis `failed` si le serveur n'a pas fait l'action.
    fn act_or<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
        failed: impl FnOnce() + 'static,
    ) {
        self.act_with(request, changes, |done| {
            if done.is_none() {
                failed();
            }
        });
    }

    /// Comme [`Data::act`], puis `then` avec la réponse (`None` : pas faite).
    pub(crate) fn act_with<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
        then: impl FnOnce(Option<T>) + 'static,
    ) {
        self.feedback.message.set(None);
        spawn_local(async move {
            let done = self.feedback.check(request.await);
            if done.is_some() {
                for topic in changes {
                    self.reload(Some(*topic));
                }
            }
            then(done);
        });
    }
}

/// Onglet Stock.
#[component]
pub fn StockTab(data: Data) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let adding = RwSignal::new(false);
    let cards = CardsUi::default();
    let message = data.feedback.message;
    view! {
        <div class="toolbar">
            <h2>"Stock"</h2>
            <button
                class="btn"
                type="button"
                aria-expanded=move || cards.all.get().to_string()
                on:click=move |_| cards.all.update(|all| *all = !*all)
            >
                "Toutes les cartes"
            </button>
            <button
                class="btn primary"
                type="button"
                aria-expanded=move || adding.get().to_string()
                on:click=move |_| adding.update(|open| *open = !*open)
            >
                "+ Ajouter"
            </button>
        </div>
        {move || message.get().map(|text| view! { <p class="notice" role="alert">{text}</p> })}
        {move || adding.get().then(|| view! { <AddForm data cards open=adding /> })}
        <AllCards data ui=cards />
        <RecentCards data ui=cards />
        <input
            type="search"
            class="search"
            placeholder="Chercher un produit"
            aria-label="Chercher un produit"
            bind:value=query
        />
        <StockList data query />
    }
}

/// Vrai si un changement de `changed` (ou `None` : tout) oblige à relire `part`. Un produit
/// renommé change aussi les lignes du stock, les cartes et les recettes ; le stock change la
/// faisabilité des recettes.
fn needs(changed: Option<Topic>, part: Topic) -> bool {
    changed.is_none_or(|changed| {
        changed == part
            || changed == Topic::Products
            || (part == Topic::Recipes && changed == Topic::Stock)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_reloads_its_part_and_products_reload_their_views() {
        for part in [Topic::Stock, Topic::Cards, Topic::Products] {
            assert!(needs(None, part));
            assert!(needs(Some(part), part));
            assert!(needs(Some(Topic::Products), part));
        }
        assert!(!needs(Some(Topic::Stock), Topic::Cards));
        assert!(!needs(Some(Topic::Cards), Topic::Stock));
        assert!(!needs(Some(Topic::Stock), Topic::Products));
        assert!(!needs(Some(Topic::Shopping), Topic::Stock));
        assert!(!needs(Some(Topic::Recipes), Topic::Cards));
    }

    #[test]
    fn recipes_follow_recipes_stock_and_products() {
        assert!(needs(None, Topic::Recipes));
        assert!(needs(Some(Topic::Recipes), Topic::Recipes));
        // La faisabilité dépend du stock, que le serveur annonce sans `recipes`.
        assert!(needs(Some(Topic::Stock), Topic::Recipes));
        assert!(needs(Some(Topic::Products), Topic::Recipes));
        assert!(!needs(Some(Topic::Cards), Topic::Recipes));
        assert!(!needs(Some(Topic::Shopping), Topic::Recipes));
        assert!(!needs(Some(Topic::Recipes), Topic::Stock));
    }
}
