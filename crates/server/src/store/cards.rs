//! Cartes d'ajout rapide en base ; les règles restent celles de `cuisine_core::cards`.

use chrono::{DateTime, Utc};
use cuisine_core::{CardId, ProductId, Qty, QuickCard, QuickCards};
use rusqlite::{Connection, Transaction};

use super::StoreError;

/// Toutes les cartes, dans l'ordre de création.
///
/// # Errors
/// Si la lecture échoue.
pub fn load(conn: &Connection) -> Result<QuickCards, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, product_id, qty, created_ms, used_ms FROM quick_cards ORDER BY rowid",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(QuickCard {
            id: CardId::new(row.get::<_, String>(0)?),
            product: ProductId::new(row.get::<_, String>(1)?),
            qty: Qty::from_hundredths(row.get(2)?),
            created: instant(row.get(3)?, 3)?,
            used: instant(row.get(4)?, 4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Enregistre l'état complet des cartes (remplace celui en base).
///
/// # Errors
/// Si l'écriture échoue (produit inconnu compris).
pub fn save(tx: &Transaction<'_>, cards: &QuickCards) -> Result<(), StoreError> {
    // Tout réécrire garde l'ordre des cartes dans celui des rowid (quelques dizaines de lignes).
    tx.execute("DELETE FROM quick_cards", [])?;
    let mut insert = tx.prepare(
        "INSERT INTO quick_cards (id, product_id, qty, created_ms, used_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for card in cards.iter() {
        insert.execute(rusqlite::params![
            card.id.as_str(),
            card.product.as_str(),
            card.qty.hundredths(),
            card.created.timestamp_millis(),
            card.used.timestamp_millis(),
        ])?;
    }
    Ok(())
}

/// Instant relu en millisecondes Unix.
fn instant(millis: i64, column: usize) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(millis)
        .ok_or(rusqlite::Error::IntegralValueOutOfRange(column, millis))
}

#[cfg(test)]
mod tests {
    use cuisine_core::{OnDuplicate, StepDirection, Unit};

    use super::*;
    use crate::store::memory_db;
    use crate::store::products::{self, tests::new_product};

    fn at(millis: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(millis).expect("instant")
    }

    #[test]
    fn cards_round_trip_with_order_and_millisecond_times() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let rice = products::create(&tx, &new_product("Riz", Unit::G)).unwrap();
        let eggs = products::create(&tx, &new_product("Œufs", Unit::Pc)).unwrap();
        let mut cards = load(&tx).unwrap();
        assert!(cards.is_empty());
        cards
            .save(
                &rice,
                Qty::units(500),
                at(1_765_000_000_123),
                OnDuplicate::Report,
            )
            .unwrap();
        let egg_card = cards
            .save(
                &eggs,
                Qty::units(6),
                at(1_765_000_001_456),
                OnDuplicate::Report,
            )
            .unwrap();
        cards.step(&egg_card, StepDirection::Up, Unit::Pc);
        cards.mark_used(&egg_card, at(1_765_000_002_789));
        // Remplacée : la carte du riz passe en dernier.
        cards
            .save(
                &rice,
                Qty::units(1000),
                at(1_765_000_003_000),
                OnDuplicate::Replace,
            )
            .unwrap();
        save(&tx, &cards).unwrap();
        tx.commit().unwrap();
        assert_eq!(load(&conn).unwrap(), cards);

        let tx = conn.transaction().unwrap();
        save(&tx, &QuickCards::default()).unwrap();
        assert!(
            load(&tx).unwrap().is_empty(),
            "l'état enregistré remplace le précédent"
        );
    }

    #[test]
    fn card_for_an_unknown_product_is_refused() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut cards = QuickCards::default();
        cards
            .save(
                &"p-deadbeef".into(),
                Qty::units(1),
                at(0),
                OnDuplicate::Report,
            )
            .unwrap();
        assert!(matches!(save(&tx, &cards), Err(StoreError::Db(_))));
    }
}
