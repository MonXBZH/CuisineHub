//! Lignes du stock par rayon : quantité (touchée : correction directe), −/+, minimum ⚠,
//! péremption modifiable, épuisés grisés, fiche « Produit ».

use cuisine_api::{ProductId, SetExpiry, SetStock, StepDirection, StepRequest, StockItem, Topic};
use leptos::prelude::*;

use super::forms::{expiry_from_input, expiry_to_input};
use super::product::ProductEditor;
use super::search::{Row, row_key, rows};
use crate::api;
use crate::data::{Data, Status};

const STOCK: &[Topic] = &[Topic::Stock];

/// Liste du stock filtrée par la recherche.
#[component]
pub fn StockList(data: Data, query: RwSignal<String>) -> impl IntoView {
    // Hors des lignes : une ligne reconstruite (stock relu) garde sa fiche ouverte.
    let editing = RwSignal::new(None::<ProductId>);
    let shown = Memo::new(move |_| {
        let query = query.get();
        data.stock
            .value
            .with(|stock| stock.as_ref().map(|stock| rows(stock, &query)))
    });
    let empty = move || match shown.get() {
        None if data.stock.status() == Status::Unread => Some("Stock pas encore lu."),
        None => Some("Chargement…"),
        Some(rows) if rows.is_empty() && query.with(|q| q.trim().is_empty()) => {
            Some("Aucun produit : ajoute ce que tu as avec « + Ajouter ».")
        }
        Some(rows) if rows.is_empty() => Some("Aucun produit trouvé."),
        Some(_) => None,
    };
    view! {
        {move || empty().map(|text| view! { <p class="empty">{text}</p> })}
        <div class="lines">
            // Clé = contenu : une ligne inchangée garde son état (correction en cours).
            <For
                each=move || shown.get().unwrap_or_default()
                key=row_key
                children=move |row| match row {
                    Row::Aisle(aisle) => view! { <h3>{aisle}</h3> }.into_any(),
                    Row::Item(item) => view! { <Line data item editing /> }.into_any(),
                }
            />
        </div>
    }
}

/// Ligne d'un produit.
#[component]
fn Line(data: Data, item: StockItem, editing: RwSignal<Option<ProductId>>) -> impl IntoView {
    let path = format!("/stock/{}", item.product);
    let name = item.name;
    let step = {
        let path = format!("{path}/step");
        move |direction| {
            data.act(
                api::post::<StockItem>(path.clone(), StepRequest { direction }),
                STOCK,
            );
        }
    };
    let expiry_path = format!("{path}/expiry");
    let expiry_input = NodeRef::<leptos::html::Input>::new();
    let saved_expiry = expiry_to_input(item.expires);
    // Refusée ou illisible : le champ revient à la date que le serveur connaît.
    let restore = move || {
        if let Some(input) = expiry_input.get_untracked() {
            input.set_value(&saved_expiry);
        }
    };
    let set_expiry = move |value: String| {
        if let Ok(date) = expiry_from_input(&value) {
            data.act_or(
                api::put::<StockItem>(expiry_path.clone(), SetExpiry { date }),
                STOCK,
                restore.clone(),
            );
        } else {
            restore();
            data.feedback
                .message
                .set(Some("Date illisible.".to_owned()));
        }
    };
    let minimum = item.minimum_text.map(|minimum| {
        let text = if item.below_minimum {
            format!("min {minimum} ⚠")
        } else {
            format!("min {minimum}")
        };
        view! { <span class="tag" class:warn=item.below_minimum>{text}</span> }
    });
    let expiry = (!item.depleted).then(|| {
        view! {
            <label class="expiry">
                "Périme le "
                <input
                    type="date"
                    aria-label=format!("Péremption : {name}")
                    node_ref=expiry_input
                    prop:value=expiry_to_input(item.expires)
                    on:change=move |ev| set_expiry(event_target_value(&ev))
                />
            </label>
        }
    });
    let product = item.product.clone();
    let is_editing = {
        let product = product.clone();
        move || editing.with(|open| open.as_ref() == Some(&product))
    };
    let toggle = {
        let product = product.clone();
        move |_| {
            editing.update(|open| {
                *open = if open.as_ref() == Some(&product) {
                    None
                } else {
                    Some(product.clone())
                };
            });
        }
    };
    let editor = {
        let is_editing = is_editing.clone();
        move || {
            is_editing().then(|| {
                // Hors suivi : relire le catalogue ne doit pas effacer la saisie en cours.
                let current = data.products.value.with_untracked(|products| {
                    products.iter().flatten().find(|p| p.id == product).cloned()
                });
                match current {
                    Some(current) => view! { <ProductEditor data current editing /> }.into_any(),
                    None => view! { <p class="hint edit">"Produit pas encore lu, réessaie."</p> }
                        .into_any(),
                }
            })
        }
    };
    view! {
        <div class="line" class:zero=item.depleted>
            <span class="name">{name.clone()}</span>
            <Amount data path name=name.clone() qty=item.qty_text />
            <div class="ctl">
                <button
                    class="btn round"
                    type="button"
                    aria-label=format!("Moins : {name}")
                    disabled=item.depleted
                    on:click={
                        let step = step.clone();
                        move |_| step(StepDirection::Down)
                    }
                >
                    "−"
                </button>
                <button
                    class="btn round"
                    type="button"
                    aria-label=format!("Plus : {name}")
                    on:click=move |_| step(StepDirection::Up)
                >
                    "+"
                </button>
            </div>
            <span class="tags">
                {item.depleted.then(|| view! { <span class="tag">"épuisé"</span> })} {minimum}
                <button
                    class="btn small"
                    type="button"
                    aria-label=format!("Modifier le produit : {name}")
                    aria-expanded=move || is_editing().to_string()
                    on:click=toggle
                >
                    "Produit"
                </button>
            </span>
            {expiry}
            {editor}
        </div>
    }
}

/// Quantité ; touchée, elle devient un champ de correction directe.
#[component]
fn Amount(data: Data, path: String, name: String, qty: String) -> impl IntoView {
    let editing = RwSignal::new(false);
    let amount = RwSignal::new(String::new());
    let label = format!("Nouvelle quantité : {name}");
    let correct = format!("Corriger la quantité : {name}, {qty}");
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        editing.set(false);
        data.act(
            api::put::<StockItem>(
                path.clone(),
                SetStock {
                    amount: amount.get_untracked(),
                },
            ),
            STOCK,
        );
    };
    move || {
        if editing.get() {
            view! {
                <form class="fix" on:submit=submit.clone()>
                    <input
                        class="amount"
                        aria-label=label.clone()
                        autocomplete="off"
                        required
                        bind:value=amount
                    />
                    <button class="btn primary" type="submit">"OK"</button>
                    <button class="btn" type="button" on:click=move |_| editing.set(false)>
                        "Annuler"
                    </button>
                </form>
            }
            .into_any()
        } else {
            let qty = qty.clone();
            view! {
                <button
                    class="qty"
                    type="button"
                    aria-label=correct.clone()
                    on:click=move |_| {
                        amount.set(qty.clone());
                        editing.set(true);
                    }
                >
                    {qty.clone()}
                </button>
            }
            .into_any()
        }
    }
}
