//! Stock de la cuisine : quantités et dates de péremption.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;
use crate::ids::ProductId;
use crate::quantity::Qty;
use crate::recipe::Recipe;

/// Ce qu'il reste d'un produit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockEntry {
    /// Quantité restante dans l'unité de base du produit.
    pub qty: Qty,
    /// Péremption la plus proche, si elle est connue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<NaiveDate>,
}

/// Stock par produit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Stock(BTreeMap<ProductId, StockEntry>);

impl Stock {
    /// État d'un produit, s'il a déjà été en stock.
    #[must_use]
    pub fn get(&self, product: &ProductId) -> Option<&StockEntry> {
        self.0.get(product)
    }

    /// Quantité disponible (zéro pour un produit jamais vu).
    #[must_use]
    pub fn qty(&self, product: &ProductId) -> Qty {
        self.get(product).map_or(Qty::ZERO, |e| e.qty)
    }

    /// Fixe directement l'état d'un produit (saisie d'inventaire).
    pub fn insert(&mut self, product: ProductId, entry: StockEntry) {
        self.0.insert(product, entry);
    }

    /// Produits dans l'ordre des identifiants.
    pub fn iter(&self) -> impl Iterator<Item = (&ProductId, &StockEntry)> {
        self.0.iter()
    }

    /// Ajoute `qty` d'un produit (ticket ou ajout manuel), le jour `today`.
    ///
    /// La péremption estimée vient de la conservation du produit. On garde la date la plus
    /// proche, sauf si le produit était épuisé : l'ancienne date ne concerne alors plus rien.
    pub fn add(&mut self, catalog: &Catalog, product: &ProductId, qty: Qty, today: NaiveDate) {
        let entry = self.0.entry(product.clone()).or_default();
        let estimated = catalog
            .get(product)
            .and_then(|p| p.shelf_days)
            .filter(|days| *days > 0)
            .and_then(|days| today.checked_add_days(Days::new(u64::from(days))));
        if let Some(new) = estimated {
            entry.expires = Some(match entry.expires {
                Some(current) if !entry.qty.is_zero() => current.min(new),
                _ => new,
            });
        }
        entry.qty += qty;
    }

    /// Retire jusqu'à `qty` d'un produit, sans passer sous zéro ; renvoie ce qui a vraiment été
    /// retiré. À zéro, la péremption est effacée.
    pub fn remove(&mut self, product: &ProductId, qty: Qty) -> Qty {
        let Some(entry) = self.0.get_mut(product) else {
            return Qty::ZERO;
        };
        let removed = entry.qty.min(qty);
        entry.qty = entry.qty.saturating_sub(qty);
        if entry.qty.is_zero() {
            entry.expires = None;
        }
        removed
    }

    /// Fixe (ou efface) la péremption d'un produit déjà suivi ; sans effet sinon.
    pub fn set_expiry(&mut self, product: &ProductId, date: Option<NaiveDate>) {
        if let Some(entry) = self.0.get_mut(product) {
            entry.expires = date;
        }
    }

    /// Retire ce qu'a consommé une recette pour `servings` parts, sans jamais passer sous zéro.
    /// Renvoie les quantités réellement retirées (celles qui ne sont pas nulles).
    pub fn cook(&mut self, recipe: &Recipe, servings: NonZeroU32) -> Vec<(ProductId, Qty)> {
        recipe
            .needs(servings)
            .into_iter()
            .filter_map(|need| {
                let removed = self.remove(&need.product, need.qty);
                (!removed.is_zero()).then_some((need.product, removed))
            })
            .collect()
    }
}

impl FromIterator<(ProductId, StockEntry)> for Stock {
    fn from_iter<I: IntoIterator<Item = (ProductId, StockEntry)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stocked(qty: Qty, expires: Option<NaiveDate>) -> (Stock, ProductId) {
        let id = ProductId::new("lait");
        let stock = Stock::from_iter([(id.clone(), StockEntry { qty, expires })]);
        (stock, id)
    }

    #[test]
    fn remove_never_goes_below_zero_and_clears_expiry() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 20);
        let (mut stock, id) = stocked(Qty::units(3), day);
        assert_eq!(stock.remove(&id, Qty::units(1)), Qty::units(1));
        assert_eq!(stock.get(&id).expect("suivi").expires, day);
        assert_eq!(stock.remove(&id, Qty::units(5)), Qty::units(2));
        assert_eq!(stock.qty(&id), Qty::ZERO);
        assert_eq!(stock.get(&id).expect("suivi").expires, None);
        assert_eq!(stock.remove(&id, Qty::units(1)), Qty::ZERO);
        assert_eq!(
            stock.remove(&ProductId::new("absent"), Qty::units(1)),
            Qty::ZERO
        );
    }

    #[test]
    fn set_expiry_only_touches_tracked_products() {
        let (mut stock, id) = stocked(Qty::units(1), None);
        let day = NaiveDate::from_ymd_opt(2026, 12, 20);
        stock.set_expiry(&id, day);
        assert_eq!(stock.get(&id).expect("suivi").expires, day);
        stock.set_expiry(&id, None);
        assert_eq!(stock.get(&id).expect("suivi").expires, None);
        stock.set_expiry(&ProductId::new("absent"), day);
        assert!(stock.get(&ProductId::new("absent")).is_none());
    }

    #[test]
    fn cook_returns_real_removed_amounts_and_clears_expiry_at_zero() {
        use crate::ids::RecipeId;
        use crate::recipe::{Ingredient, Provenance, Recipe, TrackedAmount, Visibility};

        let tracked = |p: &str, n: u64| Ingredient {
            label: None,
            tracked: Some(TrackedAmount {
                product: ProductId::new(p),
                qty: Qty::units(n),
            }),
        };
        let recipe = Recipe {
            id: RecipeId::new("r"),
            title: "R".to_owned(),
            servings: NonZeroU32::new(2).expect("non nul"),
            minutes: 10,
            provenance: Provenance::Own,
            visibility: Visibility::Private,
            ingredients: vec![
                tracked("farine", 500),
                tracked("lait", 200),
                tracked("sucre", 50),
            ],
            steps: Vec::new(),
        };
        let day = NaiveDate::from_ymd_opt(2026, 12, 20);
        let mut stock = Stock::from_iter([
            (
                ProductId::new("farine"),
                StockEntry {
                    qty: Qty::units(300),
                    expires: day,
                },
            ),
            (
                ProductId::new("lait"),
                StockEntry {
                    qty: Qty::units(1000),
                    expires: day,
                },
            ),
        ]);

        let removed = stock.cook(&recipe, NonZeroU32::new(2).expect("non nul"));

        assert_eq!(
            removed,
            [
                (ProductId::new("farine"), Qty::units(300)),
                (ProductId::new("lait"), Qty::units(200)),
            ]
        );
        let farine = stock.get(&ProductId::new("farine")).expect("suivi");
        assert_eq!((farine.qty, farine.expires), (Qty::ZERO, None));
        let lait = stock.get(&ProductId::new("lait")).expect("suivi");
        assert_eq!((lait.qty, lait.expires), (Qty::units(800), day));
        assert!(stock.get(&ProductId::new("sucre")).is_none());
    }
}
