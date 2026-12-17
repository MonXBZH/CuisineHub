//! Onglet Stock : rayons, recherche, cartes rapides, ajout, −/+, correction, péremption, fiche
//! « Produit », scanner.
//! L'écran envoie les actions et relit ce que le serveur renvoie : rien n'est compté ici.

mod add;
mod cards;
mod forms;
mod lines;
mod product;
mod search;

use leptos::prelude::*;

use crate::data::Data;
use crate::scan::ScanPanel;
use add::AddForm;
use cards::{AllCards, CardsUi, RecentCards};
use lines::StockList;

pub(crate) use add::{Suggestions, UnitAisle, resolve};
pub(crate) use forms::{UNITS, check_amount, new_product};
pub(crate) use search::find_product;

/// Onglet Stock.
#[component]
pub fn StockTab(data: Data) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let adding = RwSignal::new(false);
    let scanning = RwSignal::new(false);
    let cards = CardsUi::default();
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
            <button
                class="btn"
                type="button"
                aria-expanded=move || scanning.get().to_string()
                on:click=move |_| scanning.update(|open| *open = !*open)
            >
                "Scanner"
            </button>
        </div>
        {move || scanning.get().then(|| view! { <ScanPanel data open=scanning /> })}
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
