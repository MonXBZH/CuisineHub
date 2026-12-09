//! « + Ajouter » : produit et quantité (« Lait, 1 L »), ou texte libre sans quantité
//! (« Éponges »). Produit inconnu avec une quantité : unité et rayon, créé avant l'ajout.

use cuisine_api::{NewProduct, NewShoppingItem, ProductId, ProductView, Topic};
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::SHOPPING;
use crate::api;
use crate::data::Data;
use crate::stock::{
    Suggestions, UNITS, UnitAisle, check_amount, find_product, new_product, resolve,
};

/// Saisie prête à envoyer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// Article libre, sans stock.
    Free(NewShoppingItem),
    /// Produit du catalogue (`None` : `new` à créer) et quantité.
    Product {
        known: Option<ProductId>,
        new: NewProduct,
        amount: String,
    },
}

/// Lit le formulaire : un nom inconnu sans quantité est un article libre ; un produit à créer
/// n'est créé que si sa quantité se lit dans son unité. Le serveur juge tout le reste.
fn read_entry(
    products: &[ProductView],
    name: &str,
    amount: &str,
    unit: &str,
    aisle: &str,
) -> Result<Entry, String> {
    let known = find_product(products, name);
    let amount = amount.trim();
    if known.is_none() && amount.is_empty() {
        return Ok(Entry::Free(NewShoppingItem {
            label: Some(name.trim().to_owned()),
            ..NewShoppingItem::default()
        }));
    }
    let new = new_product(name, unit, aisle, "");
    if known.is_none() {
        check_amount(amount, new.unit)?;
    }
    Ok(Entry::Product {
        known,
        new,
        amount: amount.to_owned(),
    })
}

/// Ajoute un produit du catalogue, créé d'abord s'il est inconnu.
fn add_product(
    data: Data,
    known: Option<ProductId>,
    new: NewProduct,
    amount: String,
    busy: RwSignal<bool>,
    send: impl FnOnce(NewShoppingItem) + 'static,
) {
    spawn_local(async move {
        let creates = known.is_none();
        let product = resolve(known, new).await;
        if creates {
            data.reload(Some(Topic::Products));
        }
        match product {
            Ok(product) => send(NewShoppingItem {
                product: Some(product),
                amount: Some(amount),
                label: None,
            }),
            Err(failure) => {
                busy.set(false);
                data.feedback.show(failure);
            }
        }
    });
}

/// Formulaire « + Ajouter » des courses.
#[component]
pub fn ShoppingAdd(data: Data, open: RwSignal<bool>) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let amount = RwSignal::new(String::new());
    let unit = RwSignal::new(UNITS[0].0.to_owned());
    let aisle = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    // Produit inconnu avec une quantité : il sera créé, il lui faut une unité et un rayon.
    let creating = move || {
        amount.with(|amount| !amount.trim().is_empty())
            && name.with(|name| {
                !name.trim().is_empty()
                    && data.products.value.with(|products| {
                        find_product(products.as_deref().unwrap_or_default(), name).is_none()
                    })
            })
    };
    let send = move |item: NewShoppingItem| {
        data.act_with(
            api::post_done("/shopping/items".to_owned(), Some(item)),
            SHOPPING,
            move |done| {
                busy.set(false);
                if done.is_some() {
                    open.set(false);
                }
            },
        );
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let entry = data.products.value.with_untracked(|products| {
            read_entry(
                products.as_deref().unwrap_or_default(),
                &name.get_untracked(),
                &amount.get_untracked(),
                &unit.get_untracked(),
                &aisle.get_untracked(),
            )
        });
        let (known, new, amount) = match entry {
            Err(message) => return data.feedback.message.set(Some(message)),
            Ok(Entry::Free(item)) => {
                busy.set(true);
                return send(item);
            }
            Ok(Entry::Product { known, new, amount }) => (known, new, amount),
        };
        data.feedback.message.set(None);
        busy.set(true);
        add_product(data, known, new, amount, busy, send);
    };
    view! {
        <form class="add card" on:submit=submit>
            <h3>"Ajouter aux courses"</h3>
            <div class="fields">
                <input
                    list="product-names"
                    aria-label="Produit ou article"
                    placeholder="Produit ou article (ex. Lait, Éponges)"
                    autocomplete="off"
                    required
                    bind:value=name
                />
                <Suggestions data />
                <input
                    aria-label="Quantité (vide : article libre)"
                    placeholder="Quantité (ex. 1 L ; vide : article libre)"
                    autocomplete="off"
                    bind:value=amount
                />
                {move || {
                    creating()
                        .then(|| {
                            view! {
                                <p class="hint">"Nouveau produit : choisis son unité et son rayon."</p>
                                <UnitAisle unit aisle />
                            }
                        })
                }}
                <button class="btn primary" type="submit" disabled=move || busy.get()>
                    "Ajouter"
                </button>
            </div>
        </form>
    }
}

#[cfg(test)]
mod tests {
    use cuisine_api::Unit;

    use super::*;

    fn milk() -> ProductView {
        ProductView {
            id: ProductId::new("p-1"),
            name: "Lait".to_owned(),
            unit: Unit::Ml,
            aisle: "Crèmerie".to_owned(),
            pack: "1 L".to_owned(),
            pack_qty: cuisine_api::Qty::units(1000),
            step: "100 ml".to_owned(),
            shelf_days: None,
            each: None,
            minimum: None,
        }
    }

    #[test]
    fn unknown_name_without_amount_is_a_free_item() {
        assert_eq!(
            read_entry(&[milk()], "  Éponges ", " ", "g", ""),
            Ok(Entry::Free(NewShoppingItem {
                label: Some("Éponges".to_owned()),
                ..NewShoppingItem::default()
            }))
        );
    }

    #[test]
    fn known_product_sends_its_amount_and_the_server_judges_it() {
        let Ok(Entry::Product { known, amount, .. }) =
            read_entry(&[milk()], "lait", " 1 L ", "g", "")
        else {
            panic!("produit attendu");
        };
        assert_eq!(known, Some(ProductId::new("p-1")));
        assert_eq!(amount, "1 L");
        // Sans quantité, un produit connu reste un produit : le serveur dira ce qui manque.
        assert!(matches!(
            read_entry(&[milk()], "Lait", "", "g", ""),
            Ok(Entry::Product { known: Some(_), .. })
        ));
    }

    #[test]
    fn unknown_product_with_amount_is_created_only_if_the_amount_reads() {
        let Ok(Entry::Product { known, new, amount }) =
            read_entry(&[], "Beurre", "250 g", "g", "Crèmerie")
        else {
            panic!("produit à créer attendu");
        };
        assert_eq!(known, None);
        assert_eq!(
            (new.name.as_str(), new.unit, new.aisle.as_str()),
            ("Beurre", Unit::G, "Crèmerie")
        );
        assert_eq!(amount, "250 g");
        assert_eq!(
            read_entry(&[], "Beurre", "1 L", "g", "Crèmerie"),
            Err("Unité incompatible : ce produit se compte en grammes (g, kg).".to_owned())
        );
    }
}
