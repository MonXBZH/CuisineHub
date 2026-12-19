//! Cartes rapides : les 6 plus récentes en tête de l'onglet, toutes sur demande avec recherche.
//! −/+ et « Supprimer » ne changent que la carte ; seul « Ajouter » touche au stock.

use cuisine_api::{CardId, CardView, StepDirection, StepRequest, StockItem, Topic};
use leptos::prelude::*;

use super::search::{find_cards, recent};
use crate::api;
use crate::data::Data;

/// État d'affichage des cartes, partagé avec le formulaire d'ajout (« Voir la carte »).
#[derive(Clone, Copy, Default)]
pub struct CardsUi {
    /// Liste de toutes les cartes ouverte.
    pub all: RwSignal<bool>,
    /// Recherche dans toutes les cartes.
    pub query: RwSignal<String>,
    /// Carte mise en évidence.
    pub highlight: RwSignal<Option<CardId>>,
}

impl CardsUi {
    /// Ouvre toutes les cartes sur `card`, mise en évidence.
    pub fn reveal(self, card: &CardView) {
        self.query.set(card.name.clone());
        self.highlight.set(Some(card.id.clone()));
        self.all.set(true);
    }
}

/// Les cartes les plus récentes.
#[component]
pub fn RecentCards(data: Data, ui: CardsUi) -> impl IntoView {
    let shown = move || {
        data.cards.value.with(|cards| {
            cards
                .as_deref()
                .map_or_default(|cards| recent(cards).to_vec())
        })
    };
    view! {
        <section class="quick" aria-label="Cartes récentes">
            {move || shown().into_iter().map(|card| quick_card(data, ui, card)).collect_view()}
        </section>
    }
}

/// Toutes les cartes, avec recherche, quand la liste est ouverte.
#[component]
pub fn AllCards(data: Data, ui: CardsUi) -> impl IntoView {
    let found = move || {
        let query = ui.query.get();
        data.cards.value.with(|cards| {
            find_cards(cards.as_deref().unwrap_or_default(), &query)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    move || {
        ui.all.get().then(|| {
            view! {
                <section class="all-cards" aria-label="Toutes les cartes">
                    <h3>"Toutes les cartes"</h3>
                    <input
                        type="search"
                        class="search"
                        placeholder="Chercher une carte"
                        aria-label="Chercher une carte"
                        bind:value=ui.query
                    />
                    {move || {
                        let cards = found();
                        if cards.is_empty() {
                            view! { <p class="empty">"Aucune carte."</p> }.into_any()
                        } else {
                            view! {
                                <div class="quick">
                                    {cards
                                        .into_iter()
                                        .map(|card| quick_card(data, ui, card))
                                        .collect_view()}
                                </div>
                            }
                                .into_any()
                        }
                    }}
                </section>
            }
        })
    }
}

fn quick_card(data: Data, ui: CardsUi, card: CardView) -> impl IntoView {
    let id = card.id.clone();
    let highlighted = move || ui.highlight.with(|on| on.as_ref() == Some(&id));
    let step_path = format!("/cards/{}/step", card.id);
    let use_path = format!("/cards/{}/use", card.id);
    let step = move |direction| {
        data.act(
            api::post::<CardView>(step_path.clone(), StepRequest { direction }),
            &[Topic::Cards],
        );
    };
    let name = card.name;
    let remove = delete_button(data, format!("/cards/{}", card.id), name.clone());
    view! {
        <div class="card qcard" class:hl=highlighted>
            <div class="t">{card.qty_text}</div>
            <div class="s">{name.clone()}</div>
            <div class="qctl">
                <button
                    class="btn"
                    type="button"
                    aria-label=format!("Carte {name} : moins")
                    on:click={
                        let step = step.clone();
                        move |_| step(StepDirection::Down)
                    }
                >
                    "−"
                </button>
                <button
                    class="btn"
                    type="button"
                    aria-label=format!("Carte {name} : plus")
                    on:click=move |_| step(StepDirection::Up)
                >
                    "+"
                </button>
            </div>
            <button
                class="btn primary"
                type="button"
                aria-label=format!("Ajouter au stock : {name}")
                on:click=move |_| {
                    data.act(
                        api::post_empty::<StockItem>(use_path.clone()),
                        &[Topic::Stock, Topic::Cards],
                    );
                }
            >
                "Ajouter"
            </button>
            {remove}
        </div>
    }
}

/// « Supprimer » (confirmé) : la carte seule, le produit et son stock restent.
fn delete_button(data: Data, path: String, name: String) -> impl IntoView {
    let confirm = RwSignal::new(false);
    move || {
        if confirm.get() {
            let path = path.clone();
            view! {
                <button
                    class="btn small danger"
                    type="button"
                    aria-label=format!("Confirmer la suppression de la carte {name}")
                    on:click=move |_| data.act(api::delete(path.clone()), &[Topic::Cards])
                >
                    "Confirmer"
                </button>
                <button
                    class="btn small"
                    type="button"
                    aria-label=format!("Garder la carte {name}")
                    on:click=move |_| confirm.set(false)
                >
                    "Garder"
                </button>
            }
            .into_any()
        } else {
            view! {
                <button
                    class="btn small"
                    type="button"
                    aria-label=format!("Supprimer la carte {name}")
                    on:click=move |_| confirm.set(true)
                >
                    "Supprimer"
                </button>
            }
            .into_any()
        }
    }
}
