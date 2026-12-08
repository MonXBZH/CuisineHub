//! Produits du catalogue : création, modification, lecture.

use std::collections::BTreeMap;

use cuisine_core::{AISLES, Catalog, Product, ProductId, Qty, Unit, is_aisle, normalize};
use rusqlite::{Connection, OptionalExtension, Transaction};

use super::{StoreError, is_constraint, text_conversion_error};

/// Produit à créer. Conditionnement et pas absents : défauts de l'unité.
#[derive(Debug, Clone)]
pub struct NewProduct {
    /// Nom affiché (1 à 80 caractères, sans caractère de contrôle).
    pub name: String,
    /// Unité de base, fixée pour toujours.
    pub unit: Unit,
    /// Rayon, un des `cuisine_core::AISLES`.
    pub aisle: String,
    /// Conditionnement acheté (défaut : 1 000 g, 1 000 ml ou 1 pièce).
    pub pack: Option<Qty>,
    /// Pas des −/+ (défaut : 100 g, 100 ml ou 1 pièce).
    pub step: Option<Qty>,
    /// Conservation en jours.
    pub shelf_days: Option<u32>,
    /// Poids moyen d'une pièce.
    pub each: Option<Qty>,
    /// Quantité à garder en stock.
    pub minimum: Option<Qty>,
}

/// Modification d'un produit : `None` laisse le champ tel quel ; `Some(None)` l'efface.
#[derive(Debug, Clone, Default)]
pub struct ProductPatch {
    /// Nouveau nom.
    pub name: Option<String>,
    /// Nouveau rayon.
    pub aisle: Option<String>,
    /// Nouveau conditionnement.
    pub pack: Option<Qty>,
    /// Nouveau pas.
    pub step: Option<Qty>,
    /// Conservation en jours.
    pub shelf_days: Option<Option<u32>>,
    /// Poids moyen d'une pièce.
    pub each: Option<Option<Qty>>,
    /// Quantité à garder en stock.
    pub minimum: Option<Option<Qty>>,
}

/// Longueur maximale d'un nom, en caractères.
const NAME_MAX_CHARS: usize = 80;

/// Conservation la plus longue acceptée, en jours (cent ans).
const SHELF_DAYS_MAX: u32 = 36_500;

/// Tentatives de tirage d'un identifiant libre (2³² possibilités : une suffit en pratique).
const ID_ATTEMPTS: usize = 8;

/// Crée un produit ; identifiant `p-` suivi de 8 chiffres hexadécimaux aléatoires.
///
/// # Errors
/// [`StoreError::Duplicate`] si le nom normalisé existe déjà, [`StoreError::Invalid`] pour une
/// saisie refusée, [`StoreError::Db`] sinon.
pub fn create(tx: &Transaction<'_>, new: &NewProduct) -> Result<ProductId, StoreError> {
    let name = checked_name(&new.name)?;
    let key = name_key(name)?;
    check_aisle(&new.aisle)?;
    let pack = positive(
        new.pack.unwrap_or(default_pack(new.unit)),
        "conditionnement",
    )?;
    let step = positive(new.step.unwrap_or(default_step(new.unit)), "pas")?;
    let shelf_days = checked_shelf_days(new.shelf_days)?;
    let id = free_id(tx)?;
    tx.execute(
        "INSERT INTO products
             (id, name, normalized, unit, aisle, pack, step, shelf_days, each_qty, minimum, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rusqlite::params![
            id.as_str(),
            name,
            key,
            unit_text(new.unit),
            new.aisle,
            pack.hundredths(),
            step.hundredths(),
            shelf_days,
            nonzero(new.each).map(Qty::hundredths),
            nonzero(new.minimum).map(Qty::hundredths),
            crate::auth::unix_now(),
        ],
    )
    .map_err(|err| duplicate_or(tx, &key, err))?;
    Ok(id)
}

/// Modifie un produit (l'unité ne change jamais).
///
/// # Errors
/// [`StoreError::NotFound`] si le produit n'existe pas, [`StoreError::Duplicate`] si le nouveau nom
/// est pris, [`StoreError::Invalid`] pour une saisie refusée, [`StoreError::Db`] sinon.
pub fn update(
    tx: &Transaction<'_>,
    id: &ProductId,
    patch: &ProductPatch,
) -> Result<(), StoreError> {
    let catalog = catalog(tx)?;
    let current = catalog.get(id).ok_or(StoreError::NotFound)?;
    let minimum = match patch.minimum {
        Some(minimum) => nonzero(minimum),
        None => minimums(tx)?.get(id).copied(),
    };
    let name = match &patch.name {
        Some(name) => checked_name(name)?,
        None => current.name.as_str(),
    };
    let key = name_key(name)?;
    let aisle = patch.aisle.as_deref().unwrap_or(&current.category);
    check_aisle(aisle)?;
    let pack = positive(patch.pack.unwrap_or(current.pack), "conditionnement")?;
    let step = positive(patch.step.unwrap_or(current.step), "pas")?;
    let shelf_days = checked_shelf_days(patch.shelf_days.unwrap_or(current.shelf_days))?;
    tx.execute(
        "UPDATE products SET name = ?2, normalized = ?3, aisle = ?4, pack = ?5, step = ?6,
             shelf_days = ?7, each_qty = ?8, minimum = ?9
         WHERE id = ?1",
        rusqlite::params![
            id.as_str(),
            name,
            key,
            aisle,
            pack.hundredths(),
            step.hundredths(),
            shelf_days,
            nonzero(patch.each.unwrap_or(current.each)).map(Qty::hundredths),
            minimum.map(Qty::hundredths),
        ],
    )
    .map_err(|err| duplicate_or(tx, &key, err))?;
    Ok(())
}

/// Tous les produits, pour la logique de `cuisine-core`.
///
/// # Errors
/// Si la lecture échoue.
pub fn catalog(conn: &Connection) -> Result<Catalog, StoreError> {
    let mut stmt = conn
        .prepare("SELECT id, name, unit, aisle, pack, step, shelf_days, each_qty FROM products")?;
    let rows = stmt.query_map([], |row| {
        let unit =
            parse_unit(&row.get::<_, String>(2)?).map_err(|e| text_conversion_error(2, e))?;
        Ok((
            ProductId::new(row.get::<_, String>(0)?),
            Product {
                name: row.get(1)?,
                unit,
                category: row.get(3)?,
                pack: Qty::from_hundredths(row.get(4)?),
                shelf_days: row.get(6)?,
                step: Qty::from_hundredths(row.get(5)?),
                each: row.get::<_, Option<u64>>(7)?.map(Qty::from_hundredths),
                tags: Vec::new(),
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Minimum à garder de chaque produit qui en a un.
///
/// # Errors
/// Si la lecture échoue.
pub fn minimums(conn: &Connection) -> Result<BTreeMap<ProductId, Qty>, StoreError> {
    let mut stmt = conn.prepare("SELECT id, minimum FROM products WHERE minimum IS NOT NULL")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            ProductId::new(row.get::<_, String>(0)?),
            Qty::from_hundredths(row.get(1)?),
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Nom affiché, sans espaces autour ; 1 à 80 caractères sans caractère de contrôle.
fn checked_name(name: &str) -> Result<&str, StoreError> {
    let name = name.trim();
    let chars = name.chars().count();
    if chars == 0 || chars > NAME_MAX_CHARS {
        return Err(StoreError::Invalid(format!(
            "Le nom doit faire entre 1 et {NAME_MAX_CHARS} caractères."
        )));
    }
    if name.chars().any(|c| c.is_control() || is_invisible(c)) {
        return Err(StoreError::Invalid(
            "Le nom contient un caractère non autorisé.".to_owned(),
        ));
    }
    Ok(name)
}

/// Caractères invisibles ou de contrôle du sens d'écriture : un nom qui s'affiche pareil qu'un
/// autre sans être égal tromperait l'unicité et l'écran.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

fn checked_shelf_days(days: Option<u32>) -> Result<Option<u32>, StoreError> {
    match days {
        Some(days) if days > SHELF_DAYS_MAX => Err(StoreError::Invalid(format!(
            "La conservation ne peut dépasser {SHELF_DAYS_MAX} jours."
        ))),
        _ => Ok(days),
    }
}

/// Clé d'unicité : nom normalisé, chaque mot sans son « s » ou « x » final, pour que
/// « Pomme de terre » et « pommes de terre » désignent le même produit.
///
/// Cette clé est enregistrée dans `products.normalized` (contrainte `UNIQUE`) : changer la règle
/// exige une migration qui recalcule la colonne (et traite les nouveaux doublons).
fn name_key(name: &str) -> Result<String, StoreError> {
    let key = normalize(name)
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(|w| match w.strip_suffix(['S', 'X']) {
            Some(stem) if stem.len() >= 2 => stem,
            _ => w,
        })
        .collect::<Vec<_>>()
        .join(" ");
    if key.is_empty() {
        return Err(StoreError::Invalid(
            "Le nom doit contenir au moins une lettre ou un chiffre.".to_owned(),
        ));
    }
    Ok(key)
}

fn check_aisle(aisle: &str) -> Result<(), StoreError> {
    if is_aisle(aisle) {
        Ok(())
    } else {
        Err(StoreError::Invalid(format!(
            "Ce rayon n'existe pas : choisis parmi {}.",
            AISLES.join(", ")
        )))
    }
}

fn positive(qty: Qty, what: &str) -> Result<Qty, StoreError> {
    if qty.is_zero() {
        Err(StoreError::Invalid(format!(
            "Le {what} doit être supérieur à zéro."
        )))
    } else {
        Ok(qty)
    }
}

/// Une quantité nulle (poids d'une pièce, minimum) vaut absence.
fn nonzero(qty: Option<Qty>) -> Option<Qty> {
    qty.filter(|q| !q.is_zero())
}

/// Violation de l'unicité du nom normalisé : [`StoreError::Duplicate`] avec le produit qui porte
/// déjà la clé ; toute autre erreur reste une erreur de base. L'unicité n'est vérifiée que par la
/// base : pas de lecture préalable qu'une écriture concurrente pourrait devancer.
fn duplicate_or(conn: &Connection, key: &str, err: rusqlite::Error) -> StoreError {
    if !is_constraint(&err, rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE) {
        return StoreError::Db(err);
    }
    let existing = conn
        .query_row(
            "SELECT id FROM products WHERE normalized = ?1",
            [key],
            |row| row.get::<_, String>(0),
        )
        .optional();
    match existing {
        Ok(Some(id)) => StoreError::Duplicate {
            existing: ProductId::new(id),
        },
        Ok(None) => StoreError::Db(err),
        Err(read) => StoreError::Db(read),
    }
}

fn free_id(conn: &Connection) -> Result<ProductId, StoreError> {
    for _ in 0..ID_ATTEMPTS {
        let mut bytes = [0_u8; 4];
        getrandom::fill(&mut bytes)
            .map_err(|e| StoreError::Invalid(format!("Hasard système indisponible : {e}")))?;
        let id = ProductId::new(format!("p-{:08x}", u32::from_be_bytes(bytes)));
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM products WHERE id = ?1)",
            [id.as_str()],
            |row| row.get(0),
        )?;
        if !taken {
            return Ok(id);
        }
    }
    Err(StoreError::Invalid(
        "Aucun identifiant libre, réessaie.".to_owned(),
    ))
}

const fn default_pack(unit: Unit) -> Qty {
    match unit {
        Unit::G | Unit::Ml => Qty::units(1000),
        Unit::Pc => Qty::units(1),
    }
}

const fn default_step(unit: Unit) -> Qty {
    match unit {
        Unit::G | Unit::Ml => Qty::units(100),
        Unit::Pc => Qty::units(1),
    }
}

const fn unit_text(unit: Unit) -> &'static str {
    match unit {
        Unit::G => "g",
        Unit::Ml => "ml",
        Unit::Pc => "pc",
    }
}

fn parse_unit(text: &str) -> Result<Unit, UnknownUnit> {
    match text {
        "g" => Ok(Unit::G),
        "ml" => Ok(Unit::Ml),
        "pc" => Ok(Unit::Pc),
        _ => Err(UnknownUnit),
    }
}

/// Unité inconnue relue en base (impossible tant que le `CHECK` du schéma tient).
#[derive(Debug, thiserror::Error)]
#[error("unité inconnue")]
struct UnknownUnit;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::memory_db;

    /// Produit minimal : défauts partout.
    pub(crate) fn new_product(name: &str, unit: Unit) -> NewProduct {
        NewProduct {
            name: name.to_owned(),
            unit,
            aisle: "Autre".to_owned(),
            pack: None,
            step: None,
            shelf_days: None,
            each: None,
            minimum: None,
        }
    }

    fn invalid(result: Result<impl std::fmt::Debug, StoreError>) -> String {
        match result {
            Err(StoreError::Invalid(message)) => message,
            other => panic!("refus attendu : {other:?}"),
        }
    }

    #[test]
    fn create_applies_the_unit_defaults() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let flour = create(&tx, &new_product("Farine", Unit::G)).unwrap();
        let milk = create(&tx, &new_product("Lait", Unit::Ml)).unwrap();
        let eggs = create(&tx, &new_product("Œufs", Unit::Pc)).unwrap();
        tx.commit().unwrap();
        let catalog = catalog(&conn).unwrap();
        let flour = catalog.get(&flour).unwrap();
        assert_eq!(
            (flour.pack, flour.step),
            (Qty::units(1000), Qty::units(100))
        );
        assert_eq!(flour.category, "Autre");
        assert_eq!(flour.shelf_days, None);
        assert_eq!(flour.each, None);
        let milk = catalog.get(&milk).unwrap();
        assert_eq!(
            (milk.unit, milk.pack, milk.step),
            (Unit::Ml, Qty::units(1000), Qty::units(100))
        );
        let eggs = catalog.get(&eggs).unwrap();
        assert_eq!(
            (eggs.name.as_str(), eggs.pack, eggs.step),
            ("Œufs", Qty::units(1), Qty::units(1))
        );
        assert!(
            minimums(&conn).unwrap().is_empty(),
            "minimum absent par défaut"
        );
    }

    #[test]
    fn ids_are_p_dash_eight_hex_digits_and_distinct() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let a = create(&tx, &new_product("Beurre", Unit::G)).unwrap();
        let b = create(&tx, &new_product("Crème", Unit::Ml)).unwrap();
        for id in [&a, &b] {
            let hex = id.as_str().strip_prefix("p-").expect("préfixe");
            assert_eq!(hex.len(), 8, "{id}");
            assert!(
                hex.chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "{id}"
            );
        }
        assert_ne!(a, b);
    }

    #[test]
    fn same_normalized_name_is_a_duplicate() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let first = create(&tx, &new_product("Pomme de terre", Unit::G)).unwrap();
        for twin in ["pommes de terre", "  POMMES  DE  TERRE ", "Pommes-de-terre"] {
            match create(&tx, &new_product(twin, Unit::G)) {
                Err(StoreError::Duplicate { existing }) => assert_eq!(existing, first, "{twin}"),
                other => panic!("doublon attendu pour {twin} : {other:?}"),
            }
        }
        create(&tx, &new_product("Pomme", Unit::G)).expect("autre produit");
    }

    #[test]
    fn create_validates_name_aisle_and_quantities() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        for name in [
            "",
            "   ",
            "--",
            "Lait\u{7}",
            "Lait\nentier",
            &"a".repeat(81),
        ] {
            assert!(
                !invalid(create(&tx, &new_product(name, Unit::Ml))).is_empty(),
                "{name:?}"
            );
        }
        for hidden in [
            "\u{200B}", "\u{200F}", "\u{2028}", "\u{202E}", "\u{2066}", "\u{2069}", "\u{FEFF}",
        ] {
            let name = format!("Lait{hidden}cru");
            assert!(
                !invalid(create(&tx, &new_product(&name, Unit::Ml))).is_empty(),
                "{name:?}"
            );
        }
        create(&tx, &new_product(&"é".repeat(80), Unit::G)).expect("80 caractères acceptés");
        let mut forever = new_product("Miel", Unit::G);
        forever.shelf_days = Some(36_501);
        invalid(create(&tx, &forever));
        forever.shelf_days = Some(36_500);
        let honey = create(&tx, &forever).expect("cent ans acceptés");
        invalid(update(
            &tx,
            &honey,
            &ProductPatch {
                shelf_days: Some(Some(36_501)),
                ..ProductPatch::default()
            },
        ));
        let mut bad_aisle = new_product("Lait", Unit::Ml);
        bad_aisle.aisle = "crèmerie".to_owned();
        assert!(invalid(create(&tx, &bad_aisle)).contains("rayon"));
        let mut zero_pack = new_product("Lait", Unit::Ml);
        zero_pack.pack = Some(Qty::ZERO);
        invalid(create(&tx, &zero_pack));
        let mut zero_step = new_product("Lait", Unit::Ml);
        zero_step.step = Some(Qty::ZERO);
        invalid(create(&tx, &zero_step));
    }

    #[test]
    fn created_name_is_trimmed_and_fields_are_kept() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let onion = create(
            &tx,
            &NewProduct {
                name: "  Oignon jaune ".to_owned(),
                unit: Unit::G,
                aisle: "Fruits et légumes".to_owned(),
                pack: Some(Qty::units(1000)),
                step: Some(Qty::units(50)),
                shelf_days: Some(30),
                each: Some(Qty::units(100)),
                minimum: Some(Qty::units(500)),
            },
        )
        .unwrap();
        tx.commit().unwrap();
        let catalog = catalog(&conn).unwrap();
        let p = catalog.get(&onion).unwrap();
        assert_eq!(p.name, "Oignon jaune");
        assert_eq!(p.category, "Fruits et légumes");
        assert_eq!(
            (p.step, p.shelf_days, p.each),
            (Qty::units(50), Some(30), Some(Qty::units(100)))
        );
        assert_eq!(
            minimums(&conn).unwrap(),
            BTreeMap::from([(onion, Qty::units(500))])
        );
    }

    #[test]
    fn update_changes_only_what_is_given() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let mut new = new_product("Lait", Unit::Ml);
        new.shelf_days = Some(7);
        new.minimum = Some(Qty::units(2000));
        let milk = create(&tx, &new).unwrap();
        update(
            &tx,
            &milk,
            &ProductPatch {
                name: Some("Lait demi-écrémé".to_owned()),
                aisle: Some("Crèmerie".to_owned()),
                shelf_days: Some(None),
                minimum: Some(Some(Qty::units(1000))),
                ..ProductPatch::default()
            },
        )
        .unwrap();
        let catalog = catalog(&tx).unwrap();
        let p = catalog.get(&milk).unwrap();
        assert_eq!(
            (p.name.as_str(), p.category.as_str()),
            ("Lait demi-écrémé", "Crèmerie")
        );
        assert_eq!(
            (p.unit, p.pack, p.shelf_days),
            (Unit::Ml, Qty::units(1000), None)
        );
        assert_eq!(minimums(&tx).unwrap()[&milk], Qty::units(1000));
        update(
            &tx,
            &milk,
            &ProductPatch {
                minimum: Some(None),
                ..ProductPatch::default()
            },
        )
        .unwrap();
        assert!(minimums(&tx).unwrap().is_empty());
        // Un minimum nul vaut « pas de minimum ».
        update(
            &tx,
            &milk,
            &ProductPatch {
                minimum: Some(Some(Qty::ZERO)),
                ..ProductPatch::default()
            },
        )
        .unwrap();
        assert!(minimums(&tx).unwrap().is_empty());
    }

    #[test]
    fn update_refuses_a_taken_name_but_accepts_its_own() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let potato = create(&tx, &new_product("Pomme de terre", Unit::G)).unwrap();
        let apple = create(&tx, &new_product("Pomme", Unit::G)).unwrap();
        let rename = |name: &str| ProductPatch {
            name: Some(name.to_owned()),
            ..ProductPatch::default()
        };
        match update(&tx, &apple, &rename("pommes de terre")) {
            Err(StoreError::Duplicate { existing }) => assert_eq!(existing, potato),
            other => panic!("doublon attendu : {other:?}"),
        }
        update(&tx, &potato, &rename("Pommes de terre")).expect("même produit");
        assert_eq!(
            catalog(&tx).unwrap().get(&potato).unwrap().name,
            "Pommes de terre"
        );
        invalid(update(&tx, &apple, &rename("")));
        invalid(update(
            &tx,
            &apple,
            &ProductPatch {
                aisle: Some("Rayon X".to_owned()),
                ..ProductPatch::default()
            },
        ));
        invalid(update(
            &tx,
            &apple,
            &ProductPatch {
                step: Some(Qty::ZERO),
                ..ProductPatch::default()
            },
        ));
        assert!(matches!(
            update(&tx, &ProductId::from("p-00000000"), &rename("Navet")),
            Err(StoreError::NotFound)
        ));
    }

    #[test]
    fn referenced_product_cannot_be_deleted() {
        let mut conn = memory_db();
        let tx = conn.transaction().unwrap();
        let butter = create(&tx, &new_product("Beurre", Unit::G)).unwrap();
        tx.execute(
            "INSERT INTO stock (product_id, qty) VALUES (?1, 25000)",
            [butter.as_str()],
        )
        .unwrap();
        let err = tx
            .execute("DELETE FROM products WHERE id = ?1", [butter.as_str()])
            .expect_err("produit en stock");
        assert!(err.to_string().contains("FOREIGN KEY"), "{err}");
        let unused = create(&tx, &new_product("Navet", Unit::G)).unwrap();
        assert_eq!(
            tx.execute("DELETE FROM products WHERE id = ?1", [unused.as_str()])
                .unwrap(),
            1
        );
    }
}
