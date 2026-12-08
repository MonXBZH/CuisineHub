//! Liste de courses persistante : besoins en attente, minimums et stock.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::catalog::{AISLES, Catalog};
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
    let products: BTreeSet<&ProductId> = pending
        .iter()
        .map(|n| &n.product)
        .chain(minimums.keys())
        .collect();
    let mut entries: Vec<((usize, String), ListEntry)> = products
        .into_iter()
        .filter_map(|id| {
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
            if to_buy.is_zero() {
                return None;
            }
            let product = catalog.get(id);
            let pack = product.map_or(Qty::units(1), |p| p.pack);
            let packs = to_buy.packs(pack);
            let buy_qty = pack_times(pack, packs);
            let key = product.map_or((AISLES.len() + 1, id.as_str().to_owned()), |p| {
                let aisle = AISLES.iter().position(|a| *a == p.category);
                (aisle.unwrap_or(AISLES.len()), normalize(&p.name))
            });
            Some((
                key,
                ListEntry {
                    product: id.clone(),
                    to_buy,
                    packs,
                    buy_qty,
                    have,
                    minimum,
                    needs,
                },
            ))
        })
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
}
