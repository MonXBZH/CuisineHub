# Recettes par MCP et mode pas à pas — conception et plan

**But :** envoyer une recette au hub depuis Mammouth ou une autre IA, puis la suivre une étape à la fois à l'écran, jusqu'au bouton qui retire les ingrédients du stock.

Demande de l'utilisateur du 20/12/2026. **Le robot est hors sujet** : ni réglage reçu, ni validation, ni envoi. Il reviendra dans un plan à part, une fois acheté.

## MCP

- Une route `POST /mcp` dans le serveur actuel (JSON-RPC, transport Streamable HTTP sans état, réponses `application/json`). `GET` et `DELETE` : 405.
- Écrit à la main plutôt qu'avec le kit `rmcp` : deux outils et aucun état ne justifient pas de nouvelles dépendances.
- Deux outils :
  - `search_products` : nom, identifiant et unité des produits du hub ;
  - `add_recipe` : les mêmes champs que `POST /api/recipes` (`RecipeInput`), par le même code.
- Une recette reçue est une recette du foyer comme les autres : elle se modifie, se cuisine, s'ajoute aux courses et se supprime à l'écran.
- Un ingrédient relié à un produit sera retiré du stock à la cuisson. Sans produit correspondant, il reste un libellé. L'IA ne crée pas de produit.
- Un titre déjà porté par une recette du foyer est refusé : un second envoi ne crée pas de doublon. Les titres des fiches Lidl ne comptent pas.
- Les retours à la ligne et espaces multiples d'une étape sont réduits à une espace (le store les refuse).

### Accès

- `CUISINEHUB_MCP_KEY` : absente ou vide, `/mcp` répond 404. Moins de 32 caractères, ou un caractère hors ASCII visible : le serveur refuse de démarrer.
- Ordre des contrôles : clé non configurée 404 ; ni HTTPS par le proxy de confiance ni local 403 ; `Origin` présent et étranger 403 ; clé absente ou fausse 401 avec `WWW-Authenticate: Bearer`.
- Empreintes SHA-256 comparées à temps constant. Pas de blocage après échecs : 32 caractères aléatoires ne se devinent pas, et l'adresse de Mammouth est partagée par tous ses clients, un blocage couperait le foyer pour la faute d'un autre.
- La clé n'ouvre que `/mcp`, une session n'ouvre pas `/mcp`.
- `/.well-known/…` répond 404 au lieu de rediriger vers la connexion : Mammouth y cherche OAuth avant de demander une clé.

## Pas à pas

- Bouton « Lancer la recette » sur toute fiche qui a des étapes.
- Page 0 : les ingrédients pour les parts choisies. Pages 1 à N : une étape chacune. Boutons « Précédent » et « Suivant » collés en bas.
- À la dernière étape, « Suivant » laisse la place à « J'ai cuisiné (N parts) », qui retire les ingrédients du stock et revient à la fiche, avec l'« Annuler » habituel.
- « Quitter » ferme sans toucher au stock. « J'ai cuisiné » reste aussi sur la fiche.
- Une étape s'affiche comme sur la fiche : celles importées de Lidl gardent leur ligne de réglage, sans rien de nouveau.
- L'écran reste allumé si le navigateur le permet (`navigator.wakeLock`).
- Une relecture par SSE garde la page courante.

## Tâches

- [x] Tests `crates/server/tests/api_mcp.rs`, puis `config.rs`, `api/mcp.rs`, `auth/routes.rs`
- [x] Compose, `.env.example`, `docs/DEPLOIEMENT.md`
- [x] `crates/web/src/recipes/{guide,awake}.rs`, bouton de la fiche, styles
- [x] Vérification dans un navigateur, relecture de sécurité, `CHANGELOG.md` 0.6.0

Aucune migration. Version 0.6.0, sur `dev`.

## Hors périmètre

Robot et Toque, minuteur, photos, création de produits ou modification de recettes par l'IA, OAuth.
