//! Planning de la semaine et liste de courses.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;
use crate::feasibility::{Feasibility, check};
use crate::ids::{PlanEntryId, ProductId, RecipeId};
use crate::quantity::Qty;
use crate::recipe::Recipes;
use crate::stock::Stock;

/// Repas de la journée. L'ordre des variantes est l'ordre chronologique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    /// Déjeuner.
    Midi,
    /// Dîner.
    Soir,
}

/// Recette planifiée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    /// Identifiant de l'entrée.
    pub id: PlanEntryId,
    /// Jour du repas.
    pub day: NaiveDate,
    /// Midi ou soir.
    pub slot: Slot,
    /// Recette prévue.
    pub recipe: RecipeId,
    /// Nombre de parts.
    pub servings: NonZeroU32,
    /// Déjà cuisinée (ses ingrédients sont sortis du stock).
    #[serde(default)]
    pub done: bool,
}

/// Faisabilité de chaque entrée, dans l'ordre chronologique et face au même stock :
/// chacune consomme ce dont elle a besoin, la suivante voit ce qui reste.
///
/// Les entrées sont prises telles quelles : à l'appelant d'écarter celles déjà cuisinées ou
/// passées. Une entrée dont la recette est inconnue est ignorée.
#[must_use]
pub fn allocate(
    entries: &[PlanEntry],
    recipes: &Recipes,
    stock: &Stock,
) -> BTreeMap<PlanEntryId, Feasibility> {
    let mut ordered: Vec<&PlanEntry> = entries.iter().collect();
    ordered.sort_by_key(|e| (e.day, e.slot));

    let mut left = stock.clone();
    let mut out = BTreeMap::new();
    for entry in ordered {
        let Some(recipe) = recipes.get(&entry.recipe) else {
            continue;
        };
        out.insert(entry.id.clone(), check(recipe, entry.servings, &left));
        left.cook(recipe, entry.servings);
    }
    out
}

/// Pourquoi un produit est sur la liste.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NeedUse {
    /// Demandé par une recette planifiée.
    Planned {
        /// Entrée du planning.
        entry: PlanEntryId,
        /// Recette de l'entrée.
        recipe: RecipeId,
        /// Quantité demandée par cette entrée.
        qty: Qty,
    },
    /// Ajouté à la main sur la liste.
    Extra {
        /// Quantité ajoutée.
        qty: Qty,
    },
}

/// Besoin cumulé d'un produit sur le planning.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedNeed {
    /// Total demandé par les recettes planifiées.
    pub total: Qty,
    /// Détail par recette (et ajouts manuels).
    pub uses: Vec<NeedUse>,
}

/// Somme des besoins des recettes planifiées non cuisinées, avec les recettes concernées.
#[must_use]
pub fn plan_needs(plan: &[PlanEntry], recipes: &Recipes) -> BTreeMap<ProductId, PlannedNeed> {
    let mut out: BTreeMap<ProductId, PlannedNeed> = BTreeMap::new();
    for entry in plan.iter().filter(|e| !e.done) {
        let Some(recipe) = recipes.get(&entry.recipe) else {
            continue;
        };
        for need in recipe.needs(entry.servings) {
            let slot = out.entry(need.product).or_default();
            slot.total += need.qty;
            slot.uses.push(NeedUse::Planned {
                entry: entry.id.clone(),
                recipe: recipe.id.clone(),
                qty: need.qty,
            });
        }
    }
    out
}

/// Article ajouté à la main sur la liste de courses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraItem {
    /// Produit à acheter.
    pub product: ProductId,
    /// Quantité voulue.
    pub qty: Qty,
}

/// Ligne de la liste de courses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShoppingItem {
    /// Produit à acheter.
    pub product: ProductId,
    /// Besoin total du planning.
    pub need: Qty,
    /// Disponible en stock.
    pub have: Qty,
    /// À acheter (manque du planning + ajouts manuels).
    pub lack: Qty,
    /// Nombre de conditionnements à prendre.
    pub packs: u64,
    /// Recettes et ajouts à l'origine du besoin.
    pub uses: Vec<NeedUse>,
}

/// Liste de courses = besoins planifiés − stock, plus les ajouts manuels (achetés en plus),
/// arrondie au conditionnement de chaque produit.
#[must_use]
pub fn shopping(
    plan: &[PlanEntry],
    recipes: &Recipes,
    stock: &Stock,
    catalog: &Catalog,
    extras: &[ExtraItem],
) -> Vec<ShoppingItem> {
    let mut needs = plan_needs(plan, recipes);
    let mut extra_totals: BTreeMap<&ProductId, Qty> = BTreeMap::new();
    for extra in extras {
        *extra_totals.entry(&extra.product).or_default() += extra.qty;
        needs
            .entry(extra.product.clone())
            .or_default()
            .uses
            .push(NeedUse::Extra { qty: extra.qty });
    }

    needs
        .into_iter()
        .filter_map(|(product, planned)| {
            let have = stock.qty(&product);
            let extra = extra_totals.get(&product).copied().unwrap_or_default();
            let lack = planned.total.saturating_sub(have) + extra;
            if lack.is_zero() {
                return None;
            }
            let pack = catalog.get(&product).map_or(Qty::units(1), |p| p.pack);
            Some(ShoppingItem {
                packs: lack.packs(pack),
                product,
                need: planned.total,
                have,
                lack,
                uses: planned.uses,
            })
        })
        .collect()
}
