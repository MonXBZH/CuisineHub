//! Liste de courses en base : lignes en attente, cochage en un achat, décochage exact, purge.
//!
//! Le calcul de ce qu'il faut acheter est celui de `cuisine_core::shopping_list` ; ici, on ne
//! fait que lire et écrire les lignes. Les instants (`now`) sont des secondes Unix passées par
//! l'appelant.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::NaiveDate;
use cuisine_core::{
    ListEntry, NeedSource, PendingNeed, ProductId, Qty, RecipeId, adjust_step,
    shopping_list_adjusted,
};
use rusqlite::{Connection, OptionalExtension, Transaction};

use super::{LABEL_MAX_CHARS, StoreError, checked_text, products, recipes, stock};

/// Âge au-delà duquel un achat disparaît d'« Acheté », en secondes (7 jours).
pub const KEEP_BOUGHT_SECONDS: i64 = 7 * 86_400;
/// Refus d'un cochage quand il ne reste rien en attente.
const ALREADY_CHECKED: &str = "Déjà coché.";
/// Lignes en attente, au plus : borne la liste et le calcul de chaque lecture.
pub const PENDING_MAX: i64 = 500;

/// Refuse d'ajouter `adding` lignes au-delà de [`PENDING_MAX`] lignes en attente.
fn check_room(tx: &Transaction<'_>, adding: usize) -> Result<(), StoreError> {
    let pending: i64 = tx.query_row(
        "SELECT COUNT(*) FROM shopping_items WHERE purchase_id IS NULL",
        [],
        |row| row.get(0),
    )?;
    let adding = i64::try_from(adding).unwrap_or(i64::MAX);
    if pending.saturating_add(adding) > PENDING_MAX {
        return Err(StoreError::Invalid("Liste de courses pleine.".to_owned()));
    }
    Ok(())
}

/// Ligne produit en attente, avec son identifiant (pour la supprimer).
#[derive(Debug, Clone)]
pub struct PendingLine {
    /// Ligne de `shopping_items`.
    pub id: i64,
    /// Besoin, tel que le lit `shopping_list`.
    pub need: PendingNeed,
}

/// Ligne à ajouter à la main.
#[derive(Debug, Clone)]
pub enum NewItem {
    /// Produit du catalogue (vérifié par l'appelant) et quantité non nulle.
    Product(ProductId, Qty),
    /// Article libre, sans stock.
    Free(String),
}

/// Un achat de la section « Acheté ».
#[derive(Debug, Clone)]
pub struct BoughtRow {
    /// Achat.
    pub purchase: i64,
    /// Produit acheté ; `None` pour un article libre.
    pub product: Option<ProductId>,
    /// Quantité ajoutée au stock.
    pub added: Qty,
    /// Libellé de l'article libre.
    pub label: Option<String>,
}

/// Vrai s'il y a des achats de plus de [`KEEP_BOUGHT_SECONDS`] à effacer.
///
/// # Errors
/// Si la lecture échoue.
pub fn has_expired(conn: &Connection, now: i64) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM purchases WHERE checked_at < ?1)",
        [now.saturating_sub(KEEP_BOUGHT_SECONDS)],
        |row| row.get(0),
    )?)
}

/// Efface les achats de plus de [`KEEP_BOUGHT_SECONDS`] (et leurs lignes) ; renvoie leur
/// nombre.
///
/// # Errors
/// Si la base échoue.
pub fn purge(tx: &Transaction<'_>, now: i64) -> Result<usize, StoreError> {
    Ok(tx.execute(
        "DELETE FROM purchases WHERE checked_at < ?1",
        [now.saturating_sub(KEEP_BOUGHT_SECONDS)],
    )?)
}

/// Lignes produit en attente, dans l'ordre d'ajout (titre de recette à jour).
///
/// # Errors
/// Si la lecture échoue.
pub fn pending(conn: &Connection) -> Result<Vec<PendingLine>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.product_id, s.qty, s.recipe_id, r.title, s.servings
         FROM shopping_items s LEFT JOIN recipes r ON r.id = s.recipe_id
         WHERE s.purchase_id IS NULL AND s.product_id IS NOT NULL ORDER BY s.id",
    )?;
    let rows = stmt.query_map([], |row| {
        let recipe: Option<String> = row.get(3)?;
        let title: Option<String> = row.get(4)?;
        let servings: Option<u32> = row.get(5)?;
        let source = match (recipe, title, servings.and_then(NonZeroU32::new)) {
            (Some(recipe), Some(title), Some(servings)) => NeedSource::Recipe {
                recipe: RecipeId::new(recipe),
                title,
                servings,
            },
            _ => NeedSource::Manual,
        };
        Ok(PendingLine {
            id: row.get(0)?,
            need: PendingNeed {
                product: ProductId::new(row.get::<_, String>(1)?),
                qty: Qty::from_hundredths(row.get(2)?),
                source,
            },
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Articles libres en attente `(ligne, libellé)`, du plus ancien au plus récent.
///
/// # Errors
/// Si la lecture échoue.
pub fn free(conn: &Connection) -> Result<Vec<(i64, String)>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, label FROM shopping_items
         WHERE purchase_id IS NULL AND label IS NOT NULL ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Achats, du plus récent au plus ancien.
///
/// # Errors
/// Si la lecture échoue.
pub fn bought(conn: &Connection) -> Result<Vec<BoughtRow>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.product_id, p.added_qty,
                (SELECT label FROM shopping_items
                 WHERE purchase_id = p.id AND label IS NOT NULL LIMIT 1)
         FROM purchases p ORDER BY p.checked_at DESC, p.id DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(BoughtRow {
            purchase: row.get(0)?,
            product: row.get::<_, Option<String>>(1)?.map(ProductId::new),
            added: Qty::from_hundredths(row.get(2)?),
            label: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Ajoute les besoins de la recette pour `servings` parts : un lot neuf, une ligne par produit
/// suivi (besoins du même produit additionnés). Deux ajouts font deux lots qui se cumulent.
/// Renvoie le nombre de lignes ajoutées (0 sans ingrédient suivi).
///
/// # Errors
/// [`StoreError::NotFound`] si la recette n'existe pas, [`StoreError::Invalid`] si la liste est
/// pleine ([`PENDING_MAX`]), [`StoreError::Db`] sinon.
pub fn add_recipe(
    tx: &Transaction<'_>,
    id: &RecipeId,
    servings: NonZeroU32,
    now: i64,
) -> Result<u32, StoreError> {
    let recipe = recipes::load(tx, id)?;
    let mut needs: BTreeMap<ProductId, Qty> = BTreeMap::new();
    for need in recipe.needs(servings) {
        *needs.entry(need.product).or_default() += need.qty;
    }
    let needs: Vec<(ProductId, Qty)> = needs.into_iter().filter(|(_, q)| !q.is_zero()).collect();
    check_room(tx, needs.len())?;
    // Numéro pris sur toutes les lignes, achetées comprises : un lot ne se fond jamais dans un autre.
    let batch: i64 = tx.query_row(
        "SELECT COALESCE(MAX(batch), 0) + 1 FROM shopping_items WHERE recipe_id = ?1",
        [id.as_str()],
        |row| row.get(0),
    )?;
    // Au plus `ITEMS_MAX` ingrédients : le compte tient toujours.
    let added = u32::try_from(needs.len()).unwrap_or(u32::MAX);
    for (product, qty) in needs {
        tx.execute(
            "INSERT INTO shopping_items
                 (product_id, qty, origin, recipe_id, servings, batch, created_at)
             VALUES (?1, ?2, 'recipe', ?3, ?4, ?5, ?6)",
            rusqlite::params![
                product.as_str(),
                qty.hundredths(),
                id.as_str(),
                servings.get(),
                batch,
                now
            ],
        )?;
    }
    Ok(added)
}

/// Ajoute une ligne à la main ; renvoie son identifiant.
///
/// # Errors
/// [`StoreError::Invalid`] pour un libellé refusé, une quantité nulle ou une liste pleine
/// ([`PENDING_MAX`]), [`StoreError::Db`] sinon.
pub fn add_item(tx: &Transaction<'_>, item: &NewItem, now: i64) -> Result<i64, StoreError> {
    check_room(tx, 1)?;
    match item {
        NewItem::Product(product, qty) => {
            if qty.is_zero() {
                return Err(StoreError::Invalid(
                    "La quantité doit être supérieure à zéro.".to_owned(),
                ));
            }
            tx.execute(
                "INSERT INTO shopping_items (product_id, qty, origin, created_at)
                 VALUES (?1, ?2, 'manual', ?3)",
                rusqlite::params![product.as_str(), qty.hundredths(), now],
            )?;
        }
        NewItem::Free(label) => {
            let label = checked_text(label, "Le libellé", LABEL_MAX_CHARS)?;
            tx.execute(
                "INSERT INTO shopping_items (label, origin, created_at) VALUES (?1, 'manual', ?2)",
                rusqlite::params![label, now],
            )?;
        }
    }
    Ok(tx.last_insert_rowid())
}

/// Supprime une ligne en attente (recette ou ajout à la main).
///
/// # Errors
/// [`StoreError::NotFound`] si elle n'existe pas ou n'est plus en attente, [`StoreError::Db`]
/// sinon.
pub fn delete_item(tx: &Transaction<'_>, id: i64) -> Result<(), StoreError> {
    match tx.execute(
        "DELETE FROM shopping_items WHERE id = ?1 AND purchase_id IS NULL",
        [id],
    )? {
        0 => Err(StoreError::NotFound),
        _ => Ok(()),
    }
}

/// Coche un produit le jour `today` : `amount` (par défaut `buy_qty`) entre au stock, un achat
/// mémorise ce qui est vraiment entré, toutes ses lignes en attente y passent, et une ligne
/// `minimum` s'il contribuait ; renvoie l'achat.
///
/// # Errors
/// [`StoreError::NotFound`] pour un produit inconnu, [`StoreError::Conflict`] s'il n'y a plus
/// rien à acheter (déjà coché), [`StoreError::Invalid`] pour une quantité nulle,
/// [`StoreError::Db`] sinon.
pub fn check_product(
    tx: &Transaction<'_>,
    product: &ProductId,
    amount: Option<Qty>,
    now: i64,
    today: NaiveDate,
) -> Result<i64, StoreError> {
    let catalog = products::catalog(tx)?;
    let before = stock::load(tx)?;
    let entry = line_of(tx, &catalog, &before, product, adjustment(tx, product)?)?
        .ok_or_else(|| StoreError::Conflict(ALREADY_CHECKED.to_owned()))?;
    let amount = amount.unwrap_or(entry.buy_qty);
    if amount.is_zero() {
        return Err(StoreError::Invalid(
            "La quantité doit être supérieure à zéro.".to_owned(),
        ));
    }
    stock::add(tx, &catalog, product, amount, today)?;
    // Le stock est borné à `Qty::MAX` : on mémorise ce qui est vraiment entré, pour que
    // décocher ne retire jamais plus.
    let added = stock::load(tx)?
        .qty(product)
        .saturating_sub(before.qty(product));
    tx.execute(
        "INSERT INTO purchases (product_id, added_qty, checked_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![product.as_str(), added.hundredths(), now],
    )?;
    let purchase = tx.last_insert_rowid();
    tx.execute(
        "UPDATE shopping_items SET purchase_id = ?1 WHERE product_id = ?2 AND purchase_id IS NULL",
        rusqlite::params![purchase, product.as_str()],
    )?;
    tx.execute(
        "DELETE FROM shopping_adjust WHERE product_id = ?1",
        [product.as_str()],
    )?;
    let from_minimum = minimum_share(&entry);
    if !from_minimum.is_zero() {
        tx.execute(
            "INSERT INTO shopping_items (product_id, qty, origin, created_at, purchase_id)
             VALUES (?1, ?2, 'minimum', ?3, ?4)",
            rusqlite::params![product.as_str(), from_minimum.hundredths(), now, purchase],
        )?;
    }
    Ok(purchase)
}

/// La ligne de `product` avec le réglage `delta` ; `None` s'il n'y a rien à acheter.
///
/// # Errors
/// [`StoreError::NotFound`] pour un produit inconnu, [`StoreError::Db`] sinon.
fn line_of(
    tx: &Transaction<'_>,
    catalog: &cuisine_core::Catalog,
    stock: &cuisine_core::Stock,
    product: &ProductId,
    delta: i64,
) -> Result<Option<ListEntry>, StoreError> {
    if catalog.get(product).is_none() {
        return Err(StoreError::NotFound);
    }
    let needs: Vec<PendingNeed> = pending(tx)?
        .into_iter()
        .map(|line| line.need)
        .filter(|need| &need.product == product)
        .collect();
    let minimums: BTreeMap<ProductId, Qty> = products::minimums(tx)?
        .into_iter()
        .filter(|(id, _)| id == product)
        .collect();
    let adjust = BTreeMap::from([(product.clone(), delta)]);
    Ok(shopping_list_adjusted(stock, catalog, &minimums, &needs, &adjust).pop())
}

/// Réglages à la main en cours, en centièmes signés par produit.
///
/// # Errors
/// [`StoreError::Db`].
pub fn adjustments(conn: &Connection) -> Result<BTreeMap<ProductId, i64>, StoreError> {
    let mut statement = conn.prepare("SELECT product_id, delta FROM shopping_adjust")?;
    let rows = statement.query_map([], |row| {
        Ok((ProductId::new(row.get::<_, String>(0)?), row.get(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Efface les réglages au −/+ des produits que la liste n'achète plus, réglage compris : un
/// réglage positif garde sa ligne, un réglage négatif s'oublie quand elle tombe à zéro.
///
/// # Errors
/// [`StoreError::Db`].
pub fn forget_stale(tx: &Transaction<'_>) -> Result<(), StoreError> {
    let adjusted = adjustments(tx)?;
    if adjusted.is_empty() {
        return Ok(());
    }
    let needs: Vec<PendingNeed> = pending(tx)?.into_iter().map(|line| line.need).collect();
    let list = shopping_list_adjusted(
        &stock::load(tx)?,
        &products::catalog(tx)?,
        &products::minimums(tx)?,
        &needs,
        &adjusted,
    );
    for product in adjusted.keys() {
        if !list.iter().any(|entry| &entry.product == product) {
            tx.execute(
                "DELETE FROM shopping_adjust WHERE product_id = ?1",
                [product.as_str()],
            )?;
        }
    }
    Ok(())
}

fn adjustment(conn: &Connection, product: &ProductId) -> Result<i64, StoreError> {
    Ok(conn
        .query_row(
            "SELECT delta FROM shopping_adjust WHERE product_id = ?1",
            [product.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// −/+ d'un pas du produit sur sa ligne de courses ; le réglage reste jusqu'au cochage.
///
/// # Errors
/// [`StoreError::NotFound`] pour un produit inconnu, [`StoreError::Conflict`] s'il n'est plus
/// à acheter, [`StoreError::Db`] sinon.
pub fn step_product(tx: &Transaction<'_>, product: &ProductId, up: bool) -> Result<(), StoreError> {
    let catalog = products::catalog(tx)?;
    let computed = line_of(tx, &catalog, &stock::load(tx)?, product, 0)?;
    let current = adjustment(tx, product)?;
    // Sans ligne à acheter, seule une ligne de recette couverte par le stock se règle.
    let covered = pending(tx)?
        .iter()
        .any(|line| &line.need.product == product);
    if computed.is_none() && current == 0 && !covered {
        return Err(StoreError::Conflict(ALREADY_CHECKED.to_owned()));
    }
    let base = computed.map_or(Qty::ZERO, |entry| entry.to_buy);
    let step = catalog.get(product).map_or(Qty::units(1), |p| p.step);
    let delta = adjust_step(base, current, step, up);
    if delta == 0 {
        tx.execute(
            "DELETE FROM shopping_adjust WHERE product_id = ?1",
            [product.as_str()],
        )?;
    } else {
        tx.execute(
            "INSERT INTO shopping_adjust (product_id, delta) VALUES (?1, ?2)
             ON CONFLICT (product_id) DO UPDATE SET delta = excluded.delta",
            rusqlite::params![product.as_str(), delta],
        )?;
    }
    Ok(())
}

/// Part du manque due au minimum : `max(0, recettes + minimum − stock) − max(0, recettes − stock)`.
fn minimum_share(entry: &cuisine_core::ListEntry) -> Qty {
    let recipes: Qty = entry
        .needs
        .iter()
        .filter(|n| !matches!(n.source, NeedSource::Manual))
        .map(|n| n.qty)
        .sum();
    let with = (recipes + entry.minimum.unwrap_or(Qty::ZERO)).saturating_sub(entry.have);
    with.saturating_sub(recipes.saturating_sub(entry.have))
}

/// Coche un article libre : un achat sans produit ni stock ; renvoie l'achat.
///
/// # Errors
/// [`StoreError::NotFound`] pour une ligne inconnue, [`StoreError::Conflict`] si elle est déjà
/// cochée, [`StoreError::Invalid`] pour une ligne produit (elle se coche avec son produit),
/// [`StoreError::Db`] sinon.
pub fn check_item(tx: &Transaction<'_>, id: i64, now: i64) -> Result<i64, StoreError> {
    let (product, purchase): (Option<String>, Option<i64>) = tx
        .query_row(
            "SELECT product_id, purchase_id FROM shopping_items WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    if purchase.is_some() {
        return Err(StoreError::Conflict(ALREADY_CHECKED.to_owned()));
    }
    if product.is_some() {
        return Err(StoreError::Invalid(
            "Cette ligne se coche avec son produit.".to_owned(),
        ));
    }
    tx.execute(
        "INSERT INTO purchases (product_id, added_qty, checked_at) VALUES (NULL, 0, ?1)",
        [now],
    )?;
    let purchase = tx.last_insert_rowid();
    tx.execute(
        "UPDATE shopping_items SET purchase_id = ?1 WHERE id = ?2",
        [purchase, id],
    )?;
    Ok(purchase)
}

/// Défait exactement un achat : ses lignes reviennent en attente, sa ligne `minimum` disparaît,
/// sa quantité quitte le stock (jamais sous zéro), puis l'achat est supprimé. Cet ordre compte :
/// supprimer l'achat d'abord emporterait ses lignes (`ON DELETE CASCADE`).
///
/// # Errors
/// [`StoreError::NotFound`] pour un achat inconnu, [`StoreError::Db`] sinon.
pub fn uncheck(tx: &Transaction<'_>, purchase: i64) -> Result<(), StoreError> {
    let (product, added): (Option<String>, u64) = tx
        .query_row(
            "SELECT product_id, added_qty FROM purchases WHERE id = ?1",
            [purchase],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    tx.execute(
        "UPDATE shopping_items SET purchase_id = NULL
         WHERE purchase_id = ?1 AND origin <> 'minimum'",
        [purchase],
    )?;
    tx.execute(
        "DELETE FROM shopping_items WHERE purchase_id = ?1 AND origin = 'minimum'",
        [purchase],
    )?;
    if let Some(product) = product {
        stock::remove(tx, &ProductId::new(product), Qty::from_hundredths(added))?;
    }
    tx.execute("DELETE FROM purchases WHERE id = ?1", [purchase])?;
    Ok(())
}

/// Vide « Acheté » (achats et leurs lignes) sans toucher au stock ; renvoie le nombre d'achats.
///
/// # Errors
/// Si la base échoue.
pub fn clear_bought(tx: &Transaction<'_>) -> Result<usize, StoreError> {
    Ok(tx.execute("DELETE FROM purchases", [])?)
}

#[cfg(test)]
mod tests {
    use cuisine_core::Unit;

    use super::*;
    use crate::store::memory_db;
    use crate::store::products::{self, tests::new_product};

    #[test]
    fn purge_keeps_exactly_seven_days() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let now = 1_800_000_000;
        tx.execute_batch(&format!(
            "INSERT INTO purchases (checked_at) VALUES ({}), ({})",
            now - KEEP_BOUGHT_SECONDS,
            now - KEEP_BOUGHT_SECONDS - 1
        ))
        .unwrap();
        assert_eq!(purge(&tx, now).unwrap(), 1);
        assert_eq!(bought(&tx).unwrap().len(), 1);
    }

    #[test]
    fn near_the_cap_uncheck_removes_only_what_check_added() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = products::create(&tx, &new_product("Lait", Unit::Ml)).unwrap();
        let almost_full = Qty::MAX.hundredths() - 50;
        tx.execute(
            "INSERT INTO stock (product_id, qty) VALUES (?1, ?2)",
            rusqlite::params![milk.as_str(), almost_full],
        )
        .unwrap();
        add_item(&tx, &NewItem::Product(milk.clone(), Qty::units(1000)), 1).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();

        let purchase = check_product(&tx, &milk, None, 2, today).unwrap();

        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::MAX);
        let added: u64 = tx
            .query_row(
                "SELECT added_qty FROM purchases WHERE id = ?1",
                [purchase],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(added, 50);
        uncheck(&tx, purchase).unwrap();
        assert_eq!(
            stock::load(&tx).unwrap().qty(&milk),
            Qty::from_hundredths(almost_full)
        );
    }

    #[test]
    fn minimum_share_counts_only_what_the_minimum_adds() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut milk = new_product("Lait", Unit::Ml);
        milk.minimum = Some(Qty::units(2000));
        let milk = products::create(&tx, &milk).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let catalog = products::catalog(&tx).unwrap();
        stock::add(&tx, &catalog, &milk, Qty::units(500), today).unwrap();
        let item = NewItem::Product(milk.clone(), Qty::units(1000));
        add_item(&tx, &item, 1).unwrap();
        // Minimum 2 L, stock 0,5 L, 1 L à la main : 1,5 L dû au minimum, 2,5 L à acheter.
        let purchase = check_product(&tx, &milk, None, 2, today).unwrap();
        let share: u64 = tx
            .query_row(
                "SELECT qty FROM shopping_items WHERE origin = 'minimum' AND purchase_id = ?1",
                [purchase],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(Qty::from_hundredths(share), Qty::units(1500));
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::units(3500));
    }
}
