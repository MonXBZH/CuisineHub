# Scan des codes-barres au retour des courses — design

Date : 2026-12-17. Statut : validé par l'utilisateur (« ok go ») sur la proposition en conversation.

## 1. Intention

Au retour des courses, remplir le stock en passant chaque article devant la caméra du téléphone Android, sans
rien taper : un produit déjà connu ajoute **+1 paquet tout de suite**. Un code inconnu ouvre une fiche pré-remplie
(Open Food Facts) qu'on valide une seule fois ; le code est ensuite mémorisé.

Pourquoi : la saisie à la main au déballage est la corvée qui fait décrocher du suivi du stock. Le scan doit
être plus rapide que de ranger l'article.

## 2. Objectifs, non-objectifs, anti-objectifs

**Objectifs**
- Scan continu : la caméra reste ouverte, on enchaîne les articles.
- Produit connu → +1 paquet immédiat, retour visuel et vibration, « Annuler le dernier ».
- Produit inconnu → caméra en pause, fiche pré-remplie (nom, unité, paquet, rayon proposé) → « Créer » ou
  « C'est un produit que j'ai déjà » → +1 paquet et code mémorisé.
- Saisie manuelle des chiffres (code abîmé, navigateur sans lecteur).
- Le stock se met à jour en direct sur les autres écrans (SSE existant).

**Non-objectifs (cette version)** : iPhone / Safari / Firefox (pas de lecteur natif) au-delà de la saisie
manuelle ; cocher les courses en magasin ; rattacher les EAN des tickets Leclerc ; décodage côté serveur ou
décodeur wasm ; codes QR ; quantités autres que « +1 paquet » au moment du scan (on corrige ensuite avec −/+
dans le Stock).

**Anti-objectifs (échec même si « ça marche »)**
- Un article ajouté **au mauvais produit** sans validation humaine. Tout code inconnu passe par la fiche.
- Un article compté deux fois parce que la caméra a relu le même code (plusieurs images par seconde).
- Le scan bloqué parce qu'Open Food Facts est lent ou en panne.
- Des données du foyer envoyées à un service externe : seul le code numérique part vers Open Food Facts, et
  seulement pour un code inconnu ; aucune adresse e-mail dans les en-têtes.

## 3. Contraintes

- Règles du dépôt (CLAUDE.md) : application en Rust (Leptos CSR, axum, SQLite), **aucune logique métier en JS**,
  `cuisine-core` pur (pas d'E/S, pas d'horloge), Conventional Commits en anglais, portes fmt / clippy / tests /
  clippy wasm, tout sur `dev`.
- API JSON existante : erreurs `{error}` en français sans écho de la saisie, `deny_unknown_fields`, écritures
  dans `write` (transaction IMMEDIATE, publication des topics après commit), routes sous `require_session`,
  contrôle d'Origin sur les méthodes non sûres.
- En-têtes : aujourd'hui `Permissions-Policy: camera=()` (crates/server/src/auth/routes.rs) — à passer en
  `camera=(self)` ; le reste inchangé. La CSP n'a pas à changer (`getUserMedia` + `<video>.srcObject`).
- `getUserMedia` exige un contexte sûr : HTTPS en production (NPM Plus), `localhost` en local.
- Le serveur tourne dans le conteneur Docker existant (pas de Pi pour l'instant, pas de second conteneur) :
  c'est lui qui appelle Open Food Facts. Le scan se fait au téléphone ; le bouton reste visible partout et, sans caméra ni
  lecteur, ouvre directement la saisie manuelle.
- Client HTTP sortant : `ureq` déjà utilisé par `crates/server/src/sync.rs` (délais, agent dédié) — réutiliser
  ce motif, pas de nouvelle dépendance HTTP.
- Base : schéma actuel v4 depuis l'import Lidl (`MIGRATIONS` dans crates/server/src/schema.rs) ; ce travail ajoute la migration v5.

## 4. Approches envisagées

| Approche | Pour | Contre |
|---|---|---|
| **A. Lecteur natif `BarcodeDetector` (Chrome Android)**, flux caméra en direct | rapide, aucune dépendance, écran inchangé en poids | absent d'iPhone/Firefox ; API « instable » dans `web-sys` |
| B. Photo + décodage sur le serveur (`rxing`) | tous les téléphones | moins fluide (photo, envoi, ~2 s) ; upload d'images à sécuriser |
| C. Décodeur `rxing` compilé dans l'écran (wasm) | direct partout | écran plus lourd, plus lent sur vieux téléphones |

**Choix : A + saisie manuelle.** L'utilisateur et le foyer sont sur Android (réponse du 16/12). B et C ne
servaient qu'à l'iPhone ; ils restent des pistes si le besoin apparaît.

## 5. Ce que voit l'utilisateur

Bouton **« Scanner »** dans l'onglet Stock (à côté de « + Ajouter »).

```
┌──────────────── Scanner ────────────────┐
│           [ image caméra arrière ]      │
│  ✓ Lait demi-écrémé        +1 L         │
│  ✓ Beurre doux             +250 g       │
│  ✓ Lait demi-écrémé        +1 L         │
│ [Annuler le dernier] [Saisir le code] [Terminer] │
└─────────────────────────────────────────┘
```

- Ouverture : demande d'accès à la caméra arrière (`facingMode: environment`). Refus, absence de caméra ou de
  `BarcodeDetector` → message clair + champ de saisie manuelle.
- **Code connu** : +1 paquet, vibration courte (`navigator.vibrate`), ligne ajoutée en tête de la liste de la
  session (nom + quantité ajoutée). Le même code lu à nouveau **dans les 3 s** est ignoré ; au-delà, c'est un
  deuxième article (deux packs de lait = deux passages).
- **« Annuler le dernier »** : retire exactement ce que le dernier scan a ajouté (jamais sous zéro) et raye la
  ligne. Utilisable plusieurs fois de suite (annule le précédent, etc.) tant que la session est ouverte.
- **Code inconnu** : caméra en pause, fiche :
  - pré-remplie si Open Food Facts connaît le code : nom (+ marque en aide), unité et paquet tirés de la
    contenance (« 500 g » → g / 500 ; « 1 L » → ml / 1000 ; « 6 x 1 L » → ml / 6000), rayon proposé d'après les
    catégories, sinon « Autre » ;
  - vide sinon (« Produit inconnu d'Open Food Facts ») ou si le service ne répond pas (« Recherche impossible
    pour l'instant ») ;
  - **« Créer »** (mêmes champs que le formulaire de nouveau produit, nom modifiable, doublon de nom → message
    du serveur) ou **« C'est un produit que j'ai déjà »** (recherche dans les produits existants) ; dans les
    deux cas : +1 paquet, code mémorisé, la caméra reprend ;
  - **« Ignorer »** : rien n'est ajouté ni mémorisé, la caméra reprend.
- **« Saisir le code »** : champ numérique, même suite que la caméra.
- **« Terminer »** ferme la caméra (pistes vidéo arrêtées), la liste de session disparaît.
- Le flux vidéo est arrêté quand l'onglet passe en arrière-plan (`visibilitychange`) et relancé au retour.

## 6. Règles

1. **Code valide** : EAN-13, EAN-8, UPC-A (12 chiffres, traité comme EAN-13 avec un 0 devant), UPC-E
   (développé en UPC-A). Chiffre de contrôle vérifié dans `cuisine-core` ; un code invalide est ignoré par la
   caméra et refusé (422) en saisie manuelle. Stockage sous forme normalisée : EAN-13 (13 chiffres) ; un EAN-8
   reste sur 8 chiffres (pas de conversion entre les deux familles).
2. **Correspondance** : un code → un seul produit ; un produit → plusieurs codes possibles. Rattacher un code
   déjà rattaché à un autre produit est refusé (409) — pas de déplacement silencieux. Supprimer un produit
   supprime ses codes (cascade).
3. **+1 paquet** = la taille de paquet du produit (`pack`), via l'ajout de stock existant (saturation au
   maximum). La quantité **réellement** ajoutée est enregistrée pour l'annulation exacte.
4. **Annulation** d'un scan : une seule fois, dans les **15 minutes**, retire la quantité enregistrée (jamais sous
   zéro) ; au-delà ou déjà annulé → 409 « Trop tard pour annuler ». Les événements de scan de plus d'un jour sont
   purgés.
5. **Anti-doublon** : la fenêtre de 3 s est appliquée par l'écran (même code consécutif). Le serveur n'en ajoute
   pas : un vrai deuxième passage doit compter.
6. **Open Food Facts** :
   - appelé **par le serveur** uniquement, pour un code **absent** de la correspondance ;
   - `GET https://world.openfoodfacts.org/api/v2/product/{code}.json?fields=product_name,product_name_fr,brands,quantity,categories_tags`
     (vérifié le 17/12 : v2 toujours servie, v3 recommandée pour les nouveaux projets ; produit absent = 404 ou
     `status` 0) ;
   - en-tête `User-Agent: CuisineHub/<version> (https://github.com/MonXBZH/CuisineHub)` — OFF demande un
     contact : l'adresse du dépôt public, jamais d'adresse e-mail ni de donnée du foyer ;
   - délai court (≈ 4 s) ; échec ou délai → fiche vide, jamais d'erreur bloquante ;
   - réponse validée comme une saisie (longueurs, caractères de contrôle) puis mise en **cache** : 30 jours pour
     un produit trouvé, 1 jour pour « inconnu », rien pour une panne ;
   - au plus une requête à la fois vers Open Food Facts, très en dessous de leur limite : une deuxième
     recherche **attend son tour** (verrou asynchrone, 4 s au plus), puis fait sa propre requête avec le même délai ;
   - OFF limite la lecture à 15 produits par minute et par IP (bannissement au-delà) : le serveur s'arrête à
     **10 par minute** ; au-delà, réponse « inconnu » sans suggestion, sans appel ;
   - `CUISINEHUB_OFF_URL` : adresse du service (défaut `https://world.openfoodfacts.org`), vide = recherche
     désactivée ; sert aussi aux tests (faux serveur local).
7. **Rayon proposé** : correspondance simple catégories OFF → rayons du hub (ex. `en:dairies` → Crèmerie,
   `en:beverages` → Boissons, `en:frozen-foods` → Surgelés…), première correspondance gagnante, sinon « Autre ».
   Logique pure dans `cuisine-core`, testée.
8. **Contenance** : analyse dans `cuisine-core` des formes courantes (`500 g`, `1 kg`, `1 L`, `75 cl`, `250 ml`,
   `6 x 1 L`, `4 x 125 g`, `x12`) → unité + paquet ; illisible → pas de proposition (l'utilisateur choisit).
   Testée sur une liste d'exemples réels.

9. **Précisions (choix du concepteur après relecture, à corriger au besoin)** :
   - Le stock est une seule ligne par produit (clé primaire `product_id`) et `pack` est toujours > 0 (contrainte
     du schéma) : « +1 paquet » n'a jamais d'ambiguïté.
   - « Annuler le dernier » suit la règle des 15 minutes : passé ce délai, le bouton est désactivé pour les
     lignes concernées (l'écran connaît l'heure de chaque scan) ; une réponse 409 affiche le message du serveur.
   - Annuler un scan **garde** le rattachement code → produit (seule la quantité est retirée).
   - Annuler retire la quantité enregistrée, bornée à zéro, même si le stock a bougé entre-temps (même règle que
     l'annulation d'une cuisson).
   - « C'est un produit que j'ai déjà » : la suggestion Open Food Facts est ignorée, le paquet et l'unité du
     produit existant font foi.
   - Deux inconnus scannés coup sur coup : le second attend la fin de la recherche du premier (≈ 1 s en
     temps normal, 8 s au pire) et reçoit sa suggestion ; le téléphone continue de scanner pendant ce temps
     (choix de l'utilisateur du 17/12 : « au plus simple »).
   - Attribution (licence ODbL) : la fiche pré-remplie affiche « Données Open Food Facts ».

## 7. Côté serveur (proposition, le plan détaille)

- **Migration v5** (la v4 est prise par l'import des recettes Lidl) : table des codes (code → produit, cascade à la suppression du produit), cache Open Food
  Facts (code, trouvé ou non, nom, marques, contenance, catégories, date), événements de scan (produit, quantité
  ajoutée, date, annulé).
- **Routes** (sous session, JSON, `deny_unknown_fields`) :
  - `POST /api/scan` `{ code }` → code connu : +1 paquet, réponse « ajouté » (produit, nom, quantité ajoutée en
    texte, identifiant d'annulation) ; code inconnu : réponse « inconnu » (code normalisé, suggestion
    facultative : nom, unité, paquet, rayon). Publie `stock` seulement quand il ajoute.
  - `POST /api/scan/link` `{ code, product }` → mémorise le code pour un produit existant **et** ajoute +1
    paquet dans la même transaction → réponse « ajouté ». Un nouveau produit est d'abord créé par
    `POST /api/products` (existant), puis `link`.
  - `POST /api/scan/{undo}/undo` → 204 / 409.
  - L'appel à Open Food Facts se fait **hors** transaction et hors verrou de base, puis le cache est écrit.
- Topics : `stock` (et `products` à la création, déjà publié). Pas de nouveau topic.
- Le délai global de requête (10 s) couvre l'appel OFF (≈ 4 s).

## 8. Côté écran (proposition)

- Nouveau module `crates/web/src/scan/` : vue caméra, boucle de détection (≈ 5 lectures/s), liste de session,
  fiche « inconnu », saisie manuelle.
- `BarcodeDetector`, `getUserMedia`, `vibrate` via `web-sys` / `js-sys`. `BarcodeDetector` est derrière le
  drapeau `web_sys_unstable_apis` : au plan de choisir entre ce drapeau (limité au crate `cuisine-web`) et un
  appel par `js_sys::Reflect` — sans JS écrit à la main dans tous les cas.
- Logique testable en fonctions pures (tests hôte) : anti-doublon 3 s, choix de la suite (connu / inconnu /
  invalide), texte des lignes.
- Réutiliser `stock/` (formulaire de nouveau produit, suggestions de produits, création à la volée) et `data.rs`
  (`act`, `Feedback`, rechargements).

## 9. Laissé au constructeur

Noms exacts des types et des routes, forme du JSON de suggestion, mise en page fine de la vue caméra, cadence de
détection, table catégories → rayons complète, liste d'exemples de contenances.

## 10. Vérification

- Tests : `cuisine-core` (contrôle EAN/UPC, normalisation, contenances, rayons) ; serveur (scan connu/inconnu,
  link, code déjà rattaché 409, annulation exacte et refus après 15 min ou double, cache OFF avec un faux client,
  panne OFF → « inconnu » sans suggestion, `Permissions-Policy: camera=(self)`) ; écran (fonctions pures).
- Manuel, sur le téléphone Android réel (seul endroit où la caméra existe) : connu → +1 ; code tenu devant la
  caméra → un seul ajout ; deux passages à 5 s → deux ajouts ; inconnu trouvé par OFF → fiche correcte ; inconnu
  absent d'OFF → fiche vide ; « Annuler le dernier » ; autre écran mis à jour en direct ; deux inconnus
  d'affilée → deux fiches pré-remplies ; mode avion pendant une fiche
  inconnue → fiche vide, pas de blocage.
