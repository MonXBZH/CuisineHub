# CuisineHub — déploiement et cycle de développement

Le hub tourne dans un seul conteneur : le serveur Rust (API et interface), avec sa base SQLite dans le
volume `cuisinehub-data`. Images pour **amd64** et **arm64** (Raspberry Pi 4).

```
écran du Pi (Chromium kiosque) ─┐
téléphone (navigateur)  ────────┴─HTTPS─> NPM Plus :443 ──HTTP─> cuisinehub:8080 ──> /data/cuisinehub.db (volume)
```

Tout passe par **Nginx Proxy Manager Plus** en HTTPS ; CuisineHub n'écoute qu'en HTTP, sur une adresse interne.
L'accès demande le compte unique du foyer (§3). Le cookie de session (`__Host-…`) exige HTTPS, sauf sur
`http://localhost`.

## 1. Avec Docker Compose (image construite sur place)

```sh
cp .env.example .env        # puis renseigner le compte (§3) et le proxy (§4)
docker compose up -d --build
curl http://<CUISINEHUB_BIND>:<CUISINEHUB_PORT>/health   # {"status":"ok","database":"ok"}
```

| Variable | Rôle | Défaut |
|---|---|---|
| `CUISINEHUB_USER` | identifiant du compte | `cuisine` |
| `CUISINEHUB_PASSWORD_HASH` | empreinte argon2id du mot de passe (prioritaire sur le clair) | absente : mot de passe généré au premier lancement (§3) |
| `CUISINEHUB_PASSWORD` | mot de passe en clair (12 caractères minimum), pour un essai : avertissement au démarrage | aucun |
| `CUISINEHUB_TRUSTED_PROXY` | IP exacte de NPM Plus vue par le conteneur (§4) | absente : connexion en local seulement |
| `CUISINEHUB_BIND` | adresse publiée sur l'hôte : l'adresse interne que NPM Plus joint | `127.0.0.1` (fermé : à ouvrir sur l'IP interne que NPM Plus joint) |
| `CUISINEHUB_PORT` | port publié sur l'hôte (le conteneur garde 8080) | `8080` |
| `CUISINEHUB_TZ` | fuseau du foyer, nom IANA : définit « aujourd'hui » et la date de péremption ; un nom inconnu empêche le démarrage | `Europe/Paris` |
| `CUISINEHUB_OFF_URL` | adresse d'Open Food Facts pour les produits scannés inconnus ; doit commencer par `http://` ou `https://`, sinon le serveur refuse de démarrer ; **vide = recherches désactivées** (exception à la règle ci-dessous) | absente : `https://world.openfoodfacts.org` |
| `CUISINEHUB_WEB_DIR` | dossier des fichiers de l'écran construits par `trunk` ; l'image les contient déjà, à ne poser que pour un écran construit à part ; sans `index.html`, avertissement et page « Connecté » minimale ; refusé s'il contient la base | `/app/web` s'il existe |
| `TZ` | fuseau du conteneur | `Europe/Paris` |
| `RUST_LOG` | niveau des journaux (`info`, `debug`…) ; même à `error` ou `off`, le mot de passe généré au premier lancement est écrit sur la sortie d'erreur | `info` |
| `CUISINEHUB_VERSION` | build local : version affichée (`git describe --tags`) | vide → `dev` |

Une variable vide compte comme absente, sauf `CUISINEHUB_OFF_URL`. Sans mot de passe fourni, le serveur en génère un au premier lancement (§3).

**Scan des codes-barres.** Pour un code inconnu, le serveur demande à Open Food Facts le nom, la marque et la contenance. Seul le numéro
du code part, sans e-mail ni donnée du foyer. Les réponses sont gardées 30 jours (produit trouvé) ou 1 jour (inconnu), avec au plus
10 recherches par minute. `CUISINEHUB_OFF_URL=` (vide) coupe ces recherches : la fiche reste à remplir à la main. La caméra du
navigateur n'est accordée qu'en HTTPS (ou sur `localhost`) : derrière NPM Plus, le certificat est donc indispensable au scan.

**Un port publié par Docker contourne le pare-feu de l'hôte** (ufw, firewalld) : Docker écrit ses propres règles
iptables. Avec `0.0.0.0`, toute machine qui joint l'hôte sur le port 8080 atteint CuisineHub sans passer par NPM Plus.
Le défaut est donc `127.0.0.1`. Mettre `CUISINEHUB_BIND` sur l'adresse interne que NPM Plus joint, et ne jamais rediriger le port 8080 depuis la box.

Le conteneur est durci : système de fichiers en lecture seule (seuls `/data` et un `/tmp` en mémoire sont
inscriptibles), aucune capacité Linux, utilisateur non-root, limites de mémoire, de processus et de CPU, journaux
plafonnés à 3 × 10 Mo. Son état de santé (`docker ps`, Portainer) vient de `cuisinehub-server healthcheck`.

Au démarrage, le serveur restreint la base SQLite (et ses fichiers `-wal` et `-shm`) au propriétaire (0600) : si les droits
du fichier ne peuvent pas être restreints, il refuse de démarrer (vérifier le propriétaire du volume `/data`). Il refuse
aussi une base, un `-wal` ou un `-shm` qui serait un lien symbolique.

Après 50 échecs en 15 minutes (toutes adresses confondues), seuls les réseaux qui se sont déjà connectés avec succès
dans les 90 derniers jours peuvent encore essayer ; cette liste survit aux redémarrages et au changement de compte.

## 2. Variante Portainer (images prêtes, aucun build sur le serveur)

Portainer déploie mieux une stack qui **tire** des images qu'une stack qui les construit. Les images sont donc
construites par GitHub et publiées sur son registre (ghcr.io) :

1. À chaque push sur `main`, le workflow `.github/workflows/images.yml` lance les tests puis publie
   `ghcr.io/monxbzh/cuisinehub` (tags `latest`, `sha-xxxxxxx`, et `1.2.0` pour un tag git `v1.2.0`), pour amd64 et arm64.
2. Le dépôt et l'image sont publics : l'image se tire sans identifiants (aucun registre à déclarer dans Portainer).
3. Portainer → Stacks → Add stack → Web editor : coller `docker-compose.portainer.yml` (ou Repository : ce dépôt,
   branche `main`, même fichier), puis dans « Environment variables » :

   | Variable | Valeur |
   |---|---|
   | `CUISINEHUB_IMAGE` | `ghcr.io/monxbzh/cuisinehub` (défaut) |
   | `CUISINEHUB_TAG` | `latest`, ou une version figée (`1.2.0`, `sha-xxxxxxx`) pour maîtriser les mises à jour |
   | `CUISINEHUB_USER`, `CUISINEHUB_PASSWORD_HASH`, `CUISINEHUB_TRUSTED_PROXY`, `CUISINEHUB_BIND`, `CUISINEHUB_PORT`, `CUISINEHUB_TZ`, `TZ`, `RUST_LOG` | comme dans le tableau ci-dessus ; empreinte : voir §3 |

4. **Mise à jour** : régler `CUISINEHUB_TAG` sur la nouvelle version, puis « Update the stack » en cochant
   « Re-pull image ». Le volume est conservé ; Portainer le préfixe du nom de la stack : `<stack>_cuisinehub-data`
   (c'est lui qu'il faut sauvegarder). **Sauvegarder `/data/cuisinehub.db` avant chaque mise à jour**, stack arrêtée (en marche, des écritures
   récentes peuvent encore être dans `cuisinehub.db-wal`) : une
   nouvelle version peut faire évoluer le schéma de la base, et l'ancienne image refuse alors de démarrer dessus ;
   revenir en arrière demande de restaurer cette sauvegarde avec l'ancien tag.

## 3. Compte et connexion

Un seul compte pour le foyer, posé par variables d'environnement.

0. **Le plus simple : laisser CuisineHub générer le mot de passe.** Ne pose ni `CUISINEHUB_PASSWORD_HASH` ni
   `CUISINEHUB_PASSWORD` (l'identifiant vaut `cuisine` sauf `CUISINEHUB_USER`) et lance le conteneur. Au premier
   démarrage, le journal (`docker compose logs cuisinehub` ; sous Portainer, le conteneur `<stack>-cuisinehub-1`, ou son onglet Logs) affiche **une seule fois** une ligne
   « aucun mot de passe fourni : identifiant « cuisine », mot de passe généré « … » » : note-le. Seule son empreinte
   est gardée dans la base ; les démarrages suivants le réutilisent et ne l'affichent plus, sans déconnecter personne.
   **Attention** : cette ligne reste lisible dans le journal par qui a accès à Docker ou à Portainer, jusqu'à la
   rotation du journal. Ensuite, pose ta propre empreinte (points 1 et 2) ou accepte ce risque.
   **Mot de passe oublié** : `docker compose run --rm cuisinehub reset-password` (efface le mot de passe généré, sur le
   même volume `/data`). Sous Portainer, la console d'un conteneur arrêté n'existe pas (image sans shell) : arrête la
   stack, puis, sur la machine Docker `docker run --rm -v <stack>_cuisinehub-data:/data ghcr.io/monxbzh/cuisinehub reset-password`. Redémarre ensuite : un
   nouveau mot de passe est généré et affiché, et tous les appareils sont déconnectés. La commande refuse une base
   absente (« base introuvable ») et reste sans effet tant que `CUISINEHUB_PASSWORD_HASH` ou `CUISINEHUB_PASSWORD` est posé.
   **Poser ou retirer une variable change le mot de passe** : dès que `CUISINEHUB_PASSWORD_HASH` ou
   `CUISINEHUB_PASSWORD` est posé, l'ancien mot de passe généré est effacé, et si la variable disparaît plus tard
   (stack recréée, faute de frappe), un NOUVEAU mot de passe est généré et affiché, jamais l'ancien. Si la ligne
   « aucun mot de passe fourni » apparaît alors que tu as posé une empreinte, vérifie le nom de la variable.
1. **Ou générer l'empreinte** (le mot de passe est demandé deux fois et n'est jamais écrit sur disque) :
   ```sh
   docker run --rm -it ghcr.io/monxbzh/cuisinehub hash-password
   ```
   Ou, sans tirer l'image à part : `docker compose run --rm cuisinehub hash-password`.
   Elle imprime une ligne `$argon2id$v=19$m=…,t=…,p=…$sel$empreinte`.
   **Le mot de passe fait 12 caractères au minimum** : `hash-password` et le mode clair le refusent en dessous. Une
   empreinte fournie directement ne peut pas être vérifiée (le serveur n'en connaît pas le mot de passe) : la
   longueur n'est contrôlée que si l'on passe par `hash-password`. Les coûts argon2 de l'empreinte sont bornés
   (mémoire 64 Mio au plus).
2. **La coller** dans `CUISINEHUB_PASSWORD_HASH`, avec `CUISINEHUB_USER`. Les `$` sont interprétés par Compose, d'où
   l'écriture (vérifiée avec `docker compose config`) :

   | Où | Écriture | Résultat |
   |---|---|---|
   | `.env` | entre guillemets simples : `CUISINEHUB_PASSWORD_HASH='$argon2id$v=19$…'` | intacte |
   | `.env` | `$` doublés, sans guillemets : `$$argon2id$$v=19$$…` | intacte |
   | `.env` | brute, sans guillemets | **abîmée** (les `$…` sont pris pour des variables) |

   Dans Portainer, « Environment variables » : coller la ligne telle quelle, sans guillemets, **à confirmer sur votre
   Portainer** (selon la version, il peut aussi falloir doubler les `$`). Le test est simple : une empreinte abîmée
   fait refuser le démarrage du serveur avec « empreinte illisible » (journal du conteneur).
3. **Changer de mot de passe** : générer une nouvelle empreinte, la remplacer, redéployer. Tous les appareils sont
   alors déconnectés. `CUISINEHUB_PASSWORD` (en clair) ne sert qu'aux essais : elle est ignorée si l'empreinte est posée,
   et sans empreinte chaque redémarrage déconnecte tout le monde (l'empreinte est recalculée avec un nouveau sel).
   Le mot de passe en clair reste dans l'environnement du processus (lisible par `docker inspect`) : préférer
   l'empreinte.
4. **Sessions** : 30 jours glissants, 90 jours au maximum. Le cookie `__Host-…` n'existe qu'en HTTPS.
5. **Blocage** : 5 échecs par IP en 15 minutes, et 50 échecs toutes IP confondues déclenchent 15 minutes d'attente (en
   IPv6, par bloc /64). Le blocage global ne touche pas les adresses qui ont déjà réussi une connexion (32 mémorisées dans la
   base, conservées au redémarrage et au changement de mot de passe). Redémarrer le conteneur remet ces compteurs à zéro : ne pas le faire pendant une attaque.

### Appareil perdu ou volé

En mode généré : `reset-password` (voir le point 0), puis redémarrer. Sinon, changer le mot de passe : générer une nouvelle empreinte (point 1), la poser dans `CUISINEHUB_PASSWORD_HASH` et
redéployer. Toutes les sessions sont effacées au démarrage : l'appareil perdu, comme tous les autres, est déconnecté.

### Ce que l'on voit après la connexion

L'écran compte trois onglets (navigation latérale sur l'écran du Pi, barre du bas sur téléphone) :

- **Stock** : les produits par rayon, avec recherche, ajout, boutons − / +, correction directe, minimum et péremption facultatifs.
- **Recettes** : saisie à la main, nombre de parts réglable, faisabilité avec le stock actuel, « Ajouter aux courses » et « J'ai cuisiné » (annulable un court instant). Recherche par titre, et import des recettes officielles Monsieur Cuisine (ci-dessous).
- **Courses** : « À acheter » et « Acheté » ; cocher un article lié à un produit l'ajoute au stock. Les ajouts libres sont possibles.

Les modifications apparaissent sans recharger sur les autres écrans connectés. La sauvegarde reste celle du volume `/data` (§2).

### Importer les recettes officielles Monsieur Cuisine

Rien n'est livré avec l'application : **le dépôt et l'image ne contiennent aucune recette du site**. Ce sont
des recettes de tiers, et les republier n'est pas à nous. Elles arrivent sur l'instance du foyer quand on
clique sur « Importer les recettes Monsieur Cuisine » dans l'onglet Recettes, et n'en sortent pas : elles
sont enregistrées privées, avec la mention de leur source.

Ce qu'il faut savoir avant de cliquer :

- Le serveur sort alors sur `https://mc-api.tecpal.com`, l'API publique de l'application du robot, et
  espace ses requêtes d'une seconde pour rester correct avec le site. **Le premier import dure près d'une
  heure** pour quelques milliers de fiches ; l'écran affiche l'avancement et une durée restante.
- Il tourne en tâche de fond : on peut fermer l'onglet, utiliser le reste de l'application, ou l'arrêter
  avec « Arrêter ». Chaque fiche est enregistrée au fur et à mesure, donc un import interrompu (arrêt
  demandé, redémarrage du conteneur) reprend où il s'était arrêté au lancement suivant.
- Les **resynchros** sont rapides : la liste du site annonce la date de mise à jour de chaque fiche, seules
  les nouvelles et les modifiées sont retéléchargées, et celles qui ont disparu du site sont retirées.
  Compter une minute. Il n'y a pas de synchro automatique : c'est toujours un clic.
- Les **ingrédients** sont rattachés aux produits du stock quand le nom correspond ; sinon ils restent non
  suivis, et la pastille dit « Probablement faisable (N à vérifier) » au lieu de promettre. Plus le
  catalogue de produits est fourni, plus l'import rattache.
- Les **réglages du robot** des fiches s'affichent sur chaque étape, marqués « à vérifier » : ils viennent
  du site, personne ne les a contrôlés, et les règles de sécurité connues sont celles du Connect (voir
  `crates/core/src/machine.rs`). Ce qui sort de ces règles est dit sous l'étape.
- Une recette importée **ne se modifie pas** dans le formulaire : la saisie ne sait pas dire un réglage du
  robot, et la resynchro écraserait la modification. Elle se supprime, par contre.

### Envoyer des recettes depuis une IA (MCP)

Mammouth, ou toute IA qui accepte un serveur MCP distant, peut ajouter des recettes au hub. Elle peut seulement
lire la liste des produits, créer la fiche d'un ingrédient qui manque (stock vide, nom déjà pris refusé) et
ajouter une recette : ni lire le stock, ni modifier, ni supprimer.

1. Créer une clé : `openssl rand -hex 32`. La poser dans `CUISINEHUB_MCP_KEY` (Portainer : « Environment variables »),
   puis redéployer. Sans elle, `/mcp` répond 404 ; trop courte, le serveur refuse de démarrer.
2. Dans Mammouth, [Connecteurs](https://mammouth.ai/app/account/settings/connectors) → « Ajouter un connecteur » :
   adresse `https://<ton hub>/mcp`, puis coller la clé dans « Clé API ».
3. Régler `search_products` sur « Toujours autoriser », `create_product` et `add_recipe` sur « Demander ».

Le hub doit être joignable depuis Internet en HTTPS, par le proxy déclaré dans `CUISINEHUB_TRUSTED_PROXY`. La clé
n'ouvre que `/mcp`. Si elle a fuité, en poser une autre et redéployer. Aucun blocage après des essais ratés : la
protection est la longueur de la clé, donc la générer et ne jamais l'inventer.

## 4. NPM Plus (reverse proxy HTTPS)

1. **Proxy Host** : domaine du hub, schéma `http`, hôte = `CUISINEHUB_BIND`, port = `CUISINEHUB_PORT`.
2. Onglet **SSL** : certificat Let's Encrypt, **Force SSL**, **HSTS Enabled**.
3. NPM Plus envoie `X-Forwarded-For` et `X-Forwarded-Proto` par défaut : rien à ajouter.
4. **`CUISINEHUB_TRUSTED_PROXY`** : l'IP **exacte** de NPM Plus telle que le conteneur CuisineHub la voit (écrire
   `192.168.1.5` ou `192.168.1.5/32`). Jamais une plage qui contienne la passerelle Docker (`172.17.0.1`…) : un client
   qui joindrait directement le port publié passerait pour le proxy, et pourrait falsifier `X-Forwarded-For`.
   `/0` est refusé. Sans cette variable, la connexion n'est possible qu'en local (avertissement au démarrage).
   **Si l'IP relevée est une passerelle Docker (`172.x.0.1`), ne pas la poser** : n'importe quel client du port
   publié passerait pour le proxy. Utiliser l'une des deux issues ci-dessous.
   - **NPM Plus et CuisineHub sur un réseau Docker commun** : NPM vise l'hôte `cuisinehub`, port `8080` ; le conteneur
     NPM reçoit une `ipv4_address` fixe, posée dans `CUISINEHUB_TRUSTED_PROXY` ; le port n'est pas publié (ou publié
     sur `127.0.0.1`).
   - **NPM sur une autre VM/LXC du même Proxmox** : `CUISINEHUB_BIND` = IP interne de la machine CuisineHub,
     `CUISINEHUB_TRUSTED_PROXY` = IP de la VM/LXC NPM.
   - **NPM Plus en `network_mode: host` sur le même hôte** : CuisineHub aussi en `network_mode: host`, avec
     `CUISINEHUB_ADDR=127.0.0.1:8080` (le port n'est alors joignable que depuis l'hôte) et
     `CUISINEHUB_TRUSTED_PROXY=127.0.0.1` ; NPM vise `127.0.0.1:8080`. Ne jamais poser la passerelle Docker.
     Retirer alors la section `ports:` du compose (sans effet en mode host). Limite : tout processus de l'hôte passe
     pour le proxy et peut forger `X-Forwarded-For` ; à réserver à un hôte où ne tourne rien d'autre de non fiable.

   Le serveur avertit au démarrage si `CUISINEHUB_TRUSTED_PROXY` couvre plus qu'un /24 (IPv4) ou un /64 (IPv6).

   Dans tous les cas, NPM doit transmettre l'hôte avec le port si HTTPS n'est pas sur 443 (en-tête
   `Host: domaine:port`), sinon `Origin` ≠ `https://Host` et la connexion répond 403.
5. **Mises à jour en direct (SSE, `/api/events`)** : chaque écran garde un flux ouvert pour être prévenu des
   changements. Le serveur envoie `X-Accel-Buffering: no`, si bien que nginx (NPM Plus) ne retient pas les
   événements : rien à régler pour cela. En revanche, le **délai de lecture du proxy doit dépasser les 15 s**
   entre deux messages de maintien du serveur (le défaut nginx, `proxy_read_timeout 60s`, convient ; ne pas le
   baisser sous 15 s dans l'onglet « Advanced »), sinon le flux est coupé et rouvert sans cesse. Côté serveur,
   les en-têtes d'une requête doivent arriver en 10 s au plus (connexion fermée sinon) ; 64 flux au plus en même
   temps (503 au-delà).
6. **Relever l'IP vue par le conteneur** (elle diffère de celle de l'hôte si NPM Plus est dans un réseau Docker) :
   - laisser la variable vide, se connecter une fois via NPM Plus, puis lire le journal : la ligne `warn`
     « connexion refusée : ni proxy HTTPS ni local » porte `ip=<adresse du pair>` : c'est l'adresse à poser, **sauf
     si c'est une passerelle Docker `172.x.0.1`** (voir l'interdiction au point 4) ;
   - ou `docker network inspect <réseau>` pour lire l'adresse du conteneur NPM Plus. Fixer cette adresse (IP statique
     ou `ipv4_address`) pour qu'elle ne change pas au redémarrage.

## 5. Cycle de développement

On ne pousse jamais directement sur `main` : tout passe par `dev`, et `main` ne reçoit que des fusions.

1. **Travail sur `dev`** : chaque push lance le workflow `ci` (format, clippy, tous les tests ; aucune publication).
   Dependabot propose chaque semaine ses mises à jour (actions, image de base, crates) sur `dev`.
2. **Mise en production** : pull request `dev` → `main`, fusionnée quand le statut `tests` est vert, en
   « Create a merge commit » (pas de squash ni de rebase, sinon les historiques de `dev` et `main` divergent).
   La fusion sur `main` relance les tests, puis publie les images `latest` et `sha-xxxxxxx`.
3. **Version** : le numéro est libre, et le tag git en est la seule trace — il n'y en a aucun dans `Cargo.toml`,
   et rien dans la CI ne vérifie de correspondance. Avant de fusionner, ajouter sur `dev` l'entrée du
   [CHANGELOG.md](../CHANGELOG.md) : son numéro sera le tag sans son « v », et c'est lui que l'écran affiche dans
   « Quoi de neuf ». Après la fusion, sur `main` à jour :
   ```sh
   git switch main && git pull
   git tag -a v1.3.0 -m "v1.3.0 : <titre>" && git push origin v1.3.0
   ```
   → images `1.3.0`. La CI refuse un tag qui n'est pas sur `main`. Puis la release GitHub, dont les notes sont
   l'entrée du `CHANGELOG.md` recopiée :
   ```sh
   gh release create v1.3.0 --verify-tag --title "v1.3.0 : <titre>" --notes "## Ajouté
   - …"
   ```
   La version est lue par `git describe` au build et inscrite dans le journal de démarrage (plus dans `/health`, public) : « 1.3.0 », ou « 1.3.0-3-gabc1234 »
   pour un commit de `main` postérieur au tag. Un build local renvoie « dev », faute de tag.
4. **Portainer** lit le compose sur `main` : un changement du compose n'arrive en production qu'après la fusion.
   Mettre `CUISINEHUB_TAG` sur la nouvelle version, puis « Update the stack » en re-téléchargeant l'image.
5. **Après une fusion**, remettre `dev` à niveau : `git switch dev && git merge main && git push`.

**`main` est la branche par défaut du dépôt**, et ne sert qu'aux fusions, aux tags et aux releases. Ce n'est pas
cosmétique : `images.yml` pose le tag d'image `latest` avec `{{is_default_branch}}`, qui ne vaut vrai que sur la
branche par défaut.

**Protection de `main`** : deux garde-fous, l'un local, l'autre sur GitHub.

Des hooks versionnés refusent tout commit sur `main` et tout push vers `main` ; à activer une fois par clone :

```sh
git config core.hooksPath .githooks
```

Sur GitHub (le dépôt est public : les règles de branche n'y demandent aucun abonnement), Settings → Rules →
Rulesets → New branch ruleset, Active, cible « Include by name » → `main` — nommer la branche plutôt que
« Include default branch », pour que la règle ne suive pas un changement de branche par défaut :
interdire la suppression et le force push, exiger une pull request (0 approbation), exiger les statuts `tests` et
`screen build` (ils n'apparaissent dans la liste qu'après une première exécution du workflow `ci`), fusion
autorisée : « Merge » seulement, et laisser la « Bypass list » vide — sinon un administrateur du dépôt peut
encore pousser directement sur `main`.

Un second ruleset, de type tag, cible `v*` avec « Restrict updates » et « Restrict deletions » : un tag publié ne
peut plus être déplacé, donc l'image et le `git describe` d'une release restent ce qu'ils étaient.

## 6. Tests en local

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```
