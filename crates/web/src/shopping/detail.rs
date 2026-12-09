//! Détail d'un produit : d'où vient la quantité (recettes, minimum, stock, ajouts à la main),
//! « Retirer » pour les lignes en attente, −/+ de la quantité prise et case « Pris ».

use cuisine_api::{DetailLine, ProductId, ToBuy};
use leptos::prelude::*;

use super::amount::Buying;
use super::list::{detail_text, detail_title};
use super::rows::{Tick, check_product};
use super::{SHOPPING, Ui};
use crate::api;
use crate::data::Data;

/// Détail ouvert sous la ligne du produit.
#[component]
pub fn Detail(data: Data, item: ToBuy, ui: Ui) -> impl IntoView {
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
    let product = item.product.clone();
    let take = {
        let product = product.clone();
        move |data, failed| {
            let chosen = ui
                .chosen
                .with_untracked(|chosen| chosen.get(&product).copied());
            let amount = buying
                .get_untracked()
                .and_then(|b| chosen.and_then(|qty| b.request(qty)));
            check_product(data, ui, product.clone(), amount, failed);
        }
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
                {move || buying.get().map(|b| view! { <Stepper buying=b ui product=product.clone() /> })}
                <Tick data label="Pris".to_owned() checked=false act=take text="Pris" />
            </div>
        </div>
    }
}

/// Ligne du détail ; une ligne en attente (recette, ajout à la main) peut être retirée.
#[component]
fn Line(data: Data, line: DetailLine) -> impl IntoView {
    view! {
        <li>
            <span class="label">{line.label.clone()}</span>
            <span class="q">{line.qty_text.clone()}</span>
            {remove_button(data, &line)}
        </li>
    }
}

/// « Retirer » d'une ligne en attente ; rien pour une ligne calculée (minimum, stock).
pub(super) fn remove_button(data: Data, line: &DetailLine) -> Option<impl IntoView + use<>> {
    let label = format!("Retirer {}", detail_text(line));
    line.item.map(|id| {
        view! {
            <button
                class="btn"
                type="button"
                aria-label=label
                on:click=move |_| data.act(api::delete(format!("/shopping/items/{id}")), SHOPPING)
            >
                "Retirer"
            </button>
        }
    })
}

/// −/+ de la quantité prise, d'un conditionnement à la fois.
#[component]
fn Stepper(buying: Buying, ui: Ui, product: ProductId) -> impl IntoView {
    let current = {
        let product = product.clone();
        Memo::new(move |_| {
            ui.chosen
                .with(|chosen| chosen.get(&product).copied())
                .unwrap_or(buying.start)
        })
    };
    let product = StoredValue::new(product);
    let step = move |up| {
        let next = buying.next(current.get_untracked(), up);
        ui.chosen.update(|chosen| {
            chosen.insert(product.get_value(), next);
        });
    };
    view! {
        <button
            class="btn round"
            type="button"
            aria-label="Un conditionnement de moins"
            disabled=move || current.get() <= buying.step
            on:click=move |_| step(false)
        >
            "−"
        </button>
        <span class="n" aria-live="polite">
            {move || current.get().display(buying.unit).to_string()}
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
