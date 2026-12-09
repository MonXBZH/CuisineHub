//! Saisie d'une recette : titre, parts, durée, ingrédients (produit suivi, créé sur place s'il
//! est inconnu, ou libellé seul), étapes une par ligne.

use cuisine_api::{NewProduct, ProductId, RecipeId, RecipeInput, RecipeView, Topic};
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::Editing;
use super::input::{Draft, FormValues, RowValues, form_values, read_recipe};
use crate::api::{self, Failure};
use crate::data::Data;
use crate::stock::{Suggestions, UNITS, UnitAisle, find_product, resolve};

/// Champs d'une ligne d'ingrédient ; `key` la garde à sa place quand une autre est retirée.
#[derive(Clone, Copy)]
struct Row {
    key: u32,
    product: RwSignal<String>,
    amount: RwSignal<String>,
    label: RwSignal<String>,
    unit: RwSignal<String>,
    aisle: RwSignal<String>,
}

impl Row {
    fn new(key: u32, values: RowValues) -> Self {
        Self {
            key,
            product: RwSignal::new(values.product),
            amount: RwSignal::new(values.amount),
            label: RwSignal::new(values.label),
            unit: RwSignal::new(if values.unit.is_empty() {
                UNITS[0].0.to_owned()
            } else {
                values.unit
            }),
            aisle: RwSignal::new(values.aisle),
        }
    }

    fn values(self) -> RowValues {
        RowValues {
            product: self.product.get_untracked(),
            amount: self.amount.get_untracked(),
            label: self.label.get_untracked(),
            unit: self.unit.get_untracked(),
            aisle: self.aisle.get_untracked(),
        }
    }
}

/// Champs du formulaire.
#[derive(Clone, Copy)]
struct Fields {
    title: RwSignal<String>,
    servings: RwSignal<String>,
    minutes: RwSignal<String>,
    steps: RwSignal<String>,
    rows: RwSignal<Vec<Row>>,
    next_key: StoredValue<u32>,
}

impl Fields {
    fn new(values: FormValues) -> Self {
        let rows: Vec<Row> = values
            .rows
            .into_iter()
            .zip(0..)
            .map(|(row, key)| Row::new(key, row))
            .collect();
        let fields = Self {
            title: RwSignal::new(values.title),
            servings: RwSignal::new(values.servings),
            minutes: RwSignal::new(values.minutes),
            steps: RwSignal::new(values.steps),
            next_key: StoredValue::new(u32::try_from(rows.len()).unwrap_or(u32::MAX)),
            rows: RwSignal::new(rows),
        };
        if fields.rows.with_untracked(Vec::is_empty) {
            fields.add_row();
        }
        fields
    }

    fn add_row(self) {
        let key = self.next_key.get_value();
        self.next_key.set_value(key.wrapping_add(1));
        self.rows
            .update(|rows| rows.push(Row::new(key, RowValues::default())));
    }

    fn values(self) -> FormValues {
        FormValues {
            title: self.title.get_untracked(),
            servings: self.servings.get_untracked(),
            minutes: self.minutes.get_untracked(),
            steps: self.steps.get_untracked(),
            rows: self
                .rows
                .with_untracked(|rows| rows.iter().map(|row| row.values()).collect()),
        }
    }
}

/// Crée les produits inconnus, puis enregistre la recette (`id` : modification).
async fn save(
    mut input: RecipeInput,
    to_create: Vec<(usize, NewProduct)>,
    id: Option<RecipeId>,
) -> Result<RecipeView, Failure> {
    for (index, new) in to_create {
        let product: ProductId = resolve(None, new).await?;
        input.ingredients[index].product = Some(product);
    }
    match id {
        None => api::post("/recipes".to_owned(), input).await,
        Some(id) => api::put(format!("/recipes/{id}"), input).await,
    }
}

/// Formulaire de création ou de modification.
#[component]
pub fn RecipeForm(
    data: Data,
    current: Editing,
    editing: RwSignal<Option<Editing>>,
) -> impl IntoView {
    let (heading, id, values) = match current {
        Editing::New => ("Nouvelle recette", None, FormValues::default()),
        Editing::Edit(id, input) => {
            let values = data.products.value.with_untracked(|products| {
                form_values(&input, products.as_deref().unwrap_or_default())
            });
            ("Modifier la recette", Some(id), values)
        }
    };
    let fields = Fields::new(values);
    let busy = RwSignal::new(false);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let draft = data.products.value.with_untracked(|products| {
            read_recipe(&fields.values(), products.as_deref().unwrap_or_default())
        });
        let Draft { input, to_create } = match draft {
            Ok(draft) => draft,
            Err(message) => return data.feedback.message.set(Some(message)),
        };
        let creates = !to_create.is_empty();
        let id = id.clone();
        data.feedback.message.set(None);
        busy.set(true);
        spawn_local(async move {
            let saved = save(input, to_create, id).await;
            if creates {
                data.reload(Some(Topic::Products));
            }
            busy.set(false);
            if let Some(view) = data.feedback.check(saved) {
                editing.set(None);
                data.recipes.fetch("/recipes", data.feedback);
                data.show_recipe(view.id, view.servings);
            }
        });
    };
    view! {
        <form class="recipe-form card" on:submit=submit>
            <h2>{heading}</h2>
            <div class="fields">
                <input aria-label="Titre" placeholder="Titre (ex. Gratin dauphinois)" required bind:value=fields.title />
                <input
                    class="short"
                    type="number"
                    min="1"
                    max="100"
                    aria-label="Parts"
                    placeholder="Parts"
                    required
                    bind:value=fields.servings
                />
                <input
                    class="short"
                    type="number"
                    min="0"
                    max="1440"
                    aria-label="Durée en minutes"
                    placeholder="Minutes"
                    bind:value=fields.minutes
                />
            </div>
            <h3>"Ingrédients"</h3>
            <p class="hint">
                "Produit suivi + quantité : compté dans le stock. Libellé seul (sel, poivre…) : non suivi."
            </p>
            <Suggestions data />
            <For
                each=move || fields.rows.get()
                key=|row| row.key
                children=move |row| view! { <RowFields data fields row /> }
            />
            <button class="btn" type="button" on:click=move |_| fields.add_row()>
                "+ Ingrédient"
            </button>
            <h3>"Étapes"</h3>
            <textarea
                aria-label="Étapes, une par ligne"
                placeholder="Une étape par ligne"
                bind:value=fields.steps
            ></textarea>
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

/// Une ligne d'ingrédient ; produit inconnu : son unité et son rayon.
#[component]
fn RowFields(data: Data, fields: Fields, row: Row) -> impl IntoView {
    let unknown = move || {
        row.product.with(|name| {
            !name.trim().is_empty()
                && data.products.value.with(|products| {
                    find_product(products.as_deref().unwrap_or_default(), name).is_none()
                })
        })
    };
    let remove = move |_| {
        fields
            .rows
            .update(|rows| rows.retain(|other| other.key != row.key));
    };
    view! {
        <div class="fields ingredient">
            <input
                list="product-names"
                aria-label="Produit suivi"
                placeholder="Produit suivi (ex. Pommes de terre)"
                autocomplete="off"
                bind:value=row.product
            />
            <input
                class="short"
                aria-label="Quantité"
                placeholder="Quantité (ex. 600 g)"
                autocomplete="off"
                bind:value=row.amount
            />
            <input
                aria-label="Libellé"
                placeholder="Ou libellé (ex. 1 pincée de sel)"
                autocomplete="off"
                bind:value=row.label
            />
            <button class="btn round" type="button" aria-label="Retirer l'ingrédient" on:click=remove>
                "×"
            </button>
            {move || {
                unknown()
                    .then(|| {
                        view! {
                            <p class="hint">"Nouveau produit : choisis son unité et son rayon."</p>
                            <UnitAisle unit=row.unit aisle=row.aisle />
                        }
                    })
            }}
        </div>
    }
}
