# Scan des codes-barres — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal :** remplir le stock en scannant les articles au téléphone Android : un code connu ajoute +1 paquet, un code
inconnu ouvre une fiche pré-remplie par Open Food Facts, validée une fois, puis mémorisée.

**Architecture :** règles pures (contrôle EAN/UPC, contenance, rayon) dans `cuisine-core` ; table des codes,
événements de scan et cache Open Food Facts en base (migration v5) ; un client Open Food Facts dans le serveur
(une requête à la fois, plafond par minute, désactivable) ; trois routes `/api/scan…` ; un module `scan/` dans
l'écran qui pilote la caméra par `BarcodeDetector` déclaré en Rust (`#[wasm_bindgen] extern`).

**Tech Stack :** Rust 2024, axum 0.8, rusqlite 0.43, ureq 2.12 (déjà là), Leptos 0.8 CSR, web-sys/js-sys 0.3.107,
wasm-bindgen 0.2.130.

**Spec :** `docs/superpowers/specs/2026-12-17-scan-codes-barres-design.md`

## Global Constraints

- Tout sur `dev` ; Conventional Commits en anglais ; identité `MonXBZH <25320779+MonXBZH@users.noreply.github.com>` exportée dans le même appel que chaque commit ; trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Portes avant chaque commit : `cargo fmt --all --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, `cargo clippy -p cuisine-web --target wasm32-unknown-unknown --locked -- -D warnings`.
- `cuisine-core` pur : pas d'E/S, pas d'horloge. Aucune logique métier en JS ; aucun fichier JS écrit à la main.
- Erreurs d'API : `{error}` en français, jamais d'écho de la saisie ; requêtes `#[serde(deny_unknown_fields)]` ; écritures dans `write` (BEGIN IMMEDIATE, topics publiés après commit). Journaux : identifiants seulement.
- Pas de nouvelle dépendance HTTP : `ureq` comme `crates/server/src/sync.rs`.
- Codes stockés normalisés : EAN-13 (13 chiffres) ou EAN-8 (8 chiffres) ; UPC-A → `0` + 12 chiffres ; UPC-E → développé en UPC-A puis EAN-13.
- « +1 paquet » = `pack` du produit ; la quantité **réellement** ajoutée est enregistrée.
- Annulation d'un scan : une fois, dans les **900 s** (15 min), bornée à zéro, garde le lien code → produit ; sinon 409 « Trop tard pour annuler. » ; événements de plus de **86 400 s** purgés.
- Anti-doublon de **3 s** côté écran seulement ; le serveur compte chaque requête.
- Open Food Facts : `GET {base}/api/v2/product/{code}.json?fields=product_name,product_name_fr,brands,quantity,categories_tags` ; `User-Agent: CuisineHub/<version> (https://github.com/MonXBZH/CuisineHub)` — jamais d'e-mail ni de donnée du foyer ; délai **4 s** ; une requête à la fois, attente de son tour **4 s** au plus ; au plus **10 requêtes par 60 s** (OFF tolère 15/min/IP, ban au-delà) ; cache **30 jours** si trouvé, **1 jour** si inconnu, rien sur panne ; réponse lue sur **256 Kio** au plus.
- `Permissions-Policy` devient `camera=(self), microphone=(), geolocation=()` ; la CSP ne change pas.
- La fiche pré-remplie affiche « Données Open Food Facts » (ODbL).

## Review Focus

1. Un code tenu 10 s devant la caméra (relu ~50 fois) → **un seul** ajout ; retiré 4 s puis remontré → deuxième ajout. (Task 5, `repeat_*`)
2. Open Food Facts renvoie un nom avec caractères de contrôle, de 5 000 caractères, ou un corps énorme → nom nettoyé/tronqué ou réponse ignorée, jamais stocké brut, jamais d'erreur. (Task 3, `parse_*`, `lookup_huge_body_*`)
3. Une rafale de codes inconnus au-delà du plafond → réponse « inconnu » immédiate sans suggestion, jamais de 503 ni de requête en plus vers OFF. (Task 3, `lookup_rate_cap_*`)
4. Annuler après que le stock a été baissé à la main sous la quantité scannée → stock à zéro, 204, pas d'erreur. (Task 2, `undo_clamps_*`)
5. Le même article saisi en UPC-A (12 chiffres) puis lu en EAN-13 → même code normalisé, même produit ; espaces autour de la saisie ignorés. (Task 1, `upc_a_*` ; Task 4, `scan_upc_a_*`)

---

### Task 1 : règles pures du scan dans `cuisine-core`

**Files :**
- Create : `crates/core/src/scan.rs`
- Modify : `crates/core/src/lib.rs` (`mod scan;` + `pub use scan::{Barcode, BarcodeError, Suggestion, aisle_for, pack_from_text, suggest};`, ligne dans la doc du module)

**Interfaces :**
- Produces :
  - `pub struct Barcode(String)` (Clone, Debug, PartialEq, Eq) ; `pub fn parse(raw: &str) -> Result<Barcode, BarcodeError>` (trim ; chiffres seulement ; 8 = EAN-8, 12 = UPC-A → `0`+code, 13 = EAN-13 ; chiffre de contrôle vérifié) ; `pub fn from_upc_e(raw: &str) -> Result<Barcode, BarcodeError>` (8 chiffres : système 0/1 + 6 + contrôle → UPC-A → EAN-13) ; `pub fn as_str(&self) -> &str`.
  - `pub enum BarcodeError { Invalid }` avec `Display` « Code-barres invalide. ».
  - `pub fn pack_from_text(text: &str) -> Option<(Unit, Qty)>` : premier succès de `qty_from_label(text, Unit::G)`, puis `Unit::Ml`, puis `Unit::Pc` (réutilise le lecteur des tickets).
  - `pub fn aisle_for(categories: &[String]) -> &'static str` : premier tag reconnu dans l'ordre des catégories, sinon `"Autre"` ; renvoie toujours un élément de `AISLES`.
  - `pub struct Suggestion { pub unit: Option<Unit>, pub pack: Option<Qty>, pub aisle: &'static str }` ; `pub fn suggest(quantity: Option<&str>, categories: &[String]) -> Suggestion`.

- [ ] **Step 1 : tests qui échouent** (dans `scan.rs`, `#[cfg(test)]`)

```rust
#[test] fn ean13_with_good_check_digit_is_kept() { assert_eq!(Barcode::parse(" 3017620422003 ").unwrap().as_str(), "3017620422003"); }
#[test] fn ean13_with_bad_check_digit_is_refused() { assert_eq!(Barcode::parse("3017620422004"), Err(BarcodeError::Invalid)); }
#[test] fn ean8_stays_on_8_digits() { assert_eq!(Barcode::parse("96385074").unwrap().as_str(), "96385074"); }
#[test] fn upc_a_becomes_ean13_with_leading_zero() { assert_eq!(Barcode::parse("036000291452").unwrap().as_str(), "0036000291452"); }
#[test] fn upc_e_expands_to_ean13() { assert_eq!(Barcode::from_upc_e("01234565").unwrap().as_str(), "0012345000065"); }
#[test] fn letters_wrong_lengths_and_empty_are_refused() {
    for raw in ["", "abc", "123", "30176204220031", "3017620422OO3"] { assert!(Barcode::parse(raw).is_err(), "{raw}"); }
}
#[test] fn pack_from_text_reads_common_forms() {
    let cases = [("500 g", Unit::G, 500), ("1 kg", Unit::G, 1000), ("1 L", Unit::Ml, 1000), ("75 cl", Unit::Ml, 750),
                 ("250 ml", Unit::Ml, 250), ("6 x 1 L", Unit::Ml, 6000), ("4 x 125 g", Unit::G, 500), ("x12", Unit::Pc, 12)];
    for (text, unit, units) in cases { assert_eq!(pack_from_text(text), Some((unit, Qty::units(units))), "{text}"); }
    assert_eq!(pack_from_text("format familial"), None);
}
#[test] fn aisle_for_takes_first_known_category() {
    let tags = |t: &[&str]| t.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(aisle_for(&tags(&["en:unknown-thing", "en:dairies"])), "Crèmerie");
    assert_eq!(aisle_for(&tags(&["en:frozen-foods"])), "Surgelés");
    assert_eq!(aisle_for(&tags(&["en:beverages"])), "Boissons");
    assert_eq!(aisle_for(&tags(&["en:unknown-thing"])), "Autre");
    assert_eq!(aisle_for(&[]), "Autre");
}
#[test] fn every_aisle_for_answer_is_an_aisle() { /* parcourt la table interne : is_aisle(rayon) pour chaque ligne */ }
```

- [ ] **Step 2 : lancer** `cargo test -p cuisine-core scan` → échec de compilation (module absent).
- [ ] **Step 3 : implémenter** `scan.rs`. Contrôle GS1 : chiffres hors contrôle pondérés 3, 1, 3… en partant de la droite ; contrôle = (10 − somme mod 10) mod 10. Développement UPC-E (6 chiffres centraux `d1..d6`) :
  - `d6` ∈ 0,1,2 → `d1 d2 d6 0000 d3 d4 d5` ; `d6` = 3 → `d1 d2 d3 00000 d4 d5` ; `d6` = 4 → `d1 d2 d3 d4 00000 d5` ; `d6` ∈ 5..9 → `d1 d2 d3 d4 d5 0000 d6` ; précédé du système, suivi du contrôle, contrôle revérifié sur l'UPC-A.
  - Table catégories → rayons (const `&[(&str, &str)]`), au minimum : `en:dairies`, `en:cheeses`, `en:yogurts`, `en:eggs` → Crèmerie ; `en:meats`, `en:fishes`, `en:seafood` → Viandes et poissons ; `en:fruits`, `en:vegetables`, `en:fresh-vegetables` → Fruits et légumes ; `en:breads`, `en:viennoiseries` → Boulangerie ; `en:frozen-foods` → Surgelés ; `en:beverages`, `en:waters` → Boissons ; `en:pet-food` → Animaux ; `en:cereals-and-potatoes`, `en:pastas`, `en:rices`, `en:sugars`, `en:breakfasts`, `en:snacks`, `en:condiments`, `en:canned-foods` → Épicerie. Le constructeur complète.
- [ ] **Step 4 : lancer** `cargo test -p cuisine-core scan` → PASS, puis les quatre portes.
- [ ] **Step 5 : commit** `feat(core): validate barcodes and read Open Food Facts quantities and categories`

---

### Task 2 : migration v5 et stockage des codes, scans et cache

**Files :**
- Modify : `crates/server/src/schema.rs` (5ᵉ élément de `MIGRATIONS` ; test `fresh_database_gets_the_latest_version` → 5 et nouvelles tables)
- Create : `crates/server/src/store/scan.rs` ; Modify : `crates/server/src/store/mod.rs` (`pub mod scan;`)

**Interfaces :**
- Consumes : `Barcode` (Task 1), `stock::{add, remove}`, `products::catalog`, `check_cap`, `StoreError`.
- Produces (`crate::store::scan`) :
  - `pub const UNDO_SECONDS: u32 = 900;` `const EVENTS_KEEP_SECONDS: i64 = 86_400;` `const TOO_LATE: &str = "Trop tard pour annuler.";`
  - `pub fn product_for(conn: &Connection, code: &Barcode) -> Result<Option<ProductId>, StoreError>`
  - `pub fn link(tx: &Transaction<'_>, code: &Barcode, product: &ProductId, now: i64) -> Result<(), StoreError>` — même produit : rien ; autre produit : `Conflict("Ce code est déjà rattaché à un autre produit.")` ; produit absent : `NotFound` ; plafond 10 000 codes (`check_cap`).
  - `pub struct Added { pub undo: i64, pub added: Qty }` ; `pub fn add_pack(tx: &Transaction<'_>, product: &ProductId, today: NaiveDate, now: i64) -> Result<Added, StoreError>` — purge les événements de plus d'un jour, ajoute `pack`, `added` = stock après − stock avant, insère l'événement.
  - `pub fn undo(tx: &Transaction<'_>, event: i64, now: i64) -> Result<(), StoreError>` — `NotFound` / `Conflict(TOO_LATE)` (âge hors `0..=900` ou déjà annulé) / sinon `stock::remove` de `added` puis `undone = 1`.
  - `pub struct Cached { pub found: bool, pub name: Option<String>, pub brands: Option<String>, pub quantity: Option<String>, pub categories: Vec<String> }` ; `pub fn cached(conn: &Connection, code: &Barcode, now: i64) -> Result<Option<Cached>, StoreError>` (trouvé : valable 30 j ; inconnu : 1 j ; périmé = `None`) ; `pub fn remember(tx: &Transaction<'_>, code: &Barcode, answer: &Cached, now: i64) -> Result<(), StoreError>` (upsert, purge des entrées de plus de 30 j).

Migration v5 (le constructeur peut ajuster, les contraintes restent) :

```sql
CREATE TABLE barcodes (
    code       TEXT PRIMARY KEY CHECK (length(code) IN (8, 13) AND code NOT GLOB '*[^0-9]*'),
    product_id TEXT NOT NULL REFERENCES products (id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL
) WITHOUT ROWID, STRICT;
CREATE INDEX barcodes_product ON barcodes (product_id);
CREATE TABLE scan_events (
    id         INTEGER PRIMARY KEY,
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
```

- [ ] **Step 1 : tests qui échouent** (`store/scan.rs`, avec `memory_db()`) :
  - `link_then_product_for_finds_the_product` ; `link_twice_to_same_product_is_fine` ; `link_to_other_product_is_conflict_and_keeps_first` ; `link_to_unknown_product_is_not_found`.
  - `add_pack_adds_the_pack_and_records_it` (pack 1000 ml → stock 1000, `added` = 1000).
  - `undo_removes_exactly_what_was_added_and_keeps_the_link`.
  - `undo_clamps_at_zero_when_stock_was_lowered` (scan 1000, `stock::remove` 800, undo → stock 0, Ok).
  - `undo_at_900_seconds_is_accepted_and_901_refused` ; `undo_twice_is_conflict` ; `undo_with_clock_behind_is_conflict` (now < created_at).
  - `events_older_than_a_day_are_purged_on_next_scan`.
  - `cache_found_lasts_30_days_unknown_lasts_1_day` (trouvé : 29 j → Some, 31 j → None ; inconnu : 23 h → Some, 25 h → None).
  - Dans `schema.rs` : base neuve en version 5 avec `barcodes`, `scan_events`, `off_cache` ; une base v4 est migrée sans perte.
- [ ] **Step 2 : lancer** `cargo test -p cuisinehub-server store::scan` et `cargo test -p cuisinehub-server schema` → échec.
- [ ] **Step 3 : implémenter** migration et `store/scan.rs` sur le modèle de `store::recipes::{cook, undo}`.
- [ ] **Step 4 : lancer** les tests → PASS, puis les quatre portes.
- [ ] **Step 5 : commit** `feat(server): store barcode links, scan events and the Open Food Facts cache`

---

### Task 3 : client Open Food Facts

**Files :**
- Create : `crates/server/src/off.rs` ; Modify : `crates/server/src/lib.rs` (`mod off;`, champ `pub(crate) off: off::Off` dans `AppState`, construit dans `state()`)
- Modify : `crates/server/src/config.rs` (`pub const OFF_URL_VAR: &str = "CUISINEHUB_OFF_URL";`, champ `pub off_url: Option<String>`)

**Interfaces :**
- Consumes : `Barcode` (Task 1), `store::scan::Cached` (Task 2).
- Produces (`crate::off`) :
  - `#[derive(Clone)] pub struct Off` (un `Arc` dedans) ; `pub fn new(base: Option<String>) -> Off` (`None` = désactivé).
  - `pub enum Lookup { Answer(Cached), Unavailable }` ; `pub async fn lookup(&self, code: &Barcode) -> Lookup` — désactivé, tour non obtenu en 4 s, plafond atteint, réseau en panne, 5xx, réponse illisible ou trop grosse → `Unavailable` ; sinon `Answer` (trouvé ou non).
  - `fn parse_answer(status: u16, body: &str) -> Option<Cached>` (pure) : 404, ou 200 avec `status` = 0 → `Cached { found: false, .. }` ; 200 avec `status` = 1 et nom non vide → trouvé ; autre → `None`.
- Config : `CUISINEHUB_OFF_URL` absent → `Some("https://world.openfoodfacts.org")` ; vide → `None` ; sinon doit commencer par `https://` ou `http://`, barre finale retirée, sinon erreur de démarrage. `tests/common` la met **vide** : aucun test n'appelle Internet.

Règles d'implémentation :
- Appel `ureq` dans `tokio::task::spawn_blocking`, agent propre (connect/read/total 4 s, `redirects(0)`, user-agent ci-dessus avec `env!("CARGO_PKG_VERSION")`), corps lu par `into_reader().take(256 * 1024 + 1)` : au-delà de 256 Kio → `Unavailable`.
- Un seul `tokio::sync::Mutex<VecDeque<Instant>>` : on attend le verrou au plus 4 s (`tokio::time::timeout`), on oublie les instants de plus de 60 s, refus si 10 restent, sinon on note l'instant et on appelle **en gardant le verrou** (une requête à la fois).
- Nettoyage : nom = `product_name_fr` non vide sinon `product_name` ; nom, marques, contenance : caractères de contrôle et invisibles retirés (même liste que `store::is_invisible`), espaces réduits, tronqués à 80 / 80 / 40 caractères ; catégories : au plus 50 tags ASCII `[a-z0-9:-]` de 80 caractères max, les autres écartés.
- Journaux : le code seulement, jamais le corps.

- [ ] **Step 1 : tests qui échouent** (unitaires dans `off.rs` ; faux serveur `axum` sur `127.0.0.1:0` lancé dans le test, qui compte ses appels) :
  - `parse_found_prefers_french_name` ; `parse_404_and_status_0_are_unknown` ; `parse_garbage_is_none`.
  - `parse_strips_control_chars_and_truncates_long_name` (nom de 5 000 caractères avec `\u{0007}` et `\u{202E}`) ; `parse_drops_odd_category_tags`.
  - `lookup_against_fake_server_found` (vérifie le chemin, `fields=`, et que `User-Agent` contient `CuisineHub/` sans `@`).
  - `lookup_server_down_is_unavailable` (base `http://127.0.0.1:1`) ; `lookup_disabled_is_unavailable_without_call`.
  - `lookup_rate_cap_answers_unavailable_after_10_calls_in_60_s` (11ᵉ appel : `Unavailable` tout de suite, compteur du faux serveur = 10).
  - `lookup_huge_body_is_unavailable` (faux serveur renvoie 1 Mio).
  - `two_lookups_run_one_after_the_other` (faux serveur lent de 300 ms, deux `lookup` en parallèle : jamais deux requêtes simultanées côté serveur, les deux réponses sont `Answer`).
  - Config : absent → URL par défaut ; vide → `None` ; `ftp://x` → erreur.
- [ ] **Step 2 : lancer** `cargo test -p cuisinehub-server off` et `cargo test -p cuisinehub-server config` → échec.
- [ ] **Step 3 : implémenter** `off.rs` et la config.
- [ ] **Step 4 : lancer** → PASS, puis les quatre portes.
- [ ] **Step 5 : commit** `feat(server): look up unknown barcodes on Open Food Facts, one at a time`

---

### Task 4 : routes `/api/scan` et caméra autorisée

**Files :**
- Modify : `crates/api/src/lib.rs` (types ci-dessous)
- Create : `crates/server/src/api/scan.rs` ; Modify : `crates/server/src/api/mod.rs` (routes), `crates/server/src/auth/routes.rs` (`camera=(self)`), `crates/server/tests/auth.rs` (valeur attendue)
- Create : `crates/server/tests/api_scan.rs` ; Modify : `crates/server/tests/common/mod.rs` (`hub_with_off(url: &str) -> Hub`, config avec `CUISINEHUB_OFF_URL`)

**Interfaces :**
- Consumes : Tasks 1 à 3.
- Produces (`cuisine-api`) :

```rust
#[serde(deny_unknown_fields)] pub struct ScanRequest { pub code: String }
#[serde(deny_unknown_fields)] pub struct ScanLink { pub code: String, pub product: ProductId }
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Scanned { Added(ScanAdded), Unknown(ScanUnknown) }
pub struct ScanAdded { pub undo: i64, pub seconds: u32, pub product: ProductId, pub name: String, pub added: String }
pub struct ScanUnknown { pub code: String, pub lookup: LookupOutcome, pub suggestion: Option<ScanSuggestion> }
#[serde(rename_all = "snake_case")] pub enum LookupOutcome { Found, NotFound, Unavailable }
pub struct ScanSuggestion { pub name: String, pub brands: Option<String>, pub unit: Option<Unit>, pub pack: Option<String>, pub aisle: String }
```

  `added` = quantité formatée (`Qty::display(unit)`) ; `pack` = `Qty::exact_text()` (relu tel quel par `POST /api/products`) ; `code` = code normalisé.
- Routes : `POST /api/scan` → `Scanned` ; `POST /api/scan/link` → `Scanned::Added` ; `POST /api/scan/{undo}/undo` → 204.
- Déroulé de `POST /api/scan` : code invalide → 422 « Code-barres invalide. » ; `read` : code rattaché → `write(&[Topic::Stock])` + `add_pack` → `Added` ; sinon cache frais → `Unknown` ; sinon `off.lookup` **hors base**, puis `write(&[])` + `remember` si `Answer` → `Unknown` (`Unavailable` : `lookup: unavailable`, pas de suggestion, rien en cache). Suggestion = `suggest(quantity, categories)` + nom + marques, seulement si trouvé.
- `link` : code invalide → 422 ; `write(&[Topic::Stock])` : `scan::link` puis `add_pack`.

- [ ] **Step 1 : tests d'intégration qui échouent** (`tests/api_scan.rs`, faux OFF comme en Task 3) :
  - `scan_known_code_adds_one_pack_and_publishes_stock` (événement SSE `stock` reçu).
  - `scan_unknown_found_returns_suggestion_and_caches` (2ᵉ scan du même code : faux OFF appelé une seule fois).
  - `scan_unknown_not_found_has_no_suggestion` ; `scan_with_off_down_is_unknown_unavailable_and_not_cached`.
  - `scan_upc_a_finds_product_linked_by_ean13` ; `scan_invalid_code_is_422_without_echo` (le corps ne contient pas le code envoyé).
  - `link_adds_one_pack_and_next_scan_is_known` ; `link_code_of_other_product_is_409`.
  - `undo_returns_204_then_409` ; `scan_requires_session` (401) ; `unknown_field_is_422`.
  - Dans `tests/auth.rs` : la valeur attendue devient exactement `camera=(self), microphone=(), geolocation=()`.
- [ ] **Step 2 : lancer** `cargo test -p cuisinehub-server --test api_scan --test auth` → échec.
- [ ] **Step 3 : implémenter** types, `api/scan.rs`, routes, en-tête.
- [ ] **Step 4 : lancer** → PASS, puis les quatre portes.
- [ ] **Step 5 : commit** `feat(server): scan API to add a pack, link a code and undo`

---

### Task 5 : écran — caméra, codes connus, annulation, saisie manuelle

**Files :**
- Create : `crates/web/src/scan/mod.rs` (`ScanPanel`), `crates/web/src/scan/camera.rs` (liaisons navigateur), `crates/web/src/scan/logic.rs` (fonctions pures)
- Modify : `crates/web/src/main.rs` (`mod scan;`), `crates/web/src/stock/mod.rs` (bouton « Scanner » à côté de « + Ajouter », ouvre/ferme `ScanPanel`), `crates/web/Cargo.toml`, la feuille de style de l'écran.

**Interfaces :**
- Consumes : `cuisine_api::{ScanRequest, Scanned, ScanAdded}`, `api::{post, post_done, Failure}`, `Data`/`Feedback`, `cuisine_core::Barcode`.
- Produces (`scan::logic`, testés sur l'hôte) :
  - `pub fn code_from_detection(raw: &str, format: &str) -> Option<String>` : `"upc_e"` → `Barcode::from_upc_e`, `"ean_13" | "ean_8" | "upc_a"` → `Barcode::parse`, autre → `None`.
  - `pub struct Repeat` (Default) ; `pub fn accept(&mut self, code: &str, now_ms: f64) -> bool` : même code que la dernière lecture, lue il y a moins de 3 000 ms → `false` ; chaque lecture remet l'horloge à jour.
  - `pub fn can_undo(scanned_at_ms: f64, now_ms: f64, seconds: u32) -> bool`.
- Produces (`scan::camera`) : déclarations Rust, pas de JS écrit à la main :

```rust
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = BarcodeDetector)] pub type Detector;
    #[wasm_bindgen(constructor, js_class = "BarcodeDetector", catch)] pub fn new(options: &JsValue) -> Result<Detector, JsValue>;
    #[wasm_bindgen(method, js_class = "BarcodeDetector")] pub fn detect(this: &Detector, source: &web_sys::HtmlVideoElement) -> js_sys::Promise;
}
```

  plus `pub fn detector_available() -> bool` (`js_sys::Reflect::has(&window, &"BarcodeDetector".into())`), ouverture du flux (`getUserMedia`, `facingMode: "environment"`), arrêt de toutes les pistes, `vibrate(80)`.
- Dépendances : `js-sys = "0.3.107"`, `wasm-bindgen-futures = "0.4.80"` (versions du `Cargo.lock`) ; features web-sys en plus : `HtmlVideoElement`, `MediaDevices`, `MediaStream`, `MediaStreamTrack`, `MediaStreamConstraints`, `Navigator`, `Document`, `VisibilityState`.

Comportement (spec §5) : détection toutes les 200 ms tant que rien n'est en cours ; code accepté → `POST /api/scan` ; `Added` → vibration, ligne « nom +quantité » en tête de la liste de session ; « Annuler le dernier » vise la dernière ligne non annulée, désactivé quand `can_undo` est faux ; une 409 affiche le message du serveur ; « Saisir le code » : champ `inputmode="numeric"`, même requête (422 → message du serveur) ; « Terminer » ou démontage → pistes arrêtées ; `visibilitychange` caché → pistes arrêtées, visible → flux relancé ; pas de caméra, refus ou pas de `BarcodeDetector` → message clair et saisie manuelle ouverte. Une réponse `Unknown` met la caméra en pause et passe la main à la Task 6 (ici : ligne « Code inconnu » et reprise).

- [ ] **Step 1 : tests hôte qui échouent** (`logic.rs`) :
  - `repeat_same_code_held_10_s_counts_once` (lectures toutes les 200 ms pendant 10 s → un seul `true`).
  - `repeat_same_code_after_4_s_gap_counts_twice` ; `repeat_other_code_is_accepted_at_once`.
  - `upc_e_detection_is_expanded` ; `unknown_format_is_ignored` ; `bad_check_digit_is_ignored`.
  - `undo_allowed_until_900_s_only`.
- [ ] **Step 2 : lancer** `cargo test -p cuisine-web scan` → échec.
- [ ] **Step 3 : implémenter** `logic.rs`, puis `camera.rs` et `ScanPanel`.
- [ ] **Step 4 : lancer** les tests hôte → PASS, puis les quatre portes et `trunk build` dans `crates/web` (sans erreur).
- [ ] **Step 5 : commit** `feat(web): scan barcodes with the phone camera to add a pack`

---

### Task 6 : écran — fiche « code inconnu »

**Files :**
- Create : `crates/web/src/scan/unknown.rs` ; Modify : `crates/web/src/scan/mod.rs`, `crates/web/src/scan/logic.rs`

**Interfaces :**
- Consumes : `ScanUnknown`, `ScanLink`, `LookupOutcome`, `stock::{new_product, UnitAisle, Suggestions, find_product}`, `api::post`.
- Produces : `pub fn lookup_message(outcome: LookupOutcome) -> Option<&'static str>` dans `logic.rs` : `NotFound` → « Produit inconnu d'Open Food Facts », `Unavailable` → « Recherche impossible pour l'instant », `Found` → `None`.

Comportement (spec §5 et §6.9) : fiche pré-remplie (nom ; marques en aide ; unité, paquet et rayon de la suggestion, rayon « Autre » à défaut) avec « Données Open Food Facts » quand la suggestion existe ; trois choix :
- **« Créer »** → `POST /api/products` (`NewProduct { pack: suggestion.pack, ..new_product(nom, unité, rayon, "") }`) puis `POST /api/scan/link` ; doublon de nom → message du serveur, la fiche reste ouverte ;
- **« C'est un produit que j'ai déjà »** → champ avec la liste des produits existants (`Suggestions`), `find_product`, puis `POST /api/scan/link` ; la suggestion OFF est ignorée ;
- **« Ignorer »** → rien n'est envoyé.

Dans les trois cas la caméra reprend ; `Added` ajoute la ligne comme en Task 5.

- [ ] **Step 1 : test hôte qui échoue** : `lookup_message_matches_the_spec` (trois cas, textes exacts ci-dessus).
- [ ] **Step 2 : lancer** `cargo test -p cuisine-web scan` → échec.
- [ ] **Step 3 : implémenter** `unknown.rs` et le branchement dans `ScanPanel`.
- [ ] **Step 4 : lancer** → PASS, puis les quatre portes et `trunk build`.
- [ ] **Step 5 : commit** `feat(web): create or link a product from an unknown barcode`

---

### Task 7 : documentation et journal

**Files :**
- Modify : `CHANGELOG.md` (entrée `## 0.5.0 — <date du jour>`, `### Ajouté`, une ligne simple par point, sans mise en forme : scan au téléphone Android, fiche pré-remplie par Open Food Facts, « Annuler le dernier », saisie manuelle du code), `docs/DEPLOIEMENT.md` (`CUISINEHUB_OFF_URL` : défaut, vide = désactivé ; seul le code part vers Open Food Facts ; la caméra exige HTTPS), `.env.example` (ligne commentée `# CUISINEHUB_OFF_URL=`).

- [ ] **Step 1 : écrire** les documents.
- [ ] **Step 2 : lancer** `cargo test --locked -p cuisine-core news` (le test du journal accepte l'entrée) → PASS.
- [ ] **Step 3 : commit** `docs: barcode scanning and the Open Food Facts setting`

---

## Test manuel (utilisateur, téléphone Android réel, après la Task 7)

Connu → +1 ; code tenu devant la caméra → un seul ajout ; deux passages à 5 s → deux ajouts ; inconnu trouvé →
fiche correcte avec « Données Open Food Facts » ; inconnu absent → fiche vide ; « Annuler le dernier » ; autre
écran mis à jour en direct ; deux inconnus d'affilée → deux fiches pré-remplies ; mode avion pendant une fiche
inconnue → fiche vide, pas de blocage ; onglet en arrière-plan → voyant caméra éteint.
