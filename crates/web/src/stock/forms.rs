//! Saisies de l'onglet Stock mises en forme de requête : le serveur valide tout le reste.

use chrono::{NaiveDate, ParseError};
use cuisine_api::{NewProduct, ProductPatch, ProductView, Unit};
use cuisine_core::amount_for;

/// Format d'un champ `<input type="date">`.
const DATE_INPUT: &str = "%Y-%m-%d";

/// Unités proposées à la création d'un produit : valeur du formulaire, libellé.
pub const UNITS: [(&str, &str); 3] = [
    ("g", "Grammes (g, kg)"),
    ("ml", "Millilitres (ml, L)"),
    ("pc", "Pièces"),
];

/// Produit à créer ; minimum vide : aucun, les autres réglages prennent les défauts du serveur.
pub fn new_product(name: &str, unit: &str, aisle: &str, minimum: &str) -> NewProduct {
    let minimum = minimum.trim();
    NewProduct {
        name: name.trim().to_owned(),
        unit: match unit {
            "ml" => Unit::Ml,
            "pc" => Unit::Pc,
            _ => Unit::G,
        },
        aisle: aisle.to_owned(),
        pack: None,
        step: None,
        shelf_days: None,
        each: None,
        minimum: (!minimum.is_empty()).then(|| minimum.to_owned()),
    }
}

/// Champs de la fiche « Produit », tels que saisis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProductFields {
    /// Nom.
    pub name: String,
    /// Rayon.
    pub aisle: String,
    /// Conditionnement (« 250 g »).
    pub pack: String,
    /// Pas des −/+.
    pub step: String,
    /// Conservation en jours ; vide : inconnue.
    pub shelf_days: String,
    /// Minimum à garder ; vide : aucun.
    pub minimum: String,
}

impl ProductFields {
    /// Champs préremplis avec le produit tel que le serveur l'affiche.
    pub fn of(product: &ProductView) -> Self {
        Self {
            name: product.name.clone(),
            aisle: product.aisle.clone(),
            pack: product.pack.clone(),
            step: product.step.clone(),
            shelf_days: product.shelf_days.map_or_default(|d| d.to_string()),
            minimum: product.minimum.clone().unwrap_or_default(),
        }
    }
}

/// `PATCH /api/products/{id}` : seuls les champs changés partent (un texte affiché arrondi,
/// « 1,3 kg » pour 1 250 g, renvoyé tel quel changerait le produit) ; un champ facultatif vidé
/// est retiré. Le serveur juge le reste.
pub fn product_patch(
    current: &ProductView,
    fields: &ProductFields,
) -> Result<ProductPatch, String> {
    let before = ProductFields::of(current);
    let changed = |now: &str, was: &str| {
        let now = now.trim();
        (now != was).then(|| now.to_owned())
    };
    let optional = |text: String| (!text.is_empty()).then_some(text);
    let shelf_days = changed(&fields.shelf_days, &before.shelf_days)
        .map(|days| {
            optional(days)
                .map(|days| days.parse::<u32>())
                .transpose()
                .map_err(|_| "La conservation se compte en jours (ex. 7).".to_owned())
        })
        .transpose()?;
    Ok(ProductPatch {
        name: changed(&fields.name, &before.name),
        aisle: changed(&fields.aisle, &before.aisle),
        pack: changed(&fields.pack, &before.pack),
        step: changed(&fields.step, &before.step),
        shelf_days,
        each: None,
        minimum: changed(&fields.minimum, &before.minimum).map(optional),
    })
}

/// Quantité lisible dans l'unité d'un produit pas encore créé, lue comme le serveur la lira
/// (`amount_for`) : un refus ici évite de créer un produit qui resterait à zéro. Le serveur
/// reste seul juge de l'ajout.
pub fn check_amount(amount: &str, unit: Unit) -> Result<(), String> {
    amount_for(amount, unit)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Péremption saisie dans un champ date (`AAAA-MM-JJ`) ; champ vidé : `None`.
pub fn expiry_from_input(value: &str) -> Result<Option<NaiveDate>, ParseError> {
    if value.is_empty() {
        return Ok(None);
    }
    NaiveDate::parse_from_str(value, DATE_INPUT).map(Some)
}

/// Valeur d'un champ date pour une péremption.
pub fn expiry_to_input(date: Option<NaiveDate>) -> String {
    date.map_or_default(|date| date.format(DATE_INPUT).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_product_trims_and_leaves_defaults_to_the_server() {
        let product = new_product("  Pommes de terre ", "g", "Fruits et légumes", "  ");
        assert_eq!(
            product,
            NewProduct {
                name: "Pommes de terre".to_owned(),
                unit: Unit::G,
                aisle: "Fruits et légumes".to_owned(),
                pack: None,
                step: None,
                shelf_days: None,
                each: None,
                minimum: None,
            }
        );
        let milk = new_product("Lait", "ml", "Crèmerie", " 2 L ");
        assert_eq!(milk.unit, Unit::Ml);
        assert_eq!(milk.minimum.as_deref(), Some("2 L"));
        assert_eq!(new_product("Œufs", "pc", "Crèmerie", "").unit, Unit::Pc);
    }

    #[test]
    fn every_offered_unit_maps_to_its_own_unit() {
        let units: Vec<_> = UNITS
            .iter()
            .map(|(value, _)| new_product("x", value, "Autre", "").unit)
            .collect();
        assert_eq!(units, [Unit::G, Unit::Ml, Unit::Pc]);
    }

    #[test]
    fn amount_is_checked_in_the_new_product_unit_before_creating_it() {
        assert_eq!(check_amount("2 kg", Unit::G), Ok(()));
        assert_eq!(check_amount("1,5", Unit::Ml), Ok(()));
        assert_eq!(check_amount("6", Unit::Pc), Ok(()));
        assert_eq!(
            check_amount("2 L", Unit::G),
            Err("Unité incompatible : ce produit se compte en grammes (g, kg).".to_owned())
        );
        assert_eq!(
            check_amount("", Unit::G),
            Err("Saisissez une quantité.".to_owned())
        );
        assert_eq!(
            check_amount("0 kg", Unit::G),
            Err("La quantité doit être supérieure à zéro.".to_owned())
        );
    }

    fn butter() -> ProductView {
        ProductView {
            id: cuisine_api::ProductId::new("p-1"),
            name: "Beurre".to_owned(),
            unit: Unit::G,
            aisle: "Crèmerie".to_owned(),
            pack: "1 kg".to_owned(),
            pack_qty: cuisine_api::Qty::units(1000),
            step: "100 g".to_owned(),
            shelf_days: Some(30),
            each: None,
            minimum: None,
        }
    }

    #[test]
    fn untouched_fields_are_not_sent() {
        let butter = butter();
        let fields = ProductFields::of(&butter);
        assert_eq!(fields.pack, "1 kg");
        assert_eq!(fields.shelf_days, "30");
        assert_eq!(fields.minimum, "");
        assert_eq!(product_patch(&butter, &fields), Ok(ProductPatch::default()));
    }

    #[test]
    fn changed_fields_are_sent_trimmed_and_emptied_ones_removed() {
        let butter = butter();
        let fields = ProductFields {
            name: " Beurre doux ".to_owned(),
            aisle: "Épicerie".to_owned(),
            pack: " 250 g ".to_owned(),
            step: "100 g".to_owned(),
            shelf_days: " ".to_owned(),
            minimum: "500 g".to_owned(),
        };
        assert_eq!(
            product_patch(&butter, &fields),
            Ok(ProductPatch {
                name: Some("Beurre doux".to_owned()),
                aisle: Some("Épicerie".to_owned()),
                pack: Some("250 g".to_owned()),
                step: None,
                shelf_days: Some(None),
                each: None,
                minimum: Some(Some("500 g".to_owned())),
            })
        );
        let mut with_minimum = butter;
        with_minimum.minimum = Some("500 g".to_owned());
        let cleared = ProductFields {
            minimum: String::new(),
            shelf_days: "7".to_owned(),
            ..ProductFields::of(&with_minimum)
        };
        let patch = product_patch(&with_minimum, &cleared).expect("lisible");
        assert_eq!(patch.minimum, Some(None));
        assert_eq!(patch.shelf_days, Some(Some(7)));
    }

    #[test]
    fn unreadable_shelf_days_are_refused_before_sending() {
        let fields = ProductFields {
            shelf_days: "une semaine".to_owned(),
            ..ProductFields::of(&butter())
        };
        assert_eq!(
            product_patch(&butter(), &fields),
            Err("La conservation se compte en jours (ex. 7).".to_owned())
        );
    }

    #[test]
    fn expiry_input_round_trips_and_clears() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).expect("date");
        assert_eq!(expiry_from_input("2026-12-14"), Ok(Some(date)));
        assert_eq!(expiry_to_input(Some(date)), "2026-12-14");
        assert_eq!(expiry_from_input(""), Ok(None));
        assert_eq!(expiry_to_input(None), "");
        assert!(expiry_from_input("14/12").is_err());
    }
}
