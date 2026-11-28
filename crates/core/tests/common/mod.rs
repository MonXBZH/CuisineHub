//! Données de démo partagées par les tests d'intégration (fixture générée depuis `maquette/data.js`).

#![allow(dead_code, clippy::missing_panics_doc)]

use std::num::NonZeroU32;

use chrono::{DateTime, NaiveDate, Utc};
use cuisine_core::{Aliases, Catalog, Qty, Recipe, RecipeId, Recipes, Stock, Ticket};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    products: Catalog,
    stock: Stock,
    recipes: Vec<Recipe>,
    aliases: Aliases,
    tickets: Vec<Ticket>,
}

/// Catalogue, stock (sans dates de péremption), recettes, alias et tickets de la maquette.
pub struct Demo {
    pub catalog: Catalog,
    pub stock: Stock,
    pub recipes: Recipes,
    pub aliases: Aliases,
    pub tickets: Vec<Ticket>,
}

impl Demo {
    pub fn load() -> Self {
        let raw = include_str!("../fixtures/demo.json");
        let f: Fixture = serde_json::from_str(raw).expect("fixture demo.json valide");
        Self {
            catalog: f.products,
            stock: f.stock,
            recipes: f.recipes.into_iter().map(|r| (r.id.clone(), r)).collect(),
            aliases: f.aliases,
            tickets: f.tickets,
        }
    }

    pub fn recipe(&self, id: &str) -> &Recipe {
        self.recipes
            .get(&RecipeId::from(id))
            .unwrap_or_else(|| panic!("recette {id} absente"))
    }
}

/// Quantité entière dans l'unité de base (g, ml ou pièce).
pub fn q(units: u64) -> Qty {
    Qty::units(units)
}

pub fn parts(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("nombre de parts non nul")
}

/// Jour de référence des tests (remplace le `now = 0` de la maquette).
pub fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 27).expect("date valide")
}

pub fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).expect("date valide")
}

/// Instant de test : `t` secondes après le début du jour de référence.
pub fn at(t: u32) -> DateTime<Utc> {
    today()
        .and_hms_opt(0, 0, 0)
        .expect("heure valide")
        .and_utc()
        + chrono::TimeDelta::seconds(i64::from(t))
}
