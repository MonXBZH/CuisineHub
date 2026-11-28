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

    /// Retire ce qu'a consommé une recette pour `servings` parts, sans jamais passer sous zéro.
    pub fn cook(&mut self, recipe: &Recipe, servings: NonZeroU32) {
        for need in recipe.needs(servings) {
            if let Some(entry) = self.0.get_mut(&need.product) {
                entry.qty = entry.qty.saturating_sub(need.qty);
            }
        }
    }
}

impl FromIterator<(ProductId, StockEntry)> for Stock {
    fn from_iter<I: IntoIterator<Item = (ProductId, StockEntry)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}
