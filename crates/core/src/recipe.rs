//! Recettes : ingrédients, étapes, provenance.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::ids::{ProductId, RecipeId};
use crate::machine::MachineSetting;
use crate::quantity::Qty;

/// Recettes indexées par identifiant.
pub type Recipes = BTreeMap<RecipeId, Recipe>;

/// Recette du hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    /// Identifiant unique.
    pub id: RecipeId,
    /// Titre affiché.
    pub title: String,
    /// Nombre de parts de référence des quantités.
    pub servings: NonZeroU32,
    /// Durée totale indicative, en minutes.
    pub minutes: u32,
    /// Recette personnelle ou d'un tiers (avec sa source).
    pub provenance: Provenance,
    /// Visibilité de la recette.
    pub visibility: Visibility,
    /// Ingrédients, dans l'ordre de la fiche.
    pub ingredients: Vec<Ingredient>,
    /// Étapes, dans l'ordre.
    pub steps: Vec<Step>,
}

/// Origine d'une recette. Une recette de tiers porte obligatoirement sa source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "origin", rename_all = "snake_case")]
pub enum Provenance {
    /// Recette personnelle.
    Own,
    /// Recette d'un tiers (Lidl, Marmiton…).
    ThirdParty {
        /// D'où vient la recette.
        source: Source,
    },
}

impl Provenance {
    /// Source d'une recette de tiers.
    #[must_use]
    pub const fn source(&self) -> Option<&Source> {
        match self {
            Self::Own => None,
            Self::ThirdParty { source } => Some(source),
        }
    }
}

/// Source d'une recette de tiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// Adresse de la fiche d'origine, si elle existe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Mention affichée (« inspiré de Marmiton »).
    pub note: String,
}

/// Visibilité d'une recette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// Visible du seul foyer.
    Private,
    /// Partageable.
    Public,
}

/// Ingrédient d'une recette : libellé d'origine et, s'il est suivi en stock, produit et quantité.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Ingredient {
    /// Libellé tel qu'écrit dans la fiche (« 1 pincée de sel »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Produit et quantité suivis en stock ; `None` = non suivi (sel, épices…), ne bloque rien.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked: Option<TrackedAmount>,
}

/// Quantité d'un produit du stock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedAmount {
    /// Produit consommé.
    pub product: ProductId,
    /// Quantité pour le nombre de parts de la recette.
    pub qty: Qty,
}

/// Étape de recette.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Step {
    /// Consigne affichée (peut être vide pour un second réglage de la même étape).
    pub text: String,
    /// Réglage du robot, si l'étape en a un.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineSetting>,
    /// Pesée sur la balance du robot, en grammes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weigh_grams: Option<u32>,
    /// Programme du robot non pris en charge : l'étape se fait à la main (« `food_processor` »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual: Option<String>,
    /// Réglage importé, à vérifier avant d'envoyer au robot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review: bool,
}

/// Besoin d'un produit pour un nombre de parts donné.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Need {
    /// Produit nécessaire.
    pub product: ProductId,
    /// Quantité nécessaire.
    pub qty: Qty,
}

impl Recipe {
    /// Besoins pour `servings` parts (ingrédients suivis seulement), au centième près.
    #[must_use]
    pub fn needs(&self, servings: NonZeroU32) -> Vec<Need> {
        self.ingredients
            .iter()
            .filter_map(|i| i.tracked.as_ref())
            .filter(|t| !t.qty.is_zero())
            .map(|t| Need {
                product: t.product.clone(),
                qty: t.qty.scale(servings.get(), self.servings),
            })
            .collect()
    }

    /// Nombre d'ingrédients non suivis en stock (à vérifier à la main).
    #[must_use]
    pub fn untracked_count(&self) -> usize {
        self.ingredients
            .iter()
            .filter(|i| i.tracked.is_none())
            .count()
    }

    /// Vrai si au moins un ingrédient est suivi en stock.
    #[must_use]
    pub fn has_tracked(&self) -> bool {
        self.ingredients.iter().any(|i| i.tracked.is_some())
    }
}
