//! Stock en base : chaque écriture relit la ligne du produit, applique la règle de
//! `cuisine_core::Stock` et réécrit le résultat.

use std::num::NonZeroU32;

use chrono::{Datelike, NaiveDate};
use cuisine_core::{Catalog, ProductId, Qty, Recipe, Stock, StockEntry};
use rusqlite::{Connection, OptionalExtension, Row, Transaction};

use super::{StoreError, text_conversion_error};

/// Années de péremption acceptées : au-delà, c'est une faute de frappe.
const EXPIRY_YEARS: std::ops::RangeInclusive<i32> = 2000..=2200;

/// Format des dates de péremption en base.
const DATE_FORMAT: &str = "%Y-%m-%d";

/// Tout le stock.
///
/// # Errors
/// Si la lecture échoue.
pub fn load(conn: &Connection) -> Result<Stock, StoreError> {
    let mut stmt = conn.prepare("SELECT product_id, qty, expires FROM stock")?;
    let rows = stmt.query_map([], read_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Ajoute `qty` d'un produit le jour `today` (péremption estimée par `shelf_days`).
///
/// # Errors
/// [`StoreError::NotFound`] si le produit n'est pas au catalogue, [`StoreError::Db`] sinon.
pub fn add(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    product: &ProductId,
    qty: Qty,
    today: NaiveDate,
) -> Result<(), StoreError> {
    if catalog.get(product).is_none() {
        return Err(StoreError::NotFound);
    }
    let mut stock = load_one(tx, product)?;
    stock.add(catalog, product, qty, today);
    write_one(tx, &stock, product)
}

/// Retire jusqu'à `qty`, sans passer sous zéro ; renvoie ce qui a vraiment été retiré.
///
/// # Errors
/// Si la base échoue.
pub fn remove(tx: &Transaction<'_>, product: &ProductId, qty: Qty) -> Result<Qty, StoreError> {
    let mut stock = load_one(tx, product)?;
    let removed = stock.remove(product, qty);
    write_one(tx, &stock, product)?;
    Ok(removed)
}

/// Retire ce qu'a consommé `recipe` pour `servings` parts (`Stock::cook`, jamais sous zéro) ;
/// renvoie les quantités réellement retirées.
///
/// # Errors
/// Si la base échoue.
pub fn cook(
    tx: &Transaction<'_>,
    recipe: &Recipe,
    servings: NonZeroU32,
) -> Result<Vec<(ProductId, Qty)>, StoreError> {
    let mut stock = load(tx)?;
    let removed = stock.cook(recipe, servings);
    for (product, _) in &removed {
        write_one(tx, &stock, product)?;
    }
    Ok(removed)
}

/// Fixe la quantité : une hausse compte comme un ajout de la différence, une baisse comme un
/// retrait.
///
/// # Errors
/// [`StoreError::NotFound`] si le produit n'est pas au catalogue, [`StoreError::Db`] sinon.
pub fn set(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    product: &ProductId,
    qty: Qty,
    today: NaiveDate,
) -> Result<(), StoreError> {
    if catalog.get(product).is_none() {
        return Err(StoreError::NotFound);
    }
    let mut stock = load_one(tx, product)?;
    let current = stock.qty(product);
    if qty > current {
        stock.add(catalog, product, qty.saturating_sub(current), today);
    } else {
        stock.remove(product, current.saturating_sub(qty));
    }
    write_one(tx, &stock, product)
}

/// Fixe ou efface la péremption d'un produit en stock ; sans effet s'il n'y a jamais été.
///
/// # Errors
/// [`StoreError::Invalid`] pour une année hors de 2000 à 2200, [`StoreError::Db`] si la base
/// échoue.
pub fn set_expiry(
    tx: &Transaction<'_>,
    product: &ProductId,
    date: Option<NaiveDate>,
) -> Result<(), StoreError> {
    if date.is_some_and(|d| !EXPIRY_YEARS.contains(&d.year())) {
        return Err(StoreError::Invalid(
            "La date de péremption doit être entre l'an 2000 et l'an 2200.".to_owned(),
        ));
    }
    let mut stock = load_one(tx, product)?;
    stock.set_expiry(product, date);
    write_one(tx, &stock, product)
}

/// Stock réduit à la ligne d'un produit (vide s'il n'a jamais été en stock).
fn load_one(conn: &Connection, product: &ProductId) -> Result<Stock, StoreError> {
    let row = conn
        .query_row(
            "SELECT product_id, qty, expires FROM stock WHERE product_id = ?1",
            [product.as_str()],
            read_row,
        )
        .optional()?;
    Ok(row.into_iter().collect())
}

/// Ligne `(product_id, qty, expires)`.
fn read_row(row: &Row<'_>) -> rusqlite::Result<(ProductId, StockEntry)> {
    let expires = row
        .get::<_, Option<String>>(2)?
        .map(|text| NaiveDate::parse_from_str(&text, DATE_FORMAT))
        .transpose()
        .map_err(|e| text_conversion_error(2, e))?;
    Ok((
        ProductId::new(row.get::<_, String>(0)?),
        StockEntry {
            qty: Qty::from_hundredths(row.get(1)?),
            expires,
        },
    ))
}

/// Réécrit la ligne d'un produit ; rien si le produit n'y est pas (jamais en stock).
fn write_one(tx: &Transaction<'_>, stock: &Stock, product: &ProductId) -> Result<(), StoreError> {
    let Some(entry) = stock.get(product) else {
        return Ok(());
    };
    tx.execute(
        "INSERT INTO stock (product_id, qty, expires) VALUES (?1, ?2, ?3)
         ON CONFLICT (product_id) DO UPDATE SET qty = excluded.qty, expires = excluded.expires",
        rusqlite::params![
            product.as_str(),
            entry.qty.hundredths(),
            entry.expires.map(|d| d.format(DATE_FORMAT).to_string()),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use cuisine_core::Unit;

    use super::*;
    use crate::store::memory_db;
    use crate::store::products::{self, tests::new_product};

    fn day(date: &str) -> NaiveDate {
        NaiveDate::parse_from_str(date, "%Y-%m-%d").expect("date")
    }

    /// Lait (conservation 7 jours) et sel (sans conservation).
    fn setup(tx: &Transaction<'_>) -> (Catalog, ProductId, ProductId) {
        let mut milk = new_product("Lait", Unit::Ml);
        milk.shelf_days = Some(7);
        let milk = products::create(tx, &milk).unwrap();
        let salt = products::create(tx, &new_product("Sel", Unit::G)).unwrap();
        (products::catalog(tx).unwrap(), milk, salt)
    }

    #[test]
    fn add_then_remove_beyond_stock_reaches_zero_and_clears_expiry() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (catalog, milk, _) = setup(&tx);
        add(&tx, &catalog, &milk, Qty::units(1000), day("2026-12-08")).unwrap();
        let entry = *load(&tx).unwrap().get(&milk).unwrap();
        assert_eq!(entry.qty, Qty::units(1000));
        assert_eq!(entry.expires, Some(day("2026-12-15")));
        assert_eq!(
            remove(&tx, &milk, Qty::units(1500)).unwrap(),
            Qty::units(1000)
        );
        tx.commit().unwrap();
        let entry = *load(&conn).unwrap().get(&milk).unwrap();
        assert_eq!(
            (entry.qty, entry.expires),
            (Qty::ZERO, None),
            "épuisé, reste listé"
        );
    }

    #[test]
    fn remove_of_a_product_never_in_stock_removes_nothing() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (_, _, salt) = setup(&tx);
        assert_eq!(remove(&tx, &salt, Qty::units(5)).unwrap(), Qty::ZERO);
        assert!(load(&tx).unwrap().get(&salt).is_none());
    }

    #[test]
    fn set_upwards_is_an_add_that_estimates_expiry() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (catalog, milk, salt) = setup(&tx);
        set(&tx, &catalog, &milk, Qty::units(500), day("2026-12-08")).unwrap();
        set(
            &tx,
            &catalog,
            &salt,
            Qty::from_hundredths(12_345),
            day("2026-12-08"),
        )
        .unwrap();
        let stock = load(&tx).unwrap();
        assert_eq!(stock.get(&milk).unwrap().qty, Qty::units(500));
        assert_eq!(stock.get(&milk).unwrap().expires, Some(day("2026-12-15")));
        assert_eq!(stock.get(&salt).unwrap().qty, Qty::from_hundredths(12_345));
        assert_eq!(stock.get(&salt).unwrap().expires, None);
        // Nouvelle hausse plus tard : la date la plus proche est gardée.
        set(&tx, &catalog, &milk, Qty::units(800), day("2026-12-10")).unwrap();
        let entry = *load(&tx).unwrap().get(&milk).unwrap();
        assert_eq!(
            (entry.qty, entry.expires),
            (Qty::units(800), Some(day("2026-12-15")))
        );
    }

    #[test]
    fn set_downwards_is_a_removal() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (catalog, milk, _) = setup(&tx);
        add(&tx, &catalog, &milk, Qty::units(1000), day("2026-12-08")).unwrap();
        set(&tx, &catalog, &milk, Qty::units(250), day("2026-12-09")).unwrap();
        let entry = *load(&tx).unwrap().get(&milk).unwrap();
        assert_eq!(
            (entry.qty, entry.expires),
            (Qty::units(250), Some(day("2026-12-15")))
        );
        set(&tx, &catalog, &milk, Qty::ZERO, day("2026-12-09")).unwrap();
        let entry = *load(&tx).unwrap().get(&milk).unwrap();
        assert_eq!((entry.qty, entry.expires), (Qty::ZERO, None));
    }

    #[test]
    fn set_expiry_overrides_and_clears_the_date() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (catalog, milk, salt) = setup(&tx);
        add(&tx, &catalog, &milk, Qty::units(1000), day("2026-12-08")).unwrap();
        set_expiry(&tx, &milk, Some(day("2027-01-02"))).unwrap();
        assert_eq!(
            load(&tx).unwrap().get(&milk).unwrap().expires,
            Some(day("2027-01-02"))
        );
        set_expiry(&tx, &milk, None).unwrap();
        assert_eq!(load(&tx).unwrap().get(&milk).unwrap().expires, None);
        set_expiry(&tx, &salt, Some(day("2027-01-02"))).unwrap();
        assert!(
            load(&tx).unwrap().get(&salt).is_none(),
            "jamais en stock : sans effet"
        );
    }

    #[test]
    fn set_expiry_refuses_absurd_years() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (catalog, milk, _) = setup(&tx);
        add(&tx, &catalog, &milk, Qty::units(1000), day("2026-12-08")).unwrap();
        for date in ["1999-12-31", "2201-01-01"] {
            assert!(
                matches!(
                    set_expiry(&tx, &milk, Some(day(date))),
                    Err(StoreError::Invalid(_))
                ),
                "{date}"
            );
        }
        set_expiry(&tx, &milk, Some(day("2000-01-01"))).unwrap();
        set_expiry(&tx, &milk, Some(day("2200-12-31"))).unwrap();
        assert_eq!(
            load(&tx).unwrap().get(&milk).unwrap().expires,
            Some(day("2200-12-31"))
        );
    }

    #[test]
    fn unknown_product_is_not_found() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let (catalog, _, _) = setup(&tx);
        let ghost = ProductId::from("p-deadbeef");
        assert!(matches!(
            add(&tx, &catalog, &ghost, Qty::units(1), day("2026-12-08")),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            set(&tx, &catalog, &ghost, Qty::units(1), day("2026-12-08")),
            Err(StoreError::NotFound)
        ));
    }
}
