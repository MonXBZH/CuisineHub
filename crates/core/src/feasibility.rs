//! Faisabilité d'une recette face au stock.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::ids::ProductId;
use crate::quantity::Qty;
use crate::recipe::Recipe;
use crate::stock::Stock;

/// Besoin d'un produit comparé au stock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedStatus {
    /// Produit concerné.
    pub product: ProductId,
    /// Quantité nécessaire.
    pub need: Qty,
    /// Quantité disponible.
    pub have: Qty,
    /// Ce qui manque (zéro si le stock suffit).
    pub lack: Qty,
}

/// Résultat de [`check`] : besoins couverts et besoins manquants.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feasibility {
    /// Produits en quantité insuffisante.
    pub missing: Vec<NeedStatus>,
    /// Produits disponibles en quantité suffisante.
    pub ok: Vec<NeedStatus>,
}

impl Feasibility {
    /// Vrai si rien ne manque.
    #[must_use]
    pub fn is_feasible(&self) -> bool {
        self.missing.is_empty()
    }
}

/// Compare les besoins de `recipe` pour `servings` parts au `stock`.
#[must_use]
pub fn check(recipe: &Recipe, servings: NonZeroU32, stock: &Stock) -> Feasibility {
    let (ok, missing) = recipe
        .needs(servings)
        .into_iter()
        .map(|n| {
            let have = stock.qty(&n.product);
            NeedStatus {
                lack: n.qty.saturating_sub(have),
                need: n.qty,
                have,
                product: n.product,
            }
        })
        .partition(|s| s.lack.is_zero());
    Feasibility { missing, ok }
}

/// Disponibilité d'une recette, telle que l'accueil la regroupe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Availability {
    /// Tout est en stock et tous les ingrédients sont suivis.
    Ready,
    /// Tout ce qui est suivi est en stock, mais certains ingrédients ne sont pas suivis.
    Probable {
        /// Ingrédients non suivis, à vérifier à la main.
        unverified: usize,
    },
    /// Il manque des produits.
    Missing {
        /// Nombre de produits manquants.
        count: usize,
    },
    /// Aucun ingrédient suivi : le stock ne dit rien de cette recette.
    Untracked,
}

impl Availability {
    /// Disponibilité de `recipe` pour `servings` parts.
    #[must_use]
    pub fn of(recipe: &Recipe, servings: NonZeroU32, stock: &Stock) -> Self {
        if !recipe.has_tracked() {
            return Self::Untracked;
        }
        let feasibility = check(recipe, servings, stock);
        if !feasibility.is_feasible() {
            return Self::Missing {
                count: feasibility.missing.len(),
            };
        }
        match recipe.untracked_count() {
            0 => Self::Ready,
            unverified => Self::Probable { unverified },
        }
    }
}
