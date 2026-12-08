//! Portage de `tools/lidl.check.mjs` : conversion d'une fiche de l'API monsieur-cuisine.com
//! (fiche synthétique, pas une vraie recette Lidl).

mod common;

use common::{Demo, q};
use cuisine_core::lidl::{ConvertError, RecipeResponse, convert, match_ingredient, to_base};
use cuisine_core::{Ingredient, MachineIssue, ProductId, Program, Unit, check_machine};

const FICHE: &str = r#"{ "data": { "recipe": {
  "id": 42, "name": " Velouté test ", "duration": 30, "lastUpdated": "2026-11-01",
  "deviceTypes": ["MC3.0"], "defaultServingSizeId": 7,
  "servingSizes": [{ "id": 7, "amount": 4, "ingredients": [
    { "order": 1, "amount": "500", "unit": "g", "name": "pommes de terre" },
    { "order": 0, "amount": "1", "unit": "", "name": "oignon" },
    { "order": 2, "amount": "2", "unit": "", "name": "gousses d'ail" },
    { "order": 3, "amount": "20", "unit": "cl", "name": "lait de coco" },
    { "order": 4, "amount": "1", "unit": "pincée", "name": "sel" },
    { "order": 5, "amount": "1/2", "unit": "kg", "name": "farine" },
    { "order": 6, "amount": "100", "unit": "g", "name": "saumon fumé" },
    { "order": 7, "amount": "", "unit": "", "name": "3 citrons non traités (de 100 g)" }
  ], "steps": [
    { "order": 0, "description": "<p>Mettre l’oignon dans le bol.</p>" },
    { "order": 1, "name": "Mode", "deviceSetting": { "mode": "customized", "reverse": false,
      "settings": [{ "order": 0, "time": 5, "speedFloat": 4.5, "temperature": 0 }] } },
    { "order": 2, "name": "Balance", "deviceSetting": { "mode": "scale", "settings": [{ "weight": 30 }] } },
    { "order": 3, "description": "Cuire", "deviceSetting": { "mode": "customized", "reverse": true, "settings": [
      { "order": 0, "time": 600, "speed": 1, "temperature": 100 },
      { "order": 1, "time": 60, "speed": 2, "temperature": 90 } ] } },
    { "order": 4, "name": "Trancheuse-rape", "deviceSetting": { "mode": "food_processor", "settings": [{ "time": 300 }] } },
    { "order": 5, "deviceSetting": { "mode": "turbo", "settings": [{ "time": 2 }] } }
  ] }]
} } }"#;

fn converted() -> cuisine_core::lidl::LidlRecipe {
    let d = Demo::load();
    let response: RecipeResponse = serde_json::from_str(FICHE).expect("fiche valide");
    convert(&response, &d.catalog).expect("fiche convertible")
}

fn ingredient<'a>(ingredients: &'a [Ingredient], label: &str) -> &'a Ingredient {
    ingredients
        .iter()
        .find(|i| i.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("ingrédient « {label} » absent"))
}

fn tracked(ingredients: &[Ingredient], label: &str) -> Option<(String, cuisine_core::Qty)> {
    ingredient(ingredients, label)
        .tracked
        .as_ref()
        .map(|t| (t.product.as_str().to_owned(), t.qty))
}

#[test]
fn converts_recipe_header() {
    let lidl = converted();
    assert_eq!(lidl.recipe.id.as_str(), "lidl-42");
    assert_eq!(lidl.recipe.title, "Velouté test");
    assert_eq!(lidl.recipe.servings.get(), 4);
    assert_eq!((lidl.api_id, lidl.updated.as_str()), (42, "2026-11-01"));
    assert_eq!(lidl.device_types, ["MC3.0"]);
}

#[test]
fn converts_and_matches_ingredients() {
    let r = converted().recipe;
    let ing = &r.ingredients;
    assert_eq!(
        ing[0].label.as_deref(),
        Some("1 oignon"),
        "ordre de la fiche"
    );
    assert_eq!(
        tracked(ing, "500 g pommes de terre"),
        Some(("pdt".into(), q(500)))
    );
    assert_eq!(
        tracked(ing, "1 oignon"),
        Some(("oignon".into(), q(100))),
        "poids moyen"
    );
    assert_eq!(tracked(ing, "2 gousses d'ail"), Some(("ail".into(), q(2))));
    assert_eq!(
        tracked(ing, "20 cl lait de coco"),
        Some(("lait_coco".into(), q(200)))
    );
    assert_eq!(tracked(ing, "1 pincée sel"), None, "pincée : non suivi");
    assert_eq!(tracked(ing, "1/2 kg farine").map(|t| t.1), Some(q(500)));
    assert_eq!(
        tracked(ing, "100 g saumon fumé"),
        None,
        "pas confondu avec les lardons fumés"
    );
    assert_eq!(
        tracked(ing, "3 citrons non traités (de 100 g)"),
        Some(("citron".into(), q(3))),
        "quantité lue dans le nom"
    );
}

#[test]
fn converts_steps_and_attaches_settings() {
    let steps = converted().recipe.steps;
    assert_eq!(steps[0].text, "Mettre l’oignon dans le bol.");
    let m0 = steps[0]
        .machine
        .as_ref()
        .expect("réglage rattaché à l'étape précédente");
    assert_eq!(
        (m0.program, m0.seconds, m0.speed, m0.temperature, m0.reverse),
        (Program::Manuel, 5, 5, 0, false)
    );
    assert!(steps[0].review, "réglage importé à vérifier");

    assert_eq!(
        (steps[1].text.as_str(), steps[1].weigh_grams),
        ("Peser 30 g", Some(30))
    );

    let m2 = steps[2].machine.as_ref().expect("cuisson");
    assert_eq!(
        (steps[2].text.as_str(), m2.temperature, m2.reverse),
        ("Cuire", 100, true)
    );
    let m3 = steps[3].machine.as_ref().expect("2e réglage");
    assert_eq!((steps[3].text.as_str(), m3.temperature), ("", 90));

    assert!(steps[4].text.contains("Trancheuse-râpe"));
    assert_eq!(steps[4].manual.as_deref(), Some("food_processor"));
    assert_eq!(
        steps[5].machine.as_ref().map(|m| m.program),
        Some(Program::Turbo)
    );

    for s in &steps {
        if let Some(m) = &s.machine {
            assert_eq!(check_machine(m), [] as [MachineIssue; 0], "{}", s.text);
        }
    }
}

#[test]
fn imported_recipe_is_private_third_party() {
    let r = converted().recipe;
    assert!(r.provenance.source().is_some(), "source obligatoire");
    assert_eq!(r.visibility, cuisine_core::Visibility::Private);
}

#[test]
fn to_base_converts_amounts() {
    assert_eq!(to_base("2-3", "", Unit::Pc, None), Some(q(2)));
    assert_eq!(to_base("20", "g", Unit::Ml, None), Some(q(20)));
    assert_eq!(to_base("½", "kg", Unit::G, None), Some(q(500)));
    assert_eq!(to_base("", "g", Unit::G, None), None);
}

#[test]
fn match_ingredient_requires_the_head_word() {
    let d = Demo::load();
    assert_eq!(
        match_ingredient("crème fraîche épaisse", &d.catalog),
        Some(ProductId::from("creme"))
    );
    assert_eq!(match_ingredient("saumon fumé", &d.catalog), None);
}

/// « Pomme » et « Pomme de terre » commencent par le même mot : rapprocher « 2 pommes » du
/// second retirerait des pommes de terre du stock, en silence et sans que rien ne le signale.
#[test]
fn a_shared_head_word_does_not_pick_the_wrong_product() {
    let d = Demo::load();
    for name in ["pomme", "pommes", "pommes golden"] {
        assert_eq!(
            match_ingredient(name, &d.catalog),
            Some(ProductId::from("pomme")),
            "{name}"
        );
    }
    for name in ["pomme de terre", "pommes de terre"] {
        assert_eq!(
            match_ingredient(name, &d.catalog),
            Some(ProductId::from("pdt")),
            "{name}"
        );
    }
}

#[test]
fn rejects_recipe_without_name() {
    let d = Demo::load();
    let response: RecipeResponse =
        serde_json::from_str(r#"{ "data": { "recipe": { "id": 1, "name": "  " } } }"#)
            .expect("json");
    assert_eq!(
        convert(&response, &d.catalog).map(|_| ()),
        Err(ConvertError::MissingName)
    );
}

#[test]
fn amount_rounding_to_zero_is_untracked() {
    assert_eq!(to_base("0.004", "g", Unit::G, None), None);
    assert_eq!(
        to_base("1", "", Unit::G, Some(cuisine_core::Qty::ZERO)),
        None
    );
}

#[test]
fn leading_quantity_in_name_ignores_unicode_digits() {
    // Comme en JS : seuls les chiffres ASCII comptent pour la quantité écrite dans le nom.
    let d = Demo::load();
    let response: RecipeResponse = serde_json::from_str(
        r#"{ "data": { "recipe": { "id": 7, "name": "T", "servingSizes": [{ "ingredients": [
            { "amount": "", "unit": "", "name": "٣ citrons" } ] }] } } }"#,
    )
    .expect("json");
    let r = convert(&response, &d.catalog).expect("fiche");
    assert_eq!(r.recipe.ingredients[0].tracked, None);
}
