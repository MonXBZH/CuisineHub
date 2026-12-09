//! Saisies de l'onglet Stock mises en forme de requête : le serveur valide tout le reste.

use chrono::{NaiveDate, ParseError};
use cuisine_api::{NewProduct, Unit};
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
