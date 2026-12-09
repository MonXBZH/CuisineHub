//! Onglet Courses : une ligne par produit à acheter, détail au toucher, case « Pris » qui
//! barre, section « Acheté ». Le serveur calcule la liste ; l'écran envoie les actions.

mod add;
mod amount;
mod detail;
mod list;
mod rows;

use cuisine_api::{ProductId, Topic};
use leptos::prelude::*;

use crate::data::Data;
use add::ShoppingAdd;
use list::{Row, row_key};
use rows::{BoughtHeading, BoughtRow, FreeRow, ProductRow};

/// Ce que change une action sur la liste seule.
const SHOPPING: &[Topic] = &[Topic::Shopping];
/// Ce que change un cochage ou un décochage : la liste et le stock.
const SHOPPING_AND_STOCK: &[Topic] = &[Topic::Shopping, Topic::Stock];

/// Onglet Courses.
#[component]
pub fn ShoppingTab(data: Data) -> impl IntoView {
    let adding = RwSignal::new(false);
    // Produit dont le détail est ouvert.
    let opened = RwSignal::new(None::<ProductId>);
    let shown = Memo::new(move |_| {
        data.shopping
            .value
            .with(|view| view.as_ref().map(list::rows))
    });
    let empty = move || match shown.get() {
        None => Some("Chargement…"),
        Some(rows) if rows.is_empty() => {
            Some("Rien à acheter : ajoute un article avec « + Ajouter ».")
        }
        Some(_) => None,
    };
    view! {
        <div class="toolbar">
            <h2>"Courses"</h2>
            <button
                class="btn primary"
                type="button"
                aria-expanded=move || adding.get().to_string()
                on:click=move |_| adding.update(|open| *open = !*open)
            >
                "+ Ajouter"
            </button>
        </div>
        {move || adding.get().then(|| view! { <ShoppingAdd data open=adding /> })}
        {move || empty().map(|text| view! { <p class="empty">{text}</p> })}
        <div class="shop">
            <For
                each=move || shown.get().unwrap_or_default()
                key=row_key
                children=move |row| match row {
                    Row::Product(item) => view! { <ProductRow data item opened /> }.into_any(),
                    Row::Free(item) => view! { <FreeRow data item /> }.into_any(),
                    Row::Heading(title) => view! { <BoughtHeading data title /> }.into_any(),
                    Row::Bought(item) => view! { <BoughtRow data item /> }.into_any(),
                }
            />
        </div>
    }
}
