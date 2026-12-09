//! Fiche « Produit », ouverte depuis sa ligne du stock : nom, rayon, conditionnement, pas,
//! conservation et minimum. Seuls les champs changés partent ; le serveur juge (nom déjà pris :
//! son message).

use cuisine_api::{ProductId, ProductPatch, ProductView, Topic};
use leptos::prelude::*;

use super::add::AisleSelect;
use super::forms::{ProductFields, product_patch};
use crate::api;
use crate::data::Data;

/// Un produit modifié change sa ligne, ses cartes, les recettes et les courses.
const PRODUCTS: &[Topic] = &[Topic::Products];

/// Fiche de `current` ; `editing` revient à `None` une fois enregistrée ou annulée.
#[component]
pub fn ProductEditor(
    data: Data,
    current: ProductView,
    editing: RwSignal<Option<ProductId>>,
) -> impl IntoView {
    let start = ProductFields::of(&current);
    let name = RwSignal::new(start.name);
    let aisle = RwSignal::new(start.aisle);
    let pack = RwSignal::new(start.pack);
    let step = RwSignal::new(start.step);
    let shelf_days = RwSignal::new(start.shelf_days);
    let minimum = RwSignal::new(start.minimum);
    let busy = RwSignal::new(false);
    let url = format!("/products/{}", current.id);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let fields = ProductFields {
            name: name.get_untracked(),
            aisle: aisle.get_untracked(),
            pack: pack.get_untracked(),
            step: step.get_untracked(),
            shelf_days: shelf_days.get_untracked(),
            minimum: minimum.get_untracked(),
        };
        match product_patch(&current, &fields) {
            Err(message) => data.feedback.message.set(Some(message)),
            Ok(patch) if patch == ProductPatch::default() => editing.set(None),
            Ok(patch) => {
                busy.set(true);
                data.act_with(
                    api::patch::<ProductView>(url.clone(), patch),
                    PRODUCTS,
                    move |done| {
                        busy.set(false);
                        if done.is_some() {
                            editing.set(None);
                        }
                    },
                );
            }
        }
    };
    view! {
        <form class="edit" on:submit=submit>
            <h3>"Produit"</h3>
            <div class="fields">
                <label class="field">
                    "Nom" <input autocomplete="off" required bind:value=name />
                </label>
                <label class="field">"Rayon" <AisleSelect aisle /></label>
                <label class="field">
                    "Conditionnement" <input autocomplete="off" placeholder="ex. 250 g" bind:value=pack />
                </label>
                <label class="field">
                    "Pas des −/+" <input autocomplete="off" placeholder="ex. 50 g" bind:value=step />
                </label>
                <label class="field">
                    "Conservation (jours)"
                    <input autocomplete="off" inputmode="numeric" placeholder="inconnue" bind:value=shelf_days />
                </label>
                <label class="field">
                    "Minimum à garder" <input autocomplete="off" placeholder="aucun" bind:value=minimum />
                </label>
            </div>
            <div class="actions">
                <button class="btn primary" type="submit" disabled=move || busy.get()>
                    "Enregistrer"
                </button>
                <button class="btn" type="button" on:click=move |_| editing.set(None)>
                    "Annuler"
                </button>
            </div>
        </form>
    }
}
