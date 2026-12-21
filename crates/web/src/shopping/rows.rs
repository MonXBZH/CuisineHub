//! Lignes de la liste : produit (case et détail), article libre, ligne couverte par le stock,
//! achats barrés et « Vider ».

use cuisine_api::{
    Bought, CheckProduct, DetailLine, FreeItem, ProductId, StepDirection, StepRequest, ToBuy,
};
use leptos::html::Input;
use leptos::prelude::*;

use super::detail::{Detail, remove_button};
use super::list::packs_text;
use super::{SHOPPING, SHOPPING_AND_STOCK, Ui};
use crate::api;
use crate::data::Data;

/// Case à cocher de 52 px ; `checked` : état connu du serveur. Une action refusée ou sans
/// réponse ramène la case à cet état ; faite, la liste relue remplace la ligne.
#[component]
pub fn Tick(
    data: Data,
    label: String,
    checked: bool,
    /// Texte montré à côté de la case.
    #[prop(optional)]
    text: &'static str,
    act: impl Fn(Data, Box<dyn FnOnce()>) + 'static,
) -> impl IntoView {
    let input = NodeRef::<Input>::new();
    let restore = move || {
        if let Some(input) = input.get_untracked() {
            input.set_checked(checked);
        }
    };
    view! {
        <label class="tick">
            <input
                type="checkbox"
                node_ref=input
                aria-label=label
                prop:checked=checked
                on:change=move |_| act(data, Box::new(restore))
            />
            {text}
        </label>
    }
}

/// Coche un produit : `amount` absent, le serveur achète ses conditionnements. Fait, la
/// quantité réglée est oubliée.
pub fn check_product(
    data: Data,
    ui: Ui,
    product: ProductId,
    amount: Option<String>,
    failed: Box<dyn FnOnce()>,
) {
    let path = format!("/shopping/products/{product}/check");
    data.act_with(
        api::post_done(path, Some(CheckProduct { amount })),
        SHOPPING_AND_STOCK,
        move |done| match done {
            Some(()) => ui.chosen.update(|chosen| {
                chosen.remove(&product);
            }),
            None => failed(),
        },
    );
}

/// Produit à acheter : case (achat par défaut), nom et quantité ; touché, le détail s'ouvre.
#[component]
pub fn ProductRow(data: Data, item: ToBuy, ui: Ui) -> impl IntoView {
    let opened = ui.opened;
    let product = item.product.clone();
    let is_open = {
        let product = product.clone();
        Memo::new(move |_| opened.with(|open| open.as_ref() == Some(&product)))
    };
    let toggle = {
        let product = product.clone();
        move |_| {
            opened.update(|open| {
                *open = if open.as_ref() == Some(&product) {
                    None
                } else {
                    Some(product.clone())
                };
            });
        }
    };
    let tick = {
        let product = product.clone();
        move |data, failed| check_product(data, ui, product.clone(), None, failed)
    };
    let packs = packs_text(&item);
    let detail = item.clone();
    let name = item.name.clone();
    view! {
        <div class="shop-row">
            <Tick data label=format!("Pris : {}", item.name) checked=false act=tick />
            <button
                class="open"
                type="button"
                aria-expanded=move || is_open.get().to_string()
                on:click=toggle
            >
                <span class="name">{item.name}</span>
                <span class="q">{item.qty_text}</span>
                <span class="dim">{packs}</span>
            </button>
            <StepButtons data product=product.clone() name minus=true />
        </div>
        {move || is_open.get().then(|| view! { <Detail data item=detail.clone() ui /> })}
    }
}

/// Article libre : case et « Retirer ».
#[component]
pub fn FreeRow(data: Data, item: FreeItem) -> impl IntoView {
    let FreeItem { id, label } = item;
    let tick = move |data: Data, failed| {
        data.act_or(
            api::post_done(format!("/shopping/items/{id}/check"), None::<()>),
            SHOPPING,
            failed,
        );
    };
    view! {
        <div class="shop-row">
            <Tick data label=format!("Pris : {label}") checked=false act=tick />
            <span class="name">{label.clone()}</span>
            <button
                class="btn"
                type="button"
                aria-label=format!("Retirer {label}")
                on:click=move |_| data.act(api::delete(format!("/shopping/items/{id}")), SHOPPING)
            >
                "Retirer"
            </button>
        </div>
    }
}

/// Ligne de recette que le stock couvre déjà : rien à acheter, « Retirer » l'enlève de la liste.
#[component]
pub fn CoveredRow(data: Data, line: DetailLine) -> impl IntoView {
    let remove = remove_button(data, &line);
    // + seul : il met le produit à acheter ; ramené à zéro, il revient ici.
    let plus = line.product.clone().map(|product| {
        view! { <StepButtons data product name=line.label.clone() minus=false /> }
    });
    view! {
        <div class="shop-row">
            <span class="name">{line.label}</span>
            <span class="q">{line.qty_text}</span>
            {plus}
            {remove}
        </div>
    }
}

/// −/+ d'un pas du produit sur la liste de courses ; `minus` : avec le −.
#[component]
fn StepButtons(data: Data, product: ProductId, name: String, minus: bool) -> impl IntoView {
    let path = format!("/shopping/products/{product}/step");
    let step = move |direction| {
        data.act(
            api::post_done(path.clone(), Some(StepRequest { direction })),
            SHOPPING,
        );
    };
    let down = step.clone();
    let minus = minus.then(|| {
        view! {
            <button
                class="btn round"
                type="button"
                aria-label=format!("Moins : {name}")
                on:click=move |_| down(StepDirection::Down)
            >
                "−"
            </button>
        }
    });
    view! {
        <div class="ctl">
            {minus}
            <button
                class="btn round"
                type="button"
                aria-label=format!("Plus : {name}")
                on:click=move |_| step(StepDirection::Up)
            >
                "+"
            </button>
        </div>
    }
}

/// Achat barré : décoché, il revient à acheter et son ajout au stock est annulé.
#[component]
pub fn BoughtRow(data: Data, item: Bought) -> impl IntoView {
    let purchase = item.purchase;
    let untick = move |data: Data, failed| {
        data.act_or(
            api::post_done(
                format!("/shopping/purchases/{purchase}/uncheck"),
                None::<()>,
            ),
            SHOPPING_AND_STOCK,
            failed,
        );
    };
    view! {
        <div class="shop-row done">
            <Tick data label=format!("Décocher {}", item.name) checked=true act=untick />
            <span class="name">{item.name}</span>
            <span class="q">{item.qty_text}</span>
        </div>
    }
}

/// Titre « Acheté » et « Vider » (confirmé).
#[component]
pub fn BoughtHeading(data: Data, title: &'static str) -> impl IntoView {
    let confirm = RwSignal::new(false);
    let clear = move |_| {
        data.act_with(
            api::delete("/shopping/bought".to_owned()),
            SHOPPING,
            move |_| {
                confirm.set(false);
            },
        );
    };
    let buttons = move || {
        if confirm.get() {
            view! {
                <button class="btn danger" type="button" on:click=clear>
                    "Vider les achats"
                </button>
                <button class="btn" type="button" on:click=move |_| confirm.set(false)>
                    "Garder"
                </button>
            }
            .into_any()
        } else {
            view! {
                <button class="btn" type="button" on:click=move |_| confirm.set(true)>
                    "Vider"
                </button>
            }
            .into_any()
        }
    };
    view! {
        <div class="shop-heading">
            <h3>{title}</h3>
            {buttons}
        </div>
    }
}
