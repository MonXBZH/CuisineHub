//! Quantités en virgule fixe et unités de base.
//!
//! Une [`Qty`] compte des **centièmes** de l'unité de base du produit (g, ml ou pièce) : la
//! maquette arrondissait déjà au centième, et des entiers évitent toute dérive des flottants
//! (0,1 + 0,2 ≠ 0,3) dans les additions de stock.

use std::fmt;
use std::num::NonZeroU32;
use std::ops::{Add, AddAssign};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use thiserror::Error;

/// Centièmes par unité.
const SCALE: u64 = 100;

/// Plus grande quantité acceptée depuis un flottant (en unités), bien en deçà de `u64::MAX`.
const MAX_UNITS: u64 = 1_000_000_000_000;
/// Même borne, en flottant (valeur exacte : 10¹² < 2⁵³).
const MAX_UNITS_F64: f64 = 1e12;
/// Même borne, en centièmes.
const MAX_HUNDREDTHS: u64 = MAX_UNITS * SCALE;

/// Unité de base d'un produit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    /// Grammes.
    G,
    /// Millilitres.
    Ml,
    /// Pièces.
    Pc,
}

/// Quantité positive dans l'unité de base, au centième près.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Qty(u64);

impl Qty {
    /// Quantité nulle.
    pub const ZERO: Self = Self(0);

    /// Plus grande quantité représentable (10¹² unités) : toute opération y est bornée, si bien
    /// qu'une quantité calculée reste toujours relisible depuis JSON ou SQLite.
    pub const MAX: Self = Self(MAX_HUNDREDTHS);

    /// Borne une valeur en centièmes à [`Qty::MAX`].
    const fn clamped(hundredths: u64) -> Self {
        Self(if hundredths > MAX_HUNDREDTHS {
            MAX_HUNDREDTHS
        } else {
            hundredths
        })
    }

    /// Quantité entière (`Qty::units(500)` = 500 g, 500 ml ou 500 pièces).
    #[must_use]
    pub const fn units(n: u64) -> Self {
        Self::clamped(n.saturating_mul(SCALE))
    }

    /// Quantité exprimée en centièmes (`from_hundredths(150)` = 1,5).
    #[must_use]
    pub const fn from_hundredths(hundredths: u64) -> Self {
        Self::clamped(hundredths)
    }

    /// Quantité en centièmes.
    #[must_use]
    pub const fn hundredths(self) -> u64 {
        self.0
    }

    /// Convertit un flottant (arrondi au centième). `None` si négatif, non fini ou démesuré.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "valeur vérifiée finie, positive et bornée juste avant"
    )]
    pub fn from_f64(value: f64) -> Option<Self> {
        if !value.is_finite() || value < 0.0 || value > MAX_UNITS_F64 {
            return None;
        }
        Some(Self((value * 100.0).round() as u64))
    }

    /// Valeur en unités, pour l'affichage et les échanges JSON.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "quantités bornées très en deçà de 2^52"
    )]
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / 100.0
    }

    /// Vrai si la quantité est nulle.
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Soustraction bornée à zéro (un stock ne devient jamais négatif).
    #[must_use]
    pub const fn saturating_sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    /// Multiplie par un nombre d'articles (« 2 × 20 cl »).
    #[must_use]
    pub const fn times(self, count: u32) -> Self {
        Self::clamped(self.0.saturating_mul(count as u64))
    }

    /// Règle de trois `self × num / den`, arrondie au centième le plus proche.
    #[must_use]
    pub fn scale(self, num: u32, den: NonZeroU32) -> Self {
        let num = u128::from(num);
        let den = u128::from(den.get());
        let scaled = (u128::from(self.0) * num * 2 + den) / (den * 2);
        Self::clamped(u64::try_from(scaled).unwrap_or(u64::MAX))
    }

    /// Nombre de conditionnements de taille `pack` pour couvrir `self` (arrondi au-dessus).
    /// Un conditionnement nul compte comme une unité.
    #[must_use]
    pub fn packs(self, pack: Self) -> u64 {
        let pack = if pack.is_zero() { SCALE } else { pack.0 };
        self.0.div_ceil(pack)
    }

    /// Nombre exact dans l'unité de base (« 1500,25 ») : `amount_for` le relit sans arrondi,
    /// contrairement à [`Qty::display`].
    #[must_use]
    pub fn exact_text(self) -> String {
        let (units, hundredths) = (self.0 / SCALE, self.0 % SCALE);
        match hundredths {
            0 => units.to_string(),
            h if h % 10 == 0 => format!("{units},{}", h / 10),
            h => format!("{units},{h:02}"),
        }
    }

    /// Affichage lisible dans l'unité donnée : 1500 g → « 1,5 kg », 250 ml → « 25 cl ».
    #[must_use]
    pub const fn display(self, unit: Unit) -> QtyDisplay {
        QtyDisplay { qty: self, unit }
    }
}

impl Add for Qty {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self::clamped(self.0.saturating_add(rhs.0))
    }
}

impl AddAssign for Qty {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl std::iter::Sum for Qty {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, Add::add)
    }
}

impl Serialize for Qty {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(self.to_f64())
    }
}

impl<'de> Deserialize<'de> for Qty {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(deserializer)?;
        Self::from_f64(value)
            .ok_or_else(|| de::Error::custom(format!("quantité invalide : {value}")))
    }
}

/// Quantité formatée pour l'affichage (voir [`Qty::display`]).
#[derive(Debug, Clone, Copy)]
pub struct QtyDisplay {
    qty: Qty,
    unit: Unit,
}

impl fmt::Display for QtyDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let units = self.qty.0 / SCALE;
        // (diviseur vers l'unité affichée, suffixe)
        let (divisor, suffix) = match self.unit {
            Unit::G if units >= 1000 => (1000, " kg"),
            Unit::G => (1, " g"),
            Unit::Ml if units >= 1000 => (1000, " L"),
            Unit::Ml if units >= 100 => (10, " cl"),
            Unit::Ml => (1, " ml"),
            Unit::Pc => (1, ""),
        };
        // Dixièmes de l'unité affichée, arrondis au plus proche.
        let tenths = (self.qty.0 + 5 * divisor) / (10 * divisor);
        if tenths.is_multiple_of(10) {
            write!(f, "{}{suffix}", tenths / 10)
        } else {
            write!(f, "{},{}{suffix}", tenths / 10, tenths % 10)
        }
    }
}

/// Quantité saisie à la main, ramenée à l'unité de base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amount {
    /// Quantité dans l'unité de base.
    pub qty: Qty,
    /// Unité de base (g, ml ou pièce).
    pub unit: Unit,
}

/// Saisie de quantité refusée.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AmountError {
    /// Rien n'a été saisi.
    #[error("Saisissez une quantité.")]
    Empty,
    /// Le nombre n'est pas lisible.
    #[error("Nombre illisible : écrivez par exemple « 1,5 kg ».")]
    InvalidNumber,
    /// L'unité n'existe pas.
    #[error("Unité inconnue : « {0} ». Unités acceptées : g, kg, ml, cl, L, pièces.")]
    UnknownUnit(String),
    /// La quantité est nulle.
    #[error("La quantité doit être supérieure à zéro.")]
    Zero,
    /// La quantité dépasse [`Qty::MAX`].
    #[error("Quantité trop grande.")]
    TooLarge,
    /// L'unité saisie ne convient pas au produit.
    #[error("Unité incompatible : ce produit se compte en {}.", unit_name(*expected))]
    WrongUnit {
        /// Unité de base du produit.
        expected: Unit,
    },
}

const fn unit_name(unit: Unit) -> &'static str {
    match unit {
        Unit::G => "grammes (g, kg)",
        Unit::Ml => "millilitres (ml, cl, L)",
        Unit::Pc => "pièces",
    }
}

/// Lit « 1,5 kg » : quantité de base et unité si elle est écrite.
fn parse_parts(text: &str) -> Result<(Qty, Option<Unit>), AmountError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AmountError::Empty);
    }
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == ',' || c == '.'))
        .unwrap_or(text.len());
    let (number, suffix) = text.split_at(split);
    let value: f64 = number
        .replace(',', ".")
        .parse()
        .map_err(|_| AmountError::InvalidNumber)?;
    let suffix = suffix.trim().to_lowercase();
    // « 1 000 g », « 1 1/2 » : un chiffre ou une fraction après le nombre n'est pas une unité.
    if suffix.starts_with(|c: char| c.is_ascii_digit() || c == '/') {
        return Err(AmountError::InvalidNumber);
    }
    // (facteur vers l'unité de base, unité)
    let (factor, unit) = match suffix.as_str() {
        "" => (1.0, None),
        "g" => (1.0, Some(Unit::G)),
        "kg" => (1000.0, Some(Unit::G)),
        "ml" => (1.0, Some(Unit::Ml)),
        "cl" => (10.0, Some(Unit::Ml)),
        "l" => (1000.0, Some(Unit::Ml)),
        "pc" | "pcs" | "pièce" | "pièces" | "piece" | "pieces" => (1.0, Some(Unit::Pc)),
        _ => return Err(AmountError::UnknownUnit(suffix)),
    };
    let base = value * factor;
    if base > MAX_UNITS_F64 {
        return Err(AmountError::TooLarge);
    }
    let qty = Qty::from_f64(base).ok_or(AmountError::InvalidNumber)?;
    if qty.is_zero() {
        return Err(AmountError::Zero);
    }
    Ok((qty, unit))
}

/// Lit une quantité saisie (« 1,5 kg », « 25 cl », « 3 pièces ») ; un nombre seul compte en pièces.
///
/// # Errors
/// [`AmountError`] si le texte est vide, illisible, nul, trop grand ou d'unité inconnue.
pub fn parse_amount(text: &str) -> Result<Amount, AmountError> {
    let (qty, unit) = parse_parts(text)?;
    Ok(Amount {
        qty,
        unit: unit.unwrap_or(Unit::Pc),
    })
}

/// Comme [`parse_amount`] pour un produit d'unité `unit` : un nombre seul est lu dans cette unité.
///
/// # Errors
/// [`AmountError::WrongUnit`] si l'unité écrite est d'une autre famille, sinon voir [`parse_amount`].
pub fn amount_for(text: &str, unit: Unit) -> Result<Qty, AmountError> {
    match parse_parts(text)? {
        (qty, None) => Ok(qty),
        (qty, Some(u)) if u == unit => Ok(qty),
        _ => Err(AmountError::WrongUnit { expected: unit }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(text: &str) -> (u64, Unit) {
        let a = parse_amount(text).expect("valide");
        (a.qty.hundredths(), a.unit)
    }

    #[test]
    fn parse_amount_reads_every_form() {
        assert_eq!(amount("2 kg"), (200_000, Unit::G));
        assert_eq!(amount("1,5 kg"), (150_000, Unit::G));
        assert_eq!(amount("1.5kg"), (150_000, Unit::G));
        assert_eq!(amount("500 g"), (50_000, Unit::G));
        assert_eq!(amount("1 L"), (100_000, Unit::Ml));
        assert_eq!(amount("1,5 l"), (150_000, Unit::Ml));
        assert_eq!(amount("25 cl"), (25_000, Unit::Ml));
        assert_eq!(amount("250 ml"), (25_000, Unit::Ml));
        assert_eq!(amount("3"), (300, Unit::Pc));
        assert_eq!(amount("3 pc"), (300, Unit::Pc));
        assert_eq!(amount(" 3 pièces "), (300, Unit::Pc));
    }

    #[test]
    fn parse_amount_rejects_bad_input() {
        assert_eq!(parse_amount(""), Err(AmountError::Empty));
        assert_eq!(parse_amount("  "), Err(AmountError::Empty));
        assert_eq!(parse_amount("abc"), Err(AmountError::InvalidNumber));
        assert_eq!(parse_amount("1.2.3 g"), Err(AmountError::InvalidNumber));
        assert_eq!(parse_amount("-2 g"), Err(AmountError::InvalidNumber));
        assert_eq!(parse_amount("0 g"), Err(AmountError::Zero));
        assert_eq!(parse_amount("0,001 g"), Err(AmountError::Zero));
        assert_eq!(
            parse_amount("2 km"),
            Err(AmountError::UnknownUnit("km".into()))
        );
        assert_eq!(parse_amount("2000000000 kg"), Err(AmountError::TooLarge));
        assert!(AmountError::Zero.to_string().contains("zéro"));
    }

    #[test]
    fn parse_amount_reports_misplaced_digits_as_invalid_number() {
        assert_eq!(parse_amount("1 000 g"), Err(AmountError::InvalidNumber));
        assert_eq!(parse_amount("1 1/2"), Err(AmountError::InvalidNumber));
        assert_eq!(parse_amount("1/2 kg"), Err(AmountError::InvalidNumber));
    }

    #[test]
    fn amount_for_reads_bare_number_in_product_unit() {
        assert_eq!(amount_for("250", Unit::G), Ok(Qty::units(250)));
        assert_eq!(amount_for("2 kg", Unit::G), Ok(Qty::units(2000)));
        assert_eq!(amount_for("3", Unit::Pc), Ok(Qty::units(3)));
        assert_eq!(
            amount_for("2 kg", Unit::Ml),
            Err(AmountError::WrongUnit { expected: Unit::Ml })
        );
        assert_eq!(
            amount_for("3 pc", Unit::G),
            Err(AmountError::WrongUnit { expected: Unit::G })
        );
    }

    fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).expect("non nul")
    }

    #[test]
    fn scale_rounds_to_nearest_hundredth() {
        assert_eq!(Qty::units(3).scale(3, nz(6)), Qty::from_hundredths(150));
        assert_eq!(Qty::units(1).scale(1, nz(3)), Qty::from_hundredths(33));
        assert_eq!(Qty::units(2).scale(1, nz(3)), Qty::from_hundredths(67));
    }

    #[test]
    fn from_f64_rejects_invalid_values() {
        assert_eq!(Qty::from_f64(2.5), Some(Qty::from_hundredths(250)));
        assert_eq!(Qty::from_f64(-1.0), None);
        assert_eq!(Qty::from_f64(f64::NAN), None);
        assert_eq!(Qty::from_f64(f64::INFINITY), None);
    }

    #[test]
    fn arithmetic_is_bounded_and_stays_loadable() {
        assert_eq!(Qty::units(u64::MAX), Qty::MAX);
        assert_eq!(Qty::MAX.times(1000), Qty::MAX);
        assert_eq!(Qty::MAX + Qty::MAX, Qty::MAX);
        assert_eq!(Qty::from_hundredths(u64::MAX), Qty::MAX);
        let json = serde_json::to_string(&Qty::MAX).expect("json");
        assert_eq!(
            serde_json::from_str::<Qty>(&json).expect("relisible"),
            Qty::MAX
        );
        assert_eq!(Qty::MAX.display(Unit::G).to_string(), "1000000000 kg");
    }

    #[test]
    fn subtraction_never_goes_negative() {
        assert_eq!(Qty::units(1).saturating_sub(Qty::units(3)), Qty::ZERO);
    }

    #[test]
    fn packs_round_up() {
        assert_eq!(Qty::units(250).packs(Qty::units(500)), 1);
        assert_eq!(Qty::units(501).packs(Qty::units(500)), 2);
        assert_eq!(Qty::units(1000).packs(Qty::units(500)), 2);
        assert_eq!(Qty::units(3).packs(Qty::ZERO), 3);
    }

    #[test]
    fn display_picks_readable_unit() {
        let show = |n: u64, u: Unit| Qty::units(n).display(u).to_string();
        assert_eq!(show(1500, Unit::G), "1,5 kg");
        assert_eq!(show(800, Unit::G), "800 g");
        assert_eq!(show(2000, Unit::Ml), "2 L");
        assert_eq!(show(250, Unit::Ml), "25 cl");
        assert_eq!(show(50, Unit::Ml), "50 ml");
        assert_eq!(
            Qty::from_hundredths(150).display(Unit::Pc).to_string(),
            "1,5"
        );
    }

    #[test]
    fn exact_text_keeps_every_hundredth_and_reads_back() {
        let exact = |h: u64| Qty::from_hundredths(h).exact_text();
        assert_eq!(exact(125_000), "1250");
        assert_eq!(exact(150), "1,5");
        assert_eq!(exact(150_025), "1500,25");
        assert_eq!(exact(5), "0,05");
        assert_eq!(exact(0), "0");
        for h in [1, 25, 150_025, Qty::MAX.hundredths()] {
            let qty = Qty::from_hundredths(h);
            assert_eq!(amount_for(&qty.exact_text(), Unit::G), Ok(qty));
        }
    }

    #[test]
    fn serde_round_trips_as_decimal_number() {
        let q: Qty = serde_json::from_str("1.5").expect("json");
        assert_eq!(q, Qty::from_hundredths(150));
        assert_eq!(serde_json::to_string(&q).expect("json"), "1.5");
        assert!(serde_json::from_str::<Qty>("-2").is_err());
    }
}
