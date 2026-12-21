//! Liste de courses persistante : besoins en attente, minimums et stock.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::catalog::{AISLES, Catalog, Product};
use crate::ids::{ProductId, RecipeId};
use crate::quantity::Qty;
use crate::stock::Stock;
use crate::text::normalize;

/// D'où vient un besoin en attente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NeedSource {
    /// Une recette ajoutée à la liste.
    Recipe {
        /// Recette concernée.
        recipe: RecipeId,
        /// Titre au moment de l'ajout.
        title: String,
        /// Nombre de parts voulues.
        servings: NonZeroU32,
    },
    /// Une ligne saisie à la main.
    Manual,
}

/// Besoin en attente d'achat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingNeed {
    /// Produit voulu.
    pub product: ProductId,
    /// Quantité voulue.
    pub qty: Qty,
    /// Origine du besoin.
    pub source: NeedSource,
}

/// Ligne de la liste de courses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    /// Produit à acheter.
    pub product: ProductId,
    /// Quantité manquante.
    pub to_buy: Qty,
    /// Nombre de conditionnements à prendre.
    pub packs: u64,
    /// Quantité réellement achetée (`packs` × conditionnement).
    pub buy_qty: Qty,
    /// Stock actuel.
    pub have: Qty,
    /// Minimum voulu en stock, s'il y en a un.
    pub minimum: Option<Qty>,
    /// Besoins en attente de ce produit, dans l'ordre reçu.
    pub needs: Vec<PendingNeed>,
    /// Réglage à la main déjà compté dans `to_buy`, en centièmes signés (voir
    /// [`ListEntry::adjusted`]).
    pub adjust: i64,
}

impl ListEntry {
    /// La ligne avec le réglage à la main `delta` (centièmes signés) : `to_buy + delta`, jamais
    /// sous `min(to_buy, pas)` ; conditionnements recalculés. `product` : sa fiche, si connue.
    #[must_use]
    pub fn adjusted(self, delta: i64, product: Option<&Product>) -> Self {
        let step = product.map_or(Qty::units(1), |p| p.step);
        let to_buy = shifted(self.to_buy, delta, step);
        let pack = product.map_or(Qty::units(1), |p| p.pack);
        let packs = to_buy.packs(pack);
        Self {
            adjust: signed(to_buy) - signed(self.to_buy),
            buy_qty: pack_times(pack, packs),
            packs,
            to_buy,
            ..self
        }
    }
}

/// Nouveau réglage après un −/+ d'un `step` sur une ligne qui demande `computed` sans réglage
/// et `delta` avec : le résultat retombe sur un multiple du pas, jamais sous `min(computed, pas)`.
#[must_use]
pub fn adjust_step(computed: Qty, delta: i64, step: Qty, up: bool) -> i64 {
    let step = if step.is_zero() { Qty::units(1) } else { step };
    let current = shifted(computed, delta, step).hundredths();
    let s = step.hundredths();
    let next = if up {
        (current / s).saturating_add(1).saturating_mul(s)
    } else {
        current.div_ceil(s).saturating_sub(1).saturating_mul(s)
    };
    let next = Qty::from_hundredths(next).max(computed.min(step));
    signed(next) - signed(computed)
}

/// `base + delta` borné à `[min(base, floor), Qty::MAX]`.
fn shifted(base: Qty, delta: i64, floor: Qty) -> Qty {
    let raw = i128::from(base.hundredths()) + i128::from(delta);
    let raw = u64::try_from(raw.max(0)).unwrap_or(u64::MAX);
    Qty::from_hundredths(raw).max(base.min(floor))
}

fn signed(qty: Qty) -> i64 {
    i64::try_from(qty.hundredths()).unwrap_or(i64::MAX)
}

/// Liste de courses : `to_buy = max(0, Σ recettes + minimum − stock) + Σ manuels`.
///
/// Une entrée seulement si `to_buy > 0`, triée par rayon (ordre de [`AISLES`]) puis par nom ;
/// un produit absent du catalogue (conditionnement : une unité) passe en dernier.
#[must_use]
pub fn shopping_list(
    stock: &Stock,
    catalog: &Catalog,
    minimums: &BTreeMap<ProductId, Qty>,
    pending: &[PendingNeed],
) -> Vec<ListEntry> {
    shopping_list_adjusted(stock, catalog, minimums, pending, &BTreeMap::new())
}

/// [`shopping_list`] avec les réglages au −/+ (`adjust` : centièmes signés par produit, voir
/// [`ListEntry::adjusted`]) : un réglage positif met à la liste un produit que le stock couvre.
#[must_use]
pub fn shopping_list_adjusted(
    stock: &Stock,
    catalog: &Catalog,
    minimums: &BTreeMap<ProductId, Qty>,
    pending: &[PendingNeed],
    adjust: &BTreeMap<ProductId, i64>,
) -> Vec<ListEntry> {
    let products: BTreeSet<&ProductId> = pending
        .iter()
        .map(|n| &n.product)
        .chain(minimums.keys())
        .chain(adjust.keys())
        .collect();
    let mut entries: Vec<((usize, String), ListEntry)> = products
        .into_iter()
        .map(|id| {
            let needs: Vec<PendingNeed> = pending
                .iter()
                .filter(|n| &n.product == id)
                .cloned()
                .collect();
            let sum = |manual: bool| -> Qty {
                needs
                    .iter()
                    .filter(|n| matches!(n.source, NeedSource::Manual) == manual)
                    .map(|n| n.qty)
                    .sum()
            };
            let minimum = minimums.get(id).copied();
            let have = stock.qty(id);
            let wanted = sum(false) + minimum.unwrap_or(Qty::ZERO);
            let to_buy = wanted.saturating_sub(have) + sum(true);
            let product = catalog.get(id);
            let pack = product.map_or(Qty::units(1), |p| p.pack);
            let packs = to_buy.packs(pack);
            let buy_qty = pack_times(pack, packs);
            let delta = adjust.get(id).copied().unwrap_or(0);
            let key = product.map_or((AISLES.len() + 1, id.as_str().to_owned()), |p| {
                let aisle = AISLES.iter().position(|a| *a == p.category);
                (aisle.unwrap_or(AISLES.len()), normalize(&p.name))
            });
            (
                key,
                ListEntry {
                    product: id.clone(),
                    to_buy,
                    packs,
                    buy_qty,
                    have,
                    minimum,
                    needs,
                    adjust: 0,
                }
                .adjusted(delta, product),
            )
        })
        .filter(|(_, entry)| !entry.to_buy.is_zero())
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.into_iter().map(|(_, e)| e).collect()
}

/// `pack × count`, borné à [`Qty::MAX`] ; un conditionnement nul compte comme une unité (voir
/// [`Qty::packs`]).
fn pack_times(pack: Qty, count: u64) -> Qty {
    let pack = if pack.is_zero() { Qty::units(1) } else { pack };
    Qty::from_hundredths(pack.hundredths().saturating_mul(count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Product;
    use crate::quantity::Unit;
    use crate::stock::StockEntry;

    fn id(s: &str) -> ProductId {
        ProductId::new(s)
    }

    fn product(name: &str, unit: Unit, category: &str, pack: Qty) -> Product {
        Product {
            name: name.to_owned(),
            unit,
            category: category.to_owned(),
            pack,
            shelf_days: None,
            step: Qty::units(1),
            each: None,
            tags: Vec::new(),
        }
    }

    fn catalog() -> Catalog {
        Catalog::from_iter([
            (
                id("lait"),
                product("Lait", Unit::Ml, "Crèmerie", Qty::units(1000)),
            ),
            (
                id("pomme"),
                product("Pomme", Unit::G, "Fruits et légumes", Qty::units(1000)),
            ),
            (
                id("eponge"),
                product("Éponge", Unit::Pc, "Hygiène et entretien", Qty::units(1)),
            ),
        ])
    }

    fn stock_of(items: &[(&str, Qty)]) -> Stock {
        items
            .iter()
            .map(|(p, qty)| {
                (
                    id(p),
                    StockEntry {
                        qty: *qty,
                        expires: None,
                    },
                )
            })
            .collect()
    }

    fn recipe_need(product: &str, qty: Qty) -> PendingNeed {
        PendingNeed {
            product: id(product),
            qty,
            source: NeedSource::Recipe {
                recipe: RecipeId::new("crepes"),
                title: "Crêpes".to_owned(),
                servings: NonZeroU32::new(4).expect("non nul"),
            },
        }
    }

    fn manual(product: &str, qty: Qty) -> PendingNeed {
        PendingNeed {
            product: id(product),
            qty,
            source: NeedSource::Manual,
        }
    }

    fn minimum_lait() -> BTreeMap<ProductId, Qty> {
        BTreeMap::from([(id("lait"), Qty::units(2000))])
    }

    #[test]
    fn spec_example_stock_minimum_and_recipe() {
        let list = shopping_list(
            &stock_of(&[("lait", Qty::units(1000))]),
            &catalog(),
            &minimum_lait(),
            &[recipe_need("lait", Qty::units(1000))],
        );
        assert_eq!(list.len(), 1);
        let e = &list[0];
        assert_eq!(e.to_buy, Qty::units(2000));
        assert_eq!(e.packs, 2);
        assert_eq!(e.buy_qty, Qty::units(2000));
        assert_eq!(e.have, Qty::units(1000));
        assert_eq!(e.minimum, Some(Qty::units(2000)));
        assert_eq!(e.needs.len(), 1);
    }

    #[test]
    fn recipe_above_minimum_rounds_up_packs() {
        let list = shopping_list(
            &stock_of(&[("lait", Qty::units(1000))]),
            &catalog(),
            &minimum_lait(),
            &[recipe_need("lait", Qty::units(1500))],
        );
        assert_eq!(list[0].to_buy, Qty::units(2500));
        assert_eq!(list[0].packs, 3);
        assert_eq!(list[0].buy_qty, Qty::units(3000));
    }

    #[test]
    fn manual_need_without_minimum_and_stock_does_not_cover_it() {
        let list = shopping_list(
            &stock_of(&[("eponge", Qty::units(5))]),
            &catalog(),
            &BTreeMap::new(),
            &[manual("eponge", Qty::units(2))],
        );
        assert_eq!(list[0].to_buy, Qty::units(2));
        assert_eq!(list[0].packs, 2);
    }

    #[test]
    fn enough_stock_and_nothing_manual_gives_no_entry() {
        let list = shopping_list(
            &stock_of(&[("lait", Qty::units(3000))]),
            &catalog(),
            &minimum_lait(),
            &[recipe_need("lait", Qty::units(1000))],
        );
        assert_eq!(list.len(), 0);
    }

    #[test]
    fn minimum_alone_produces_entry_when_stock_is_low() {
        let list = shopping_list(&Stock::default(), &catalog(), &minimum_lait(), &[]);
        assert_eq!(list[0].to_buy, Qty::units(2000));
        assert_eq!(list[0].needs.len(), 0);
    }

    #[test]
    fn same_recipe_lines_are_summed_in_input_order() {
        let list = shopping_list(
            &Stock::default(),
            &catalog(),
            &BTreeMap::new(),
            &[
                recipe_need("lait", Qty::units(300)),
                manual("lait", Qty::units(100)),
                recipe_need("lait", Qty::units(400)),
            ],
        );
        assert_eq!(list[0].to_buy, Qty::units(800));
        assert_eq!(list[0].needs.len(), 3);
        assert_eq!(list[0].needs[1].source, NeedSource::Manual);
    }

    #[test]
    fn sorted_by_aisle_then_name_with_unknown_products_last() {
        let list = shopping_list(
            &Stock::default(),
            &catalog(),
            &BTreeMap::new(),
            &[
                manual("inconnu", Qty::units(1)),
                manual("eponge", Qty::units(1)),
                manual("lait", Qty::units(1)),
                manual("pomme", Qty::units(1)),
            ],
        );
        let order: Vec<&str> = list.iter().map(|e| e.product.as_str()).collect();
        assert_eq!(order, ["pomme", "lait", "eponge", "inconnu"]);
        assert_eq!(list[3].packs, 1);
        assert_eq!(list[3].buy_qty, Qty::units(1));
    }

    #[test]
    fn recipe_needs_are_summed_before_subtracting_stock() {
        let list = shopping_list(
            &stock_of(&[("lait", Qty::units(500))]),
            &catalog(),
            &BTreeMap::new(),
            &[
                recipe_need("lait", Qty::units(300)),
                recipe_need("lait", Qty::units(400)),
            ],
        );
        assert_eq!(list[0].to_buy, Qty::units(200));
    }

    #[test]
    fn minimum_only_product_below_minimum_gives_entry_and_at_minimum_none() {
        let low = shopping_list(
            &stock_of(&[("lait", Qty::units(500))]),
            &catalog(),
            &minimum_lait(),
            &[],
        );
        assert_eq!(low.len(), 1);
        assert_eq!(low[0].to_buy, Qty::units(1500));
        let ok = shopping_list(
            &stock_of(&[("lait", Qty::units(2000))]),
            &catalog(),
            &minimum_lait(),
            &[],
        );
        assert_eq!(ok.len(), 0);
    }

    #[test]
    fn same_aisle_sorts_by_accent_insensitive_name_and_odd_category_goes_after_aisles() {
        let mut catalog = catalog();
        catalog.insert(
            id("zeste"),
            product("Zeste", Unit::G, "Hygiène et entretien", Qty::units(1)),
        );
        catalog.insert(
            id("eponge"),
            product("Éponge", Unit::Pc, "Hygiène et entretien", Qty::units(1)),
        );
        catalog.insert(
            id("truc"),
            product("Truc", Unit::Pc, "Rayon inventé", Qty::units(1)),
        );
        let list = shopping_list(
            &Stock::default(),
            &catalog,
            &BTreeMap::new(),
            &[
                manual("truc", Qty::units(1)),
                manual("zeste", Qty::units(1)),
                manual("eponge", Qty::units(1)),
                manual("lait", Qty::units(1)),
            ],
        );
        let order: Vec<&str> = list.iter().map(|e| e.product.as_str()).collect();
        assert_eq!(order, ["lait", "eponge", "zeste", "truc"]);
    }

    #[test]
    fn a_hand_adjustment_moves_the_line_by_steps_and_recounts_packs() {
        let butter = Product {
            step: Qty::units(100),
            ..product("Beurre", Unit::G, "Crèmerie", Qty::units(250))
        };
        let catalog = Catalog::from_iter([(id("beurre"), butter.clone())]);
        let line = |delta: i64| {
            shopping_list(
                &Stock::default(),
                &catalog,
                &BTreeMap::new(),
                &[recipe_need("beurre", Qty::units(200))],
            )
            .remove(0)
            .adjusted(delta, Some(&butter))
        };
        let up = adjust_step(Qty::units(200), 0, butter.step, true);
        assert_eq!(up, 10_000, "200 g → 300 g");
        let e = line(up);
        assert_eq!(
            (e.to_buy, e.packs, e.buy_qty, e.adjust),
            (Qty::units(300), 2, Qty::units(500), 10_000)
        );

        let down = adjust_step(Qty::units(200), 0, butter.step, false);
        assert_eq!(line(down).to_buy, Qty::units(100), "200 g → 100 g");
        let floor = adjust_step(Qty::units(200), down, butter.step, false);
        assert_eq!(line(floor).to_buy, Qty::units(100), "jamais sous un pas");
        assert_eq!(
            line(-1_000_000).to_buy,
            Qty::units(100),
            "réglage trop bas borné"
        );
        assert_eq!(line(0).adjust, 0);
    }

    #[test]
    fn steps_land_on_multiples_and_a_small_need_stays_reachable() {
        let step = Qty::units(100);
        assert_eq!(
            adjust_step(Qty::units(250), 0, step, true),
            5_000,
            "250 → 300"
        );
        assert_eq!(
            adjust_step(Qty::units(250), 0, step, false),
            -5_000,
            "250 → 200"
        );
        assert_eq!(
            adjust_step(Qty::units(50), 0, step, false),
            0,
            "50 g reste 50 g"
        );
        assert_eq!(
            adjust_step(Qty::units(50), 0, step, true),
            5_000,
            "50 → 100"
        );
        assert_eq!(
            adjust_step(Qty::units(2), 0, Qty::ZERO, true),
            100,
            "pas nul : une unité"
        );
    }

    #[test]
    fn a_positive_adjustment_puts_a_covered_product_on_the_list() {
        let stock = stock_of(&[("lait", Qty::units(5000))]);
        let needs = [recipe_need("lait", Qty::units(1000))];
        assert_eq!(
            shopping_list(&stock, &catalog(), &BTreeMap::new(), &needs),
            []
        );
        let more = BTreeMap::from([(id("lait"), 100_000)]);
        let list = shopping_list_adjusted(&stock, &catalog(), &BTreeMap::new(), &needs, &more);
        assert_eq!(
            (list[0].to_buy, list[0].packs, list[0].adjust),
            (Qty::units(1000), 1, 100_000)
        );
        let less = BTreeMap::from([(id("lait"), -100_000)]);
        assert_eq!(
            shopping_list_adjusted(&stock, &catalog(), &BTreeMap::new(), &needs, &less),
            []
        );
    }
}
