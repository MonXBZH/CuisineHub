//! Onglet Stock : rayons, recherche, cartes rapides, ajout, −/+, correction, péremption.
//! L'écran envoie les actions et relit ce que le serveur renvoie : rien n'est compté ici.

mod add;
mod cards;
mod forms;
mod lines;
mod search;

use std::future::Future;

use cuisine_api::{CardView, ProductView, StockView, Topic};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;

use crate::api::{self, Failure, Feedback};
use add::AddForm;
use cards::{AllCards, CardsUi, RecentCards};
use lines::StockList;

/// Une partie relue en entier sur le serveur.
struct Part<T: Send + Sync + 'static> {
    value: RwSignal<Option<T>>,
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

    fn fetch(self, path: &'static str, feedback: Feedback) {
        self.sequence.update_value(|n| *n = n.wrapping_add(1));
        let ticket = self.sequence.get_value();
        spawn_local(async move {
            let result = api::get::<T>(path).await;
            if self.sequence.get_value() != ticket {
                return;
            }
            if let Some(value) = feedback.check(result) {
                self.value.set(Some(value));
            }
        });
    }
}

/// Données de l'onglet Stock, gardées par l'écran entier : l'onglet peut être quitté et rouvert.
#[derive(Clone, Copy)]
pub struct Data {
    stock: Part<StockView>,
    /// Toutes les cartes, de la plus récente à la plus ancienne.
    cards: Part<Vec<CardView>>,
    products: Part<Vec<ProductView>>,
    feedback: Feedback,
}

impl Data {
    /// Données vides ; [`Data::reload`] les lit.
    pub fn new(feedback: Feedback) -> Self {
        Self {
            stock: Part::new(),
            cards: Part::new(),
            products: Part::new(),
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
    }

    /// Action de l'utilisateur : message effacé, requête, puis relecture de ce qu'elle change
    /// (sans attendre le flux temps réel, qui peut être coupé).
    fn act<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
    ) {
        self.act_or(request, changes, || {});
    }

    /// Comme [`Data::act`], puis `failed` si le serveur n'a pas fait l'action.
    fn act_or<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
        failed: impl FnOnce() + 'static,
    ) {
        self.feedback.message.set(None);
        spawn_local(async move {
            if self.feedback.check(request.await).is_some() {
                for topic in changes {
                    self.reload(Some(*topic));
                }
            } else {
                failed();
            }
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
/// renommé change aussi les lignes du stock et les cartes.
fn needs(changed: Option<Topic>, part: Topic) -> bool {
    changed.is_none_or(|changed| changed == part || changed == Topic::Products)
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
}
