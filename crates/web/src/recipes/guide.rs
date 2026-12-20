//! Recette suivie pas à pas : les ingrédients, puis une étape à la fois, et « J'ai cuisiné » à
//! la dernière.

use leptos::html::H3;
use leptos::prelude::*;

use super::awake::keep_awake;
use super::sheet::{CookButton, ingredient, step_body};
use crate::data::Data;

/// Page affichée : 0 pour les ingrédients, puis une par étape. Une recette raccourcie pendant
/// qu'on la suit ramène à sa dernière étape.
fn clamp_page(page: usize, steps: usize) -> usize {
    page.min(steps)
}

fn page_label(page: usize, steps: usize) -> String {
    match page {
        0 => "Ingrédients".to_owned(),
        _ => format!("Étape {page} sur {steps}"),
    }
}

/// Pas à pas de la recette ouverte ; `guided` repasse à faux pour revenir à la fiche.
#[component]
pub fn Guide(data: Data, guided: RwSignal<bool>) -> impl IntoView {
    keep_awake();
    let asked = RwSignal::new(0_usize);
    let steps = Memo::new(move |_| {
        data.recipe
            .value
            .with(|recipe| recipe.as_ref().map_or(0, |recipe| recipe.steps.len()))
    });
    let page = Memo::new(move |_| clamp_page(asked.get(), steps.get()));
    // Nouvelle page : le titre prend le focus, lu à voix haute et ramené en haut de l'écran.
    let heading = NodeRef::<H3>::new();
    Effect::new(move |_| {
        page.track();
        if let Some(heading) = heading.get() {
            let _ = heading.focus();
        }
    });
    let title = move || {
        data.recipe
            .value
            .with(|recipe| recipe.as_ref().map(|recipe| recipe.title.clone()))
    };
    let content = move || {
        let page = page.get();
        data.recipe.value.with(|recipe| {
            let recipe = recipe.as_ref()?;
            Some(match page.checked_sub(1) {
                None => view! {
                    <ul class="ings">
                        {recipe.ingredients.iter().cloned().map(ingredient).collect_view()}
                    </ul>
                }
                .into_any(),
                Some(at) => {
                    let step = recipe.steps.get(at)?.clone();
                    view! { <div class="step">{step_body(step)}</div> }.into_any()
                }
            })
        })
    };
    let last = Memo::new(move |_| page.get() == steps.get());
    view! {
        <section class="guide" aria-label="Recette pas à pas">
            <div class="toolbar">
                <button class="btn" type="button" on:click=move |_| guided.set(false)>
                    "← Quitter"
                </button>
                <h2>{title}</h2>
            </div>
            <h3 node_ref=heading tabindex="-1">{move || page_label(page.get(), steps.get())}</h3>
            <div class="page">{content}</div>
            <div class="moves">
                <button
                    class="btn"
                    type="button"
                    disabled=move || page.get() == 0
                    on:click=move |_| asked.set(page.get_untracked().saturating_sub(1))
                >
                    "Précédent"
                </button>
                {move || {
                    if last.get() {
                        view! { <CookButton data done=move || guided.set(false) /> }.into_any()
                    } else {
                        view! {
                            <button
                                class="btn primary"
                                type="button"
                                on:click=move |_| asked.set(page.get_untracked() + 1)
                            >
                                "Suivant"
                            </button>
                        }
                            .into_any()
                    }
                }}
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_stays_within_the_recipe() {
        assert_eq!(clamp_page(0, 3), 0);
        assert_eq!(clamp_page(3, 3), 3);
        assert_eq!(clamp_page(9, 3), 3);
        assert_eq!(clamp_page(2, 0), 0);
    }

    #[test]
    fn ingredients_come_first_then_numbered_steps() {
        assert_eq!(page_label(0, 8), "Ingrédients");
        assert_eq!(page_label(3, 8), "Étape 3 sur 8");
    }
}
