//! Scan des codes-barres en base : lien code → produit, événements de scan (pour l'annuler) et
//! cache des réponses d'Open Food Facts.

use chrono::NaiveDate;
use cuisine_core::{Barcode, ProductId, Qty};
use rusqlite::{Connection, OptionalExtension, Transaction};

use super::{StoreError, check_cap, products, stock};

/// Délai, en secondes, pendant lequel un scan peut être annulé.
pub const UNDO_SECONDS: u32 = 900;

/// Âge, en secondes, au-delà duquel un événement de scan est purgé.
const EVENTS_KEEP_SECONDS: i64 = 86_400;

/// Refus d'une annulation hors délai, déjà faite ou à l'horloge reculée.
const TOO_LATE: &str = "Trop tard pour annuler.";

/// Nombre maximal de codes rattachés à des produits.
const BARCODES_MAX: i64 = 10_000;

/// Durée de validité d'une réponse « trouvé » d'Open Food Facts, en secondes (30 jours).
const FOUND_TTL_SECONDS: i64 = 30 * 86_400;

/// Durée de validité d'une réponse « inconnu », en secondes (1 jour).
const UNKNOWN_TTL_SECONDS: i64 = 86_400;

/// Produit rattaché à `code`, s'il y en a un.
///
/// # Errors
/// [`StoreError::Db`] si la lecture échoue.
pub fn product_for(conn: &Connection, code: &Barcode) -> Result<Option<ProductId>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT product_id FROM barcodes WHERE code = ?1",
            [code.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(ProductId::new))
}

/// Rattache `code` à `product` à l'instant `now` ; sans effet si le lien existe déjà.
///
/// # Errors
/// [`StoreError::NotFound`] pour un produit inconnu, [`StoreError::Conflict`] si le code est
/// déjà rattaché à un autre produit, [`StoreError::Invalid`] au-delà de 10 000 codes,
/// [`StoreError::Db`] sinon.
pub fn link(
    tx: &Transaction<'_>,
    code: &Barcode,
    product: &ProductId,
    now: i64,
) -> Result<(), StoreError> {
    if let Some(existing) = product_for(tx, code)? {
        return if existing == *product {
            Ok(())
        } else {
            Err(StoreError::Conflict(
                "Ce code est déjà rattaché à un autre produit.".to_owned(),
            ))
        };
    }
    if products::catalog(tx)?.get(product).is_none() {
        return Err(StoreError::NotFound);
    }
    check_cap(
        tx,
        "barcodes",
        BARCODES_MAX,
        "Trop de codes-barres (10 000 au plus).",
    )?;
    tx.execute(
        "INSERT INTO barcodes (code, product_id, created_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![code.as_str(), product.as_str(), now],
    )?;
    Ok(())
}

/// Un scan enregistré.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Added {
    /// Identifiant de l'événement, à donner à [`undo`].
    pub undo: i64,
    /// Quantité réellement ajoutée au stock.
    pub added: Qty,
}

/// Ajoute un paquet de `product` au stock le jour `today` et enregistre le scan à l'instant
/// `now` ; purge les événements de plus d'un jour.
///
/// # Errors
/// [`StoreError::NotFound`] pour un produit inconnu, [`StoreError::Db`] sinon.
pub fn add_pack(
    tx: &Transaction<'_>,
    product: &ProductId,
    today: NaiveDate,
    now: i64,
) -> Result<Added, StoreError> {
    let catalog = products::catalog(tx)?;
    let pack = catalog.get(product).ok_or(StoreError::NotFound)?.pack;
    tx.execute(
        "DELETE FROM scan_events WHERE created_at < ?1",
        [now.saturating_sub(EVENTS_KEEP_SECONDS)],
    )?;
    let before = stock::load(tx)?.qty(product);
    stock::add(tx, &catalog, product, pack, today)?;
    // `Stock::add` sature à `Qty::MAX` : on enregistre ce qui est réellement entré.
    let added = Qty::from_hundredths(
        stock::load(tx)?
            .qty(product)
            .hundredths()
            .saturating_sub(before.hundredths()),
    );
    tx.execute(
        "INSERT INTO scan_events (product_id, added, created_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![product.as_str(), added.hundredths(), now],
    )?;
    Ok(Added {
        undo: tx.last_insert_rowid(),
        added,
    })
}

/// Annule le scan `event` à l'instant `now` : retire du stock ce qu'il avait ajouté (sans passer
/// sous zéro) ; le lien code → produit est gardé.
///
/// # Errors
/// [`StoreError::NotFound`] pour un scan inconnu, [`StoreError::Conflict`] au-delà de
/// [`UNDO_SECONDS`] ou s'il est déjà annulé, [`StoreError::Db`] sinon.
pub fn undo(tx: &Transaction<'_>, event: i64, now: i64) -> Result<(), StoreError> {
    let (product, added, created_at, undone) = tx
        .query_row(
            "SELECT product_id, added, created_at, undone FROM scan_events WHERE id = ?1",
            [event],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, bool>(3)?,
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
    stock::remove(tx, &ProductId::new(product), Qty::from_hundredths(added))?;
    tx.execute("UPDATE scan_events SET undone = 1 WHERE id = ?1", [event])?;
    Ok(())
}

/// Réponse d'Open Food Facts mémorisée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cached {
    /// Le code est connu d'Open Food Facts.
    pub found: bool,
    /// Nom du produit.
    pub name: Option<String>,
    /// Marques.
    pub brands: Option<String>,
    /// Contenance, telle qu'écrite.
    pub quantity: Option<String>,
    /// Catégories.
    pub categories: Vec<String>,
}

/// Réponse mémorisée pour `code`, si elle est encore valable à `now` (30 jours si trouvé, un
/// jour si inconnu).
///
/// # Errors
/// [`StoreError::Db`] si la lecture échoue ou si les catégories stockées sont illisibles.
pub fn cached(conn: &Connection, code: &Barcode, now: i64) -> Result<Option<Cached>, StoreError> {
    let row = conn
        .query_row(
            "SELECT found, name, brands, quantity, categories, fetched_at
             FROM off_cache WHERE code = ?1",
            [code.as_str()],
            |row| {
                Ok((
                    Cached {
                        found: row.get(0)?,
                        name: row.get(1)?,
                        brands: row.get(2)?,
                        quantity: row.get(3)?,
                        categories: Vec::new(),
                    },
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((mut answer, categories, fetched_at)) = row else {
        return Ok(None);
    };
    let ttl = if answer.found {
        FOUND_TTL_SECONDS
    } else {
        UNKNOWN_TTL_SECONDS
    };
    if now.saturating_sub(fetched_at) > ttl {
        return Ok(None);
    }
    // Catégories illisibles : on traite l'entrée comme absente, elle sera réécrite au prochain appel.
    let Ok(categories) = serde_json::from_str(&categories) else {
        return Ok(None);
    };
    answer.categories = categories;
    Ok(Some(answer))
}

/// Mémorise la réponse d'Open Food Facts pour `code` et purge les entrées de plus de 30 jours.
///
/// # Errors
/// [`StoreError::Db`] si l'écriture échoue.
pub fn remember(
    tx: &Transaction<'_>,
    code: &Barcode,
    answer: &Cached,
    now: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM off_cache WHERE fetched_at < ?1",
        [now.saturating_sub(FOUND_TTL_SECONDS)],
    )?;
    // Un code inconnu ne garde aucun détail, quoi que l'appelant ait passé.
    let empty = Cached {
        found: false,
        name: None,
        brands: None,
        quantity: None,
        categories: Vec::new(),
    };
    let answer = if answer.found { answer } else { &empty };
    let categories = serde_json::to_string(&answer.categories)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    tx.execute(
        "INSERT INTO off_cache (code, found, name, brands, quantity, categories, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (code) DO UPDATE SET found = excluded.found, name = excluded.name,
             brands = excluded.brands, quantity = excluded.quantity,
             categories = excluded.categories, fetched_at = excluded.fetched_at",
        rusqlite::params![
            code.as_str(),
            answer.found,
            answer.name,
            answer.brands,
            answer.quantity,
            categories,
            now
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use cuisine_core::Unit;

    use super::*;
    use crate::store::memory_db;
    use crate::store::products::tests::new_product;

    const T0: i64 = 1_000_000;
    const DAY: i64 = 86_400;

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 17).expect("date")
    }

    fn code(text: &str) -> Barcode {
        Barcode::parse(text).unwrap()
    }

    fn nutella() -> Barcode {
        code("3017620422003")
    }

    fn milk(tx: &Transaction<'_>) -> ProductId {
        products::create(tx, &new_product("Lait", Unit::Ml)).unwrap()
    }

    fn answer(found: bool) -> Cached {
        if !found {
            return Cached {
                found,
                name: None,
                brands: None,
                quantity: None,
                categories: Vec::new(),
            };
        }
        Cached {
            found,
            name: Some("Lait demi-écrémé".to_owned()),
            brands: None,
            quantity: Some("1 l".to_owned()),
            categories: vec!["en:milks".to_owned(), "en:dairies".to_owned()],
        }
    }

    #[test]
    fn link_then_product_for_finds_the_product() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        assert_eq!(product_for(&tx, &nutella()).unwrap(), None);
        link(&tx, &nutella(), &milk, T0).unwrap();
        assert_eq!(product_for(&tx, &nutella()).unwrap(), Some(milk));
    }

    #[test]
    fn link_twice_to_same_product_is_fine() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        link(&tx, &nutella(), &milk, T0).unwrap();
        link(&tx, &nutella(), &milk, T0 + 5).unwrap();
        assert_eq!(product_for(&tx, &nutella()).unwrap(), Some(milk));
    }

    #[test]
    fn link_to_other_product_is_conflict_and_keeps_first() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let flour = products::create(&tx, &new_product("Farine", Unit::G)).unwrap();
        link(&tx, &nutella(), &milk, T0).unwrap();
        assert!(matches!(
            link(&tx, &nutella(), &flour, T0),
            Err(StoreError::Conflict(m)) if m == "Ce code est déjà rattaché à un autre produit."
        ));
        assert_eq!(product_for(&tx, &nutella()).unwrap(), Some(milk));
    }

    #[test]
    fn link_to_unknown_product_is_not_found() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let ghost = ProductId::new("p-inconnu".to_owned());
        assert!(matches!(
            link(&tx, &nutella(), &ghost, T0),
            Err(StoreError::NotFound)
        ));
        assert_eq!(product_for(&tx, &nutella()).unwrap(), None);
    }

    #[test]
    fn link_is_refused_beyond_the_cap() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        tx.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2)
             INSERT INTO barcodes (code, product_id, created_at)
             SELECT printf('%013d', i), ?1, 0 FROM n",
            rusqlite::params![milk.as_str(), BARCODES_MAX],
        )
        .unwrap();
        assert!(matches!(
            link(&tx, &nutella(), &milk, T0),
            Err(StoreError::Invalid(_))
        ));
    }

    #[test]
    fn add_pack_adds_the_pack_and_records_it() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let added = add_pack(&tx, &milk, day(), T0).unwrap();
        assert_eq!(added.added, Qty::units(1000));
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::units(1000));
        let (stored, at): (i64, i64) = tx
            .query_row(
                "SELECT added, created_at FROM scan_events WHERE id = ?1",
                [added.undo],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, 100_000, "centièmes");
        assert_eq!(at, T0);
    }

    #[test]
    fn add_pack_to_unknown_product_is_not_found() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let ghost = ProductId::new("p-inconnu".to_owned());
        assert!(matches!(
            add_pack(&tx, &ghost, day(), T0),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn undo_removes_exactly_what_was_added_and_keeps_the_link() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        link(&tx, &nutella(), &milk, T0).unwrap();
        let first = add_pack(&tx, &milk, day(), T0).unwrap();
        add_pack(&tx, &milk, day(), T0 + 1).unwrap();
        undo(&tx, first.undo, T0 + 2).unwrap();
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::units(1000));
        assert_eq!(product_for(&tx, &nutella()).unwrap(), Some(milk));
    }

    #[test]
    fn undo_clamps_at_zero_when_stock_was_lowered() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let added = add_pack(&tx, &milk, day(), T0).unwrap();
        stock::remove(&tx, &milk, Qty::units(800)).unwrap();
        undo(&tx, added.undo, T0 + 1).unwrap();
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::ZERO);
    }

    #[test]
    fn undo_at_900_seconds_is_accepted_and_901_refused() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let added = add_pack(&tx, &milk, day(), T0).unwrap();
        assert!(matches!(
            undo(&tx, added.undo, T0 + 901),
            Err(StoreError::Conflict(m)) if m == TOO_LATE
        ));
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::units(1000));
        undo(&tx, added.undo, T0 + 900).unwrap();
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::ZERO);
    }

    #[test]
    fn undo_twice_is_conflict() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let added = add_pack(&tx, &milk, day(), T0).unwrap();
        add_pack(&tx, &milk, day(), T0).unwrap();
        undo(&tx, added.undo, T0 + 1).unwrap();
        assert!(matches!(
            undo(&tx, added.undo, T0 + 2),
            Err(StoreError::Conflict(m)) if m == TOO_LATE
        ));
        assert_eq!(stock::load(&tx).unwrap().qty(&milk), Qty::units(1000));
    }

    #[test]
    fn undo_with_clock_behind_is_conflict() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let added = add_pack(&tx, &milk, day(), T0).unwrap();
        assert!(matches!(
            undo(&tx, added.undo, T0 - 1),
            Err(StoreError::Conflict(m)) if m == TOO_LATE
        ));
    }

    #[test]
    fn undo_of_unknown_event_is_not_found() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        assert!(matches!(undo(&tx, 42, T0), Err(StoreError::NotFound)));
    }

    #[test]
    fn events_older_than_a_day_are_purged_on_next_scan() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let old = add_pack(&tx, &milk, day(), T0).unwrap();
        let edge = add_pack(&tx, &milk, day(), T0 + 1).unwrap();
        add_pack(&tx, &milk, day(), T0 + DAY + 1).unwrap();
        let count = |id: i64| -> i64 {
            tx.query_row(
                "SELECT COUNT(*) FROM scan_events WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(count(old.undo), 0, "plus d'un jour : purgé");
        assert_eq!(count(edge.undo), 1, "exactement un jour : gardé");
    }

    #[test]
    fn cache_found_lasts_30_days_unknown_lasts_1_day() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (hit, miss) = (nutella(), code("96385074"));
        remember(&tx, &hit, &answer(true), T0).unwrap();
        remember(&tx, &miss, &answer(false), T0).unwrap();
        assert_eq!(
            cached(&tx, &hit, T0 + 29 * DAY).unwrap(),
            Some(answer(true))
        );
        assert_eq!(cached(&tx, &hit, T0 + 31 * DAY).unwrap(), None);
        assert_eq!(
            cached(&tx, &miss, T0 + 23 * 3600).unwrap(),
            Some(answer(false))
        );
        assert_eq!(cached(&tx, &miss, T0 + 25 * 3600).unwrap(), None);
    }

    #[test]
    fn remember_replaces_the_previous_answer_and_purges_old_entries() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (hit, other) = (nutella(), code("96385074"));
        remember(&tx, &other, &answer(true), T0).unwrap();
        remember(&tx, &hit, &answer(false), T0 + 31 * DAY).unwrap();
        remember(&tx, &hit, &answer(true), T0 + 31 * DAY + 1).unwrap();
        assert_eq!(
            cached(&tx, &hit, T0 + 31 * DAY + 2).unwrap(),
            Some(answer(true))
        );
        let rows: i64 = tx
            .query_row("SELECT COUNT(*) FROM off_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1, "l'entrée de 31 jours est purgée");
    }

    #[test]
    fn undo_ids_are_never_reused_after_a_purge() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let milk = milk(&tx);
        let old = add_pack(&tx, &milk, day(), T0).unwrap();
        tx.execute("DELETE FROM scan_events", []).unwrap();
        let new = add_pack(&tx, &milk, day(), T0 + 1).unwrap();
        assert!(new.undo > old.undo);
    }

    #[test]
    fn unreadable_categories_are_a_cache_miss() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "INSERT INTO off_cache (code, found, categories, fetched_at)
             VALUES (?1, 1, '{\"a\":1}', ?2)",
            rusqlite::params![nutella().as_str(), T0],
        )
        .unwrap();
        assert_eq!(cached(&tx, &nutella(), T0).unwrap(), None);
    }

    #[test]
    fn remember_unknown_stores_no_details() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut noisy = answer(true);
        noisy.found = false;
        remember(&tx, &nutella(), &noisy, T0).unwrap();
        let got = cached(&tx, &nutella(), T0).unwrap().unwrap();
        assert_eq!(
            got,
            Cached {
                found: false,
                name: None,
                brands: None,
                quantity: None,
                categories: vec![]
            }
        );
    }

    #[test]
    fn cache_without_optional_fields_round_trips() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let bare = Cached {
            found: true,
            name: None,
            brands: None,
            quantity: None,
            categories: Vec::new(),
        };
        remember(&tx, &nutella(), &bare, T0).unwrap();
        assert_eq!(cached(&tx, &nutella(), T0).unwrap(), Some(bare));
    }
}
