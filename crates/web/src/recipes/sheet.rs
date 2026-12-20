//! Fiche d'une recette : parts −/+ (le serveur recalcule), ingrédients, étapes, actions.

use cuisine_api::{
    Availability, CookRequest, Cooked, IngredientView, RecipeAdded, RecipeId, RecipeInput,
    RecipeShopping, StepView, Topic,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::Editing;
use super::guide::Guide;
use super::toast::show_toast;
use crate::api;
use crate::data::Data;

/// Une cuisson change le stock (donc la faisabilité) et ce qui reste à acheter.
pub const COOK_TOPICS: &[Topic] = &[Topic::Stock, Topic::Shopping];

/// Parts permises par le serveur.
const SERVINGS: std::ops::RangeInclusive<i64> = 1..=100;

/// Parts du sélecteur, ramenées dans 1..=100.
pub fn clamp_servings(value: i64) -> u32 {
    let clamped = value.clamp(*SERVINGS.start(), *SERVINGS.end());
    u32::try_from(clamped).unwrap_or(1)
}

/// « 1 part », « 6 parts » (comme le serveur libelle les lignes de courses).
#[must_use]
pub fn parts_label(servings: u32) -> String {
    format!("{servings} part{}", if servings > 1 { "s" } else { "" })
}

/// Durée lisible d'un coup d'œil : « 45 min », « 1 h 30 », « 24 h ». Les recettes importées à
/// long repos se comptent en heures, et « 1440 min » ne se lit pas.
pub fn duration_label(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, rest) => format!("{rest} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, rest) => format!("{hours} h {rest:02}"),
    }
}

/// Badge de faisabilité : classe CSS, texte.
pub fn badge(availability: Availability) -> (&'static str, String) {
    match availability {
        Availability::Ready => ("ok", "Faisable".to_owned()),
        Availability::Probable { unverified } => (
            "ok",
            format!("Probablement faisable ({unverified} à vérifier)"),
        ),
        Availability::Missing { count: 1 } => ("warn", "Il manque 1 produit".to_owned()),
        Availability::Missing { count } => ("warn", format!("Il manque {count} produits")),
        Availability::Untracked => ("", "Non suivie".to_owned()),
    }
}

/// Parts choisies pour la recette ouverte (suivi réactif).
fn servings(data: Data) -> u32 {
    data.open.with(|open| open.as_ref().map_or(1, |(_, n)| *n))
}

/// Début d'une action sur la recette ouverte, une à la fois : la recette et ses parts.
fn begin(data: Data, busy: RwSignal<bool>) -> Option<(RecipeId, u32)> {
    if busy.get_untracked() {
        return None;
    }
    let open = data.open.get_untracked()?;
    busy.set(true);
    Some(open)
}

/// Recette ouverte : sa fiche, ou son pas à pas une fois lancée.
#[component]
pub fn RecipeSheet(data: Data, editing: RwSignal<Option<Editing>>) -> impl IntoView {
    let guided = RwSignal::new(false);
    move || {
        if guided.get() {
            view! { <Guide data guided /> }.into_any()
        } else {
            view! { <Sheet data editing guided /> }.into_any()
        }
    }
}

/// Fiche de la recette ouverte.
#[component]
fn Sheet(data: Data, editing: RwSignal<Option<Editing>>, guided: RwSignal<bool>) -> impl IntoView {
    let title = move || {
        data.recipe
            .value
            .with(|recipe| recipe.as_ref().map(|r| r.title.clone()))
            .unwrap_or_else(|| "Chargement…".to_owned())
    };
    let meta = move || {
        data.recipe
            .value
            .with(|recipe| recipe.as_ref().map(|r| (badge(r.availability), r.minutes)))
            .map(|((class, text), minutes)| {
                view! {
                    <p class="meta">
                        <span class=format!("tag {class}")>{text}</span>
                        {(minutes > 0).then(|| duration_label(minutes))}
                    </p>
                }
            })
    };
    // La source se lit juste sous le titre : c'est une mention obligatoire, pas une note de bas
    // de fiche.
    let source = move || {
        data.recipe.value.with(|recipe| {
            recipe
                .as_ref()
                .and_then(|recipe| recipe.source.clone())
                .map(|source| {
                    let link = source.url.map(|url| {
                        view! {
                            <a href=url target="_blank" rel="noreferrer noopener">
                                "Voir la fiche d'origine"
                            </a>
                        }
                    });
                    view! { <p class="source">{source.note} " " {link}</p> }
                })
        })
    };
    let has_steps = Memo::new(move |_| {
        data.recipe.value.with(|recipe| {
            recipe
                .as_ref()
                .is_some_and(|recipe| !recipe.steps.is_empty())
        })
    });
    let launch = move || {
        has_steps.get().then(|| {
            view! {
                <button class="btn primary launch" type="button" on:click=move |_| guided.set(true)>
                    "Lancer la recette"
                </button>
            }
        })
    };
    let body = move || {
        data.recipe.value.get().map(|recipe| {
            view! {
                <h3>"Ingrédients"</h3>
                <ul class="ings">{recipe.ingredients.into_iter().map(ingredient).collect_view()}</ul>
                <h3>"Étapes"</h3>
                <ol class="steps">{recipe.steps.into_iter().map(|item| view! { <li>{step_body(item)}</li> }).collect_view()}</ol>
            }
        })
    };
    view! {
        <div class="toolbar">
            <button class="btn" type="button" on:click=move |_| data.open.set(None)>
                "← Recettes"
            </button>
            <h2>{title}</h2>
        </div>
        {meta}
        {source}
        <Stepper data />
        {launch}
        {body}
        <div class="actions">
            <CookActions data />
            <ManageActions data editing />
        </div>
    }
}

/// Sélecteur de parts : chaque changement relit la recette sur le serveur.
///
/// Les conditions de `disabled` tiennent dans des accolades : un « > » nu dans un attribut de
/// `view!` referme la balise, et tout ce qui suit (y compris le `on:click`) devient du texte.
#[component]
fn Stepper(data: Data) -> impl IntoView {
    let step = move |delta: i64| {
        if let Some((id, n)) = data.open.get_untracked() {
            let next = clamp_servings(i64::from(n) + delta);
            if next != n {
                data.show_recipe(id, next);
            }
        }
    };
    view! {
        <div class="servings">
            <button
                class="btn round"
                type="button"
                aria-label="Une part de moins"
                disabled={move || i64::from(servings(data)) <= *SERVINGS.start()}
                on:click=move |_| step(-1)
            >
                "−"
            </button>
            <span class="n" aria-live="polite">
                {move || parts_label(servings(data))}
            </span>
            <button
                class="btn round"
                type="button"
                aria-label="Une part de plus"
                disabled={move || i64::from(servings(data)) >= *SERVINGS.end()}
                on:click=move |_| step(1)
            >
                "+"
            </button>
        </div>
    }
}

/// « Ajouter aux courses pour N parts » et « J'ai cuisiné (N parts) ».
#[component]
fn CookActions(data: Data) -> impl IntoView {
    let busy = RwSignal::new(false);
    let added = RwSignal::new(None::<String>);
    // D'autres parts : « Ajouté aux courses pour N parts » ne vaut plus.
    Effect::new(move |previous: Option<u32>| {
        let now = servings(data);
        if previous.is_some_and(|previous| previous != now) {
            added.set(None);
        }
        now
    });
    let shop = move |_| {
        let Some((id, servings)) = begin(data, busy) else {
            return;
        };
        added.set(None);
        data.act_with(
            api::post::<RecipeAdded>(
                format!("/recipes/{id}/shopping"),
                RecipeShopping { servings },
            ),
            &[Topic::Shopping],
            move |done| {
                busy.set(false);
                added.set(done.map(|done| added_text(done.added, servings)));
            },
        );
    };
    view! {
        <button class="btn" type="button" disabled=move || busy.get() on:click=shop>
            {move || format!("Ajouter aux courses pour {}", parts_label(servings(data)))}
        </button>
        <CookButton data done=|| () />
        {move || {
            added
                .get()
                .map(|text| view! { <p class="hint" role="status">{text}</p> })
        }}
    }
}

/// « J'ai cuisiné (N parts) » : retire les ingrédients du stock, annulable, puis `done`.
#[component]
pub fn CookButton(data: Data, done: impl Fn() + Copy + 'static) -> impl IntoView {
    let busy = RwSignal::new(false);
    let cook = move |_| {
        let Some((id, servings)) = begin(data, busy) else {
            return;
        };
        data.act_with(
            api::post::<Cooked>(format!("/recipes/{id}/cook"), CookRequest { servings }),
            COOK_TOPICS,
            move |cooked| {
                busy.set(false);
                if let Some(cooked) = cooked {
                    show_toast(data, cooked);
                    done();
                }
            },
        );
    };
    view! {
        <button class="btn primary" type="button" disabled=move || busy.get() on:click=cook>
            {move || format!("J'ai cuisiné ({})", parts_label(servings(data)))}
        </button>
    }
}

/// Réponse à « Ajouter aux courses » : `added` lignes ajoutées pour `servings` parts.
fn added_text(added: u32, servings: u32) -> String {
    if added == 0 {
        "Rien à ajouter.".to_owned()
    } else {
        format!("Ajouté aux courses pour {}.", parts_label(servings))
    }
}

/// « Modifier » (saisie enregistrée relue) et « Supprimer » (confirmé).
#[component]
fn ManageActions(data: Data, editing: RwSignal<Option<Editing>>) -> impl IntoView {
    let busy = RwSignal::new(false);
    let confirm = RwSignal::new(false);
    let edit = move |_| {
        let Some((id, _)) = begin(data, busy) else {
            return;
        };
        data.feedback.message.set(None);
        spawn_local(async move {
            let input = api::get::<RecipeInput>(&format!("/recipes/{id}/input")).await;
            busy.set(false);
            if let Some(input) = data.feedback.check(input) {
                editing.set(Some(Editing::Edit(id, input)));
            }
        });
    };
    let delete = move |_| {
        let Some((id, _)) = begin(data, busy) else {
            return;
        };
        data.act_with(
            api::delete(format!("/recipes/{id}")),
            &[Topic::Recipes, Topic::Shopping],
            move |done| {
                busy.set(false);
                confirm.set(false);
                if done.is_some() {
                    data.open.set(None);
                }
            },
        );
    };
    let remove = move || {
        if confirm.get() {
            view! {
                <button class="btn danger" type="button" disabled=move || busy.get() on:click=delete>
                    "Confirmer la suppression"
                </button>
                <button class="btn" type="button" on:click=move |_| confirm.set(false)>
                    "Garder"
                </button>
            }
            .into_any()
        } else {
            view! {
                <button class="btn" type="button" on:click=move |_| confirm.set(true)>
                    "Supprimer"
                </button>
            }
            .into_any()
        }
    };
    // Une recette importée ne se modifie pas : la saisie ne sait pas dire un réglage du robot,
    // et la resynchro écraserait la modification au passage suivant.
    let change = move || {
        data.recipe
            .value
            .with(|recipe| recipe.as_ref().is_some_and(|recipe| recipe.editable))
            .then(|| {
                view! {
                    <button class="btn" type="button" disabled=move || busy.get() on:click=edit>
                        "Modifier"
                    </button>
                }
            })
    };
    view! {
        {change}
        {remove}
    }
}

/// Étape : la consigne, le réglage du robot et ce qu'il faut en penser. Un réglage importé
/// d'une fiche n'a été vérifié par personne : il est marqué, et ce qui sort des règles connues
/// de la machine est dit.
pub fn step_body(item: StepView) -> impl IntoView {
    let StepView {
        text,
        machine,
        review,
        warnings,
    } = item;
    let machine = machine.map(|label| {
        view! {
            <p class="machine">
                <span class="prog">{label}</span>
                {review.then(|| view! { <span class="tag warn">"à vérifier"</span> })}
            </p>
        }
    });
    let warnings =
        (!warnings.is_empty()).then(|| view! { <p class="caution">{warnings.join(" · ")}</p> });
    view! {
        {(!text.is_empty()).then_some(text)}
        {machine}
        {warnings}
    }
}

/// Ligne d'ingrédient : texte, quantité, ce qui manque ou ce qu'il y a en stock.
pub fn ingredient(item: IngredientView) -> impl IntoView {
    let status = match (item.missing_text, item.have_text) {
        (Some(missing), _) => Some(
            view! { <span class="tag warn">{format!("il manque {missing}")}</span> }.into_any(),
        ),
        (None, Some(have)) => {
            Some(view! { <span class="dim">{format!("en stock : {have}")}</span> }.into_any())
        }
        (None, None) => None,
    };
    view! {
        <li class="ing">
            <span class="name">{item.text}</span>
            <span class="st">{item.qty_text}</span>
            {status}
        </li>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_nothing_says_so() {
        assert_eq!(added_text(0, 4), "Rien à ajouter.");
        assert_eq!(added_text(2, 4), "Ajouté aux courses pour 4 parts.");
        assert_eq!(added_text(2, 1), "Ajouté aux courses pour 1 part.");
    }

    #[test]
    fn a_long_rest_reads_in_hours() {
        assert_eq!(duration_label(45), "45 min");
        assert_eq!(duration_label(60), "1 h");
        assert_eq!(duration_label(90), "1 h 30");
        assert_eq!(duration_label(65), "1 h 05");
        assert_eq!(duration_label(1440), "24 h");
    }

    #[test]
    fn one_serving_stays_singular() {
        assert_eq!(parts_label(1), "1 part");
        assert_eq!(parts_label(2), "2 parts");
        assert_eq!(parts_label(100), "100 parts");
    }

    #[test]
    fn stepper_stays_within_one_to_a_hundred() {
        assert_eq!(clamp_servings(0), 1);
        assert_eq!(clamp_servings(-5), 1);
        assert_eq!(clamp_servings(1), 1);
        assert_eq!(clamp_servings(7), 7);
        assert_eq!(clamp_servings(100), 100);
        assert_eq!(clamp_servings(101), 100);
        assert_eq!(clamp_servings(i64::MAX), 100);
    }

    #[test]
    fn badge_says_what_the_stock_allows() {
        assert_eq!(badge(Availability::Ready), ("ok", "Faisable".to_owned()));
        assert_eq!(
            badge(Availability::Probable { unverified: 2 }),
            ("ok", "Probablement faisable (2 à vérifier)".to_owned())
        );
        assert_eq!(
            badge(Availability::Missing { count: 1 }),
            ("warn", "Il manque 1 produit".to_owned())
        );
        assert_eq!(
            badge(Availability::Missing { count: 3 }),
            ("warn", "Il manque 3 produits".to_owned())
        );
        assert_eq!(
            badge(Availability::Untracked),
            ("", "Non suivie".to_owned())
        );
    }
}
