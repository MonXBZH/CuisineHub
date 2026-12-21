//! Schéma versionné de la base (`PRAGMA user_version`).

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, TransactionBehavior};

/// Étapes de migration : l'élément `i` fait passer la base de la version `i` à `i + 1`.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE sessions (
        token_hash   BLOB PRIMARY KEY,
        created_at   INTEGER NOT NULL,
        last_used_at INTEGER NOT NULL,
        expires_at   INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE auth_meta (
        key   TEXT PRIMARY KEY,
        value BLOB NOT NULL
    );
",
    "
    CREATE TABLE known_clients (
        key          TEXT PRIMARY KEY,
        last_success INTEGER NOT NULL
    );
",
    // v3 : stock, courses et recettes (quantités en centièmes, instants en secondes Unix).
    // Tables STRICT : un type inattendu est refusé au lieu d'être converti en silence.
    "
    CREATE TABLE products (
        id         TEXT PRIMARY KEY,
        name       TEXT NOT NULL,
        normalized TEXT NOT NULL UNIQUE,
        unit       TEXT NOT NULL CHECK (unit IN ('g', 'ml', 'pc')),
        aisle      TEXT NOT NULL,
        pack       INTEGER NOT NULL CHECK (pack > 0),
        step       INTEGER NOT NULL CHECK (step > 0),
        shelf_days INTEGER CHECK (shelf_days BETWEEN 0 AND 36500),
        each_qty   INTEGER CHECK (each_qty > 0),
        minimum    INTEGER CHECK (minimum > 0),
        created_at INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE stock (
        product_id TEXT PRIMARY KEY REFERENCES products (id) ON DELETE RESTRICT,
        qty        INTEGER NOT NULL CHECK (qty >= 0),
        expires    TEXT CHECK (expires IS NULL OR date(expires) IS expires)
    ) WITHOUT ROWID, STRICT;
    -- Instants en millisecondes, comme `QuickCard` ; `position` = ordre des cartes.
    CREATE TABLE quick_cards (
        id         TEXT PRIMARY KEY,
        product_id TEXT NOT NULL UNIQUE REFERENCES products (id) ON DELETE RESTRICT,
        qty        INTEGER NOT NULL CHECK (qty > 0),
        position   INTEGER NOT NULL UNIQUE CHECK (position >= 0),
        created_ms INTEGER NOT NULL,
        used_ms    INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE recipes (
        id         TEXT PRIMARY KEY,
        title      TEXT NOT NULL,
        servings   INTEGER NOT NULL CHECK (servings BETWEEN 1 AND 100),
        minutes    INTEGER NOT NULL CHECK (minutes BETWEEN 0 AND 1440),
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE recipe_ingredients (
        recipe_id  TEXT NOT NULL REFERENCES recipes (id) ON DELETE CASCADE,
        position   INTEGER NOT NULL CHECK (position >= 0),
        label      TEXT,
        product_id TEXT REFERENCES products (id) ON DELETE RESTRICT,
        qty        INTEGER CHECK (qty > 0),
        PRIMARY KEY (recipe_id, position),
        CHECK ((product_id IS NULL) = (qty IS NULL)),
        CHECK (label IS NOT NULL OR product_id IS NOT NULL)
    ) WITHOUT ROWID, STRICT;
    CREATE INDEX recipe_ingredients_product ON recipe_ingredients (product_id);
    CREATE TABLE recipe_steps (
        recipe_id TEXT NOT NULL REFERENCES recipes (id) ON DELETE CASCADE,
        position  INTEGER NOT NULL CHECK (position >= 0),
        text      TEXT NOT NULL,
        PRIMARY KEY (recipe_id, position)
    ) WITHOUT ROWID, STRICT;
    -- Un achat : ce qui a été ajouté au stock au cochage, pour le défaire exactement.
    CREATE TABLE purchases (
        id         INTEGER PRIMARY KEY,
        product_id TEXT REFERENCES products (id) ON DELETE RESTRICT,
        added_qty  INTEGER NOT NULL DEFAULT 0 CHECK (added_qty >= 0),
        checked_at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX purchases_product ON purchases (product_id);
    CREATE INDEX purchases_checked_at ON purchases (checked_at);
    -- Lignes de courses. `recipe` : une ligne par produit suivi, regroupées par `batch` (un ajout
    -- de la recette) ; `minimum` : n'existe qu'une fois cochée ; `manual` : produit et quantité,
    -- ou libellé libre seul. `purchase_id` non nul = ligne dans « Acheté » ; supprimer l'achat
    -- supprime ses lignes (purge, « Vider ») : pour décocher, détacher les lignes d'abord.
    CREATE TABLE shopping_items (
        id          INTEGER PRIMARY KEY,
        product_id  TEXT REFERENCES products (id) ON DELETE RESTRICT,
        label       TEXT,
        qty         INTEGER CHECK (qty > 0),
        origin      TEXT NOT NULL CHECK (origin IN ('manual', 'recipe', 'minimum')),
        recipe_id   TEXT REFERENCES recipes (id) ON DELETE CASCADE,
        servings    INTEGER CHECK (servings BETWEEN 1 AND 100),
        batch       INTEGER,
        created_at  INTEGER NOT NULL,
        purchase_id INTEGER REFERENCES purchases (id) ON DELETE CASCADE,
        CHECK (CASE origin
            WHEN 'recipe' THEN product_id IS NOT NULL AND qty IS NOT NULL AND label IS NULL
                AND recipe_id IS NOT NULL AND servings IS NOT NULL AND batch IS NOT NULL
            WHEN 'minimum' THEN product_id IS NOT NULL AND qty IS NOT NULL AND label IS NULL
                AND recipe_id IS NULL AND purchase_id IS NOT NULL
            ELSE recipe_id IS NULL AND ((product_id IS NOT NULL AND qty IS NOT NULL AND label IS NULL)
                OR (product_id IS NULL AND qty IS NULL AND label IS NOT NULL))
        END)
    ) STRICT;
    -- Lignes en attente : ce que lisent la liste, le cochage et la cuisson.
    CREATE INDEX shopping_items_pending_product ON shopping_items (product_id)
        WHERE purchase_id IS NULL;
    CREATE INDEX shopping_items_pending_recipe ON shopping_items (recipe_id, batch)
        WHERE purchase_id IS NULL;
    CREATE INDEX shopping_items_purchase ON shopping_items (purchase_id);
    -- Cuisson : quantités réellement retirées et lignes de courses retirées (JSON), pour
    -- l'annulation.
    CREATE TABLE cook_events (
        id            INTEGER PRIMARY KEY,
        recipe_id     TEXT NOT NULL REFERENCES recipes (id) ON DELETE CASCADE,
        servings      INTEGER NOT NULL CHECK (servings BETWEEN 1 AND 100),
        removed       TEXT NOT NULL CHECK (json_valid(removed)),
        removed_items TEXT CHECK (removed_items IS NULL OR json_valid(removed_items)),
        created_at    INTEGER NOT NULL,
        undone        INTEGER NOT NULL DEFAULT 0 CHECK (undone IN (0, 1))
    ) STRICT;
    CREATE INDEX cook_events_recipe ON cook_events (recipe_id);
    CREATE INDEX cook_events_created_at ON cook_events (created_at);
",
    // v4 : recettes importées d'une source tierce (Monsieur Cuisine) et réglages du robot.
    // `source_note` non nul = recette de tiers, dont la mention s'affiche sur la fiche ;
    // `source_api_id` est la clé de la resynchro (une fiche du site = une recette ici) et
    // `source_updated` sa date de mise à jour chez la source, qui dit quoi retélécharger.
    // Les colonnes d'étape décrivent un réglage du robot ; `review` = réglage importé, à
    // vérifier avant de l'envoyer à la machine. Les valeurs sont écrites par le seul code du
    // store : un `program` inconnu relu devient une étape à faire à la main.
    "
    ALTER TABLE recipes ADD COLUMN source_note TEXT;
    ALTER TABLE recipes ADD COLUMN source_url TEXT;
    ALTER TABLE recipes ADD COLUMN source_api_id TEXT;
    ALTER TABLE recipes ADD COLUMN source_updated TEXT;
    CREATE UNIQUE INDEX recipes_source_api_id ON recipes (source_api_id)
        WHERE source_api_id IS NOT NULL;
    ALTER TABLE recipe_steps ADD COLUMN program TEXT;
    ALTER TABLE recipe_steps ADD COLUMN seconds INTEGER;
    ALTER TABLE recipe_steps ADD COLUMN speed INTEGER;
    ALTER TABLE recipe_steps ADD COLUMN temperature INTEGER;
    ALTER TABLE recipe_steps ADD COLUMN reverse INTEGER;
    ALTER TABLE recipe_steps ADD COLUMN weigh_grams INTEGER;
    ALTER TABLE recipe_steps ADD COLUMN manual TEXT;
    ALTER TABLE recipe_steps ADD COLUMN review INTEGER NOT NULL DEFAULT 0
        CHECK (review IN (0, 1));
",
    // v5 : scan des codes-barres. `barcodes` relie un code normalisé (EAN-13 ou EAN-8) à un
    // produit ; `scan_events` garde ce qu'un scan a réellement ajouté, pour l'annuler ;
    // `off_cache` mémorise la réponse d'Open Food Facts (`categories` : tableau JSON).
    "
    CREATE TABLE barcodes (
        code       TEXT PRIMARY KEY CHECK (length(code) IN (8, 13) AND code NOT GLOB '*[^0-9]*'),
        product_id TEXT NOT NULL REFERENCES products (id) ON DELETE CASCADE,
        created_at INTEGER NOT NULL
    ) WITHOUT ROWID, STRICT;
    CREATE INDEX barcodes_product ON barcodes (product_id);
    CREATE TABLE scan_events (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        product_id TEXT NOT NULL REFERENCES products (id) ON DELETE CASCADE,
        added      INTEGER NOT NULL CHECK (added >= 0),
        created_at INTEGER NOT NULL,
        undone     INTEGER NOT NULL DEFAULT 0 CHECK (undone IN (0, 1))
    ) STRICT;
    CREATE INDEX scan_events_created_at ON scan_events (created_at);
    CREATE TABLE off_cache (
        code       TEXT PRIMARY KEY CHECK (length(code) IN (8, 13) AND code NOT GLOB '*[^0-9]*'),
        found      INTEGER NOT NULL CHECK (found IN (0, 1)),
        name       TEXT, brands TEXT, quantity TEXT,
        categories TEXT NOT NULL CHECK (json_valid(categories)),
        fetched_at INTEGER NOT NULL
    ) WITHOUT ROWID, STRICT;
    CREATE INDEX off_cache_fetched_at ON off_cache (fetched_at);
",
    // v6 : −/+ des lignes de courses. Le réglage à la main d'un produit, en centièmes signés,
    // s'ajoute à ce que la liste calcule ; il disparaît quand le produit est coché.
    "
    CREATE TABLE shopping_adjust (
        product_id TEXT PRIMARY KEY REFERENCES products (id) ON DELETE CASCADE,
        delta      INTEGER NOT NULL CHECK (delta <> 0)
    ) WITHOUT ROWID, STRICT;
",
];

/// Amène la base à la dernière version du schéma, en une seule transaction.
///
/// # Errors
/// Si la base a été créée par une version plus récente, ou si une étape échoue.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let latest = i64::try_from(MIGRATIONS.len())?;
    // Verrou d'écriture pris avant de lire la version : deux démarrages ne migrent pas en double.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > latest {
        bail!("base créée par une version plus récente (schéma {current}, connu jusqu'à {latest})");
    }
    if current == latest {
        return Ok(());
    }
    for (i, step) in MIGRATIONS
        .iter()
        .enumerate()
        .skip(usize::try_from(current)?)
    {
        tx.execute_batch(step)
            .with_context(|| format!("migration vers la version {}", i + 1))?;
    }
    tx.pragma_update(None, "user_version", latest)?;
    Ok(tx.commit()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn has_table(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    }

    #[test]
    fn fresh_database_gets_the_latest_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 6);
        assert!(has_table(&conn, "sessions"));
        assert!(has_table(&conn, "auth_meta"));
        assert!(has_table(&conn, "known_clients"));
        for table in V3_TABLES.into_iter().chain(V5_TABLES) {
            assert!(has_table(&conn, table), "{table}");
        }
        assert!(has_table(&conn, "shopping_adjust"));
    }

    const V5_TABLES: [&str; 3] = ["barcodes", "scan_events", "off_cache"];

    const V3_TABLES: [&str; 9] = [
        "products",
        "stock",
        "quick_cards",
        "recipes",
        "recipe_ingredients",
        "recipe_steps",
        "shopping_items",
        "purchases",
        "cook_events",
    ];

    #[test]
    fn version_2_database_is_upgraded_and_keeps_its_sessions() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute_batch(MIGRATIONS[1]).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        conn.execute(
            "INSERT INTO sessions (token_hash, created_at, last_used_at, expires_at)
             VALUES (x'0102', 1, 2, 3)",
            [],
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 6);
        for table in V3_TABLES {
            assert!(has_table(&conn, table), "{table}");
        }
        let kept: i64 = conn
            .query_row(
                "SELECT expires_at FROM sessions WHERE token_hash = x'0102'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 3);
    }

    #[test]
    fn shopping_items_accept_only_coherent_lines() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT INTO products (id, name, normalized, unit, aisle, pack, step, created_at)
                 VALUES ('p-1', 'Lait', 'LAIT', 'ml', 'Crèmerie', 100000, 10000, 0);
             INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
                 VALUES ('r-1', 'Gratin', 6, 60, 0, 0);",
        )
        .unwrap();
        let insert = |columns: &str, values: &str| {
            conn.execute(
                &format!("INSERT INTO shopping_items ({columns}, created_at) VALUES ({values}, 0)"),
                [],
            )
        };
        insert("origin, label", "'manual', 'Éponges'").expect("article libre");
        insert("origin, product_id, qty", "'manual', 'p-1', 100000").expect("ajout à la main");
        insert(
            "origin, product_id, qty, recipe_id, servings, batch",
            "'recipe', 'p-1', 100000, 'r-1', 6, 1",
        )
        .expect("ligne de recette");
        for (columns, values) in [
            ("origin, product_id, qty", "'manual', 'p-1', 0"),
            ("origin", "'manual'"),
            ("origin, product_id", "'manual', 'p-1'"),
            ("origin, label, qty", "'manual', 'Éponges', 100"),
            (
                "origin, product_id, qty, recipe_id, servings",
                "'recipe', 'p-1', 1, 'r-1', 6",
            ),
            ("origin, product_id, qty", "'minimum', 'p-1', 100"),
            ("origin, label", "'autre', 'x'"),
        ] {
            assert!(insert(columns, values).is_err(), "{columns} = {values}");
        }
    }

    /// Base migrée avec un produit `p-1` et une recette `r-1`.
    fn seeded() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT INTO products (id, name, normalized, unit, aisle, pack, step, created_at)
                 VALUES ('p-1', 'Lait', 'LAIT', 'ml', 'Crèmerie', 100000, 10000, 0);
             INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
                 VALUES ('r-1', 'Gratin', 6, 60, 0, 0);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn checks_refuse_malformed_values() {
        let conn = seeded();
        for sql in [
            "INSERT INTO stock (product_id, qty, expires) VALUES ('p-1', 100, 'demain')",
            "INSERT INTO stock (product_id, qty, expires) VALUES ('p-1', 100, '2026-02-30')",
            "INSERT INTO cook_events (recipe_id, servings, removed, created_at)
                 VALUES ('r-1', 2, 'pas du json', 0)",
            "INSERT INTO cook_events (recipe_id, servings, removed, removed_items, created_at)
                 VALUES ('r-1', 2, '[]', '{', 0)",
            "INSERT INTO recipe_steps (recipe_id, position, text) VALUES ('r-1', -1, 'Cuire')",
            "INSERT INTO recipe_ingredients (recipe_id, position, label) VALUES ('r-1', -1, 'Sel')",
            "INSERT INTO recipe_ingredients (recipe_id, position, product_id, qty)
                 VALUES ('r-1', 0, 'p-1', 0)",
        ] {
            assert!(conn.execute(sql, []).is_err(), "{sql}");
        }
        conn.execute(
            "INSERT INTO stock (product_id, qty, expires) VALUES ('p-1', 100, '2026-12-31')",
            [],
        )
        .expect("date valide");
        conn.execute(
            "INSERT INTO cook_events (recipe_id, servings, removed, removed_items, created_at)
                 VALUES ('r-1', 2, '[[\"p-1\", 100]]', NULL, 0)",
            [],
        )
        .expect("JSON valide");
    }

    #[test]
    fn products_used_by_a_card_or_a_recipe_cannot_be_deleted() {
        let conn = seeded();
        conn.execute(
            "INSERT INTO recipe_ingredients (recipe_id, position, product_id, qty)
                 VALUES ('r-1', 0, 'p-1', 100)",
            [],
        )
        .unwrap();
        assert!(
            conn.execute("DELETE FROM products WHERE id = 'p-1'", [])
                .is_err()
        );
        conn.execute("DELETE FROM recipe_ingredients", []).unwrap();
        conn.execute(
            "INSERT INTO quick_cards (id, product_id, qty, position, created_ms, used_ms)
                 VALUES ('c-1', 'p-1', 100, 0, 0, 0)",
            [],
        )
        .unwrap();
        assert!(
            conn.execute("DELETE FROM products WHERE id = 'p-1'", [])
                .is_err()
        );
        conn.execute("DELETE FROM quick_cards", []).unwrap();
        conn.execute("DELETE FROM products WHERE id = 'p-1'", [])
            .expect("plus aucune référence");
    }

    #[test]
    fn version_1_database_is_upgraded_and_keeps_its_data() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute("INSERT INTO auth_meta (key, value) VALUES ('k', x'01')", [])
            .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 6);
        assert!(has_table(&conn, "known_clients"));
        let kept: i64 = conn
            .query_row("SELECT COUNT(*) FROM auth_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[test]
    fn version_3_database_keeps_its_recipes_and_gains_the_import_columns() {
        let mut conn = Connection::open_in_memory().unwrap();
        for step in &MIGRATIONS[..3] {
            conn.execute_batch(step).unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.execute_batch(
            "INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
                 VALUES ('r-1', 'Gratin', 6, 60, 0, 0);
             INSERT INTO recipe_steps (recipe_id, position, text) VALUES ('r-1', 0, 'Cuire.');",
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 6);
        let (title, note, review): (String, Option<String>, i64) = conn
            .query_row(
                "SELECT r.title, r.source_note, s.review FROM recipes r
                 JOIN recipe_steps s ON s.recipe_id = r.id WHERE r.id = 'r-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(title, "Gratin", "la recette existante est gardée");
        assert_eq!(note, None, "une recette d'avant la v4 n'a pas de source");
        assert_eq!(review, 0, "ses étapes ne sont pas à vérifier");
    }

    #[test]
    fn version_4_database_is_upgraded_and_keeps_its_data() {
        let mut conn = Connection::open_in_memory().unwrap();
        for step in &MIGRATIONS[..4] {
            conn.execute_batch(step).unwrap();
        }
        conn.pragma_update(None, "user_version", 4).unwrap();
        conn.execute_batch(
            "INSERT INTO products (id, name, normalized, unit, aisle, pack, step, created_at)
                 VALUES ('p-1', 'Lait', 'LAIT', 'ml', 'Crèmerie', 100000, 10000, 0);",
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 6);
        for table in V5_TABLES {
            assert!(has_table(&conn, table), "{table}");
        }
        let name: String = conn
            .query_row("SELECT name FROM products WHERE id = 'p-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(name, "Lait");
    }

    #[test]
    fn two_recipes_cannot_share_a_source_identifier() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        let insert = |id: &str, api: &str| {
            conn.execute(
                "INSERT INTO recipes
                     (id, title, servings, minutes, created_at, updated_at, source_api_id)
                 VALUES (?1, 'Soupe', 4, 10, 0, 0, ?2)",
                rusqlite::params![id, api],
            )
        };
        insert("r-1", "42").expect("première fiche importée");
        assert!(insert("r-2", "42").is_err(), "deux fois la même fiche");
        insert("r-3", "43").expect("une autre fiche");
        // Plusieurs recettes à la main (sans source) restent possibles.
        conn.execute(
            "INSERT INTO recipes (id, title, servings, minutes, created_at, updated_at)
                 VALUES ('r-4', 'À moi', 4, 10, 0, 0), ('r-5', 'À moi aussi', 4, 10, 0, 0)",
            [],
        )
        .expect("recettes sans source");
    }

    #[test]
    fn migrate_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), 6);
    }

    #[test]
    fn database_open_migrates_a_new_file_then_leaves_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neuve.db");
        let db = crate::Database::open(&path).unwrap();
        db.with_conn(|c| {
            assert_eq!(version(c), 6);
            assert!(has_table(c, "sessions"));
            c.execute("INSERT INTO auth_meta (key, value) VALUES ('k', x'01')", [])?;
            Ok(())
        })
        .unwrap();
        drop(db);
        let again = crate::Database::open(&path).unwrap();
        again
            .with_conn(|c| {
                assert_eq!(version(c), 6);
                let kept: i64 = c.query_row("SELECT COUNT(*) FROM auth_meta", [], |r| r.get(0))?;
                assert_eq!(kept, 1, "la réouverture ne refait aucune migration");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn newer_schema_is_refused() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        let err = migrate(&mut conn).unwrap_err();
        assert!(err.to_string().contains("version plus récente"), "{err}");
        assert_eq!(version(&conn), 99);
    }
}
