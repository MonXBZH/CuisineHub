//! Quantité réellement prise, réglée au −/+ du détail : elle part de l'achat par défaut et
//! avance d'un conditionnement exact (`pack_qty`, jamais le texte arrondi ; d'une unité sans
//! conditionnement).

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
        let pack = Some(product.pack_qty).filter(|pack| !pack.is_zero());
        let packs = u32::try_from(item.packs).unwrap_or(u32::MAX);
        let step = pack.unwrap_or(Qty::units(1));
        let start = pack
            .map(|pack| pack.times(packs))
            .filter(|start| !start.is_zero())
            .or_else(|| amount_for(&item.buy_text, unit).ok())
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

    /// Produit au conditionnement exact `pack` (unités de base), affiché arrondi comme le serveur.
    fn product(unit: Unit, pack: u64) -> ProductView {
        let pack = Qty::units(pack);
        ProductView {
            id: ProductId::new("p-1"),
            name: "Lait".to_owned(),
            unit,
            aisle: "Crèmerie".to_owned(),
            pack: pack.display(unit).to_string(),
            pack_qty: pack,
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
        let buying = Buying::new(&to_buy(2, "2 L"), &product(Unit::Ml, 1000));
        assert_eq!(buying.start, units(2000));
        assert_eq!(buying.step, units(1000));
        assert_eq!(buying.next(buying.start, true), units(3000));
        assert_eq!(buying.next(buying.start, false), units(1000));
    }

    #[test]
    fn rounded_pack_text_never_feeds_the_maths() {
        // 1 250 g s'affiche « 1,3 kg » : seul `pack_qty` compte.
        let butter = Buying::new(&to_buy(2, "2,5 kg"), &product(Unit::G, 1250));
        assert_eq!(butter.start, units(2500));
        let more = butter.next(butter.start, true);
        assert_eq!(butter.request(more).as_deref(), Some("3750"));
        let five = Buying::new(&to_buy(5, "6,3 kg"), &product(Unit::G, 1250));
        assert_eq!(five.start, units(6250));
    }

    #[test]
    fn never_goes_below_one_step_nor_above_the_maximum() {
        let buying = Buying::new(&to_buy(1, "1 L"), &product(Unit::Ml, 1000));
        assert_eq!(buying.next(units(1000), false), units(1000));
        assert_eq!(buying.next(Qty::MAX, true), Qty::MAX);
    }

    #[test]
    fn no_pack_steps_by_one_unit_from_the_server_amount() {
        let buying = Buying::new(&to_buy(2, "2 L"), &product(Unit::Ml, 0));
        assert_eq!(buying.start, units(2000));
        assert_eq!(buying.step, units(1));
        assert_eq!(buying.next(units(2000), true), units(2001));
        let eggs = Buying::new(&to_buy(1, "6"), &product(Unit::Pc, 0));
        assert_eq!(eggs.step, units(1));
        assert_eq!(eggs.next(units(6), false), units(5));
    }

    #[test]
    fn zero_packs_fall_back_to_the_server_amount() {
        let buying = Buying::new(&to_buy(0, "2 L"), &product(Unit::Ml, 1000));
        assert_eq!(buying.start, units(2000));
        let nothing = Buying::new(&to_buy(0, "?"), &product(Unit::Ml, 1000));
        assert_eq!(nothing.start, units(1000));
    }

    #[test]
    fn default_amount_is_left_to_the_server_and_others_sent_exactly() {
        let buying = Buying::new(&to_buy(5, "1,3 kg"), &product(Unit::G, 250));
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
