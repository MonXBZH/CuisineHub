//! Détail d'un produit : d'où vient la quantité (recettes, minimum, stock, ajouts à la main),
//! « Retirer » pour les lignes en attente, −/+ de la quantité prise et case « Pris ».

use cuisine_api::{DetailLine, ToBuy};
use cuisine_core::Qty;
use leptos::prelude::*;

use super::SHOPPING;
use super::amount::Buying;
use super::list::{detail_text, detail_title};
use super::rows::{Tick, check_product};
use crate::api;
use crate::data::Data;

/// Détail ouvert sous la ligne du produit.
#[component]
pub fn Detail(data: Data, item: ToBuy) -> impl IntoView {
    let buying = {
        let item = item.clone();
        // Produit pas encore lu : pas de −/+, « Pris » achète le défaut du serveur.
        Memo::new(move |_| {
            data.products.value.with(|products| {
                products
                    .iter()
                    .flatten()
                    .find(|p| p.id == item.product)
                    .map(|p| Buying::new(&item, p))
            })
        })
    };
    // Quantité réglée au −/+ ; `None` : l'achat par défaut.
    let chosen = RwSignal::new(None::<Qty>);
    let product = item.product.clone();
    let take = move |data, failed| {
        let amount = buying
            .get_untracked()
            .and_then(|b| chosen.get_untracked().and_then(|qty| b.request(qty)));
        check_product(data, &product, amount, failed);
    };
    let title = detail_title(&item);
    let lines = item
        .detail
        .into_iter()
        .map(|line| view! { <Line data line /> })
        .collect_view();
    view! {
        <div class="detail card">
            <p class="title">{title}</p>
            <ul>{lines}</ul>
            <div class="buy">
                {move || buying.get().map(|b| view! { <Stepper buying=b chosen /> })}
                <Tick data label="Pris".to_owned() checked=false act=take text="Pris" />
            </div>
        </div>
    }
}

/// Ligne du détail ; une ligne en attente (recette, ajout à la main) peut être retirée.
#[component]
fn Line(data: Data, line: DetailLine) -> impl IntoView {
    let remove = line.item.map(|id| {
        view! {
            <button
                class="btn"
                type="button"
                aria-label=format!("Retirer {}", detail_text(&line))
                on:click=move |_| data.act(api::delete(format!("/shopping/items/{id}")), SHOPPING)
            >
                "Retirer"
            </button>
        }
    });
    view! {
        <li>
            <span class="label">{line.label.clone()}</span>
            <span class="q">{line.qty_text.clone()}</span>
            {remove}
        </li>
    }
}

/// −/+ de la quantité prise, d'un conditionnement à la fois.
#[component]
fn Stepper(buying: Buying, chosen: RwSignal<Option<Qty>>) -> impl IntoView {
    let current = move || chosen.get().unwrap_or(buying.start);
    let step = move |up| chosen.set(Some(buying.next(current(), up)));
    view! {
        <button
            class="btn round"
            type="button"
            aria-label="Un conditionnement de moins"
            disabled=move || current() <= buying.step
            on:click=move |_| step(false)
        >
            "−"
        </button>
        <span class="n" aria-live="polite">
            {move || current().display(buying.unit).to_string()}
        </span>
        <button
            class="btn round"
            type="button"
            aria-label="Un conditionnement de plus"
            on:click=move |_| step(true)
        >
            "+"
        </button>
    }
}
