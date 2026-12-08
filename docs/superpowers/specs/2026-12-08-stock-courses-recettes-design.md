# Stock, courses et recettes — conception (v0.3.0)

> Validée par étapes avec l'utilisateur le 08/12/2026. Ce qui est marqué **[choix Claude]** n'a pas été demandé par
> l'utilisateur : c'est une proposition qu'il peut corriger. La spec `2026-12-06-connexion-design.md` reste valable
> pour tout ce qui touche la connexion.

## 1. Intention

Le hub est en ligne (`https://cuisine.<domaine>`, Portainer + NPM Plus) mais n'affiche que « Connecté ». L'utilisateur
veut s'en servir **dans sa cuisine, tout de suite**, pour :

1. **gérer son stock** : ajouter ce qu'il achète ou reçoit, voir ce qu'il a ;
2. **générer des listes de courses**, dans un onglet à part ;
3. **écrire ses propres recettes** (ingrédients avec quantités, nombre de parts) et changer le nombre de parts, **le
   serveur recalculant les quantités**.

C'est la première version utilisable **de bout en bout** : base, API, écran (Pi 10" tactile et téléphone), temps réel.
Elle remplace l'ordre « tout le serveur, puis l'écran » prévu à l'origine (phase 2 puis Leptos).

**Réussite** : sur le téléphone en magasin, l'utilisateur coche ses courses ; rentré chez lui, le stock du Pi est déjà à
jour ; il choisit une recette faisable, la cuisine, et le stock diminue.

## 2. Périmètre

### Dans cette version
- Onglet **Stock** : liste par rayon, recherche, ajout, −/+, correction directe, minimum facultatif, péremption.
- **Produits créés à la volée** (pas de catalogue à remplir d'avance).
- **Cartes d'ajout rapide** (règles de la maquette, déjà codées dans `cuisine_core::cards`).
- Onglet **Courses** : À acheter / Acheté ; minimums non atteints, ajouts depuis une recette, ajouts libres ; cocher un
  article lié à un produit l'ajoute au stock.
- Onglet **Recettes** : saisie à la main, nombre de parts réglable (recalcul serveur), faisabilité, « Ajouter aux
  courses pour N parts », « J'ai cuisiné » avec annulation.
- **Synchronisation en temps réel** entre tous les écrans ouverts.

### Hors de cette version (non-objectifs)
Tickets Leclerc, planning de la semaine, robot / Toque, recettes Lidl et autres sites (présentés à l'utilisateur
**après** cette version : comment s'y connecter), photos, plusieurs comptes, mode hors ligne, suppression des cartes
rapides (déjà en attente dans le cahier des charges).

### Anti-objectifs (échec même si « ça marche »)
- Une donnée perdue en silence : un ajout, une cuisson ou un cochage qui disparaît, ou un stock compté deux fois.
- Une route ou un fichier métier accessible sans session, ou une baisse des protections de la v0.2.0.
- De la logique métier en JavaScript (règle du projet : **tout en Rust**).
- Un écran du Pi inutilisable au doigt (cibles < 52 px, texte illisible à 1 m).

## 3. Contraintes

- Règles du dépôt (`CLAUDE.md` local) : branche `dev`, identité MonXBZH, Conventional Commits en anglais, trois portes
  (`cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), `unsafe` interdit, clippy
  pedantic, `missing_docs`, TDD.
- `cuisine-core` reste **pur** (aucune E/S, aucune lecture d'horloge) : le serveur lui passe `today`/`now`.
- L'appli est **exposée sur Internet** : la sécurité de la v0.2.0 est un plancher (session, CSRF par `Origin`, CSP,
  en-têtes, proxy de confiance).
- Image unique `ghcr.io/monxbzh/cuisinehub`, amd64 + arm64, distroless sans shell, non-root, `read_only`, 128 Mo.
- Base SQLite unique sous `/data`, migrations versionnées (`schema.rs`, `PRAGMA user_version`), aujourd'hui v2.

## 4. Approches envisagées

Le choix de **Leptos** pour l'interface est arrêté depuis le 27/11 ; la question était de le brancher.

| | Approche | Pour | Contre |
|---|---|---|---|
| **A (retenue)** | Leptos **côté navigateur** (WebAssembly) + **API JSON** axum + flux d'événements (SSE) | API réutilisable par l'appli Android des tickets et par Toque ; le serveur et la connexion auditée ne bougent pas ; écran et serveur testés séparément | Étape `trunk` (wasm) dans l'image ; CSP à ouvrir pour le wasm (`'wasm-unsafe-eval'`) ; ~1 Mo au premier chargement |
| B | Leptos **rendu serveur + hydratation** (cargo-leptos, fonctions serveur) | Premier affichage plus rapide, un seul projet | Leptos prend la main sur axum (connexion à réintégrer et réauditer) ; fonctions serveur ≠ API pour Android/Toque ; outillage lourd en CI arm64 |
| C | Pages HTML serveur sans Leptos | Le plus simple | Revient sur un choix arrêté ; moins fluide au tactile |

**L'utilisateur a choisi A le 08/12**, pour l'API commune aux trois clients et la connexion inchangée.

## 5. Fonctionnement décidé avec l'utilisateur

### 5.1 Stock
- Une ligne par produit : nom, quantité, péremption la plus proche si connue, minimum s'il existe (⚠ s'il n'est pas
  atteint). Regroupement par rayon, recherche.
- **Ajouter** : nom du produit + quantité (« Pommes de terre, 2 kg »). Si le produit n'existe pas, il est **créé** à ce
  moment (unité, rayon ; le reste facultatif). Chaque ajout crée ou met à jour une **carte rapide** (règles
  `cuisine_core::cards` : une carte par denrée, doublon → « voir la carte » ou « remplacer », −/+ ne changent que la
  carte, seul « Ajouter » touche au stock ; l'onglet Stock montre les 6 plus récentes).
- **Diminuer** : boutons −/+ (pas du produit) et correction directe de la quantité ; « J'ai cuisiné » sur une recette.
- **Minimum** : **facultatif, par produit** (« lait : toujours 2 L ») ; la plupart des produits n'en ont pas.

```
STOCK                               [ + Ajouter ]
Fruits et légumes
  Pommes de terre    2 kg      −  +
  Oignons            600 g     −  +   min 500 g
Crèmerie
  Lait               1 L       −  +   min 2 L  ⚠
  Beurre demi-sel    250 g     −  +   périme le 14/12
```

### 5.2 Courses
- Deux sections : **À acheter** et **Acheté**.
- **À acheter** réunit, par produit :
  - les **minimums non atteints** (quantité pour revenir au minimum) ;
  - ce qui a été **ajouté depuis une recette** (« Ajouter aux courses pour N parts ») ;
  - les **ajouts libres** (« éponges » : texte sans produit, ou produit + quantité).
  Quantités **arrondies au conditionnement** (il manque 1 L de lait, la bouteille fait 1 L → 1 bouteille).
- **Menu dédié « Courses »** (demandé par l'utilisateur le 08/12) : une ligne par produit à acheter avec **sa
  quantité**, et une **case à cocher** qui **barre** le produit pour indiquer qu'il est pris.
- **En touchant le produit**, on voit son **détail** : pour quelle(s) recette(s) il est dans la liste (avec le nombre de
  parts et la quantité de chacune), ou qu'il y est **sans recette** (ajout à la main, minimum non atteint).
- **Cocher** en magasin : le produit est **barré** ; s'il est lié à un produit du stock, **la quantité achetée est
  ajoutée au stock** (validé par l'utilisateur : c'est ce qui remplace le ticket pour l'instant). Décocher le
  débarre et annule cet ajout. Les produits barrés descendent en bas de la liste (section « Acheté »)
  **[choix Claude : place des barrés]**.

```
COURSES                                   [ + Ajouter ]
☐  Lait                     2 L   (2 bouteilles)
☐  Beurre demi-sel          250 g (1 plaquette)
☐  Éponges
── Acheté ──
☑  ~~Pommes de terre        2,5 kg~~

┌ Lait ── 2 L à acheter ────────────────┐
│ Gratin dauphinois, 6 parts      1 L   │
│ Minimum à garder                2 L   │
│ Déjà en stock                  −1 L   │
│                    [ ☐ Pris ]         │
└───────────────────────────────────────┘
```

### 5.3 Recettes
- Saisie à la main : titre, **nombre de parts**, durée indicative, ingrédients, étapes (texte, une par ligne).
- Ingrédient **suivi** = produit (créé à la volée comme au stock) + quantité ; **non suivi** = libellé seul (sel,
  poivre, « huile pour la poêle ») : il ne compte ni dans le stock ni dans les courses.
- **Nombre de parts réglable** ; **le serveur recalcule** les quantités (`Recipe::needs` : règle de trois exacte au
  centième, sans dérive) ; l'écran arrondit à l'affichage (« 533 g », « 3 œufs »). Les parts choisies ne modifient pas
  la recette enregistrée.
- **Faisabilité** affichée (`cuisine_core::feasibility::Availability`) : faisable / probablement faisable (seuls des
  non suivis) / « il manque 200 g de beurre ».
- **Ajouter aux courses pour N parts** (option 1 choisie ; le planning viendra plus tard).
- **J'ai cuisiné (N parts)** : retire les ingrédients suivis du stock (`Stock::cook`, jamais sous zéro), avec
  **Annuler** pendant quelques secondes.
- Toute recette saisie est `Provenance::Own`, `Visibility::Private`.

### 5.4 Temps réel
Toute modification (stock, courses, recettes, produits, cartes) apparaît sans recharger sur les autres écrans connectés.

## 6. Conception technique

### 6.1 Découpage **[choix Claude]**
- `crates/core` : inchangé dans son rôle ; on y ajoute la logique métier pure qui manque (minimums dans le calcul des
  courses, arrondi d'affichage kg/L, lecture d'une quantité saisie « 1,5 kg » → `Qty` + unité). Le recalcul des parts
  et la faisabilité existent déjà.
- `crates/api` (nouveau, `cuisine-api`) : **types JSON** des requêtes et réponses, partagés par le serveur et l'écran
  (serde seulement), pour qu'un changement d'API casse la compilation des deux côtés.
- `crates/server` : tables, routes `/api/…`, SSE, service des fichiers de l'écran.
- `crates/web` (nouveau, Leptos CSR, cible `wasm32-unknown-unknown`, construit par `trunk`) : l'écran. Aucune logique
  métier : il affiche ce que l'API renvoie (y compris les quantités recalculées) et envoie les actions.

### 6.2 Données (migration v3) **[choix Claude, à affiner par le constructeur]**
- `products` : id, nom, **nom normalisé unique** (`text::normalize` : « Pomme de terre » = « pommes de terre » → même
  produit, avertissement à la création), unité (`g`/`ml`/`pc`), rayon (liste fixe + « Autre »), conditionnement
  (défaut 1 000 g / 1 000 ml / 1 pièce), pas des −/+ (défaut 100 g / 100 ml / 1), conservation en jours (facultative),
  poids d'une pièce (facultatif), **minimum (facultatif, NULL par défaut)**.
- `stock` : produit (clé), quantité en centièmes (entier, comme `Qty`), péremption (facultative).
- `quick_cards` : comme `QuickCard`.
- `recipes`, `recipe_ingredients` (ordre, libellé, produit et quantité facultatifs), `recipe_steps` (ordre, texte).
- `shopping_items` : produit **ou** libellé libre, quantité, origine (`manual` / `recipe` avec la recette et les parts /
  `minimum` une fois coché), date de cochage, quantité ajoutée au stock au cochage (pour défaire exactement).
- `cook_events` : quantités réellement retirées par une cuisson (pour l'annulation exacte), purgées après expiration.
- Un produit utilisé par une recette, le stock ou les courses ne peut pas être supprimé (refus explicite).
- Quantités en **entiers** (centièmes), jamais en flottants en base.

### 6.3 Règles de calcul (toutes **[choix Claude]**, issues de la relecture)
- **À acheter pour un produit** = max(0, besoins des recettes en attente + minimum − stock) + ajouts libres en
  quantité, arrondi au conditionnement. Les recettes en attente gardent leur **besoin** (pas leur manque) : sinon le
  stock serait compté deux fois face au minimum (stock 1 L, minimum 2 L, recette 1,5 L → il faut 2,5 L, pas 1,5 L).
  L'écran montre donc toujours « ce qui manque ». C'est la règle de `cuisine_core::planning::shopping` étendue au
  minimum.
- **Une ligne par produit à l'écran** ; elle regroupe les lignes en attente de ce produit (recettes, ajouts libres) et
  le minimum calculé.
- **Cocher** une ligne produit, dans **une seule transaction** :
  - toutes les lignes en attente de ce produit passent dans Acheté, sous un même « achat » ;
  - si le minimum y contribuait, une ligne `minimum` est enregistrée dans cet achat ;
  - `paquets × conditionnement` est ajouté au stock (quantité modifiable par −/+ avant de cocher), et la quantité
    réellement ajoutée est mémorisée dans l'achat.

  **Décocher** défait exactement cet achat : les lignes reviennent en attente, la ligne `minimum` disparaît et la
  quantité mémorisée est retirée du stock, sans passer sous zéro.
- Un article libre (« éponges ») se coche seul et ne touche pas au stock.
- **Ajouter une recette aux courses** plusieurs fois **cumule** (deux repas = deux lignes). **J'ai cuisiné** retire la
  plus ancienne ligne en attente de cette recette, s'il y en a une : la recette est faite, ses besoins ne sont plus à
  acheter. Supprimer la ligne à la main reste possible.
- **Acheté** est vidé par un bouton « Vider » ; les achats de plus de 7 jours disparaissent seuls.
- **Stock, −/+ et correction** :
  - « − » retire un pas, sans passer sous zéro ; « + » ajoute un pas comme un ajout (`Stock::add`, péremption
    estimée).
  - La correction directe fixe la quantité : une hausse compte comme un ajout de la différence, une baisse comme un
    retrait.
  - Un produit à zéro reste dans la liste, grisé (« épuisé »), et perd sa date de péremption.
  - Les −/+ partent comme des **écarts** (« −100 g »), jamais comme une valeur absolue, pour que deux écrans qui
    agissent en même temps s'additionnent. Pour la correction directe, la dernière écriture l'emporte : c'est
    acceptable pour un seul foyer.
- **Péremption saisie à la main** : facultative, modifiable sur la ligne du stock. À l'ajout, on garde l'estimation
  par `shelf_days` quand elle existe.
- **Annuler une cuisson** : possible **30 s** côté serveur (l'écran affiche le bouton 10 s). L'annulation remet les
  quantités réellement retirées (mémorisées dans `cook_events`) **comme des ajouts**, quoi qu'il se soit passé
  depuis. Elle remet aussi en attente la ligne de courses retirée. Au-delà de 30 s : refus explicite.
- **Rayons** (liste fixe, dans cet ordre) : Fruits et légumes, Viandes et poissons, Crèmerie, Boulangerie, Épicerie,
  Surgelés, Boissons, Hygiène et entretien, Animaux, Autre. Les quatre premiers et Épicerie sont ceux de la maquette.
- **Renommer** un produit vers un nom (normalisé) déjà pris : refus, sans fusion dans cette version. Un article libre
  reste un texte : il n'est jamais rattaché après coup à un produit.
- Une ligne « minimum » n'est pas stockée tant qu'elle n'est pas cochée (elle est calculée).
- **Péremption** à l'ajout : `Stock::add` avec la date **du foyer** (fuseau `Europe/Paris` par défaut, variable
  `CUISINEHUB_TZ`) ; l'image distroless n'a pas de base de fuseaux : la fournir dans le binaire. **[choix Claude]**
  Crate au choix du constructeur, **maintenue** (l'audit signale `chrono` peu suivi) : seul le serveur s'en sert pour
  obtenir la date du jour, transmise au cœur en `NaiveDate`.
- Toute écriture qui touche le stock se fait **dans une seule transaction** SQLite avec ce qui la cause (cochage,
  cuisson, annulation).

### 6.4 API **[choix Claude, forme laissée au constructeur]**
- JSON sous `/api/…`, derrière `require_session` (déjà en place : 401 pour une requête d'API sans session, contrôle
  `Origin` sur toute méthode non sûre).
- Lecture : stock (avec minimums et alertes), produits, cartes récentes et toutes, recettes, **une recette pour N
  parts** (quantités recalculées par le serveur, faisabilité), liste de courses calculée.
- Écriture : créer/modifier un produit ; ajouter au stock / fixer une quantité ; carte (sauver, utiliser, −/+) ;
  recette (créer, modifier, supprimer) ; ajouter une recette aux courses ; cuisiner / annuler ; article (ajouter,
  modifier, cocher, décocher, supprimer) ; vider Acheté.
- **Temps réel** : `GET /api/events` en SSE ; chaque écriture publie « ce qui a changé » (stock, courses, recettes,
  produits, cartes), l'écran relit la partie concernée. Pas de données dans l'événement.

### 6.5 Écran (Leptos)
- Trois onglets : **Stock**, **Courses**, **Recettes** ; navigation latérale sur le Pi (1280×800), barre du bas sur
  téléphone (≤ 760 px) ; thème sombre et cibles ≥ 52 px **repris de la maquette** (dans l'historique Git :
  `git show f03584d:maquette/index.html`, `app.js` — référence visuelle seulement, aucun code JS repris).
- Page de connexion et déconnexion : celles de la v0.2.0, inchangées ; « Se déconnecter » rejoint l'écran.
- Les erreurs du serveur s'affichent en clair (« Le serveur ne répond pas, réessaie ») ; aucune action n'est
  considérée faite tant que le serveur ne l'a pas confirmée.

### 6.6 Sécurité (plancher v0.2.0 + points de l'audit dus à cette version)
- CSP : garder `default-src 'self'`, ajouter seulement ce que le wasm exige (`script-src 'self' 'wasm-unsafe-eval'`) ;
  **aucun script en ligne** (le chargeur généré par `trunk` doit être un fichier, ou couvert par une empreinte).
- Fichiers de l'écran servis **derrière la session** ; `index.html` en `no-store`, fichiers à empreinte en cache long.
- Points d'audit à traiter ici : délai de lecture des en-têtes et délai par requête, limite de taille du corps (API :
  64 Kio), limite de requêtes simultanées ; `vocabulary()` recalculé ligne × produit (à ne pas appeler par requête
  sur tout le catalogue) ; validation de toute entrée (noms 1–80 caractères sans caractères de contrôle, quantités
  bornées par `Qty::MAX`, nombre de parts 1–100, produits existants) ; aucun contenu utilisateur dans les journaux
  au-delà de l'identifiant.
- Le flux SSE ne contourne ni la session ni le proxy de confiance ; nombre de flux ouverts borné.

### 6.7 Livraison
- Image : étape `trunk build --release` ajoutée au `Dockerfile` (le wasm ne dépend pas de l'architecture : construit
  une fois), fichiers copiés dans l'image finale.
- CI : clippy et tests aussi pour `crates/web` (cible wasm).
- Version **0.3.0** à la fin.

## 7. Tests
- Cœur : tests unitaires des nouvelles règles (minimum dans les courses, lecture « 1,5 kg », affichage kg/L).
- Serveur : tests d'intégration comme `crates/server/tests/auth.rs` (requêtes axum en mémoire) : chaque route, refus
  sans session, refus d'`Origin` étrangère, cochage → stock, décochage → retour exact, cuisson + annulation, double
  cochage simultané compté une fois, migration v2 → v3 sur une base existante.
- Écran : vérification dans un vrai Chromium (Playwright) par le contrôleur : ajout, courses, recette, deux onglets
  ouverts qui se mettent à jour.

## 8. Laissé au constructeur
Forme exacte des routes et des types JSON, découpage en composants Leptos, choix de la crate de fuseaux, crate
d'embarquement ou dossier pour les fichiers de l'écran, mise en page détaillée dans l'esprit de la maquette, ordre des
tâches (en commençant par ce qui rend le Stock utilisable).
