# Stock, courses et recettes (v0.3.0) — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal :** première version utilisable de bout en bout : onglets Stock, Courses et Recettes (saisie manuelle, parts
recalculées par le serveur), synchronisés en temps réel entre le Pi et le téléphone.

**Architecture :** écran Leptos compilé en WebAssembly (`crates/web`, `trunk`), servi par axum derrière la session
existante ; API JSON `/api/…` + flux SSE `/api/events` dans `crates/server` ; types JSON partagés dans `crates/api` ;
logique pure dans `crates/core`. Base SQLite, migration v3.

**Tech Stack :** Rust 1.100.1 (édition 2024), axum 0.8, rusqlite 0.43, tokio, tower-http (fichiers, délais, limites),
jiff (fuseau du foyer, base des fuseaux embarquée), Leptos (CSR, dernière 0.x stable au démarrage), trunk, serde.

**Spec :** `docs/superpowers/specs/2026-12-08-stock-courses-recettes-design.md` (à lire avec ce plan ; §5 = ce que
l'utilisateur a décidé, §6.3 = règles de calcul exactes).

## Global Constraints

- Branche `dev` uniquement. **Identité Git** : dans le même appel shell que chaque `git commit` :
  `export GIT_AUTHOR_NAME=MonXBZH GIT_COMMITTER_NAME=MonXBZH GIT_AUTHOR_EMAIL=25320779+MonXBZH@users.noreply.github.com GIT_COMMITTER_EMAIL=25320779+MonXBZH@users.noreply.github.com`,
  puis `git log -1 --format='%ae %ce'`. Ne jamais contourner les hooks. Aucun push sans demande.
- Conventional Commits en anglais ; trailer exact `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Portes avant chaque commit : `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` ;
  plus, dès la tâche 1, `cargo clippy -p cuisine-web --target wasm32-unknown-unknown -- -D warnings`.
  `unsafe` interdit, clippy pedantic, `missing_docs`. TDD : test d'abord, échec réel observé.
- `cuisine-core` : aucune E/S, aucune lecture d'horloge ; `today: NaiveDate` / `now` passés en paramètre.
- **Aucune logique métier dans `crates/web`** : il affiche ce que l'API renvoie (quantités déjà recalculées et
  formatées) et envoie des actions. Aucun JavaScript écrit à la main.
- Quantités en base : entiers en centièmes (`Qty::hundredths`), jamais de flottant.
- Toute écriture qui modifie le stock se fait dans **une seule transaction** `BEGIN IMMEDIATE` avec ce qui la cause.
- Toute route `/api/…` et tout fichier de l'écran passent par `require_session` (401 sans session pour `/api/…`,
  contrôle `Origin` sur toute méthode non sûre : déjà en place).
- Limites : corps des requêtes API 64 Kio ; nom de produit et libellé 1–80 caractères sans caractère de contrôle ;
  parts 1–100 ; durée 0–1440 min ; 50 ingrédients et 50 étapes au plus, étape ≤ 2 000 caractères ; quantités ≤
  `Qty::MAX`. Refus → 422 avec un message français lisible.
- Rayons, dans cet ordre : `Fruits et légumes`, `Viandes et poissons`, `Crèmerie`, `Boulangerie`, `Épicerie`,
  `Surgelés`, `Boissons`, `Hygiène et entretien`, `Animaux`, `Autre`.
- Défauts d'un produit créé : conditionnement 1 000 g / 1 000 ml / 1 pièce ; pas 100 g / 100 ml / 1 pièce ; minimum
  absent.
- Journaux : aucun contenu saisi (noms, libellés, étapes) au-delà des identifiants.
- Annulation de cuisson acceptée 30 s côté serveur ; bouton affiché 10 s. Acheté purgé après 7 jours.
- Fuseau du foyer : `CUISINEHUB_TZ`, défaut `Europe/Paris`, nom invalide → refus de démarrer en nommant la variable.
- CSP : `default-src 'self'` conservé ; seul ajout permis : `script-src 'self' 'wasm-unsafe-eval'` ; **aucun script
  en ligne**.
- Revue ECC à chaque tâche : `ecc:rust-reviewer` ; `ecc:security-reviewer` en plus pour les tâches 1, 3, 4, 6, 8 ;
  `ecc:database-reviewer` pour la tâche 3.

## Review Focus

1. Deux écrans qui appuient sur « − » en même temps → les deux retraits comptent. *Tâche 4.*
2. Cocher puis décocher après que le stock a changé entre-temps → seule la quantité de l'achat est retirée, jamais
   sous zéro. *Tâche 8.*
3. Quantité saisie avec une unité incompatible (« 2 kg » pour du lait en ml) → 422 clair, rien n'est écrit. *Tâches 2 et 4.*
4. Écran ouvert pendant un redémarrage du serveur ou une coupure réseau → le flux SSE se reconnecte et l'écran se
   relit entièrement. *Tâches 5 et 9.*
5. Session expirée pendant que l'écran est ouvert → les appels reçoivent 401 et l'écran renvoie vers `/login`. *Tâche 5.*

---

### Task 0 : prérequis de la machine (contrôleur, sans commit)

- [ ] `rustup toolchain list` contient `1.100.1` ; sinon
      `sudo env RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo rustup toolchain install 1.100.1 -c rustfmt -c clippy -t wasm32-unknown-unknown`
      puis `sudo chown -R coder /opt/cargo/registry /opt/cargo/git`.
- [ ] `trunk` installé (`cargo install trunk --locked`, dans le scratchpad si `/opt` est en lecture seule) ;
      `cargo test` vert sur `dev` (ligne de base).

### Task 1 : squelette de l'écran servi derrière la session (risque principal en premier)

**Files :** Create `crates/web/{Cargo.toml,index.html,Trunk.toml,src/main.rs,src/app.rs,style.css}`,
`crates/api/{Cargo.toml,src/lib.rs}` ; Modify `Cargo.toml` (membres), `rust-toolchain.toml`
(`targets = ["wasm32-unknown-unknown"]`), `crates/server/src/auth/routes.rs` (CSP, `/`), `crates/server/src/config.rs`
(`CUISINEHUB_WEB_DIR`), `Dockerfile`, `.github/workflows/ci.yml`, `.github/workflows/images.yml` si besoin ;
Test `crates/server/tests/web.rs`.

**Interfaces :**
- Produces : `Config.web_dir: Option<PathBuf>` (`CUISINEHUB_WEB_DIR`, défaut `/app/web` s'il existe, sinon `None`) ;
  `/` renvoie `web_dir/index.html` (`no-store`) s'il existe, sinon la page « Connecté » actuelle ; les fichiers de
  `web_dir` sont servis derrière la session (fichiers à empreinte : `Cache-Control: public, max-age=31536000, immutable`).
- Produces : crate `cuisine-api` (vide hormis la doc), dépend de `cuisine-core` et `serde`.
- Produces : écran avec trois onglets vides Stock / Courses / Recettes (onglet dans le fragment d'URL : `#stock`,
  `#courses`, `#recettes`), navigation latérale ≥ 761 px, barre du bas ≤ 760 px, cibles ≥ 52 px, thème sombre
  repris de `git show f03584d:maquette/index.html` (couleurs, espacements ; aucun JS repris), bouton
  « Se déconnecter » = formulaire `POST /logout`.

- [ ] **Test (RED)** `crates/server/tests/web.rs` : avec un `web_dir` temporaire contenant `index.html` et
      `app-abc123.wasm` :
      `serves_index_behind_session` (sans session → 303 vers `/login?next=%2F` ; avec session → 200, corps = fichier,
      `cache-control: no-store`) ; `serves_hashed_asset_with_long_cache` ;
      `wasm_csp_allows_wasm_but_no_inline_script` (CSP contient `script-src 'self' 'wasm-unsafe-eval'`, ne contient
      pas `'unsafe-inline'` dans `script-src`) ; `no_web_dir_keeps_connected_page`.
- [ ] Implémenter côté serveur (tower-http `ServeDir` ou équivalent) ; tests verts.
- [ ] Écran Leptos CSR minimal ; `trunk build --release` produit `dist/` **sans script en ligne** (le chargeur doit
      être un fichier référencé par `src`, ou le contrôleur vérifie l'empreinte) ; servir `dist/` en local avec
      `CUISINEHUB_WEB_DIR` et vérifier dans un vrai Chromium (Playwright) : connexion → les trois onglets s'affichent,
      console sans violation CSP. **Si la CSP ne peut pas être tenue sans `'unsafe-inline'`, s'arrêter et le signaler.**
- [ ] `Dockerfile` : étape `trunk build --release` sur `$BUILDPLATFORM` (une fois pour toutes les architectures),
      `dist/` copié en `/app/web`. CI : cible wasm + clippy de `cuisine-web`.
- [ ] Portes, commit `feat: serve the Leptos screen behind the session`.

### Task 2 : cœur — saisie des quantités, rayons, retraits, liste de courses

**Files :** Modify `crates/core/src/quantity.rs`, `catalog.rs`, `stock.rs`, `lib.rs` ; Create
`crates/core/src/shopping.rs` ; Test dans les modules (`#[cfg(test)]`) ou `crates/core/tests/logic.rs`.

**Interfaces (Produces) :**
- `pub struct Amount { pub qty: Qty, pub unit: Unit }` ; `pub fn parse_amount(text: &str) -> Result<Amount, AmountError>`
  dans `quantity.rs` : accepte « 2 kg », « 1,5 kg », « 1.5kg », « 500 g », « 1 L », « 1,5 l », « 25 cl », « 250 ml »,
  « 3 », « 3 pc », « 3 pièces » ; ramène à l'unité de base (kg ×1000 → g, l ×1000 et cl ×10 → ml, nombre seul → pc) ;
  `AmountError` (vide, nombre illisible, unité inconnue, nul, trop grand) avec message français.
- `pub fn amount_for(text: &str, unit: Unit) -> Result<Qty, AmountError>` : comme `parse_amount`, mais un nombre seul
  est lu dans `unit` et une unité incompatible donne `AmountError::WrongUnit { expected: Unit }`.
- `catalog.rs` : `pub const AISLES: [&str; 10]` (ordre des Global Constraints) ; `pub fn is_aisle(label: &str) -> bool`.
- `stock.rs` : `pub fn remove(&mut self, product: &ProductId, qty: Qty) -> Qty` (renvoie ce qui a vraiment été retiré ;
  à zéro, `expires = None`) ; `pub fn set_expiry(&mut self, product: &ProductId, date: Option<NaiveDate>)`.
  `cook` passe par `remove` et renvoie `Vec<(ProductId, Qty)>` des quantités réellement retirées.
- `shopping.rs` :
  ```rust
  pub enum NeedSource { Recipe { recipe: RecipeId, title: String, servings: NonZeroU32 }, Manual }
  pub struct PendingNeed { pub product: ProductId, pub qty: Qty, pub source: NeedSource }
  pub struct ListEntry {
      pub product: ProductId, pub to_buy: Qty, pub packs: u64, pub buy_qty: Qty,
      pub have: Qty, pub minimum: Option<Qty>, pub needs: Vec<PendingNeed>,
  }
  pub fn shopping_list(stock: &Stock, catalog: &Catalog, minimums: &BTreeMap<ProductId, Qty>, pending: &[PendingNeed]) -> Vec<ListEntry>
  ```
  `to_buy = max(0, Σ recettes + minimum − stock) + Σ manuels` ; `packs = to_buy.packs(pack)` ; `buy_qty = pack × packs` ;
  une entrée seulement si `to_buy > 0` ; ordre : rayon (ordre de `AISLES`) puis nom.

- [ ] **Tests (RED)** : `parse_amount` (chaque forme ci-dessus ; « 0 g », « abc », « 2 km » refusés) ;
      `amount_for("2 kg", Unit::Ml)` → `WrongUnit` ; `remove` jamais sous zéro et efface la péremption à zéro ;
      `shopping_list` : exemple de la spec (stock 1 L, minimum 2 L, recette 1 L → `to_buy` 2 L, 2 paquets de 1 L) ;
      stock 1 L, minimum 2 L, recette 1,5 L → 2,5 L ; manuel 2 éponges sans minimum → 2 ; stock suffisant et rien de
      manuel → aucune entrée ; deux lignes de la même recette → cumulées.
- [ ] Implémenter ; tests verts ; portes ; commit `feat(core): amounts, aisles, stock removal and shopping list`.

### Task 3 : base v3 et accès aux données produits / stock / cartes

**Files :** Modify `crates/server/src/schema.rs` ; Create `crates/server/src/store/{mod.rs,products.rs,stock.rs,cards.rs}`,
`crates/server/src/household.rs` (fuseau) ; Modify `config.rs` (`CUISINEHUB_TZ`), `Cargo.toml` (jiff) ; Tests dans
les modules.

**Interfaces (Produces) :**
- Migration v3 (une entrée de `MIGRATIONS`) : tables `products`, `stock`, `quick_cards`, `recipes`,
  `recipe_ingredients`, `recipe_steps`, `shopping_items`, `purchases`, `cook_events` (colonnes : spec §6.2 ;
  `products.normalized` `UNIQUE`, `shopping_items.purchase_id` → `purchases.id`, clés étrangères actives,
  `ON DELETE RESTRICT` vers `products`). Tout le schéma d'un coup : les tâches 6 et 8 n'ajoutent pas de migration.
- `Household::from_env_value(Option<&str>) -> Result<Household>` ; `fn today(&self, now: SystemTime) -> NaiveDate`.
- `store::products` : `create(tx, NewProduct) -> Result<ProductId, StoreError>` (id `p-` + 8 hex aléatoires ;
  `StoreError::Duplicate { existing: ProductId }` si le nom normalisé existe) ; `update(tx, &ProductId, ProductPatch)` ;
  `catalog(conn) -> Catalog` ; `minimums(conn) -> BTreeMap<ProductId, Qty>`.
- `store::stock` : `load(conn) -> Stock` ; `add(tx, &Catalog, &ProductId, Qty, today)` ;
  `remove(tx, &ProductId, Qty) -> Qty` ; `set(tx, &Catalog, &ProductId, Qty, today)` (hausse = ajout de la différence,
  baisse = retrait) ; `set_expiry(tx, &ProductId, Option<NaiveDate>)`. Toutes passent par `cuisine_core::Stock`.
- `store::cards` : charger / enregistrer `QuickCards` (règles `cuisine_core::cards`).

- [ ] **Tests (RED)** : migration v2 → v3 sur une base v2 existante (sessions conservées) ; `user_version` = 3 ;
      nom en double (« Pomme de terre » / « pommes de terre ») → `Duplicate` ; suppression d'un produit référencé →
      refusée par la base ; `add` puis `remove` au-delà du stock → 0 et péremption effacée ; `set` à la hausse
      estime la péremption ; `CUISINEHUB_TZ=Mars/Olympus` → erreur qui nomme la variable ; `today` à 23 h 30 UTC le
      31/12 → 01/01 à Paris.
- [ ] Implémenter ; tests verts ; portes ; commit `feat(server): schema v3 and stock storage`.

### Task 4 : API stock, produits, cartes + temps réel + garde-fous HTTP

**Files :** Create `crates/server/src/api/{mod.rs,stock.rs,products.rs,cards.rs,events.rs,error.rs}` ; Modify
`crates/api/src/lib.rs` (types), `lib.rs` (routes, état), `main.rs` (délai d'en-têtes) ; Test
`crates/server/tests/api_stock.rs` (reprend `hub()`, `via_proxy` et la connexion de `tests/auth.rs` dans un module
commun `tests/common/mod.rs`).

**Interfaces (Produces, routes et types `cuisine-api`) :**
- `GET /api/products` → `Vec<ProductView>` ; `POST /api/products` (`NewProduct { name, unit, aisle, pack?, step?, shelf_days?, each?, minimum? }`)
  → 201 `ProductView` | 409 `{ existing }` ; `PATCH /api/products/{id}` (`ProductPatch`, `minimum: Option<Option<String>>`
  : absent = inchangé, `null` = retiré).
- `GET /api/stock` → `StockView { aisles: Vec<AisleView { aisle, items: Vec<StockItem> }> }` ;
  `StockItem { product, name, unit, qty_text, expires, minimum_text, below_minimum, depleted }` (textes formatés par
  le serveur avec `Qty::display`).
- `POST /api/stock/add` `{ product, amount, on_duplicate_card: "report" | "replace" }` → 200 | 409 `{ card }` (la carte
  existante, rien n'est ajouté au stock) ; `POST /api/stock/{product}/step` `{ direction: "up" | "down" }` (écart d'un
  pas : `up` = ajout, `down` = retrait) ; `PUT /api/stock/{product}` `{ amount }` ; `PUT /api/stock/{product}/expiry`
  `{ date: Option<NaiveDate> }`.
- `GET /api/cards?limit=6` ; `POST /api/cards/{id}/use` (ajoute la quantité de la carte au stock, `mark_used`) ;
  `POST /api/cards/{id}/step` `{ direction }`.
- `GET /api/events` : SSE, événement `changed`, donnée ∈ `stock|products|cards|recipes|shopping` ; `tokio::sync::broadcast`
  dans l'état ; chaque écriture réussie publie après validation de la transaction ; 16 flux au plus (au-delà 503) ;
  `keep-alive` 15 s.
- Erreurs : `ApiError` → JSON `{ "error": "<message français>" }` avec 404 / 409 / 422 / 503.
- Garde-fous : limite de corps 64 Kio sur `/api` ; délai 10 s par requête (hors SSE) ; 64 requêtes simultanées ;
  délai de lecture des en-têtes 10 s (boucle `hyper-util` si `axum::serve` ne l'offre pas).

- [ ] **Tests (RED)** : sans session → 401 sur chaque route `/api` ; `POST` avec `Origin` étrangère → 403 ;
      création puis ajout « 2 kg » → stock 2 kg ; « 2 kg » sur un produit en ml → 422 et stock inchangé ; deux
      `step down` simultanés (`tokio::join!`) → deux pas retirés ; ajout avec carte existante et `report` → 409 et
      stock inchangé ; `replace` → carte remplacée et stock augmenté ; renommer un produit vers un nom déjà pris → 409 ; corps de 65 Kio → 413 ; un abonné SSE reçoit
      `stock` après un ajout ; 17ᵉ flux → 503.
- [ ] Implémenter ; tests verts ; portes ; commit `feat(server): stock, products and cards API with live events`.

### Task 5 : écran — onglet Stock

**Files :** Create `crates/web/src/{api.rs,events.rs,stock/*.rs}` ; Modify `app.rs`.

**Interfaces :** consomme les routes et types de la tâche 4.
- `api.rs` : client `fetch` typé (`cuisine-api`) ; 401 → `window.location = "/login?next=/"` ; erreur réseau ou 5xx →
  bandeau « Le serveur ne répond pas, réessaie ».
- `events.rs` : `EventSource("/api/events")` ; à chaque `changed`, relit la ressource concernée ; à la reconnexion,
  relit tout.
- Stock (spec §5.1 et croquis) : rayons dans l'ordre, recherche, 6 cartes récentes (Ajouter, −/+) + « Toutes les
  cartes » avec recherche, formulaire d'ajout (nom avec suggestions des produits existants ; produit inconnu →
  champs unité + rayon + minimum facultatif ; quantité en texte libre), doublon de carte → « Voir la carte » /
  « Remplacer », −/+ par ligne, correction directe, date de péremption modifiable, minimum ⚠, épuisés grisés.
- [ ] Vérification Playwright (Chromium, serveur local) : ajouter « Pommes de terre, 2 kg » (création) → visible ;
      « − » → 1,9 kg ; deux onglets ouverts : un ajout dans l'un apparaît dans l'autre sans recharger ; largeur
      390 px → barre du bas.
- [ ] Portes (dont clippy wasm) ; commit `feat(web): stock tab`.

### Task 6 : API recettes, parts recalculées, cuisson et annulation

**Files :** Create `crates/server/src/store/recipes.rs`, `crates/server/src/api/recipes.rs` ; Modify `crates/api` ;
Test `crates/server/tests/api_recipes.rs`.

**Interfaces (Produces) :**
- `RecipeInput { title, servings, minutes, ingredients: Vec<IngredientInput { label?, product?, amount? }>, steps: Vec<String> }`
  (ingrédient suivi = `product` + `amount` lu par `amount_for` dans l'unité du produit ; non suivi = `label` seul) ;
  stockée en `Provenance::Own`, `Visibility::Private`.
- `GET /api/recipes` → liste `{ id, title, servings, availability }` (`Availability` pour les parts d'origine) ;
  `GET /api/recipes/{id}?servings=N` → `RecipeView { …, servings: N, ingredients: [{ text, product?, qty_text?, have_text?, missing_text? }], steps, availability }`
  (quantités via `Recipe::needs(N)`, jamais modifiée en base) ; `POST`, `PUT /api/recipes/{id}`, `DELETE`.
- `POST /api/recipes/{id}/cook` `{ servings }` → `{ undo: i64, seconds: 30 }` : une transaction = `Stock::cook`,
  `cook_events` (quantités réellement retirées), retrait de la plus ancienne ligne de courses en attente de cette
  recette (mémorisée dans l'événement) ; `POST /api/cook/{undo}/undo` → remet les quantités **comme des ajouts** et
  la ligne de courses ; > 30 s ou déjà annulé → 409 « Trop tard pour annuler ».
- Publie `recipes`, `stock`, `shopping` selon ce qui change.

- [ ] **Tests (RED)** : recette 6 parts, 600 g → `servings=4` → « 400 g » ; `servings=0` et `101` → 422 ; produit
      inexistant → 422 ; cuisson avec stock insuffisant → stock 0 (pas négatif) et annulation qui remet exactement
      ce qui a été retiré ; annulation à 31 s (horloge injectée) → 409 ; double annulation → 409 ; suppression d'une
      recette avec des lignes de courses en attente → lignes supprimées avec elle.
- [ ] Implémenter ; tests verts ; portes ; commit `feat(server): manual recipes, scaling and cooking`.

### Task 7 : écran — onglet Recettes

**Files :** Create `crates/web/src/recipes/*.rs` ; Modify `app.rs`.

- Liste avec badge de faisabilité ; fiche : sélecteur de parts −/+ (chaque changement redemande
  `GET …?servings=N`, aucun calcul côté écran), ingrédients avec « il manque … », étapes ; « Ajouter aux courses pour
  N parts » ; « J'ai cuisiné (N parts) » + toast « Annuler » 10 s ; formulaire de création / modification
  (ingrédient suivi : produit existant ou créé sur place via `POST /api/products`).
- [ ] Vérification Playwright : créer une recette 6 parts, passer à 3 parts → quantités divisées par deux ; cuisiner
      → stock diminué ; Annuler → stock revenu.
- [ ] Portes ; commit `feat(web): recipes tab`.

### Task 8 : API courses

**Files :** Create `crates/server/src/store/shopping.rs`, `crates/server/src/api/shopping.rs` ; Modify `crates/api` ;
Test `crates/server/tests/api_shopping.rs`.

**Interfaces (Produces) :**
- `GET /api/shopping` → `ShoppingView { to_buy: Vec<ToBuy>, free: Vec<FreeItem>, bought: Vec<Bought> }` ;
  `ToBuy { product, name, qty_text, packs, buy_text, detail: Vec<DetailLine { label, qty_text }> }` où `detail` liste
  chaque recette (« Gratin dauphinois, 6 parts — 1 L »), le minimum (« Minimum à garder — 2 L »), le stock
  (« Déjà en stock — −1 L ») et les ajouts à la main (« Ajouté à la main — 1 L ») — calcul par
  `cuisine_core::shopping::shopping_list`.
- `POST /api/recipes/{id}/shopping` `{ servings }` (lignes `recipe`, une par produit suivi, quantité = besoin ;
  cumul si répété) ; `POST /api/shopping/items` `{ product, amount } | { label }` ; `DELETE /api/shopping/items/{id}`.
- `POST /api/shopping/products/{product}/check` `{ amount? }` (défaut `buy_qty`) : une transaction = nouvelle ligne
  `purchases` (quantité ajoutée), lignes en attente du produit rattachées, ligne `minimum` si le minimum contribuait,
  `store::stock::add`. `POST /api/shopping/items/{id}/check` pour un article libre (sans stock).
- `POST /api/shopping/purchases/{id}/uncheck` : lignes remises en attente, ligne `minimum` supprimée, quantité de
  l'achat retirée (jamais sous zéro). `DELETE /api/shopping/bought` ; purge des achats > 7 jours au démarrage et à
  chaque lecture.
- Publie `shopping` et `stock`.

- [ ] **Tests (RED)** : exemple de la spec (stock 1 L, minimum 2 L, recette 1 L) → 2 L, 2 paquets, détail à trois
      lignes ; cocher → stock 3 L, liste vide, Acheté contient le lait ; décocher → stock 1 L, ligne de recette de
      retour ; cocher, puis retirer 2,5 L du stock, puis décocher → stock 0 ; deux `check` simultanés du même produit
      → un seul achat ; recette ajoutée deux fois → besoins cumulés ; cuisson de cette recette → une seule ligne
      retirée ; article libre coché → stock inchangé ; achat de 8 jours → absent.
- [ ] Implémenter ; tests verts ; portes ; commit `feat(server): shopping list API`.

### Task 9 : écran — onglet Courses

**Files :** Create `crates/web/src/shopping/*.rs` ; Modify `app.rs`.

- Croquis de la spec §5.2 : une ligne par produit (nom, quantité, paquets) avec case à cocher qui **barre** ;
  toucher la ligne ouvre le **détail** (recettes avec parts et quantités, minimum, stock, ajouts à la main) avec la
  case « Pris » et le −/+ de la quantité achetée ; articles libres ; section « Acheté » en bas (barrés, décochables),
  bouton « Vider » ; « + Ajouter » (produit + quantité ou texte libre).
- [ ] Vérification Playwright : scénario de la spec (stock 1 L, minimum 2 L, recette 1 L) → ligne « Lait 2 L »,
      détail correct ; cocher sur le téléphone (390 px) → barré et stock du Pi (1280 px, autre onglet) à jour sans
      recharger ; décocher → revenu ; coupure du serveur puis redémarrage → l'écran se resynchronise.
- [ ] Portes ; commit `feat(web): shopping tab`.

### Task 10 : documentation et version

**Files :** Modify `docs/DEPLOIEMENT.md` (image publique : plus de `docker login` ; `CUISINEHUB_TZ` ; sauvegarde
inchangée), `.env.example`, les deux `docker-compose*.yml` (`CUISINEHUB_TZ`), `Cargo.toml` (`version = "0.3.0"`),
`Cargo.lock`.

- [ ] Portes ; commit `chore: release 0.3.0`. Fusion, tag et release : **demander à l'utilisateur**.

## Vérifications du contrôleur (après la tâche 10)

- Image construite localement si Docker est disponible (sinon CI), démarrée : `/health`, connexion, trois onglets.
- Revue de sécurité finale de toute la branche (`ecc:security-reviewer`) et revue globale (`ecc:rust-reviewer`).
- Non vérifiable ici : Pi 4 réel (performances du wasm, écran tactile), build arm64 (CI), NPM Plus.
