//! Fiche « code inconnu » : créer le produit (pré-rempli par Open Food Facts), le rattacher à un
//! produit du foyer, ou ignorer. La caméra est en pause tant que la fiche est ouverte.

use cuisine_api::{NewProduct, ProductView, ScanLink, ScanUnknown, Scanned, Topic, Unit};
use leptos::prelude::*;

use super::Scanner;
use super::logic::{lookup_message, pack_for};
use crate::api::{self, Failure};
use crate::stock::{Suggestions, UnitAisle, find_product, new_product};

const LINK_TOPICS: &[Topic] = &[Topic::Stock];
const CREATE_TOPICS: &[Topic] = &[Topic::Stock, Topic::Products];
const DEFAULT_AISLE: &str = "Autre";
const PICK_PRODUCT: &str = "Choisis un produit de la liste.";

/// Valeur de formulaire de l'unité (voir `UNITS`).
fn unit_value(unit: Option<Unit>) -> &'static str {
    match unit {
        Some(Unit::Ml) => "ml",
        Some(Unit::Pc) => "pc",
        None | Some(Unit::G) => "g",
    }
}

/// Crée le produit, puis y rattache le code (un doublon de nom : refus du serveur, rien n'est lié).
async fn create_and_link(new: NewProduct, code: String) -> Result<Scanned, Failure> {
    let created = api::post::<ProductView>("/products".to_owned(), new).await?;
    let link = ScanLink {
        code,
        product: created.id,
    };
    api::post("/scan/link".to_owned(), link).await
}

/// Champ « Paquet » : celui d'Open Food Facts dans son unité, vidé dès que l'unité change.
fn pack_field(
    suggested_unit: Option<&'static str>,
    suggested_pack: Option<String>,
    unit: RwSignal<String>,
) -> RwSignal<String> {
    let proposed = move |chosen: &str| {
        pack_for(suggested_unit, suggested_pack.as_deref(), chosen).unwrap_or_default()
    };
    let pack = RwSignal::new(proposed(&unit.get_untracked()));
    Effect::new(move |previous: Option<()>| {
        let chosen = unit.get();
        if previous.is_some() {
            pack.set(proposed(&chosen));
        }
    });
    pack
}

/// Fiche d'un code inconnu : trois choix, la fiche reste ouverte tant que le serveur refuse.
#[component]
pub(super) fn UnknownSheet(scanner: Scanner, sheet: ScanUnknown) -> impl IntoView {
    let ScanUnknown {
        code,
        lookup,
        suggestion,
    } = sheet;
    // `Found` sans suggestion : fiche vide, comme un code inconnu d'Open Food Facts.
    let notice = suggestion
        .is_none()
        .then(|| lookup_message(lookup).unwrap_or("Produit inconnu d'Open Food Facts"));
    let brands = suggestion.as_ref().and_then(|s| s.brands.clone());
    let suggested_pack = suggestion.as_ref().and_then(|s| s.pack.clone());
    let suggested_unit = suggestion
        .as_ref()
        .and_then(|s| s.unit)
        .map(|unit| unit_value(Some(unit)));
    let from_off = suggestion.is_some();
    let name = RwSignal::new(
        suggestion
            .as_ref()
            .map_or_else(String::new, |s| s.name.clone()),
    );
    let unit = RwSignal::new(unit_value(suggestion.as_ref().and_then(|s| s.unit)).to_owned());
    let pack = pack_field(suggested_unit, suggested_pack, unit);
    let aisle = RwSignal::new(suggestion.map_or_else(|| DEFAULT_AISLE.to_owned(), |s| s.aisle));
    let linking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let data = scanner.data;

    let create = {
        let code = code.clone();
        move |ev: leptos::ev::SubmitEvent| {
            ev.prevent_default();
            if busy.get_untracked() {
                return;
            }
            let typed_pack = pack.get_untracked().trim().to_owned();
            let new = NewProduct {
                pack: (!typed_pack.is_empty()).then_some(typed_pack),
                ..new_product(
                    &name.get_untracked(),
                    &unit.get_untracked(),
                    &aisle.get_untracked(),
                    "",
                )
            };
            let code = code.clone();
            busy.set(true);
            let request = create_and_link(new, code.clone());
            data.act_with(request, CREATE_TOPICS, move |done| {
                busy.try_set(false);
                scanner.settle(&code, done);
            });
        }
    };

    let ignore = move |_| scanner.dismiss_sheet();
    let create_form = move || {
        view! {
            <form class="fields" on:submit=create.clone()>
                <input aria-label="Nom du produit" required autocomplete="off" bind:value=name />
                <UnitAisle unit aisle />
                <input
                    aria-label="Paquet"
                    placeholder="Paquet"
                    inputmode="decimal"
                    autocomplete="off"
                    bind:value=pack
                />
                <button class="btn primary" type="submit" disabled=move || busy.get()>
                    "Créer"
                </button>
            </form>
        }
    };
    view! {
        <div class="scan-sheet" role="dialog" aria-label="Code inconnu">
            <h4>{format!("Code inconnu : {code}")}</h4>
            {notice.map(|text| view! { <p class="hint">{text}</p> })}
            {from_off.then(|| view! { <p class="hint">"Données Open Food Facts"</p> })}
            {brands.map(|brands| view! { <p class="hint">{brands}</p> })}
            {move || if linking.get() { view! { <LinkForm scanner code=code.clone() busy /> }.into_any() } else { create_form().into_any() }}
            <div class="fields">
                <button
                    class="btn"
                    type="button"
                    disabled=move || busy.get()
                    on:click=move |_| linking.update(|linking| *linking = !*linking)
                >
                    {move || if linking.get() { "Créer un produit" } else { "C'est un produit que j'ai déjà" }}
                </button>
                <button
                    class="btn"
                    type="button"
                    disabled=move || busy.get()
                    on:click=ignore
                >
                    "Ignorer"
                </button>
            </div>
        </div>
    }
}

/// Rattachement du code à un produit déjà au catalogue (la suggestion Open Food Facts est ignorée).
#[component]
fn LinkForm(scanner: Scanner, code: String, busy: RwSignal<bool>) -> impl IntoView {
    let data = scanner.data;
    let existing = RwSignal::new(String::new());
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let found = data.products.value.with_untracked(|products| {
            find_product(
                products.as_deref().unwrap_or_default(),
                &existing.get_untracked(),
            )
        });
        let Some(product) = found else {
            data.feedback.message.set(Some(PICK_PRODUCT.to_owned()));
            return;
        };
        busy.set(true);
        let link = ScanLink {
            code: code.clone(),
            product,
        };
        let request = api::post::<Scanned>("/scan/link".to_owned(), link);
        let code = code.clone();
        data.act_with(request, LINK_TOPICS, move |done| {
            busy.try_set(false);
            scanner.settle(&code, done);
        });
    };
    view! {
        <form class="fields" on:submit=submit>
            <input
                list="product-names"
                aria-label="Produit existant"
                placeholder="Produit existant"
                required
                autocomplete="off"
                bind:value=existing
            />
            <Suggestions data />
            <button class="btn primary" type="submit" disabled=move || busy.get()>
                "Rattacher"
            </button>
        </form>
    }
}
