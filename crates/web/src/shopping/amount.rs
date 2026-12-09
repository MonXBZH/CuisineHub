//! Quantité réellement prise, réglée au −/+ du détail : elle part de l'achat par défaut et
//! avance d'un conditionnement (d'une unité sans conditionnement lisible).

use cuisine_api::{ProductView, ToBuy, Unit};
use cuisine_core::{Qty, amount_for};

/// Réglage de la quantité prise pour un produit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buying {
    /// Unité du produit.
    pub unit: Unit,
    /// Achat par défaut (`packs` conditionnements).
    pub start: Qty,
    /// Pas du −/+.
    pub step: Qty,
}

impl Buying {
    /// Réglage pour `item`, si son produit est connu.
    pub fn new(item: &ToBuy, product: &ProductView) -> Self {
        let unit = product.unit;
        let pack = amount_for(&product.pack, unit).ok();
        let packs = u32::try_from(item.packs).unwrap_or(u32::MAX);
        let step = pack.unwrap_or(Qty::units(1));
        let start = pack
            .map(|pack| pack.times(packs))
            .or_else(|| amount_for(&item.buy_text, unit).ok())
            .filter(|start| !start.is_zero())
            .unwrap_or(step);
        Self { unit, start, step }
    }

    /// Quantité suivante : un pas de plus ou de moins, jamais sous un pas ni au-delà de `Qty::MAX`.
    pub fn next(self, current: Qty, up: bool) -> Qty {
        if up {
            current + self.step
        } else {
            current.saturating_sub(self.step).max(self.step)
        }
    }

    /// Quantité à envoyer avec « Pris » : aucune si c'est l'achat par défaut (le serveur le
    /// connaît exactement), sinon la quantité exacte dans l'unité du produit.
    pub fn request(self, current: Qty) -> Option<String> {
        (current != self.start).then(|| exact_text(current))
    }
}

/// Nombre exact dans l'unité de base (« 1500,25 ») : `amount_for` le relit sans arrondi.
fn exact_text(qty: Qty) -> String {
    let (units, hundredths) = (qty.hundredths() / 100, qty.hundredths() % 100);
    match hundredths {
        0 => units.to_string(),
        h if h % 10 == 0 => format!("{units},{}", h / 10),
        h => format!("{units},{h:02}"),
    }
}

#[cfg(test)]
mod tests {
    use cuisine_api::ProductId;

    use super::*;

    fn product(unit: Unit, pack: &str) -> ProductView {
        ProductView {
            id: ProductId::new("p-1"),
            name: "Lait".to_owned(),
            unit,
            aisle: "Crèmerie".to_owned(),
            pack: pack.to_owned(),
            step: "100 ml".to_owned(),
            shelf_days: None,
            each: None,
            minimum: None,
        }
    }

    fn to_buy(packs: u64, buy_text: &str) -> ToBuy {
        ToBuy {
            product: ProductId::new("p-1"),
            name: "Lait".to_owned(),
            qty_text: buy_text.to_owned(),
            packs,
            buy_text: buy_text.to_owned(),
            detail: vec![],
        }
    }

    fn units(n: u64) -> Qty {
        Qty::units(n)
    }

    #[test]
    fn starts_at_the_packs_to_buy_and_steps_by_one_pack() {
        let buying = Buying::new(&to_buy(2, "2 L"), &product(Unit::Ml, "1 L"));
        assert_eq!(buying.start, units(2000));
        assert_eq!(buying.step, units(1000));
        assert_eq!(buying.next(buying.start, true), units(3000));
        assert_eq!(buying.next(buying.start, false), units(1000));
    }

    #[test]
    fn start_is_exact_even_when_the_shown_text_is_rounded() {
        // 5 × 250 g s'affiche « 1,3 kg » : on repart des conditionnements, pas du texte.
        let butter = Buying::new(&to_buy(5, "1,3 kg"), &product(Unit::G, "250 g"));
        assert_eq!(butter.start, units(1250));
    }

    #[test]
    fn never_goes_below_one_step_nor_above_the_maximum() {
        let buying = Buying::new(&to_buy(1, "1 L"), &product(Unit::Ml, "1 L"));
        assert_eq!(buying.next(units(1000), false), units(1000));
        assert_eq!(buying.next(Qty::MAX, true), Qty::MAX);
    }

    #[test]
    fn unreadable_pack_steps_by_one_unit_from_the_server_amount() {
        let buying = Buying::new(&to_buy(2, "2 L"), &product(Unit::Ml, "?"));
        assert_eq!(buying.start, units(2000));
        assert_eq!(buying.step, units(1));
        assert_eq!(buying.next(units(2000), true), units(2001));
        let eggs = Buying::new(&to_buy(1, "6"), &product(Unit::Pc, ""));
        assert_eq!(eggs.step, units(1));
        assert_eq!(eggs.next(units(6), false), units(5));
    }

    #[test]
    fn default_amount_is_left_to_the_server_and_others_sent_exactly() {
        let buying = Buying::new(&to_buy(5, "1,3 kg"), &product(Unit::G, "250 g"));
        assert_eq!(buying.request(buying.start), None);
        let more = buying.next(buying.start, true);
        let sent = buying.request(more).expect("quantité réglée");
        assert_eq!(sent, "1500");
        assert_eq!(amount_for(&sent, Unit::G), Ok(more));
        let odd = Qty::from_hundredths(150_025);
        let sent = buying.request(odd).expect("quantité réglée");
        assert_eq!(amount_for(&sent, Unit::G), Ok(odd));
        assert_eq!(sent, "1500,25");
        assert_eq!(
            buying.request(Qty::from_hundredths(150)),
            Some("1,5".to_owned())
        );
    }
}
