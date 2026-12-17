//! Règles pures du scan : contrôle des codes-barres, contenance et rayon d'après Open Food Facts.

use thiserror::Error;

use crate::catalog::AISLES;
use crate::quantity::{Qty, Unit};
use crate::receipt::qty_from_label;

/// Code-barres valide, normalisé : EAN-13 (13 chiffres) ou EAN-8 (8 chiffres).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Barcode(String);

/// Code-barres refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BarcodeError {
    /// Pas des chiffres, mauvaise longueur ou mauvais chiffre de contrôle.
    #[error("Code-barres invalide.")]
    Invalid,
}

/// Contrôle GS1 : chiffres pondérés 3, 1, 3… depuis la droite, le dernier étant le contrôle.
fn check_digit_ok(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .skip(1)
        .enumerate()
        .map(|(i, d)| u32::from(*d) * if i % 2 == 0 { 3 } else { 1 })
        .sum();
    let expected = (10 - sum % 10) % 10;
    digits.last().is_some_and(|d| u32::from(*d) == expected)
}

/// Chiffres de `raw` (espaces autour ignorés), `None` si autre chose que des chiffres ASCII.
fn digits_of(raw: &str) -> Option<Vec<u8>> {
    let raw = raw.trim();
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(raw.bytes().map(|b| b - b'0').collect())
}

fn to_text(digits: &[u8]) -> String {
    digits.iter().map(|d| char::from(b'0' + d)).collect()
}

impl Barcode {
    /// Lit un EAN-8, un UPC-A (12 chiffres, devient EAN-13) ou un EAN-13.
    ///
    /// # Errors
    /// [`BarcodeError::Invalid`] si la saisie n'est pas un de ces codes avec un contrôle exact.
    pub fn parse(raw: &str) -> Result<Self, BarcodeError> {
        let mut digits = digits_of(raw).ok_or(BarcodeError::Invalid)?;
        if !matches!(digits.len(), 8 | 12 | 13) || !check_digit_ok(&digits) {
            return Err(BarcodeError::Invalid);
        }
        if digits.len() == 12 {
            digits.insert(0, 0);
        }
        Ok(Self(to_text(&digits)))
    }

    /// Lit un UPC-E (8 chiffres : système 0 ou 1, 6 chiffres, contrôle) et le développe en EAN-13.
    ///
    /// # Errors
    /// [`BarcodeError::Invalid`] si le code n'est pas un UPC-E dont le contrôle tient une fois développé.
    pub fn from_upc_e(raw: &str) -> Result<Self, BarcodeError> {
        let digits = digits_of(raw).ok_or(BarcodeError::Invalid)?;
        let [system @ (0 | 1), d1, d2, d3, d4, d5, d6, check] = digits[..] else {
            return Err(BarcodeError::Invalid);
        };
        let body: Vec<u8> = match d6 {
            0..=2 => vec![d1, d2, d6, 0, 0, 0, 0, d3, d4, d5],
            3 => vec![d1, d2, d3, 0, 0, 0, 0, 0, d4, d5],
            4 => vec![d1, d2, d3, d4, 0, 0, 0, 0, 0, d5],
            _ => vec![d1, d2, d3, d4, d5, 0, 0, 0, 0, d6],
        };
        let mut upc_a = vec![system];
        upc_a.extend(body);
        upc_a.push(check);
        if !check_digit_ok(&upc_a) {
            return Err(BarcodeError::Invalid);
        }
        upc_a.insert(0, 0);
        Ok(Self(to_text(&upc_a)))
    }

    /// Le code normalisé.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Contenance d'un paquet lue dans « 500 g », « 6 x 1 L »… ; réutilise le lecteur des tickets.
#[must_use]
pub fn pack_from_text(text: &str) -> Option<(Unit, Qty)> {
    [Unit::G, Unit::Ml, Unit::Pc]
        .into_iter()
        .find_map(|unit| qty_from_label(text, unit).map(|qty| (unit, qty)))
}

/// Catégories Open Food Facts → rayons (toujours des éléments de [`AISLES`]).
const CATEGORY_AISLES: &[(&str, &str)] = &[
    ("en:dairies", "Crèmerie"),
    ("en:cheeses", "Crèmerie"),
    ("en:yogurts", "Crèmerie"),
    ("en:eggs", "Crèmerie"),
    ("en:meats", "Viandes et poissons"),
    ("en:fishes", "Viandes et poissons"),
    ("en:seafood", "Viandes et poissons"),
    ("en:fruits", "Fruits et légumes"),
    ("en:vegetables", "Fruits et légumes"),
    ("en:fresh-vegetables", "Fruits et légumes"),
    ("en:breads", "Boulangerie"),
    ("en:viennoiseries", "Boulangerie"),
    ("en:frozen-foods", "Surgelés"),
    ("en:beverages", "Boissons"),
    ("en:waters", "Boissons"),
    ("en:pet-food", "Animaux"),
    ("en:cereals-and-potatoes", "Épicerie"),
    ("en:pastas", "Épicerie"),
    ("en:rices", "Épicerie"),
    ("en:sugars", "Épicerie"),
    ("en:breakfasts", "Épicerie"),
    ("en:snacks", "Épicerie"),
    ("en:condiments", "Épicerie"),
    ("en:canned-foods", "Épicerie"),
];

/// Rayon du premier tag reconnu, dans l'ordre des catégories ; sinon « Autre ».
#[must_use]
pub fn aisle_for(categories: &[String]) -> &'static str {
    categories
        .iter()
        .find_map(|tag| CATEGORY_AISLES.iter().find(|(known, _)| known == tag))
        .map_or(AISLES[AISLES.len() - 1], |(_, aisle)| aisle)
}

/// Pré-remplissage d'une fiche produit.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// Unité de base lue dans la contenance.
    pub unit: Option<Unit>,
    /// Contenance d'un paquet.
    pub pack: Option<Qty>,
    /// Rayon proposé.
    pub aisle: &'static str,
}

/// Suggestion d'après la contenance (« 500 g ») et les catégories Open Food Facts.
#[must_use]
pub fn suggest(quantity: Option<&str>, categories: &[String]) -> Suggestion {
    let (unit, pack) = quantity.and_then(pack_from_text).unzip();
    Suggestion {
        unit,
        pack,
        aisle: aisle_for(categories),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::is_aisle;

    #[test]
    fn ean13_with_good_check_digit_is_kept() {
        assert_eq!(
            Barcode::parse(" 3017620422003 ").unwrap().as_str(),
            "3017620422003"
        );
    }
    #[test]
    fn ean13_with_bad_check_digit_is_refused() {
        assert_eq!(Barcode::parse("3017620422004"), Err(BarcodeError::Invalid));
    }
    #[test]
    fn ean8_stays_on_8_digits() {
        assert_eq!(Barcode::parse("96385074").unwrap().as_str(), "96385074");
    }
    #[test]
    fn upc_a_becomes_ean13_with_leading_zero() {
        assert_eq!(
            Barcode::parse("036000291452").unwrap().as_str(),
            "0036000291452"
        );
    }
    #[test]
    fn upc_e_expands_to_ean13() {
        assert_eq!(
            Barcode::from_upc_e("01234565").unwrap().as_str(),
            "0012345000065"
        );
    }
    #[test]
    fn upc_e_refuses_bad_input() {
        for raw in ["01234566", "21234565", "0123456", "0123456a"] {
            assert!(Barcode::from_upc_e(raw).is_err(), "{raw}");
        }
    }
    #[test]
    fn letters_wrong_lengths_and_empty_are_refused() {
        for raw in ["", "abc", "123", "30176204220031", "3017620422OO3"] {
            assert!(Barcode::parse(raw).is_err(), "{raw}");
        }
    }
    #[test]
    fn pack_from_text_reads_common_forms() {
        let cases = [
            ("500 g", Unit::G, 500),
            ("1 kg", Unit::G, 1000),
            ("1 L", Unit::Ml, 1000),
            ("75 cl", Unit::Ml, 750),
            ("250 ml", Unit::Ml, 250),
            ("6 x 1 L", Unit::Ml, 6000),
            ("4 x 125 g", Unit::G, 500),
            ("x12", Unit::Pc, 12),
        ];
        for (text, unit, units) in cases {
            assert_eq!(
                pack_from_text(text),
                Some((unit, Qty::units(units))),
                "{text}"
            );
        }
        assert_eq!(pack_from_text("format familial"), None);
    }
    fn tags(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| (*s).to_owned()).collect()
    }
    #[test]
    fn aisle_for_takes_first_known_category() {
        assert_eq!(
            aisle_for(&tags(&["en:unknown-thing", "en:dairies"])),
            "Crèmerie"
        );
        assert_eq!(aisle_for(&tags(&["en:frozen-foods"])), "Surgelés");
        assert_eq!(aisle_for(&tags(&["en:beverages"])), "Boissons");
        assert_eq!(aisle_for(&tags(&["en:unknown-thing"])), "Autre");
        assert_eq!(aisle_for(&[]), "Autre");
    }
    #[test]
    fn every_aisle_for_answer_is_an_aisle() {
        for (tag, aisle) in CATEGORY_AISLES {
            assert!(is_aisle(aisle), "{tag} -> {aisle}");
            assert_eq!(aisle_for(&tags(&[tag])), *aisle);
        }
        assert!(is_aisle(aisle_for(&[])));
    }
    #[test]
    fn suggest_combines_pack_and_aisle() {
        let s = suggest(Some("6 x 1 L"), &tags(&["en:waters"]));
        assert_eq!(
            (s.unit, s.pack, s.aisle),
            (Some(Unit::Ml), Some(Qty::units(6000)), "Boissons")
        );
        let none = suggest(None, &[]);
        assert_eq!((none.unit, none.pack, none.aisle), (None, None, "Autre"));
    }
}
