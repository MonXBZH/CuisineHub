# Connexion à CuisineHub — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal :** protéger tout CuisineHub (sauf `/health`) derrière une page de connexion à compte unique défini par
variables d'environnement, joignable seulement en HTTPS via Nginx Proxy Manager Plus.

**Architecture :** un module `auth` dans `crates/server` : identifiants lus au démarrage (argon2id), sessions en
SQLite (empreinte SHA-256 du jeton), limiteur d'essais en mémoire, contexte de requête (IP réelle et schéma lus du
RP de confiance), pages HTML rendues par le serveur, middleware axum qui garde toutes les routes. Précédé de la
mise à jour de sécurité `rusqlite` 0.43.

**Tech Stack :** Rust 1.100.1 (édition 2024), axum 0.8, rusqlite 0.43 (bundled), argon2 0.6, sha2 0.11,
getrandom 0.4, subtle 2.6, rpassword 7.5, tokio.

**Spec :** `docs/superpowers/specs/2026-12-06-connexion-design.md` (à lire avec ce plan).

## Global Constraints

- Branche `dev` uniquement ; vérifier `git branch --show-current` = `dev` et `git config user.email` =
  `25320779+MonXBZH@users.noreply.github.com` avant chaque commit. Commits locaux ; **aucun push sans demande**.
- Messages Conventional Commits en anglais, trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Avant chaque commit, les trois portes : `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`. `unsafe` interdit, clippy pedantic, `missing_docs` (doc sur chaque élément public).
- `cuisine-core` n'est pas touché (aucune E/S ni horloge) : tout est dans `crates/server`.
- Le temps est **passé en paramètre** (`now: i64` secondes Unix, ou `Instant`) aux fonctions de session et de
  limitation : seules les couches HTTP lisent l'horloge.
- Aucun secret (mot de passe, empreinte, jeton) dans un `Debug`, un `Display` ou un journal : type `Secret` à
  `Debug` = `[masqué]`.
- Textes visibles en français. Valeurs fixées par la spec : cookie `__Host-cuisinehub_session` ; session 30 jours
  glissants, plafond 90 jours, prolongation écrite au plus 1×/heure ; 5 échecs/IP/15 min → 15 min ; 50 échecs
  globaux/15 min → 15 min ; corps `POST /login` ≤ 4 Kio ; message d'erreur « Identifiant ou mot de passe
  incorrect » ; blocage « Trop d'essais, réessaie dans N minutes » ; hors RP « Passe par l'adresse HTTPS du hub ».
- Revue ECC à chaque tâche : `ecc:rust-reviewer` ; en plus `ecc:security-reviewer` pour les tâches 3 à 7.

## Review Focus

1. Empreinte abîmée par Compose (`$argon2id$…` amputé de ses segments `$…`) → refus de démarrer, jamais un serveur
   ouvert. *Test : tâche 3, `mangled_hash_refuses_to_start`.*
2. `X-Forwarded-For` à plusieurs valeurs dont une forgée en tête → seule la dernière compte ; en-tête venu d'une
   IP non fiable → ignoré. *Test : tâche 5, `rightmost_forwarded_for_wins` et `untrusted_peer_headers_ignored`.*
3. `next` piégé encodé (`%2F%2Fx.com`, `/%5Cx.com`, `/\x.com`, `%0d%0a`) → `/`. *Test : tâche 5, `safe_next_rejects_tricks`.*
4. En-tête `Cookie` bizarre (plusieurs cookies, cookie vide, jeton non hexadécimal, 10 Kio) → pas de session, pas
   de panique. *Test : tâche 7, `malformed_cookies_are_anonymous`.*
5. Base indisponible pendant la vérification de session → 503, jamais laisser passer. *Test : tâche 7,
   `session_check_fails_closed`.*

---

### Task 1 : `rusqlite` 0.43 et vrai `rust-version`

**Files :**
- Modify : `Cargo.toml` (`[workspace.package] rust-version`), `crates/server/Cargo.toml` (`rusqlite`), `Cargo.lock`
- Modify au besoin : `crates/server/src/db.rs` (casse d'API)

**Interfaces :** Produces : `rusqlite` 0.43 pour les tâches 2 et 4. Aucune API publique ne change.

- [ ] **Step 1 :** passer `rust-version` à `"1.100"` (le toolchain épinglé ; l'ancien `1.88` est faux,
  `u64::is_multiple_of` est plus récent, et il plafonnait la résolution).
- [ ] **Step 2 :** `rusqlite = { version = "0.43.0", features = ["bundled"] }`, puis `cargo update -p rusqlite`.
  Attendu : `libsqlite3-sys` ≥ 0.39 dans `Cargo.lock` (`grep -A1 'name = "libsqlite3-sys"' Cargo.lock`).
- [ ] **Step 3 :** `cargo test` ; corriger toute casse d'API dans `db.rs` sans changer le comportement.
  Attendu : 97 tests verts.
- [ ] **Step 4 :** les trois portes, puis commit `fix(deps): bump rusqlite to 0.43 for CVE-2026-119375 and set the real MSRV`.

---

### Task 2 : schéma versionné de la base

**Files :**
- Create : `crates/server/src/schema.rs`
- Modify : `crates/server/src/db.rs` (appel de la migration dans `Database::open`, accès verrouillé pour les autres modules), `crates/server/src/lib.rs` (`mod schema;`)
- Test : `crates/server/src/schema.rs` (`#[cfg(test)]`)

**Interfaces :**
- Produces : `Database::with_conn<T>(&self, f: impl FnOnce(&mut rusqlite::Connection) -> Result<T>) -> Result<T>`
  (verrouille, exécute ; utilisé par les tâches 4 et 7) ; `schema::migrate(conn: &mut Connection) -> Result<()>`.
- Tables (version 1) :
  - `sessions(token_hash BLOB PRIMARY KEY, created_at INTEGER NOT NULL, last_used_at INTEGER NOT NULL, expires_at INTEGER NOT NULL) WITHOUT ROWID`
  - `auth_meta(key TEXT PRIMARY KEY, value BLOB NOT NULL)`

- [ ] **Step 1 : tests**
  - `fresh_database_gets_version_1` : `PRAGMA user_version` = 1, tables `sessions` et `auth_meta` présentes.
  - `migrate_is_idempotent` : deux `migrate` de suite → pas d'erreur, version 1.
  - `newer_schema_is_refused` : `user_version` = 99 → `migrate` renvoie une erreur (« base créée par une version plus récente »).
- [ ] **Step 2 :** les lancer, attendu : échec (module absent).
- [ ] **Step 3 :** `migrate` : lit `user_version`, applique dans **une transaction** les étapes manquantes (tableau
  `MIGRATIONS: &[&str]`), écrit la nouvelle version ; refuse une version supérieure à `MIGRATIONS.len()`.
- [ ] **Step 4 :** tests verts, les trois portes, commit `feat(server): versioned database schema with sessions table`.

---

### Task 3 : identifiants et sous-commande `hash-password`

**Files :**
- Create : `crates/server/src/auth/mod.rs`, `crates/server/src/auth/secret.rs`, `crates/server/src/auth/credentials.rs`
- Modify : `crates/server/src/config.rs` (champ `credentials`), `crates/server/src/main.rs` (sous-commande, avertissements), `crates/server/src/lib.rs`, `crates/server/Cargo.toml` (`argon2 = "0.6"` avec `password-hash`/`std`, `sha2 = "0.11"`, `subtle = "2.6"`, `rpassword = "7.5"`)
- Test : `#[cfg(test)]` dans `credentials.rs` et `config.rs`

**Interfaces :**
- Produces :
  - `pub struct Secret(String)` : `Debug`/`Display` → `[masqué]` ; `expose(&self) -> &str`.
  - `pub enum PasswordSource { Hash, Plaintext }`
  - `pub struct Credentials { user: Secret, phc: Secret, source: PasswordSource }` ;
    `Credentials::from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<(Credentials, Vec<String>)>`
    (le `Vec` = avertissements à journaliser) ; `verify(&self, user: &str, password: &str) -> bool` (bloquant) ;
    `fingerprint(&self) -> [u8; 32]` (SHA-256 de `user` + `\0` + `phc`) ; `source(&self) -> PasswordSource`.
  - `pub fn hash_password(password: &str) -> Result<String>` (PHC argon2id, paramètres par défaut de la crate).
  - Constantes `USER_VAR = "CUISINEHUB_USER"`, `HASH_VAR = "CUISINEHUB_PASSWORD_HASH"`, `PASSWORD_VAR = "CUISINEHUB_PASSWORD"`.
  - `Config` gagne `credentials: Credentials` (et garde `Debug` sans fuite).

- [ ] **Step 1 : tests**
  - `missing_user_refuses_to_start`, `missing_password_refuses_to_start` (ni hash ni clair) : erreur dont le
    message cite les variables et `hash-password`.
  - `hash_wins_over_plaintext` : les deux posés → `source() == Hash`, avertissement contenant `CUISINEHUB_PASSWORD` ignoré.
  - `plaintext_is_accepted_with_warning` : `source() == Plaintext`, avertissement « mot de passe en clair ».
  - `mangled_hash_refuses_to_start` : `"$argon2id"`, `"argon2id$v=19"`, `"$argon2id$v=19$m=19456,t=2,p=1"` (sans
    sel ni empreinte), `"=19$m"` → erreur « empreinte illisible », jamais repli sur le clair.
  - `verify_accepts_right_and_rejects_wrong` : bon couple → `true` ; mauvais mot de passe, mauvais identifiant,
    identifiant vide → `false`.
  - `debug_never_shows_secrets` : `format!("{config:?}")` ne contient ni l'identifiant, ni le mot de passe, ni `$argon2id`.
  - `fingerprint_changes_with_password_not_with_restart` (mode hash) : même env → même empreinte ; autre hash → autre.
- [ ] **Step 2 :** les lancer, attendu : échec.
- [ ] **Step 3 :** implémenter. Le PHC est validé au démarrage (`PasswordHash::new` + algorithme `argon2id`). En
  mode clair, le clair est haché au démarrage puis abandonné. `verify` : comparaison de l'identifiant en temps
  constant (`subtle`), et **toujours** une vérification argon2 — contre une empreinte factice calculée une fois
  (`OnceLock`) si l'identifiant est faux.
- [ ] **Step 4 :** `main.rs` : `hash-password` traité **avant** `Config::from_env` (ne demande pas de compte) :
  `rpassword::prompt_password` deux fois (« Mot de passe : », « Encore une fois : »), refus si différents ou vide,
  imprime l'empreinte seule sur stdout. Au démarrage normal, journaliser chaque avertissement en `warn`.
- [ ] **Step 5 :** tests verts ; essai manuel `printf 'x\nx\n' | cargo run -p cuisinehub-server -- hash-password`
  (sans terminal, `rpassword` lit stdin) → une ligne `$argon2id$…`. Les trois portes, commit
  `feat(server): account credentials from environment and hash-password command`.

---

### Task 4 : magasin de sessions

**Files :**
- Create : `crates/server/src/auth/sessions.rs`
- Modify : `crates/server/Cargo.toml` (`getrandom = "0.4"`)
- Test : `#[cfg(test)]` dans `sessions.rs` (base temporaire `tempfile`)

**Interfaces :**
- Consumes : `Database::with_conn` (tâche 2), `Credentials::fingerprint` (tâche 3).
- Produces :
  - Constantes `SLIDING_SECS = 30 * 86_400`, `ABSOLUTE_SECS = 90 * 86_400`, `TOUCH_EVERY_SECS = 3_600`.
  - `pub struct SessionToken(Secret)` ; `to_cookie_value(&self) -> &str` (64 caractères hexadécimaux minuscules) ;
    `SessionToken::parse(raw: &str) -> Option<SessionToken>` (exactement 64 hex minuscules, sinon `None`).
  - `pub fn create(db: &Database, now: i64) -> Result<SessionToken>`
  - `pub fn validate(db: &Database, token: &SessionToken, now: i64) -> Result<bool>` (prolonge si besoin)
  - `pub fn revoke(db: &Database, token: &SessionToken) -> Result<()>`
  - `pub fn purge_expired(db: &Database, now: i64) -> Result<usize>`
  - `pub fn reset_if_credentials_changed(db: &Database, fingerprint: [u8; 32]) -> Result<bool>` (efface tout si
    l'empreinte stockée dans `auth_meta` diffère, puis la stocke ; `true` si effacé).

- [ ] **Step 1 : tests**
  - `created_session_validates` ; `unknown_token_is_invalid` ; `revoked_session_is_invalid`.
  - `session_slides_but_not_past_absolute` : créée à t0 ; validée à t0+29 j → `true` ; puis à t0+58 j → `true` ;
    à t0+87 j → `true` ; à t0+90 j+1 s → `false` malgré l'usage régulier.
  - `idle_session_expires_after_30_days` : t0+30 j+1 s sans usage → `false`.
  - `touch_written_at_most_hourly` : deux validations à 10 min d'écart → `last_used_at` inchangé ; à 61 min → mis à jour.
  - `database_stores_only_token_hash` : la valeur du cookie n'apparaît pas dans `sessions.token_hash`.
  - `credentials_change_wipes_sessions` : sessions existantes, nouvelle empreinte → `true` et plus aucune session ;
    même empreinte → `false`, sessions intactes.
  - `parse_rejects_bad_tokens` : vide, 63/65 caractères, non-hex, majuscules → `None`.
- [ ] **Step 2 :** attendu : échec.
- [ ] **Step 3 :** implémenter. Jeton = 32 octets `getrandom`, encodé en hex minuscule ; clé = SHA-256 du jeton.
  `expires_at = min(last_used + SLIDING, created + ABSOLUTE)`.
- [ ] **Step 4 :** tests verts, les trois portes, commit `feat(server): SQLite session store with sliding and absolute expiry`.

---

### Task 5 : contexte de requête (RP de confiance, `next`, origine)

**Files :**
- Create : `crates/server/src/auth/client.rs`
- Modify : `crates/server/src/config.rs` (`trusted_proxy: Option<TrustedProxy>` depuis `CUISINEHUB_TRUSTED_PROXY`)
- Test : `#[cfg(test)]` dans `client.rs` et `config.rs`

**Interfaces :**
- Produces :
  - `pub struct TrustedProxy { net: IpAddr, prefix: u8 }` ; `parse(raw: &str) -> Result<TrustedProxy>` (IP seule =
    /32 ou /128, ou CIDR v4/v6) ; `contains(&self, ip: IpAddr) -> bool` (IPv4 mappée en IPv6 ramenée en IPv4).
  - `pub struct ClientInfo { pub ip: IpAddr, pub https: bool, pub via_proxy: bool, pub local: bool }`
  - `pub fn client_info(peer: SocketAddr, headers: &HeaderMap, proxy: Option<&TrustedProxy>) -> ClientInfo`
  - `pub fn may_log_in(info: &ClientInfo) -> bool` (= `(via_proxy && https) || local`)
  - `pub fn safe_next(raw: Option<&str>) -> String`
  - `pub fn same_origin(headers: &HeaderMap, info: &ClientInfo) -> bool` (`Origin` == `https://` + `Host` ; en local,
    `http://` + `Host` accepté aussi ; sans `Origin`, `Sec-Fetch-Site: same-origin` accepté ; sinon `false`)

- [ ] **Step 1 : tests**
  - `rightmost_forwarded_for_wins` : pair = proxy, `X-Forwarded-For: 6.6.6.6, 203.0.113.7` → ip `203.0.113.7`.
  - `untrusted_peer_headers_ignored` : pair hors plage avec `X-Forwarded-For` et `X-Forwarded-Proto: https` → ip
    du pair, `https == false`, `may_log_in == false`.
  - `no_proxy_configured_only_loopback_logs_in` : `proxy = None` ; pair 127.0.0.1 → `true` ; pair 192.168.1.5 → `false`.
  - `proxy_over_http_cannot_log_in` : pair = proxy, `X-Forwarded-Proto: http` → `false`.
  - `cidr_parsing` : `10.0.0.0/24` contient `10.0.0.9`, pas `10.0.1.1` ; `fd00::/8` ; `::ffff:10.0.0.9` contenu ;
    `10.0.0.0/33`, `abc`, chaîne vide → erreur.
  - `safe_next_rejects_tricks` : `/stock` → `/stock` ; `None`, `//x.com`, `/\x.com`, `/%5Cx.com`, `%2F%2Fx.com`,
    `https://x.com`, `/a%0d%0aSet-Cookie:x`, `/a\u{7}` → `/`.
  - `origin_checks` : bonne origine → `true` ; autre hôte, `null`, absente sans `Sec-Fetch-Site`, `Sec-Fetch-Site: cross-site` → `false`.
  - `bad_trusted_proxy_refuses_to_start` (config) : `CUISINEHUB_TRUSTED_PROXY=abc` → erreur ; absente → `None`.
- [ ] **Step 2 :** attendu : échec.
- [ ] **Step 3 :** implémenter (pas de dépendance CIDR : masque sur les octets). `safe_next` contrôle la chaîne
  brute **et** sa version percent-décodée.
- [ ] **Step 4 :** tests verts, les trois portes, commit `feat(server): trust forwarded headers only from the configured proxy`.

---

### Task 6 : limiteur d'essais

**Files :**
- Create : `crates/server/src/auth/limiter.rs`
- Test : `#[cfg(test)]` dans `limiter.rs`

**Interfaces :**
- Produces :
  - Constantes `PER_IP_MAX = 5`, `GLOBAL_MAX = 50`, `WINDOW = 15 min`, `LOCK = 15 min`.
  - `pub struct Limiter` (état sous `Mutex`, `Send + Sync`) ; `Limiter::new()`.
  - `pub fn reserve(&self, ip: IpAddr, now: Instant) -> Result<Attempt, Duration>` (`Err` = blocage restant).
  - `pub struct Attempt` ; `succeed(self)` (rend l'essai) ; `fail(self, now: Instant)` (le compte comme échec).
    Un `Attempt` abandonné sans appel compte comme échec (`Drop`).

- [ ] **Step 1 : tests**
  - `five_failures_lock_the_ip` : 5 échecs → 6e `reserve` = `Err(~15 min)` ; autre IP → `Ok`.
  - `success_does_not_count` : 4 échecs, 1 succès, 1 échec → la réservation suivante est `Err` (5 échecs) ; avec
    4 échecs puis 1 succès seulement → `Ok`.
  - `reservations_count_before_verification` : 5 `reserve` simultanés non terminés → le 6e est refusé.
  - `attempts_during_lock_do_not_extend_it` : bloqué à t ; essais à t+5 min, t+10 min ; à t+15 min → `Ok`.
  - `window_forgets_old_failures` : 4 échecs à t, 1 à t+16 min → `Ok`.
  - `global_cap_locks_everyone` : 50 échecs répartis sur 50 IP → toute IP refusée ; après 15 min → `Ok`.
  - `memory_is_bounded` : 100 000 IP différentes avec un échec chacune, puis `reserve` 16 min plus tard → les
    entrées hors fenêtre sont purgées (taille interne ≤ 1).
- [ ] **Step 2 :** attendu : échec.
- [ ] **Step 3 :** implémenter : par IP, file des instants d'échec dans la fenêtre + `locked_until` ; idem global ;
  purge des entrées vides à chaque `reserve`.
- [ ] **Step 4 :** tests verts, les trois portes, commit `feat(server): login attempt limiter per client IP with a global cap`.

---

### Task 7 : routes, pages et middleware

**Files :**
- Create : `crates/server/src/auth/pages.rs` (HTML), `crates/server/src/auth/routes.rs` (handlers + middleware + en-têtes)
- Modify : `crates/server/src/lib.rs` (`AppState`, `app`), `crates/server/src/main.rs` (`into_make_service_with_connect_info::<SocketAddr>()`, purge au démarrage, reset si identifiants changés, message si pas de RP), `crates/server/src/health.rs` (état), `crates/server/tests/health.rs` (nouvelle signature)
- Test : `crates/server/tests/auth.rs` (intégration, `tower::ServiceExt` + `MockConnectInfo`)

**Interfaces :**
- Consumes : tâches 3 à 6.
- Produces :
  - `pub struct AppState { db: Database, auth: Arc<AuthState> }` avec `FromRef` manuel vers `Database` ;
    `AuthState { credentials, limiter, trusted_proxy, verify_slots: Semaphore(1) }`.
  - `pub fn app(db: Database, config: &Config) -> Router` (remplace `app(db)`).
  - Routes : `GET /health` (libre), `GET /login`, `POST /login` (`Form { user, password, next }`), `POST /logout`,
    `GET /` (page « Connecté » + « Se déconnecter »).
  - Middleware sur tout sauf `/health` et `/login` : session valide → passe ; sinon `/api/…` → 401, autre → 303
    vers `/login?next=<chemin encodé>` ; erreur de base → 503.
  - En-têtes sur `/login` et les pages protégées : `Cache-Control: no-store`,
    `Content-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'`,
    `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`.
  - `DefaultBodyLimit::max(4096)` sur `POST /login`.
  - Cookie posé : `__Host-cuisinehub_session=<jeton>; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=7776000`.

- [ ] **Step 1 : tests d'intégration** (`tests/auth.rs` ; aide `login(app, peer, headers, user, pass)` ;
  requêtes « via RP » = pair dans `CUISINEHUB_TRUSTED_PROXY` + `X-Forwarded-Proto: https`, `Host`, `Origin` cohérents)
  - `health_stays_public`.
  - `anonymous_page_redirects_to_login` : `GET /stock` → 303 `Location: /login?next=%2Fstock`.
  - `anonymous_api_gets_401` : `GET /api/x` → 401.
  - `login_via_proxy_sets_secure_cookie` : 303 vers `next`, cookie avec `__Host-`, `Secure`, `HttpOnly`, `SameSite=Strict`, `Path=/`.
  - `session_cookie_opens_home` : `GET /` avec le cookie → 200, contient « Se déconnecter ».
  - `wrong_password_shows_generic_error` : 401 avec « Identifiant ou mot de passe incorrect », pas de cookie.
  - `login_refused_outside_proxy` : pair hors RP non local → 403 « Passe par l'adresse HTTPS du hub ».
  - `login_refused_without_same_origin` : `Origin: https://evil.example` → 403 ; ni `Origin` ni `Sec-Fetch-Site` → 403.
  - `sixth_failure_is_locked` : 5 mauvais essais depuis une IP → 6e « Trop d'essais, réessaie dans 15 minutes » ;
    autre IP → peut se connecter.
  - `logout_revokes_session` : `POST /logout` → cookie expiré + ancienne valeur refusée ensuite.
  - `malformed_cookies_are_anonymous` : `Cookie: a=b; __Host-cuisinehub_session=`, jeton non hex, 10 Kio de cookie → 303 vers `/login`, pas de panique.
  - `session_check_fails_closed` : base rendue inutilisable (table `sessions` supprimée par `with_conn`) → 503 sur `GET /`, jamais 200.
  - `oversized_login_body_rejected` : corps de 5 Kio → 413.
  - `security_headers_present` : les quatre en-têtes sur `/login` et `/`.
  - `next_is_sanitized_after_login` : `next=//evil.com` → `Location: /`.
- [ ] **Step 2 :** attendu : échec.
- [ ] **Step 3 : `pages.rs`** : `login_page(error: Option<&str>, next: &str) -> Html<String>` et
  `home_page() -> Html<String>` ; CSS en ligne, thème sombre, cibles ≥ 52 px, `lang="fr"`,
  `autocomplete="username"` / `"current-password"`, valeurs échappées (`next` dans un champ caché).
- [ ] **Step 4 : `routes.rs`** : vérification argon2 dans `spawn_blocking` sous un permis du sémaphore ;
  `reserve` avant, `succeed`/`fail` après ; journal `warn` des échecs avec `ip`, sans identifiant ni mot de passe ;
  l'horloge (`SystemTime`, `Instant`) n'est lue qu'ici.
- [ ] **Step 5 : `main.rs`** : `purge_expired` et `reset_if_credentials_changed` au démarrage (journal `info` si
  effacé) ; sans `CUISINEHUB_TRUSTED_PROXY`, `warn` « `CUISINEHUB_TRUSTED_PROXY` absent : connexion possible
  seulement en local » ; service avec `ConnectInfo<SocketAddr>`. Adapter `tests/health.rs` (compte de test fixe).
- [ ] **Step 6 :** tous les tests verts (anciens compris), les trois portes, commit `feat(server): login page, sessions and route protection`.

---

### Task 8 : déploiement et documentation

**Files :**
- Modify : `docs/DEPLOIEMENT.md`, `.env.example`, `docker-compose.yml`, `docker-compose.portainer.yml`, `CLAUDE.md` (local, non suivi)

**Interfaces :** Consumes : noms des variables (tâches 3 et 5), sous-commande `hash-password`.

- [ ] **Step 1 : écriture de l'empreinte** : vérifier avec `docker compose config` (n'exige pas le démon) comment
  sort une empreinte placée (a) dans `.env` entre guillemets simples, (b) avec `$$`, (c) brute. Retenir l'écriture
  qui ressort intacte ; noter ce que Portainer attend dans « Environment variables » (à confirmer par
  l'utilisateur sur son Portainer) ; vérifier qu'une écriture fausse donne bien « empreinte illisible » (tâche 3).
- [ ] **Step 2 : compose** : passer `CUISINEHUB_USER`, `CUISINEHUB_PASSWORD_HASH`, `CUISINEHUB_PASSWORD`,
  `CUISINEHUB_TRUSTED_PROXY` dans `environment` (sans valeur par défaut pour les secrets) ; commentaire :
  `CUISINEHUB_BIND` = adresse interne joignable par NPM, un port publié contourne le pare-feu.
- [ ] **Step 3 : `DEPLOIEMENT.md`** : retirer « Aucune authentification » ; nouveau schéma (tout passe par NPM Plus
  en HTTPS) ; section « Compte » (générer l'empreinte, la coller, changer de mot de passe = tout le monde est
  déconnecté, redémarrer remet les compteurs de blocage) ; section « NPM Plus » (hôte proxy vers l'adresse interne,
  Let's Encrypt, HSTS, `X-Forwarded-For`/`-Proto` par défaut, relever l'IP vue par le conteneur pour
  `CUISINEHUB_TRUSTED_PROXY`) ; `.env.example` complété.
- [ ] **Step 4 :** `CLAUDE.md` local : §6 point 2 « fait », variables ajoutées.
- [ ] **Step 5 :** les trois portes, commit `docs: account setup and Nginx Proxy Manager deployment`.
- [ ] **Step 6 : revue finale de la branche** (`git diff origin/dev...HEAD`) par `ecc:security-reviewer` et
  `ecc:rust-reviewer` (modèle le plus capable), une seule vague de corrections, les trois portes, résumé à
  l'utilisateur avec ce qui reste à vérifier sur l'installation réelle (IP vue par le conteneur, Portainer, Pi 4).
