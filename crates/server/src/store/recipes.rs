//! Recettes saisies à la main, cuisson et annulation de la cuisson.
//!
//! Toute recette enregistrée ici est `Provenance::Own`, `Visibility::Private`. Les instants
//! (`now`) sont des secondes Unix passées par l'appelant, comme pour les sessions.

use std::num::NonZeroU32;

use chrono::NaiveDate;
use cuisine_core::{
    Ingredient, ProductId, Provenance, Qty, Recipe, RecipeId, Step, TrackedAmount, Visibility,
};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use super::{LABEL_MAX_CHARS, StoreError, checked_text, free_id, products, stock};

/// Délai d'annulation d'une cuisson, en secondes.
pub const UNDO_SECONDS: u32 = 30;
/// Parts acceptées, au plus.
const SERVINGS_MAX: u32 = 100;
/// Durée indicative la plus longue, en minutes (24 h).
const MINUTES_MAX: u32 = 1440;
/// Ingrédients, et étapes, au plus.
const ITEMS_MAX: usize = 50;
/// Longueur maximale d'une étape, en caractères.
const STEP_MAX_CHARS: usize = 2000;
/// Âge au-delà duquel une cuisson (qui n'est plus annulable) est effacée, en secondes (un jour).
const COOK_EVENTS_KEEP_SECONDS: i64 = 86_400;
/// Recettes, au plus.
pub const RECIPES_MAX: i64 = 500;
/// Refus d'une annulation expirée ou déjà faite.
const TOO_LATE: &str = "Trop tard pour annuler.";

/// Recette à créer ou à remplacer ; les produits des ingrédients suivis existent (vérifié par
/// l'appelant, qui lit leurs quantités dans leur unité).
#[derive(Debug, Clone)]
pub struct NewRecipe {
    /// Titre (1 à 80 caractères).
    pub title: String,
    /// Parts de référence (1 à 100).
    pub servings: u32,
    /// Durée indicative (0 à 1 440 min).
    pub minutes: u32,
    /// Ingrédients (50 au plus) : libellé et/ou produit suivi.
    pub ingredients: Vec<Ingredient>,
    /// Étapes (50 au plus, 2 000 caractères chacune).
    pub steps: Vec<String>,
}

/// Nombre de parts vérifié (1 à 100).
///
/// # Errors
/// [`StoreError::Invalid`] hors de 1 à 100.
pub fn checked_servings(servings: u32) -> Result<NonZeroU32, StoreError> {
    NonZeroU32::new(servings)
        .filter(|s| s.get() <= SERVINGS_MAX)
        .ok_or_else(|| {
            StoreError::Invalid(format!(
                "Le nombre de parts doit être entre 1 et {SERVINGS_MAX}."
            ))
        })
}

/// Nombre d'ingrédients et d'étapes vérifié (50 au plus chacun), avant toute autre lecture.
///
/// # Errors
/// [`StoreError::Invalid`] au-delà.
pub fn checked_counts(ingredients: usize, steps: usize) -> Result<(), StoreError> {
    if ingredients > ITEMS_MAX || steps > ITEMS_MAX {
        return Err(StoreError::Invalid(format!(
            "Une recette a au plus {ITEMS_MAX} ingrédients et {ITEMS_MAX} étapes."
        )));
    }
    Ok(())
}

/// Crée une recette ; identifiant `r-` suivi de 8 chiffres hexadécimaux aléatoires.
///
/// # Errors
/// [`StoreError::Invalid`] pour une saisie refusée ou trop de recettes ([`RECIPES_MAX`]),
/// [`StoreError::Db`] sinon.
pub fn create(tx: &Transaction<'_>, new: &NewRecipe, now: i64) -> Result<RecipeId, StoreError> {
    super::check_cap(
        tx,
        "recipes",
        RECIPES_MAX,
        "Trop de recettes (500 au plus).",
    )?;
    let new = checked(new)?;
    let id = RecipeId::new(free_id(tx, "recipes", 'r')?);
    tx.execute(
        "INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        rusqlite::params![id.as_str(), new.title, new.servings, new.minutes, now],
    )?;
    write_lines(tx, &id, &new)?;
    Ok(id)
}

/// Remplace une recette entière.
///
/// # Errors
/// [`StoreError::NotFound`] si elle n'existe pas, [`StoreError::Invalid`] pour une saisie
/// refusée, [`StoreError::Db`] sinon.
pub fn update(
    tx: &Transaction<'_>,
    id: &RecipeId,
    new: &NewRecipe,
    now: i64,
) -> Result<(), StoreError> {
    let new = checked(new)?;
    let changed = tx.execute(
        "UPDATE recipes SET title = ?2, servings = ?3, minutes = ?4, updated_at = ?5
         WHERE id = ?1",
        rusqlite::params![id.as_str(), new.title, new.servings, new.minutes, now],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound);
    }
    tx.execute(
        "DELETE FROM recipe_ingredients WHERE recipe_id = ?1",
        [id.as_str()],
    )?;
    tx.execute(
        "DELETE FROM recipe_steps WHERE recipe_id = ?1",
        [id.as_str()],
    )?;
    write_lines(tx, id, &new)
}

/// Supprime une recette avec ses lignes de courses en attente ; ses lignes déjà achetées restent
/// dans leur achat, détachées de la recette (elles deviennent des ajouts à la main).
///
/// # Errors
/// [`StoreError::NotFound`] si elle n'existe pas, [`StoreError::Db`] sinon.
pub fn delete(tx: &Transaction<'_>, id: &RecipeId) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE shopping_items
         SET origin = 'manual', recipe_id = NULL, servings = NULL, batch = NULL
         WHERE recipe_id = ?1 AND purchase_id IS NOT NULL",
        [id.as_str()],
    )?;
    // Cascade : ingrédients, étapes, lignes en attente, cuissons.
    match tx.execute("DELETE FROM recipes WHERE id = ?1", [id.as_str()])? {
        0 => Err(StoreError::NotFound),
        _ => Ok(()),
    }
}

/// Une recette.
///
/// # Errors
/// [`StoreError::NotFound`] si elle n'existe pas, [`StoreError::Db`] sinon.
pub fn load(conn: &Connection, id: &RecipeId) -> Result<Recipe, StoreError> {
    read(conn, Some(id))?.pop().ok_or(StoreError::NotFound)
}

/// Toutes les recettes, par identifiant.
///
/// # Errors
/// Si la lecture échoue.
pub fn load_all(conn: &Connection) -> Result<Vec<Recipe>, StoreError> {
    read(conn, None)
}

/// Ligne de courses retirée par une cuisson, mémorisée pour l'annulation.
#[derive(Debug, Serialize, Deserialize)]
struct RemovedItem {
    product: String,
    qty: u64,
    servings: u32,
    batch: i64,
    created_at: i64,
}

/// Cuisine `servings` parts, dans la transaction de l'appelant : retire du stock ce qui est
/// consommé (jamais sous zéro), retire le plus ancien lot en attente de la recette dans les
/// courses et mémorise les deux (les cuissons de plus d'un jour sont effacées) ; renvoie l'identifiant de la cuisson, pour l'annuler.
///
/// # Errors
/// [`StoreError::NotFound`] si la recette n'existe pas, [`StoreError::Db`] sinon.
pub fn cook(
    tx: &Transaction<'_>,
    id: &RecipeId,
    servings: NonZeroU32,
    now: i64,
) -> Result<i64, StoreError> {
    let recipe = load(tx, id)?;
    tx.execute(
        "DELETE FROM cook_events WHERE created_at < ?1",
        [now.saturating_sub(COOK_EVENTS_KEEP_SECONDS)],
    )?;
    let removed: Vec<(String, u64)> = stock::cook(tx, &recipe, servings)?
        .into_iter()
        .map(|(product, qty)| (product.as_str().to_owned(), qty.hundredths()))
        .collect();
    let items = take_oldest_batch(tx, id)?;
    let items = if items.is_empty() {
        None
    } else {
        Some(json(&items)?)
    };
    tx.execute(
        "INSERT INTO cook_events (recipe_id, servings, removed, removed_items, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id.as_str(), servings.get(), json(&removed)?, items, now],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Annule la cuisson `event` à l'instant `now` : remet les quantités retirées comme des ajouts
/// du jour `today` et le lot de courses retiré ; tout ou rien.
///
/// # Errors
/// [`StoreError::NotFound`] pour une cuisson inconnue, [`StoreError::Conflict`] au-delà de
/// [`UNDO_SECONDS`], si elle est déjà annulée ou si un de ses produits a été supprimé,
/// [`StoreError::Db`] sinon.
pub fn undo(
    tx: &Transaction<'_>,
    event: i64,
    now: i64,
    today: NaiveDate,
) -> Result<(), StoreError> {
    let (recipe, removed, items, created_at, undone) = tx
        .query_row(
            "SELECT recipe_id, removed, removed_items, created_at, undone
             FROM cook_events WHERE id = ?1",
            [event],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    // Un écart négatif (horloge reculée) n'ouvre pas une annulation tardive.
    let age = now.saturating_sub(created_at);
    if undone || !(0..=i64::from(UNDO_SECONDS)).contains(&age) {
        return Err(StoreError::Conflict(TOO_LATE.to_owned()));
    }
    let removed: Vec<(String, u64)> = parse(&removed, 1)?;
    let items: Vec<RemovedItem> = items.map(|i| parse(&i, 2)).transpose()?.unwrap_or_default();
    let catalog = products::catalog(tx)?;
    let products = removed
        .iter()
        .map(|(p, _)| p)
        .chain(items.iter().map(|i| &i.product));
    if products
        .map(ProductId::new)
        .any(|p| catalog.get(&p).is_none())
    {
        return Err(StoreError::Conflict(
            "Un produit de cette cuisson a été supprimé : impossible d'annuler.".to_owned(),
        ));
    }
    for (product, qty) in removed {
        let qty = Qty::from_hundredths(qty);
        stock::add(tx, &catalog, &ProductId::new(product), qty, today)?;
    }
    restore_batch(tx, &recipe, &items)?;
    tx.execute("UPDATE cook_events SET undone = 1 WHERE id = ?1", [event])?;
    Ok(())
}

/// Retire le plus ancien lot en attente de la recette et le renvoie (vide s'il n'y en a pas).
fn take_oldest_batch(tx: &Transaction<'_>, id: &RecipeId) -> Result<Vec<RemovedItem>, StoreError> {
    let batch: Option<i64> = tx
        .query_row(
            "SELECT batch FROM shopping_items WHERE recipe_id = ?1 AND purchase_id IS NULL
             ORDER BY created_at, batch LIMIT 1",
            [id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(batch) = batch else {
        return Ok(Vec::new());
    };
    let params = rusqlite::params![id.as_str(), batch];
    let items = tx
        .prepare(
            "SELECT product_id, qty, servings, created_at FROM shopping_items
             WHERE recipe_id = ?1 AND batch = ?2 AND purchase_id IS NULL ORDER BY id",
        )?
        .query_map(params, |row| {
            Ok(RemovedItem {
                product: row.get(0)?,
                qty: row.get(1)?,
                servings: row.get(2)?,
                batch,
                created_at: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    tx.execute(
        "DELETE FROM shopping_items WHERE recipe_id = ?1 AND batch = ?2 AND purchase_id IS NULL",
        params,
    )?;
    Ok(items)
}

/// Remet en attente un lot retiré ; si son numéro a été repris entre-temps, il en prend un neuf
/// pour ne pas se fondre dans un autre ajout.
fn restore_batch(
    tx: &Transaction<'_>,
    recipe: &str,
    items: &[RemovedItem],
) -> Result<(), StoreError> {
    let Some(first) = items.first() else {
        return Ok(());
    };
    let taken: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM shopping_items WHERE recipe_id = ?1 AND batch = ?2)",
        rusqlite::params![recipe, first.batch],
        |row| row.get(0),
    )?;
    let batch: i64 = if taken {
        tx.query_row(
            "SELECT COALESCE(MAX(batch), 0) + 1 FROM shopping_items WHERE recipe_id = ?1",
            [recipe],
            |row| row.get(0),
        )?
    } else {
        first.batch
    };
    for item in items {
        tx.execute(
            "INSERT INTO shopping_items
                 (product_id, qty, origin, recipe_id, servings, batch, created_at)
             VALUES (?1, ?2, 'recipe', ?3, ?4, ?5, ?6)",
            rusqlite::params![
                item.product,
                item.qty,
                recipe,
                item.servings,
                batch,
                item.created_at
            ],
        )?;
    }
    Ok(())
}

fn json<T: Serialize>(value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value)
        .map_err(|e| StoreError::Db(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))
}

/// JSON relu en base (colonne `column` de `cook_events`).
fn parse<T: for<'de> Deserialize<'de>>(text: &str, column: usize) -> Result<T, StoreError> {
    serde_json::from_str(text).map_err(|e| super::text_conversion_error(column, e).into())
}

/// Saisie vérifiée et nettoyée (textes sans espaces autour).
fn checked(new: &NewRecipe) -> Result<NewRecipe, StoreError> {
    let title = checked_text(&new.title, "Le titre", LABEL_MAX_CHARS)?.to_owned();
    checked_servings(new.servings)?;
    if new.minutes > MINUTES_MAX {
        return Err(StoreError::Invalid(format!(
            "La durée doit être entre 0 et {MINUTES_MAX} minutes."
        )));
    }
    checked_counts(new.ingredients.len(), new.steps.len())?;
    let ingredients = new
        .ingredients
        .iter()
        .map(|ingredient| {
            let label = ingredient
                .label
                .as_deref()
                .map(|l| checked_text(l, "Le libellé", LABEL_MAX_CHARS).map(str::to_owned))
                .transpose()?;
            if label.is_none() && ingredient.tracked.is_none() {
                return Err(StoreError::Invalid(
                    "Chaque ingrédient a un libellé ou un produit.".to_owned(),
                ));
            }
            Ok(Ingredient {
                label,
                tracked: ingredient.tracked.clone(),
            })
        })
        .collect::<Result<_, StoreError>>()?;
    let steps = new
        .steps
        .iter()
        .map(|s| checked_text(s, "Une étape", STEP_MAX_CHARS).map(str::to_owned))
        .collect::<Result<_, _>>()?;
    Ok(NewRecipe {
        title,
        servings: new.servings,
        minutes: new.minutes,
        ingredients,
        steps,
    })
}

fn write_lines(tx: &Transaction<'_>, id: &RecipeId, new: &NewRecipe) -> Result<(), StoreError> {
    for (position, ingredient) in new.ingredients.iter().enumerate() {
        let tracked = ingredient.tracked.as_ref();
        tx.execute(
            "INSERT INTO recipe_ingredients (recipe_id, position, label, product_id, qty)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                id.as_str(),
                position,
                ingredient.label,
                tracked.map(|t| t.product.as_str()),
                tracked.map(|t| t.qty.hundredths()),
            ],
        )?;
    }
    for (position, text) in new.steps.iter().enumerate() {
        tx.execute(
            "INSERT INTO recipe_steps (recipe_id, position, text) VALUES (?1, ?2, ?3)",
            rusqlite::params![id.as_str(), position, text],
        )?;
    }
    Ok(())
}

/// Recettes (toutes, ou celle de `only`), ingrédients et étapes dans l'ordre.
fn read(conn: &Connection, only: Option<&RecipeId>) -> Result<Vec<Recipe>, StoreError> {
    let only = only.map(RecipeId::as_str);
    let mut recipes = conn
        .prepare(
            "SELECT id, title, servings, minutes FROM recipes
             WHERE ?1 IS NULL OR id = ?1 ORDER BY id",
        )?
        .query_map([only], |row| {
            let servings = row.get::<_, u32>(2)?;
            Ok(Recipe {
                id: RecipeId::new(row.get::<_, String>(0)?),
                title: row.get(1)?,
                servings: NonZeroU32::new(servings)
                    .ok_or(rusqlite::Error::IntegralValueOutOfRange(2, 0))?,
                minutes: row.get(3)?,
                provenance: Provenance::Own,
                visibility: Visibility::Private,
                ingredients: Vec::new(),
                steps: Vec::new(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut ingredients = conn.prepare(
        "SELECT recipe_id, label, product_id, qty FROM recipe_ingredients
         WHERE ?1 IS NULL OR recipe_id = ?1 ORDER BY recipe_id, position",
    )?;
    let ingredients = ingredients.query_map([only], |row| {
        let product = row.get::<_, Option<String>>(2)?;
        let qty = row.get::<_, Option<u64>>(3)?;
        Ok((
            row.get::<_, String>(0)?,
            Ingredient {
                label: row.get(1)?,
                tracked: product.zip(qty).map(|(product, qty)| TrackedAmount {
                    product: ProductId::new(product),
                    qty: Qty::from_hundredths(qty),
                }),
            },
        ))
    })?;
    for row in ingredients {
        let (recipe, ingredient) = row?;
        if let Some(r) = recipes.iter_mut().find(|r| r.id.as_str() == recipe) {
            r.ingredients.push(ingredient);
        }
    }
    let mut steps = conn.prepare(
        "SELECT recipe_id, text FROM recipe_steps
         WHERE ?1 IS NULL OR recipe_id = ?1 ORDER BY recipe_id, position",
    )?;
    let steps = steps.query_map([only], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in steps {
        let (recipe, text) = row?;
        if let Some(r) = recipes.iter_mut().find(|r| r.id.as_str() == recipe) {
            r.steps.push(Step {
                text,
                ..Step::default()
            });
        }
    }
    Ok(recipes)
}

#[cfg(test)]
mod tests {
    use cuisine_core::{Catalog, Unit};

    use super::*;
    use crate::store::memory_db;
    use crate::store::products::tests::new_product;

    const T0: i64 = 1_000_000;

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 9).expect("date")
    }

    /// Farine (300 g en stock) et recette de 500 g pour 2 parts, cuisinée à `T0`.
    fn cooked(tx: &Transaction<'_>) -> (ProductId, i64) {
        let flour = products::create(tx, &new_product("Farine", Unit::G)).unwrap();
        let catalog: Catalog = products::catalog(tx).unwrap();
        stock::add(tx, &catalog, &flour, Qty::units(300), day()).unwrap();
        let recipe = NewRecipe {
            title: "Pâte".to_owned(),
            servings: 2,
            minutes: 10,
            ingredients: vec![Ingredient {
                label: None,
                tracked: Some(TrackedAmount {
                    product: flour.clone(),
                    qty: Qty::units(500),
                }),
            }],
            steps: vec!["Pétrir.".to_owned()],
        };
        let id = create(tx, &recipe, T0).unwrap();
        let event = cook(tx, &id, NonZeroU32::new(2).unwrap(), T0).unwrap();
        (flour, event)
    }

    #[test]
    fn undo_is_accepted_at_30_seconds_and_refused_at_31() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (flour, event) = cooked(&tx);
        assert!(matches!(
            undo(&tx, event, T0 + 31, day()),
            Err(StoreError::Conflict(m)) if m == TOO_LATE
        ));
        assert_eq!(stock::load(&tx).unwrap().qty(&flour), Qty::ZERO);
        undo(&tx, event, T0 + 30, day()).unwrap();
        assert_eq!(stock::load(&tx).unwrap().qty(&flour), Qty::units(300));
    }

    #[test]
    fn undo_with_a_deleted_product_is_a_conflict_and_changes_nothing() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (flour, event) = cooked(&tx);
        // Produit disparu (aucune route ne supprime encore : on force en base).
        tx.execute_batch(
            "PRAGMA defer_foreign_keys = ON;
             DELETE FROM recipe_ingredients; DELETE FROM stock; DELETE FROM products;",
        )
        .unwrap();
        assert!(matches!(
            undo(&tx, event, T0 + 1, day()),
            Err(StoreError::Conflict(m)) if m.contains("supprimé")
        ));
        assert!(stock::load(&tx).unwrap().get(&flour).is_none());
    }

    #[test]
    fn titles_labels_and_steps_are_trimmed_and_checked() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut recipe = NewRecipe {
            title: "  Soupe  ".to_owned(),
            servings: 4,
            minutes: 0,
            ingredients: vec![Ingredient {
                label: Some(" Sel ".to_owned()),
                tracked: None,
            }],
            steps: vec![" Chauffer. ".to_owned()],
        };
        let id = create(&tx, &recipe, T0).unwrap();
        let stored = load(&tx, &id).unwrap();
        assert_eq!(stored.title, "Soupe");
        assert_eq!(stored.ingredients[0].label.as_deref(), Some("Sel"));
        assert_eq!(stored.steps[0].text, "Chauffer.");
        assert_eq!(
            (stored.provenance, stored.visibility),
            (Provenance::Own, Visibility::Private)
        );
        recipe.steps = vec!["Ligne\nsuivante".to_owned()];
        assert!(matches!(
            create(&tx, &recipe, T0),
            Err(StoreError::Invalid(_))
        ));
        recipe.steps = vec!["x".repeat(STEP_MAX_CHARS)];
        create(&tx, &recipe, T0).unwrap();
    }
}
