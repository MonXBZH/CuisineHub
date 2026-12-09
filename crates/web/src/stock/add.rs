//! Formulaire d'ajout : « Pommes de terre, 2 kg ». Nom avec suggestions du catalogue ; produit
//! inconnu : unité, rayon et minimum facultatif, créé avant l'ajout. Carte déjà là : « Voir la
//! carte » ou « Remplacer ».

use cuisine_api::{
    AddStock, CardView, NewProduct, OnDuplicateCard, ProductId, ProductView, StockItem, Topic,
};
use cuisine_core::AISLES;
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::cards::CardsUi;
use super::forms::{UNITS, check_amount, new_product};
use super::search::find_product;
use crate::api::{self, Failure};
use crate::data::Data;

/// Identifiant du produit : celui du catalogue, sinon celui du produit créé (ou déjà créé
/// entre-temps sous ce nom).
pub(crate) async fn resolve(
    known: Option<ProductId>,
    new: NewProduct,
) -> Result<ProductId, Failure> {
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

/// Saisie prête à envoyer : produit du catalogue (`None` : `new` à créer), produit à créer,
/// quantité. Un produit à créer n'est créé que si sa quantité se lit dans son unité : sinon le
/// message du refus, et rien n'est écrit.
fn read_form(
    products: &[ProductView],
    name: &str,
    unit: &str,
    aisle: &str,
    minimum: &str,
    amount: String,
) -> Result<(Option<ProductId>, NewProduct, String), String> {
    let known = find_product(products, name);
    let new = new_product(name, unit, aisle, minimum);
    if known.is_none() {
        check_amount(&amount, new.unit)?;
    }
    Ok((known, new, amount))
}

/// Champs du formulaire.
#[derive(Clone, Copy)]
struct Fields {
    name: RwSignal<String>,
    amount: RwSignal<String>,
    unit: RwSignal<String>,
    aisle: RwSignal<String>,
    minimum: RwSignal<String>,
}

impl Fields {
    fn new() -> Self {
        Self {
            name: RwSignal::new(String::new()),
            amount: RwSignal::new(String::new()),
            unit: RwSignal::new(UNITS[0].0.to_owned()),
            aisle: RwSignal::new(String::new()),
            minimum: RwSignal::new(String::new()),
        }
    }

    /// Saisie du moment (hors suivi réactif : appelé depuis un gestionnaire d'événement).
    fn read(
        self,
        products: &[ProductView],
    ) -> Result<(Option<ProductId>, NewProduct, String), String> {
        read_form(
            products,
            &self.name.get_untracked(),
            &self.unit.get_untracked(),
            &self.aisle.get_untracked(),
            &self.minimum.get_untracked(),
            self.amount.get_untracked(),
        )
    }
}

/// Formulaire d'ajout au stock.
#[component]
pub fn AddForm(data: Data, cards: CardsUi, open: RwSignal<bool>) -> impl IntoView {
    let fields = Fields::new();
    let busy = RwSignal::new(false);
    let duplicate = RwSignal::new(None::<(CardView, AddStock)>);
    let unknown = move || {
        fields.name.with(|name| {
            !name.trim().is_empty()
                && data.products.value.with(|products| {
                    find_product(products.as_deref().unwrap_or_default(), name).is_none()
                })
        })
    };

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
        duplicate.set(None);
        let form = data
            .products
            .value
            .with_untracked(|products| fields.read(products.as_deref().unwrap_or_default()));
        let (known, new, amount) = match form {
            Ok(form) => form,
            Err(message) => return data.feedback.message.set(Some(message)),
        };
        let creates = known.is_none();
        data.feedback.message.set(None);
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
                    bind:value=fields.name
                />
                <Suggestions data />
                <input
                    aria-label="Quantité"
                    placeholder="Quantité (ex. 2 kg)"
                    autocomplete="off"
                    required
                    bind:value=fields.amount
                />
                {move || {
                    unknown().then(|| view! { <NewProductFields fields /> })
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
fn NewProductFields(fields: Fields) -> impl IntoView {
    view! {
        <p class="hint">"Nouveau produit : choisis son unité et son rayon."</p>
        <UnitAisle unit=fields.unit aisle=fields.aisle />
        <input
            aria-label="Minimum à garder (facultatif)"
            placeholder="Minimum (facultatif, ex. 2 L)"
            autocomplete="off"
            bind:value=fields.minimum
        />
    }
}

/// Unité et rayon d'un produit à créer.
#[component]
pub(crate) fn UnitAisle(unit: RwSignal<String>, aisle: RwSignal<String>) -> impl IntoView {
    view! {
        <select aria-label="Unité" bind:value=unit>
            {UNITS
                .iter()
                .map(|(value, label)| view! { <option value=*value>{*label}</option> })
                .collect_view()}
        </select>
        <AisleSelect aisle />
    }
}

/// Choix du rayon, dans l'ordre du magasin.
#[component]
pub(crate) fn AisleSelect(aisle: RwSignal<String>) -> impl IntoView {
    view! {
        <select aria-label="Rayon" required bind:value=aisle>
            <option value="" disabled>
                "Rayon…"
            </option>
            {AISLES
                .iter()
                .map(|aisle| view! { <option value=*aisle>{*aisle}</option> })
                .collect_view()}
        </select>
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
pub(crate) fn Suggestions(data: Data) -> impl IntoView {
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

#[cfg(test)]
mod tests {
    use cuisine_api::Unit;

    use super::*;

    fn potatoes() -> ProductView {
        ProductView {
            id: ProductId::new("p-1"),
            name: "Pommes de terre".to_owned(),
            unit: Unit::G,
            aisle: "Fruits et légumes".to_owned(),
            pack: "1 kg".to_owned(),
            pack_qty: cuisine_api::Qty::units(1000),
            step: "100 g".to_owned(),
            shelf_days: None,
            each: None,
            minimum: None,
        }
    }

    #[test]
    fn a_new_product_with_an_unreadable_amount_is_not_created() {
        let refused = read_form(&[], "Lait", "ml", "Crèmerie", "", "2 kg".to_owned());
        assert_eq!(
            refused,
            Err("Unité incompatible : ce produit se compte en millilitres (ml, cl, L).".to_owned())
        );
        let (known, new, amount) =
            read_form(&[], "Lait", "ml", "Crèmerie", "", "1 L".to_owned()).expect("lisible");
        assert_eq!(
            (known, new.name.as_str(), amount.as_str()),
            (None, "Lait", "1 L")
        );
    }

    #[test]
    fn a_known_product_leaves_the_amount_to_the_server() {
        let (known, _, amount) = read_form(
            &[potatoes()],
            "pommes de terre",
            "g",
            "",
            "",
            "beaucoup".to_owned(),
        )
        .expect("le serveur juge");
        assert_eq!(known, Some(ProductId::new("p-1")));
        assert_eq!(amount, "beaucoup");
    }
}
