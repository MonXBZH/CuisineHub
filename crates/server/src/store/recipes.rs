//! Recettes saisies à la main ou importées d'une source tierce, cuisson et annulation.
//!
//! Une recette saisie est `Provenance::Own` ; une recette importée porte la source de sa fiche
//! et l'identifiant qu'elle y a (`source_api_id`), qui sert de clé à la resynchro. Toutes sont
//! `Visibility::Private` : rien n'est republié. Les instants (`now`) sont des secondes Unix
//! passées par l'appelant, comme pour les sessions.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;

use chrono::NaiveDate;
use cuisine_core::{
    Ingredient, MachineSetting, ProductId, Program, Provenance, Qty, Recipe, RecipeId, Source,
    Step, TrackedAmount, Visibility,
};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use super::{LABEL_MAX_CHARS, StoreError, checked_text, free_id, is_invisible, products, stock};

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
/// Recettes saisies à la main, au plus.
pub const RECIPES_MAX: i64 = 500;
/// Recettes importées d'une source tierce, au plus : de quoi tenir le catalogue entier d'une
/// source sans qu'une synchro emballée puisse remplir le disque.
pub const IMPORTED_MAX: i64 = 10_000;
/// Ingrédients, et étapes, au plus d'une recette importée : les fiches d'un robot découpent
/// chaque réglage en étape, elles en ont plus qu'une saisie à la main.
const IMPORTED_ITEMS_MAX: usize = 200;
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
    // Les recettes importées ne comptent pas : en importer le catalogue d'une source ne doit
    // pas empêcher d'en saisir une.
    let own: i64 = tx.query_row(
        "SELECT COUNT(*) FROM recipes WHERE source_api_id IS NULL",
        [],
        |row| row.get(0),
    )?;
    if own >= RECIPES_MAX {
        return Err(StoreError::Invalid(format!(
            "Trop de recettes à la main ({RECIPES_MAX} au plus)."
        )));
    }
    let new = checked(new)?;
    let id = RecipeId::new(free_id(tx, "recipes", 'r')?);
    tx.execute(
        "INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        rusqlite::params![id.as_str(), new.title, new.servings, new.minutes, now],
    )?;
    write_lines(tx, &id, &new.ingredients, &own_steps(&new.steps))?;
    Ok(id)
}

/// Étapes d'une recette saisie : du texte, sans réglage du robot.
fn own_steps(steps: &[String]) -> Vec<Step> {
    steps
        .iter()
        .map(|text| Step {
            text: text.clone(),
            ..Step::default()
        })
        .collect()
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
    // La saisie ne sait pas dire un réglage du robot : la réécrire effacerait ceux d'une fiche
    // importée, et la resynchro écraserait la modification au passage suivant.
    let imported: Option<bool> = tx
        .query_row(
            "SELECT source_api_id IS NOT NULL FROM recipes WHERE id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    match imported {
        None => return Err(StoreError::NotFound),
        Some(true) => {
            return Err(StoreError::Conflict(
                "Cette recette vient d'une source extérieure : elle ne se modifie pas ici."
                    .to_owned(),
            ));
        }
        Some(false) => {}
    }
    tx.execute(
        "UPDATE recipes SET title = ?2, servings = ?3, minutes = ?4, updated_at = ?5
         WHERE id = ?1",
        rusqlite::params![id.as_str(), new.title, new.servings, new.minutes, now],
    )?;
    clear_lines(tx, id)?;
    write_lines(tx, id, &new.ingredients, &own_steps(&new.steps))
}

/// Enregistre une recette venue d'une source tierce, ou met à jour celle qui porte déjà cet
/// identifiant chez la source : la fiche du site est la référence, elle remplace tout.
///
/// La recette reste privée. Les textes trop longs ou porteurs de caractères refusés par la base
/// sont ramenés à ce qu'elle accepte plutôt que de faire perdre la fiche entière.
///
/// # Errors
/// [`StoreError::Invalid`] si la recette n'a pas de source, n'a pas de titre lisible, compte
/// plus de [`IMPORTED_ITEMS_MAX`] ingrédients ou étapes, ou si [`IMPORTED_MAX`] est atteint ;
/// [`StoreError::Db`] sinon.
pub fn import(
    tx: &Transaction<'_>,
    recipe: &Recipe,
    api_id: &str,
    updated: &str,
    now: i64,
) -> Result<RecipeId, StoreError> {
    let source = recipe
        .provenance
        .source()
        .ok_or_else(|| StoreError::Invalid("Une recette importée porte sa source.".to_owned()))?;
    let title = shortened(&recipe.title, LABEL_MAX_CHARS).ok_or_else(|| {
        StoreError::Invalid("Une recette importée a un titre lisible.".to_owned())
    })?;
    let servings = checked_servings(recipe.servings.get())?;
    // Le site annonce la durée totale, repos compris : pains au levain, confits et cannelés
    // dépassent les 24 h que la colonne accepte. Refuser perdrait la recette entière pour une
    // indication ; la ramener au plafond garde la fiche, et ses étapes disent le vrai repos.
    // shortcut: une durée au-delà de 24 h s'affiche « 24 h », à revoir le jour où le plafond
    // de la colonne `minutes` monte (migration qui reconstruit `recipes`).
    let minutes = recipe.minutes.min(MINUTES_MAX);
    if recipe.ingredients.len() > IMPORTED_ITEMS_MAX || recipe.steps.len() > IMPORTED_ITEMS_MAX {
        return Err(StoreError::Invalid(format!(
            "Fiche trop longue : {IMPORTED_ITEMS_MAX} ingrédients et étapes au plus."
        )));
    }
    let head = ImportedHead {
        title: &title,
        servings: servings.get(),
        minutes,
        now,
        note: &source.note,
        url: source.url.as_deref(),
        api_id,
        updated,
    };
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM recipes WHERE source_api_id = ?1",
            [api_id],
            |row| row.get(0),
        )
        .optional()?;
    let id = match existing {
        Some(id) => replace_imported(tx, RecipeId::new(id), &head)?,
        None => insert_imported(tx, &head)?,
    };
    let ingredients = imported_ingredients(&recipe.ingredients);
    write_lines(tx, &id, &ingredients, &imported_steps(&recipe.steps))?;
    Ok(id)
}

/// Ce qu'une fiche importée écrit dans `recipes`, déjà vérifié.
struct ImportedHead<'a> {
    title: &'a str,
    servings: u32,
    minutes: u32,
    now: i64,
    note: &'a str,
    url: Option<&'a str>,
    api_id: &'a str,
    updated: &'a str,
}

/// Remplace la recette qui porte déjà cet identifiant de source : la fiche du site fait foi.
fn replace_imported(
    tx: &Transaction<'_>,
    id: RecipeId,
    head: &ImportedHead<'_>,
) -> Result<RecipeId, StoreError> {
    tx.execute(
        "UPDATE recipes SET title = ?2, servings = ?3, minutes = ?4, updated_at = ?5,
             source_note = ?6, source_url = ?7, source_updated = ?8
         WHERE id = ?1",
        rusqlite::params![
            id.as_str(),
            head.title,
            head.servings,
            head.minutes,
            head.now,
            head.note,
            head.url,
            head.updated,
        ],
    )?;
    clear_lines(tx, &id)?;
    Ok(id)
}

/// Enregistre une fiche encore inconnue.
fn insert_imported(tx: &Transaction<'_>, head: &ImportedHead<'_>) -> Result<RecipeId, StoreError> {
    super::check_cap(
        tx,
        "recipes WHERE source_api_id IS NOT NULL",
        IMPORTED_MAX,
        "Trop de recettes importées : lance une suppression avant de resynchroniser.",
    )?;
    let id = RecipeId::new(free_id(tx, "recipes", 'r')?);
    tx.execute(
        "INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at,
             source_note, source_url, source_api_id, source_updated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            id.as_str(),
            head.title,
            head.servings,
            head.minutes,
            head.now,
            head.note,
            head.url,
            head.api_id,
            head.updated,
        ],
    )?;
    Ok(id)
}

/// Identifiant chez la source → date de mise à jour relue, pour toutes les recettes importées :
/// ce que la synchro compare à la liste du site pour savoir quoi retélécharger.
///
/// # Errors
/// Si la lecture échoue.
pub fn imported_versions(conn: &Connection) -> Result<HashMap<String, String>, StoreError> {
    let mut rows = conn.prepare(
        "SELECT source_api_id, COALESCE(source_updated, '') FROM recipes
         WHERE source_api_id IS NOT NULL",
    )?;
    let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Supprime les recettes importées dont l'identifiant n'est plus chez la source ; renvoie
/// combien. Comme une suppression à la main : leurs lignes de courses en attente partent avec
/// elles, les lignes déjà achetées restent dans leur achat.
///
/// # Errors
/// Si la lecture ou une suppression échoue.
pub fn delete_gone<S: std::hash::BuildHasher>(
    tx: &Transaction<'_>,
    live: &HashSet<String, S>,
) -> Result<usize, StoreError> {
    let mut rows =
        tx.prepare("SELECT id, source_api_id FROM recipes WHERE source_api_id IS NOT NULL")?;
    let gone = rows
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(_, api_id)| !live.contains(api_id))
        .map(|(id, _)| id);
    let mut removed = 0;
    for id in gone {
        delete(tx, &RecipeId::new(id))?;
        removed += 1;
    }
    Ok(removed)
}

/// Ingrédients importés : libellés ramenés à ce que la base accepte, ligne sans rien gardée
/// seulement si elle vise un produit.
fn imported_ingredients(ingredients: &[Ingredient]) -> Vec<Ingredient> {
    ingredients
        .iter()
        .filter_map(|ingredient| {
            let label = ingredient
                .label
                .as_deref()
                .and_then(|l| shortened(l, LABEL_MAX_CHARS));
            (label.is_some() || ingredient.tracked.is_some()).then(|| Ingredient {
                label,
                tracked: ingredient.tracked.clone(),
            })
        })
        .collect()
}

/// Étapes importées : consignes ramenées à ce que la base accepte. Une étape sans texte est
/// gardée telle quelle, c'est un second réglage de l'étape précédente.
fn imported_steps(steps: &[Step]) -> Vec<Step> {
    steps
        .iter()
        .map(|step| Step {
            text: shortened(&step.text, STEP_MAX_CHARS).unwrap_or_default(),
            ..step.clone()
        })
        .collect()
}

/// Texte importé ramené à ce que la base accepte : sans caractère de contrôle ni invisible,
/// sans espaces autour, coupé à `max_chars` caractères ; `None` s'il ne reste rien. Couper vaut
/// mieux que refuser la fiche : c'est du texte d'affichage.
fn shortened(text: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.chars().take(max_chars).collect())
}

/// Efface les ingrédients et les étapes d'une recette, avant de les réécrire.
fn clear_lines(tx: &Transaction<'_>, id: &RecipeId) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM recipe_ingredients WHERE recipe_id = ?1",
        [id.as_str()],
    )?;
    tx.execute(
        "DELETE FROM recipe_steps WHERE recipe_id = ?1",
        [id.as_str()],
    )?;
    Ok(())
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
    read(conn, Some(id), true)?
        .pop()
        .ok_or(StoreError::NotFound)
}

/// Toutes les recettes, par identifiant.
///
/// # Errors
/// Si la lecture échoue.
pub fn load_all(conn: &Connection) -> Result<Vec<Recipe>, StoreError> {
    read(conn, None, true)
}

/// Toutes les recettes sans leurs étapes : ce que la liste lit pour juger la faisabilité.
///
/// # Errors
/// Si la lecture échoue.
pub fn load_summaries(conn: &Connection) -> Result<Vec<Recipe>, StoreError> {
    read(conn, None, false)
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

fn write_lines(
    tx: &Transaction<'_>,
    id: &RecipeId,
    ingredients: &[Ingredient],
    steps: &[Step],
) -> Result<(), StoreError> {
    for (position, ingredient) in ingredients.iter().enumerate() {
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
    for (position, step) in steps.iter().enumerate() {
        let machine = step.machine.as_ref();
        tx.execute(
            "INSERT INTO recipe_steps (recipe_id, position, text, program, seconds, speed,
                 temperature, reverse, weigh_grams, manual, review)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                id.as_str(),
                position,
                step.text,
                machine.map(|m| m.program.as_str()),
                machine.map(|m| m.seconds),
                machine.map(|m| m.speed),
                machine.map(|m| m.temperature),
                machine.map(|m| m.reverse),
                step.weigh_grams,
                step.manual,
                step.review,
            ],
        )?;
    }
    Ok(())
}

/// Clause qui restreint la lecture à une recette, ou rien du tout. Un `?1 IS NULL OR id = ?1`
/// tiendrait en une seule requête, mais empêcherait SQLite d'utiliser l'index : ouvrir une fiche
/// parcourrait alors les ingrédients et les étapes de tout le catalogue. `column` est toujours
/// une constante du code.
fn restriction(column: &str, only: Option<&str>) -> String {
    match only {
        Some(_) => format!("WHERE {column} = ?1"),
        None => String::new(),
    }
}

/// Recettes (toutes, ou celle de `only`), ingrédients et étapes dans l'ordre. Sans `steps`,
/// les étapes ne sont pas lues : la liste n'en a pas besoin et le catalogue importé en a
/// beaucoup.
fn read(
    conn: &Connection,
    only: Option<&RecipeId>,
    steps: bool,
) -> Result<Vec<Recipe>, StoreError> {
    let only = only.map(RecipeId::as_str);
    let mut recipes = conn
        .prepare(&format!(
            "SELECT id, title, servings, minutes, source_note, source_url FROM recipes
             {} ORDER BY id",
            restriction("id", only)
        ))?
        .query_map(rusqlite::params_from_iter(only), |row| {
            let servings = row.get::<_, u32>(2)?;
            Ok(Recipe {
                id: RecipeId::new(row.get::<_, String>(0)?),
                title: row.get(1)?,
                servings: NonZeroU32::new(servings)
                    .ok_or(rusqlite::Error::IntegralValueOutOfRange(2, 0))?,
                minutes: row.get(3)?,
                provenance: match row.get::<_, Option<String>>(4)? {
                    Some(note) => Provenance::ThirdParty {
                        source: Source {
                            url: row.get(5)?,
                            note,
                        },
                    },
                    None => Provenance::Own,
                },
                visibility: Visibility::Private,
                ingredients: Vec::new(),
                steps: Vec::new(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    // Place de chaque recette : rattacher les lignes sans reparcourir la liste à chacune, qui
    // coûterait le carré du nombre de recettes sur un catalogue importé.
    let index: HashMap<String, usize> = recipes
        .iter()
        .enumerate()
        .map(|(at, recipe)| (recipe.id.as_str().to_owned(), at))
        .collect();
    let mut rows = conn.prepare(&format!(
        "SELECT recipe_id, label, product_id, qty FROM recipe_ingredients
         {} ORDER BY recipe_id, position",
        restriction("recipe_id", only)
    ))?;
    let mut rows = rows.query_map(rusqlite::params_from_iter(only), |row| {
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
    let mut at = Vec::new();
    for row in rows.by_ref() {
        let (recipe, ingredient) = row?;
        if let Some(&place) = index.get(&recipe) {
            at.push((place, ingredient));
        }
    }
    for (place, ingredient) in at {
        recipes[place].ingredients.push(ingredient);
    }
    if steps {
        read_steps(conn, only, &index, &mut recipes)?;
    }
    Ok(recipes)
}

/// Étapes des recettes lues, dans l'ordre, avec leur réglage du robot.
fn read_steps(
    conn: &Connection,
    only: Option<&str>,
    index: &HashMap<String, usize>,
    recipes: &mut [Recipe],
) -> Result<(), StoreError> {
    let mut rows = conn.prepare(&format!(
        "SELECT recipe_id, text, program, seconds, speed, temperature, reverse, weigh_grams,
             manual, review
         FROM recipe_steps {} ORDER BY recipe_id, position",
        restriction("recipe_id", only)
    ))?;
    let mut rows = rows.query_map(rusqlite::params_from_iter(only), |row| {
        let program = row.get::<_, Option<String>>(2)?;
        // Un programme qu'on ne connaît plus (base écrite par une version d'après) devient une
        // étape à faire à la main plutôt que de faire échouer la lecture.
        let (machine, unknown) = match program.as_deref().map(str::parse::<Program>) {
            None => (None, None),
            Some(Ok(program)) => (
                Some(MachineSetting {
                    program,
                    seconds: row.get::<_, Option<u32>>(3)?.unwrap_or(0),
                    speed: row.get::<_, Option<u8>>(4)?.unwrap_or(0),
                    temperature: row.get::<_, Option<u16>>(5)?.unwrap_or(0),
                    reverse: row.get::<_, Option<bool>>(6)?.unwrap_or(false),
                }),
                None,
            ),
            Some(Err(_)) => (None, program),
        };
        Ok((
            row.get::<_, String>(0)?,
            Step {
                text: row.get(1)?,
                machine,
                weigh_grams: row.get(7)?,
                manual: row.get::<_, Option<String>>(8)?.or(unknown),
                review: row.get(9)?,
            },
        ))
    })?;
    let mut at = Vec::new();
    for row in rows.by_ref() {
        let (recipe, step) = row?;
        if let Some(&place) = index.get(&recipe) {
            at.push((place, step));
        }
    }
    for (place, step) in at {
        recipes[place].steps.push(step);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use cuisine_core::{Catalog, MachineSetting, Program, Unit};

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

    /// Fiche importée : « Soupe », 4 parts, une étape avec un réglage du robot à vérifier.
    fn fiche(title: &str) -> Recipe {
        Recipe {
            id: RecipeId::new("ignoré".to_owned()),
            title: title.to_owned(),
            servings: NonZeroU32::new(4).expect("4 parts"),
            minutes: 20,
            provenance: Provenance::ThirdParty {
                source: Source {
                    url: None,
                    note: "Recette officielle Monsieur Cuisine (Lidl)".to_owned(),
                },
            },
            visibility: Visibility::Private,
            ingredients: vec![Ingredient {
                label: Some("1 pincée de sel".to_owned()),
                tracked: None,
            }],
            steps: vec![
                Step {
                    text: "Mixer.".to_owned(),
                    machine: Some(MachineSetting {
                        program: Program::Manuel,
                        seconds: 150,
                        speed: 4,
                        temperature: 90,
                        reverse: true,
                    }),
                    review: true,
                    ..Step::default()
                },
                Step {
                    text: "Servir.".to_owned(),
                    ..Step::default()
                },
            ],
        }
    }

    #[test]
    fn an_imported_recipe_keeps_its_source_and_its_machine_settings() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let id = import(&tx, &fiche("Soupe"), "4242", "2026-12-01", T0).unwrap();
        let stored = load(&tx, &id).unwrap();
        assert_eq!(stored.title, "Soupe");
        assert_eq!(
            stored.provenance.source().map(|s| s.note.as_str()),
            Some("Recette officielle Monsieur Cuisine (Lidl)")
        );
        assert_eq!(
            stored.visibility,
            Visibility::Private,
            "rien d'importé n'est partageable"
        );
        assert_eq!(
            stored.steps[0].machine,
            Some(MachineSetting {
                program: Program::Manuel,
                seconds: 150,
                speed: 4,
                temperature: 90,
                reverse: true,
            })
        );
        assert!(
            stored.steps[0].review,
            "un réglage importé reste à vérifier"
        );
        assert_eq!(stored.steps[1].machine, None);
        assert!(!stored.steps[1].review);
    }

    #[test]
    fn importing_the_same_sheet_again_replaces_it_instead_of_doubling_it() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let first = import(&tx, &fiche("Soupe"), "4242", "2026-12-01", T0).unwrap();
        let mut changed = fiche("Soupe de poireaux");
        changed.steps.truncate(1);
        let again = import(&tx, &changed, "4242", "2026-12-08", T0 + 1).unwrap();
        assert_eq!(first, again, "la fiche garde son identifiant");
        let all = load_all(&tx).unwrap();
        assert_eq!(all.len(), 1, "une fiche du site = une recette ici");
        assert_eq!(all[0].title, "Soupe de poireaux");
        assert_eq!(
            all[0].steps.len(),
            1,
            "les étapes sont remplacées, pas ajoutées"
        );
        assert_eq!(
            imported_versions(&tx)
                .unwrap()
                .get("4242")
                .map(String::as_str),
            Some("2026-12-08"),
            "la date suivie est la nouvelle"
        );
    }

    #[test]
    fn a_sheet_gone_from_the_site_is_removed_and_the_cook_s_own_recipes_are_left_alone() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        import(&tx, &fiche("Soupe"), "1", "a", T0).unwrap();
        import(&tx, &fiche("Tarte"), "2", "a", T0).unwrap();
        let mine = create(
            &tx,
            &NewRecipe {
                title: "À moi".to_owned(),
                servings: 2,
                minutes: 5,
                ingredients: vec![Ingredient {
                    label: Some("Sel".to_owned()),
                    tracked: None,
                }],
                steps: vec!["Mélanger.".to_owned()],
            },
            T0,
        )
        .unwrap();
        let live: HashSet<String> = ["2".to_owned()].into_iter().collect();
        assert_eq!(delete_gone(&tx, &live).unwrap(), 1);
        let left: Vec<String> = load_all(&tx)
            .unwrap()
            .into_iter()
            .map(|r| r.title)
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.contains(&"Tarte".to_owned()), "{left:?}");
        assert!(
            left.contains(&"À moi".to_owned()),
            "une recette à moi n'est pas du site"
        );
        load(&tx, &mine).expect("elle est toujours là");
    }

    #[test]
    fn an_imported_recipe_cannot_be_rewritten_by_the_form() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let id = import(&tx, &fiche("Soupe"), "4242", "2026-12-01", T0).unwrap();
        let rewritten = NewRecipe {
            title: "La mienne".to_owned(),
            servings: 2,
            minutes: 5,
            ingredients: vec![Ingredient {
                label: Some("Sel".to_owned()),
                tracked: None,
            }],
            steps: vec!["Mélanger.".to_owned()],
        };
        assert!(matches!(
            update(&tx, &id, &rewritten, T0 + 1),
            Err(StoreError::Conflict(message)) if message.contains("source extérieure")
        ));
        assert_eq!(load(&tx, &id).unwrap().title, "Soupe");
    }

    #[test]
    fn a_sheet_with_overlong_text_is_shortened_rather_than_lost() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut long = fiche(&"T".repeat(LABEL_MAX_CHARS + 40));
        long.ingredients = vec![
            Ingredient {
                label: Some("L".repeat(LABEL_MAX_CHARS + 40)),
                tracked: None,
            },
            // Ni libellé ni produit : rien à afficher, la ligne part.
            Ingredient::default(),
        ];
        long.steps = vec![Step {
            text: "É".repeat(STEP_MAX_CHARS + 10),
            ..Step::default()
        }];
        let id = import(&tx, &long, "7", "a", T0).unwrap();
        let stored = load(&tx, &id).unwrap();
        assert_eq!(stored.title.chars().count(), LABEL_MAX_CHARS);
        assert_eq!(stored.ingredients.len(), 1);
        assert_eq!(
            stored.ingredients[0]
                .label
                .as_deref()
                .map(str::chars)
                .map(Iterator::count),
            Some(LABEL_MAX_CHARS)
        );
        assert_eq!(stored.steps[0].text.chars().count(), STEP_MAX_CHARS);
    }

    #[test]
    fn a_sheet_that_rests_for_days_is_kept_with_its_duration_brought_back_to_the_cap() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut cannele = fiche("Cannelés bordelais");
        cannele.minutes = 1580;
        import(&tx, &cannele, "255", "a", T0).expect("la fiche est gardée");
        let stored = load_all(&tx).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].minutes, MINUTES_MAX);
    }

    #[test]
    fn a_sheet_without_a_source_or_a_title_is_refused() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut own = fiche("Soupe");
        own.provenance = Provenance::Own;
        assert!(matches!(
            import(&tx, &own, "1", "a", T0),
            Err(StoreError::Invalid(message)) if message.contains("source")
        ));
        let mut nameless = fiche("   ");
        nameless.title = "\u{200b} ".to_owned();
        assert!(matches!(
            import(&tx, &nameless, "2", "a", T0),
            Err(StoreError::Invalid(message)) if message.contains("titre")
        ));
        let mut huge = fiche("Soupe");
        huge.steps = vec![Step::default(); IMPORTED_ITEMS_MAX + 1];
        assert!(matches!(
            import(&tx, &huge, "3", "a", T0),
            Err(StoreError::Invalid(message)) if message.contains("trop longue")
        ));
        assert_eq!(load_all(&tx).unwrap().len(), 0);
    }

    #[test]
    fn imported_recipes_do_not_use_up_the_room_for_the_cook_s_own() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        for api_id in 0..5 {
            import(&tx, &fiche("Soupe"), &api_id.to_string(), "a", T0).unwrap();
        }
        let own: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM recipes WHERE source_api_id IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(own, 0, "aucune des cinq ne compte comme une recette à moi");
        create(
            &tx,
            &NewRecipe {
                title: "À moi".to_owned(),
                servings: 2,
                minutes: 5,
                ingredients: vec![Ingredient {
                    label: Some("Sel".to_owned()),
                    tracked: None,
                }],
                steps: vec!["Mélanger.".to_owned()],
            },
            T0,
        )
        .expect("la saisie reste possible");
    }

    #[test]
    fn a_summary_skips_the_steps_but_keeps_what_judges_feasibility() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        import(&tx, &fiche("Soupe"), "4242", "a", T0).unwrap();
        let summaries = load_summaries(&tx).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].steps, [], "la liste n'a pas besoin des étapes");
        assert_eq!(summaries[0].ingredients.len(), 1);
        assert_eq!(summaries[0].untracked_count(), 1);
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
