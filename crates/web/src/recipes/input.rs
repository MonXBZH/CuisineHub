//! Formulaire de recette mis en forme de requête (`RecipeInput`), et l'inverse pour le
//! préremplir. Le serveur valide tout le reste (longueurs, parts, quantités des produits connus).

use cuisine_api::{IngredientInput, NewProduct, ProductView, RecipeInput};

use crate::stock::{check_amount, find_product, new_product};

/// Une ligne d'ingrédient telle que saisie. Produit renseigné : ingrédient suivi ; sinon
/// libellé seul (non suivi).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowValues {
    /// Nom du produit suivi.
    pub product: String,
    /// Quantité pour les parts de la recette.
    pub amount: String,
    /// Libellé (seul : non suivi ; avec un produit : texte affiché).
    pub label: String,
    /// Unité d'un produit à créer (`g`, `ml`, `pc`).
    pub unit: String,
    /// Rayon d'un produit à créer.
    pub aisle: String,
}

/// Le formulaire entier, tel que saisi.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormValues {
    /// Titre.
    pub title: String,
    /// Parts.
    pub servings: String,
    /// Durée en minutes (vide : 0).
    pub minutes: String,
    /// Étapes, une par ligne.
    pub steps: String,
    /// Ingrédients.
    pub rows: Vec<RowValues>,
}

/// Recette prête à envoyer, sauf les produits encore inconnus : `(rang de l'ingrédient, produit
/// à créer)`, dont l'identifiant reste à placer dans `input.ingredients[rang].product`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// Requête, produits à créer laissés à `None`.
    pub input: RecipeInput,
    /// Produits à créer avant l'envoi.
    pub to_create: Vec<(usize, NewProduct)>,
}

/// Lit le formulaire ; refus : message à montrer, rien n'est écrit.
pub fn read_recipe(form: &FormValues, products: &[ProductView]) -> Result<Draft, String> {
    let servings = form
        .servings
        .trim()
        .parse()
        .map_err(|_| "Parts : saisis un nombre entier.".to_owned())?;
    let minutes = match form.minutes.trim() {
        "" => 0,
        text => text
            .parse()
            .map_err(|_| "Durée : saisis un nombre de minutes.".to_owned())?,
    };
    let mut ingredients = Vec::new();
    let mut to_create = Vec::new();
    for row in &form.rows {
        let Some((ingredient, new)) = read_row(row, products)? else {
            continue;
        };
        if let Some(new) = new {
            to_create.push((ingredients.len(), new));
        }
        ingredients.push(ingredient);
    }
    Ok(Draft {
        input: RecipeInput {
            title: form.title.trim().to_owned(),
            servings,
            minutes,
            ingredients,
            steps: form
                .steps
                .lines()
                .map(str::trim)
                .filter(|step| !step.is_empty())
                .map(str::to_owned)
                .collect(),
        },
        to_create,
    })
}

/// Ligne lue : `None` si vide ; avec le produit à créer s'il est inconnu (quantité vérifiée
/// dans son unité, pour ne pas créer un produit inutilisable).
fn read_row(
    row: &RowValues,
    products: &[ProductView],
) -> Result<Option<(IngredientInput, Option<NewProduct>)>, String> {
    let (name, amount, label) = (row.product.trim(), row.amount.trim(), row.label.trim());
    let label = (!label.is_empty()).then(|| label.to_owned());
    if name.is_empty() {
        return match (amount.is_empty(), label) {
            (false, _) => Err(format!(
                "« {amount} » : choisis le produit suivi, ou écris la quantité dans le libellé."
            )),
            (true, None) => Ok(None),
            (true, label) => Ok(Some((
                IngredientInput {
                    label,
                    ..IngredientInput::default()
                },
                None,
            ))),
        };
    }
    if amount.is_empty() {
        return Err(format!("{name} : indique la quantité."));
    }
    let known = find_product(products, name);
    let new = if known.is_some() {
        None
    } else {
        let new = new_product(name, &row.unit, &row.aisle, "");
        check_amount(amount, new.unit).map_err(|err| format!("{name} : {err}"))?;
        Some(new)
    };
    let ingredient = IngredientInput {
        label,
        product: known,
        amount: Some(amount.to_owned()),
    };
    Ok(Some((ingredient, new)))
}

/// Formulaire prérempli par la saisie enregistrée (`GET /api/recipes/{id}/input`).
pub fn form_values(input: &RecipeInput, products: &[ProductView]) -> FormValues {
    let rows = input
        .ingredients
        .iter()
        .map(|ingredient| RowValues {
            // Produit absent du catalogue lu : nom vide, la ligne sera refusée à l'envoi.
            product: ingredient
                .product
                .as_ref()
                .and_then(|id| products.iter().find(|p| &p.id == id))
                .map_or_default(|p| p.name.clone()),
            amount: ingredient.amount.clone().unwrap_or_default(),
            label: ingredient.label.clone().unwrap_or_default(),
            ..RowValues::default()
        })
        .collect();
    FormValues {
        title: input.title.clone(),
        servings: input.servings.to_string(),
        minutes: input.minutes.to_string(),
        steps: input.steps.join("\n"),
        rows,
    }
}

#[cfg(test)]
mod tests {
    use cuisine_api::{ProductId, Unit};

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

    fn row(product: &str, amount: &str, label: &str) -> RowValues {
        RowValues {
            product: product.to_owned(),
            amount: amount.to_owned(),
            label: label.to_owned(),
            unit: "g".to_owned(),
            aisle: String::new(),
        }
    }

    fn gratin() -> FormValues {
        FormValues {
            title: "  Gratin ".to_owned(),
            servings: " 6 ".to_owned(),
            minutes: "60".to_owned(),
            steps: "Éplucher.\n\n  Cuire 1 h.  \n".to_owned(),
            rows: vec![
                row("pommes de terre", " 600 g ", ""),
                row("", "", ""),
                row("  ", "", " 1 pincée de sel "),
            ],
        }
    }

    #[test]
    fn form_becomes_the_recipe_input() {
        let draft = read_recipe(&gratin(), &[potatoes()]).expect("lisible");
        assert_eq!(
            draft,
            Draft {
                input: RecipeInput {
                    title: "Gratin".to_owned(),
                    servings: 6,
                    minutes: 60,
                    ingredients: vec![
                        IngredientInput {
                            label: None,
                            product: Some(ProductId::new("p-1")),
                            amount: Some("600 g".to_owned()),
                        },
                        IngredientInput {
                            label: Some("1 pincée de sel".to_owned()),
                            product: None,
                            amount: None,
                        },
                    ],
                    steps: vec!["Éplucher.".to_owned(), "Cuire 1 h.".to_owned()],
                },
                to_create: vec![],
            }
        );
    }

    #[test]
    fn empty_duration_is_zero_and_bad_numbers_are_refused() {
        let mut form = gratin();
        form.minutes = " ".to_owned();
        assert_eq!(
            read_recipe(&form, &[potatoes()])
                .expect("lisible")
                .input
                .minutes,
            0
        );
        form.minutes = "une heure".to_owned();
        assert_eq!(
            read_recipe(&form, &[potatoes()]),
            Err("Durée : saisis un nombre de minutes.".to_owned())
        );
        let mut form = gratin();
        form.servings = "six".to_owned();
        assert_eq!(
            read_recipe(&form, &[potatoes()]),
            Err("Parts : saisis un nombre entier.".to_owned())
        );
    }

    #[test]
    fn an_unknown_product_is_created_only_with_a_readable_amount() {
        let mut form = gratin();
        form.rows = vec![RowValues {
            unit: "ml".to_owned(),
            aisle: "Crèmerie".to_owned(),
            ..row(" Crème ", "20 cl", "crème épaisse")
        }];
        let draft = read_recipe(&form, &[potatoes()]).expect("lisible");
        assert_eq!(
            draft.input.ingredients,
            [IngredientInput {
                label: Some("crème épaisse".to_owned()),
                product: None,
                amount: Some("20 cl".to_owned()),
            }]
        );
        assert_eq!(
            draft.to_create,
            [(0, new_product("Crème", "ml", "Crèmerie", ""))]
        );
        form.rows[0].amount = "200 g".to_owned();
        assert_eq!(
            read_recipe(&form, &[potatoes()]),
            Err(
                "Crème : Unité incompatible : ce produit se compte en millilitres (ml, cl, L)."
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_tracked_row_needs_both_product_and_amount() {
        let mut form = gratin();
        form.rows = vec![row("Pommes de terre", " ", "")];
        assert_eq!(
            read_recipe(&form, &[potatoes()]),
            Err("Pommes de terre : indique la quantité.".to_owned())
        );
        form.rows = vec![row("", "600 g", "patates")];
        assert_eq!(
            read_recipe(&form, &[potatoes()]),
            Err(
                "« 600 g » : choisis le produit suivi, ou écris la quantité dans le libellé."
                    .to_owned()
            )
        );
    }

    #[test]
    fn saved_input_prefills_the_form_and_reads_back_unchanged() {
        let draft = read_recipe(&gratin(), &[potatoes()]).expect("lisible");
        let form = form_values(&draft.input, &[potatoes()]);
        assert_eq!(form.title, "Gratin");
        assert_eq!(form.servings, "6");
        assert_eq!(form.steps, "Éplucher.\nCuire 1 h.");
        assert_eq!(form.rows[0].product, "Pommes de terre");
        assert_eq!(form.rows[1].label, "1 pincée de sel");
        assert_eq!(read_recipe(&form, &[potatoes()]), Ok(draft));
    }
}
