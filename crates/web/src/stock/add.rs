//! Formulaire d'ajout : « Pommes de terre, 2 kg ». Nom avec suggestions du catalogue ; produit
//! inconnu : unité, rayon et minimum facultatif, créé avant l'ajout. Carte déjà là : « Voir la
//! carte » ou « Remplacer ».

use cuisine_api::{
    AddStock, CardView, NewProduct, OnDuplicateCard, ProductId, ProductView, StockItem, Topic,
};
use cuisine_core::AISLES;
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::Data;
use super::cards::CardsUi;
use super::forms::{UNITS, new_product};
use super::search::find_product;
use crate::api::{self, Failure};

/// Identifiant du produit : celui du catalogue, sinon celui du produit créé (ou déjà créé
/// entre-temps sous ce nom).
async fn resolve(known: Option<ProductId>, new: NewProduct) -> Result<ProductId, Failure> {
    if let Some(id) = known {
        return Ok(id);
    }
    match api::post::<ProductView>("/products".to_owned(), new).await {
        Ok(created) => Ok(created.id),
        Err(Failure::Refused(body)) => match body.existing {
            Some(id) => Ok(id),
            None => Err(Failure::Refused(body)),
        },
        Err(failure) => Err(failure),
    }
}

/// Formulaire d'ajout au stock.
#[component]
pub fn AddForm(data: Data, cards: CardsUi, open: RwSignal<bool>) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let amount = RwSignal::new(String::new());
    let unit = RwSignal::new(UNITS[0].0.to_owned());
    let aisle = RwSignal::new(String::new());
    let minimum = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let duplicate = RwSignal::new(None::<(CardView, AddStock)>);
    let known = move || {
        let name = name.get();
        data.products
            .value
            .with(|products| find_product(products.as_deref().unwrap_or_default(), &name))
    };
    let unknown = move || name.with(|n| !n.trim().is_empty()) && known().is_none();

    // Fin d'un ajout : formulaire fermé si fait, choix proposé si la carte existe déjà.
    let finish = move |request: AddStock, result: Result<StockItem, Failure>| {
        busy.set(false);
        match result {
            Ok(_) => {
                data.feedback.check(Ok(()));
                open.set(false);
                data.reload(None);
            }
            Err(Failure::Refused(body)) if body.card.is_some() => {
                duplicate.set(body.card.map(|card| (card, request)));
            }
            Err(failure) => data.feedback.show(failure),
        }
    };
    let send = move |request: AddStock| {
        busy.set(true);
        spawn_local(async move {
            let result = api::post::<StockItem>("/stock/add".to_owned(), request.clone()).await;
            finish(request, result);
        });
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let known = known();
        let creates = known.is_none();
        let new = new_product(
            &name.get_untracked(),
            &unit.get_untracked(),
            &aisle.get_untracked(),
            &minimum.get_untracked(),
        );
        let amount = amount.get_untracked();
        data.feedback.message.set(None);
        duplicate.set(None);
        busy.set(true);
        spawn_local(async move {
            let product = resolve(known, new).await;
            if creates {
                data.reload(Some(Topic::Products));
            }
            match product {
                Ok(product) => send(AddStock {
                    product,
                    amount,
                    on_duplicate_card: OnDuplicateCard::Report,
                }),
                Err(failure) => {
                    busy.set(false);
                    data.feedback.show(failure);
                }
            }
        });
    };

    view! {
        <form class="add card" on:submit=submit>
            <h3>"Ajouter au stock"</h3>
            <div class="fields">
                <input
                    list="product-names"
                    aria-label="Produit"
                    placeholder="Produit (ex. Pommes de terre)"
                    autocomplete="off"
                    required
                    bind:value=name
                />
                <Suggestions data />
                <input
                    aria-label="Quantité"
                    placeholder="Quantité (ex. 2 kg)"
                    autocomplete="off"
                    required
                    bind:value=amount
                />
                {move || {
                    unknown().then(|| view! { <NewProductFields unit aisle minimum /> })
                }}
                <button class="btn primary" type="submit" disabled=move || busy.get()>
                    "Ajouter"
                </button>
            </div>
            <DuplicatePrompt duplicate busy open cards send />
        </form>
    }
}

/// Champs d'un produit encore inconnu : unité, rayon, minimum facultatif.
#[component]
fn NewProductFields(
    unit: RwSignal<String>,
    aisle: RwSignal<String>,
    minimum: RwSignal<String>,
) -> impl IntoView {
    view! {
        <p class="hint">"Nouveau produit : choisis son unité et son rayon."</p>
        <select aria-label="Unité" bind:value=unit>
            {UNITS
                .iter()
                .map(|(value, label)| view! { <option value=*value>{*label}</option> })
                .collect_view()}
        </select>
        <select aria-label="Rayon" required bind:value=aisle>
            <option value="" disabled>
                "Rayon…"
            </option>
            {AISLES
                .iter()
                .map(|aisle| view! { <option value=*aisle>{*aisle}</option> })
                .collect_view()}
        </select>
        <input
            aria-label="Minimum à garder (facultatif)"
            placeholder="Minimum (facultatif, ex. 2 L)"
            autocomplete="off"
            bind:value=minimum
        />
    }
}

/// Carte déjà là pour ce produit : la montrer, ou la remplacer en ajoutant.
#[component]
fn DuplicatePrompt(
    duplicate: RwSignal<Option<(CardView, AddStock)>>,
    busy: RwSignal<bool>,
    open: RwSignal<bool>,
    cards: CardsUi,
    send: impl Fn(AddStock) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        duplicate.get().map(|(card, request)| {
            let text = format!(
                "Une carte existe déjà pour {} ({}).",
                card.name, card.qty_text
            );
            view! {
                <div class="notice" role="alert">
                    <span>{text}</span>
                    <button
                        class="btn"
                        type="button"
                        on:click=move |_| {
                            duplicate.set(None);
                            open.set(false);
                            cards.reveal(&card);
                        }
                    >
                        "Voir la carte"
                    </button>
                    <button
                        class="btn primary"
                        type="button"
                        disabled=move || busy.get()
                        on:click=move |_| {
                            duplicate.set(None);
                            send(AddStock {
                                on_duplicate_card: OnDuplicateCard::Replace,
                                ..request.clone()
                            });
                        }
                    >
                        "Remplacer"
                    </button>
                </div>
            }
        })
    }
}

/// Noms du catalogue proposés pendant la saisie du produit.
#[component]
fn Suggestions(data: Data) -> impl IntoView {
    let names = move || {
        data.products.value.with(|products| {
            products
                .iter()
                .flatten()
                .map(|product| view! { <option value=product.name.clone()></option> })
                .collect_view()
        })
    };
    view! { <datalist id="product-names">{names}</datalist> }
}
