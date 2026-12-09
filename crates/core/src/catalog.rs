//! Catalogue des produits suivis en stock.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::ProductId;
use crate::quantity::{Qty, Unit};
use crate::text::{normalize, significant_words};

/// Rayons, dans l'ordre du parcours en magasin ; sert à valider et à trier.
pub const AISLES: [&str; 10] = [
    "Fruits et légumes",
    "Viandes et poissons",
    "Crèmerie",
    "Boulangerie",
    "Épicerie",
    "Surgelés",
    "Boissons",
    "Hygiène et entretien",
    "Animaux",
    "Autre",
];

/// Vrai si `label` est exactement un des [`AISLES`].
#[must_use]
pub fn is_aisle(label: &str) -> bool {
    AISLES.contains(&label)
}

/// Produit du catalogue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Product {
    /// Nom affiché (« Pomme de terre »).
    pub name: String,
    /// Unité de base des quantités.
    pub unit: Unit,
    /// Rayon (« Fruits et légumes »…).
    pub category: String,
    /// Conditionnement acheté : la liste de courses arrondit à ce multiple.
    pub pack: Qty,
    /// Conservation estimée en jours (date de péremption à l'ajout), si connue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shelf_days: Option<u32>,
    /// Pas des boutons ± de l'écran de stock.
    pub step: Qty,
    /// Poids moyen d'une pièce, pour un produit au poids (« 1 oignon » → 100 g).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub each: Option<Qty>,
    /// Autres mots qui désignent le produit (« pdt », « golden »…).
    #[serde(default)]
    pub tags: Vec<String>,
}

impl Product {
    /// Mots significatifs du nom et des tags, normalisés.
    pub(crate) fn vocabulary(&self) -> Vec<String> {
        let text = normalize(&format!("{} {}", self.name, self.tags.join(" ")));
        significant_words(&text).map(str::to_owned).collect()
    }

    /// Premier mot du nom normalisé (« Lardons fumés » → « LARDONS »).
    pub(crate) fn head_word(&self) -> String {
        normalize(&self.name)
            .split(' ')
            .next()
            .unwrap_or_default()
            .to_owned()
    }
}

/// Ensemble des produits, indexés par identifiant (ordre stable).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Catalog(BTreeMap<ProductId, Product>);

impl Catalog {
    /// Produit d'identifiant `id`.
    #[must_use]
    pub fn get(&self, id: &ProductId) -> Option<&Product> {
        self.0.get(id)
    }

    /// Accès modifiable à un produit.
    pub fn get_mut(&mut self, id: &ProductId) -> Option<&mut Product> {
        self.0.get_mut(id)
    }

    /// Ajoute ou remplace un produit ; renvoie l'ancien s'il existait.
    pub fn insert(&mut self, id: ProductId, product: Product) -> Option<Product> {
        self.0.insert(id, product)
    }

    /// Produits dans l'ordre des identifiants.
    pub fn iter(&self) -> impl Iterator<Item = (&ProductId, &Product)> {
        self.0.iter()
    }

    /// Nombre de produits.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Vrai si le catalogue est vide.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<(ProductId, Product)> for Catalog {
    fn from_iter<I: IntoIterator<Item = (ProductId, Product)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_aisle_is_exact() {
        assert!(is_aisle("Crèmerie"));
        assert!(is_aisle("Autre"));
        assert!(!is_aisle("crèmerie"));
        assert!(!is_aisle(""));
    }
}
