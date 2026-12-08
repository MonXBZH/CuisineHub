# Connexion à CuisineHub — conception

Date : 2026-12-06. Statut : à valider par l'utilisateur. Relu par un constructeur et par `ecc:security-reviewer`.

## 1. Pourquoi

CuisineHub va être publié sur Internet derrière le reverse proxy (RP) du homelab, avec un certificat Let's Encrypt.
Le HTTPS est d'abord nécessaire pour la **caméra** : le navigateur Android ne l'autorise que dans un contexte sécurisé.
Une fois le hub sur Internet, il faut empêcher quiconque d'autre d'y entrer : aujourd'hui le serveur n'a aucune
authentification (seul `GET /health` existe).

Utilisateurs : l'utilisateur et sa compagne, **un seul compte partagé**. Appareils : l'écran du Pi (Chromium en
kiosque, allumé en permanence) et deux téléphones Android.

## 2. Objectifs, non-objectifs, anti-objectifs

**Objectifs**
- Une page de connexion (identifiant + mot de passe) avant toute page ou API, sauf `/health`.
- Le compte se définit **par variables d'environnement** du conteneur (stack Portainer ou `.env`).
- Une session longue : l'écran du Pi ne doit pratiquement jamais redemander le mot de passe.
- Résister aux essais de mots de passe à la chaîne, puisque la page est publique.

**Non-objectifs**
- Plusieurs comptes, des droits, l'historique « qui a fait quoi ».
- Création ou changement de mot de passe depuis l'interface (on change la variable et on redémarre).
- Le HTTPS dans l'application : il est assuré par le RP (Let's Encrypt).
- Double authentification, connexion par passkey, « mot de passe oublié ».

**Anti-objectifs** (ce qui serait un échec même si « ça marche »)
- Un serveur qui démarre **ouvert à tous** parce qu'une variable manque ou est mal écrite.
- Un mot de passe ou un jeton de session qui apparaît dans les journaux ou dans `Debug`.
- Une session qui fonctionne en HTTP simple sur Internet (cookie volé en clair).

## 3. Contraintes

- Rust, axum 0.8, rusqlite (base unique `/data/cuisinehub.db`, une connexion derrière un `Mutex`, appels bloquants
  via `spawn_blocking` — voir `crates/server/src/db.rs`). `unsafe` interdit, clippy pedantic, édition 2024.
- Image distroless sans shell, système de fichiers en lecture seule sauf `/data` et `/tmp`.
- **Tout passe par le RP**, y compris à la maison (décision de l'utilisateur) : téléphones et écran du Pi ouvrent
  l'adresse HTTPS publique. Le RP est **Nginx Proxy Manager Plus**, sur le même hôte Proxmox que CuisineHub ; il
  parle au conteneur en HTTP sur le réseau interne.
- Prérequis : la mise à jour de sécurité `rusqlite` 0.40 → 0.43 (avec le vrai `rust-version`) est faite **avant**
  ce travail, pour ne pas écrire le premier schéma sur une API qui va changer.
- L'interface Leptos n'existe pas encore : la page de connexion est du **HTML rendu par le serveur**, sans JavaScript.
- Aucune logique métier en JavaScript (règle du projet).
- Développement selon le workflow ECC du projet : TDD, revues `rust-reviewer` et `security-reviewer`, les trois portes
  (fmt, clippy, tests) avant chaque commit.

## 4. Approches considérées (choix de l'utilisateur : C)

| | Variables | Avantage | Inconvénient |
|---|---|---|---|
| A | `CUISINEHUB_USER`, `CUISINEHUB_PASSWORD` (en clair) | le plus simple | le mot de passe se lit dans `docker inspect` et l'export Portainer |
| B | `CUISINEHUB_USER`, `CUISINEHUB_PASSWORD_HASH` (argon2id) | une fuite de la variable ne donne pas le mot de passe | une étape de plus pour le définir |
| **C** | **B en priorité, A accepté avec un avertissement** | souplesse : en clair pour essayer, empreinte ensuite | un peu plus de code et de tests |

**Choisi : C**, par l'utilisateur. A seul a été écarté pour la fuite via Portainer ; B seul pour la commodité.

## 5. Ce qui est décidé

### 5.1 Variables d'environnement

| Variable | Rôle |
|---|---|
| `CUISINEHUB_USER` | identifiant (défaut `cuisine`) |
| `CUISINEHUB_PASSWORD_HASH` | empreinte argon2id au format PHC (`$argon2id$v=19$…`) |
| `CUISINEHUB_PASSWORD` | mot de passe en clair, accepté seulement si l'empreinte est absente |

Règles au démarrage :
- `USER` absent ou vide → identifiant `cuisine`. **Ni** `PASSWORD_HASH` **ni** `PASSWORD` → mot de passe généré
  (voir « Mot de passe généré » ci-dessous) ; le serveur ne refuse plus de démarrer.
- `PASSWORD_HASH` présent mais illisible (pas un PHC argon2 valide) → refus de démarrer. Jamais de repli silencieux
  sur `PASSWORD`.
- Les deux présents → l'empreinte gagne, avertissement « `CUISINEHUB_PASSWORD` ignoré, retire-le ».
- `PASSWORD` de moins de 12 caractères → refus de démarrer, avec un message clair. `hash-password` applique la même
  règle ; une empreinte fournie ne peut pas être vérifiée.
- `PASSWORD` seul → démarre, avertissement à chaque démarrage : « mot de passe en clair dans l'environnement,
  utilise `CUISINEHUB_PASSWORD_HASH` ».
- `/health` reste sans authentification (sonde Docker et RP) et ne renvoie pas la version (elle figure dans le journal
  de démarrage).

#### Mot de passe généré

Sans empreinte ni mot de passe en clair, le serveur génère au premier lancement 20 caractères aléatoires (alphabet sans
`0 O o 1 l I`), ne stocke que leur empreinte argon2id (`auth_meta`, clé `generated_password_hash`) et affiche le mot de
passe une seule fois dans le journal. Les lancements suivants réutilisent l'empreinte (l'empreinte des identifiants, donc
les sessions, survit au redémarrage). La sous-commande `reset-password` efface cette clé : le lancement suivant en génère
un nouveau et déconnecte tout le monde. Compromis : la ligne reste lisible dans le journal du conteneur.

### 5.2 Générer l'empreinte

Nouvelle sous-commande du binaire, à côté de `healthcheck` :

```sh
docker run --rm -it ghcr.io/monxbzh/cuisinehub hash-password
```

Elle demande le mot de passe (deux fois, sans l'afficher si le terminal le permet) et imprime l'empreinte à coller.
La doc (`docs/DEPLOIEMENT.md`, `.env.example`) explique où la coller **et comment l'écrire** : l'empreinte contient
des `$`, que Docker Compose interprète comme des variables (voir §7, point à vérifier).

### 5.3 Sessions

- Connexion réussie → jeton aléatoire de 32 octets (générateur du système), envoyé dans un cookie ; la base ne garde
  que **son empreinte SHA-256** (une copie de la base ne donne pas de session valable).
- Cookie `__Host-cuisinehub_session` : `HttpOnly`, `Secure`, `SameSite=Strict`, `Path=/`, sans `Domain`.
  Conséquence voulue : en HTTP simple, hors `localhost`, la session ne tient pas. On passe par le RP.
- Durée : **30 jours glissants** (prolongée à l'usage, au plus une écriture en base par heure et par session),
  avec un **plafond absolu de 90 jours** depuis la connexion (un cookie volé et utilisé ne vit pas indéfiniment).
- Table `sessions` (empreinte du jeton, création, dernière utilisation, expiration). Les sessions expirées sont
  supprimées au démarrage et à la connexion.
- **Changer le mot de passe déconnecte tous les appareils** : la base garde une empreinte (SHA-256) de
  l'identifiant et de la **chaîne PHC argon2** configurée — jamais du mot de passe lui-même ; au démarrage, si elle a
  changé, toutes les sessions sont effacées.
- En mode « mot de passe en clair », le serveur calcule une empreinte argon2 au démarrage et ne travaille qu'avec
  elle ; le clair n'est jamais écrit en base, mais la variable reste dans l'environnement du processus (et dans
  `docker inspect`) : c'est une raison de recommander l'empreinte. Le sel étant aléatoire, chaque redémarrage en
  mode clair déconnecte tous les appareils : une raison de plus de passer à l'empreinte.
- Une nouvelle connexion **révoque l'ancienne session** du cookie présenté, dans la même tâche que la création.
- Les coûts argon2 de l'empreinte sont bornés au démarrage (m ≤ 65 536 Kio, soit 64 Mio sous `mem_limit: 128m`, t ≤ 16, p ≤ 8) ; au-delà, refus.
- « Se déconnecter » (`POST /logout`) supprime la session de l'appareil courant.

### 5.4 Protection des routes

- Un middleware axum protège tout sauf `GET /health`, `GET /login`, `POST /login` et les fichiers de la page de
  connexion. Sans session valable : une page → redirection 303 vers `/login?next=<chemin>` ; un appel `/api/…` → 401.
- `next` n'accepte qu'un chemin local : commence par `/`, le deuxième caractère n'est ni `/` ni `\`, aucun `\`
  ni caractère de contrôle (décodé ou non). Sinon, redirection vers `/`. Les navigateurs lisent `\` comme `/` :
  `/\site.com` mènerait ailleurs.
- Une session présentée hors proxy HTTPS et hors local est refusée en 403 (même règle que `POST /login`).
- Le fichier de la base est créé en 0600 (propriétaire seul).
- **Tout `POST`** (connexion comprise : `SameSite` ne protège pas `/login`, où il n'y a pas encore de cookie) exige un
  en-tête `Origin` égal à l'origine publique (`https://` + `Host`) ; à défaut d'`Origin`, `Sec-Fetch-Site: same-origin`
  est accepté ; sinon 403.
- En-têtes sur la page de connexion et les pages protégées : `Cache-Control: no-store`,
  `Content-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'`,
  `Referrer-Policy: same-origin` (`no-referrer` ferait envoyer `Origin: null` sur un POST de formulaire),
  `X-Content-Type-Options: nosniff`. Le HSTS est posé par le RP.

### 5.4 bis Réseau : le RP seul

- Nouvelle variable **`CUISINEHUB_TRUSTED_PROXY`** : adresse IP ou plage CIDR de NPM Plus vu depuis le conteneur.
- Une requête **venant de cette adresse** : l'IP du visiteur est la **dernière** valeur de `X-Forwarded-For` (celle
  ajoutée par NPM ; les précédentes peuvent être forgées par le visiteur), et le schéma est lu dans
  `X-Forwarded-Proto`.
- **La connexion (`POST /login`) n'est acceptée que** d'une requête venue du RP de confiance avec
  `X-Forwarded-Proto: https`, ou d'une requête **locale** (boucle locale, pour le développement). Toute autre
  provenance reçoit 403 « Passe par l'adresse HTTPS du hub » : le mot de passe ne circule jamais en clair, même si le
  port du conteneur est joignable par erreur.
- Variable absente : seule la boucle locale peut se connecter, et le serveur l'annonce au démarrage
  (« `CUISINEHUB_TRUSTED_PROXY` absent : connexion possible seulement en local »). Pas de refus de démarrer : le
  serveur reste fermé, pas ouvert.
- Documentation : `CUISINEHUB_BIND` sur l'adresse interne que NPM joint (pas d'exposition au-delà), et rappel qu'un
  port publié par Docker contourne le pare-feu de l'hôte.

### 5.5 Essais à la chaîne

- Le contrôle du mot de passe passe par argon2id (lent par construction), dans `spawn_blocking`, **une
  vérification à la fois** (sémaphore dont le permis suit la tâche bloquante : un client qui coupe ne libère pas la
  place avant la fin du calcul ; l'essai abandonné compte comme un échec et est journalisé) : une rafale de requêtes ne sature ni la mémoire ni le processeur du serveur.
- Identifiant comparé en temps constant ; un mauvais identifiant est vérifié contre une **empreinte factice** pour
  coûter le même calcul argon2 qu'un bon (pas de fuite par le temps de réponse).
- **L'essai est compté avant la vérification** (réservé), puis libéré si elle réussit : 200 requêtes parallèles ne
  donnent pas 200 essais.
- **Limite par IP du visiteur** (§5.4 bis) : après 5 échecs en 15 minutes, cette IP est refusée 15 minutes
  (« Trop d'essais, réessaie dans N minutes »). Les essais faits pendant le blocage ne le prolongent pas.
- **Filet global**, beaucoup plus large : 50 échecs en 15 minutes toutes IP confondues → toute connexion refusée
  15 minutes. Les sessions déjà ouvertes continuent de marcher. Échappatoire documentée : redémarrer le conteneur
  remet les compteurs (en mémoire) à zéro.
- Chaque échec est journalisé (niveau `warn`) **avec l'IP du visiteur** (pour fail2ban ou un blocage côté NPM), sans
  l'identifiant tapé ni le mot de passe.

### 5.6 Page de connexion

- HTML rendu par le serveur, thème sombre et cibles tactiles ≥ 52 px comme la maquette, en français, sans JS.
- Champs `autocomplete="username"` / `"current-password"` (le gestionnaire de mots de passe d'Android les remplit).
- Message d'erreur unique, « Identifiant ou mot de passe incorrect », sans dire lequel.
- En attendant l'interface Leptos, la racine `/` une fois connecté affiche une page minimale « Connecté » avec le
  bouton « Se déconnecter » (remplacée plus tard par l'application).

### 5.7 Hygiène

- Mot de passe, empreinte et jetons dans des types dont `Debug` affiche `[masqué]`. `Config` dérive `Debug` :
  les nouveaux champs ne doivent jamais s'y afficher en clair.
- Le corps du `POST /login` est limité (ex. 4 Kio).

## 6. Laissé au constructeur

- Choix précis des crates (argon2 de RustCrypto, générateur aléatoire, SHA-256, lecture du cookie, lecture du mot de
  passe sans écho), en limitant les nouvelles dépendances et en vérifiant licence et maintenance.
- Mécanisme de schéma de la base (aujourd'hui aucun) : un numéro de version via `PRAGMA user_version` suffit.
- Paramètres argon2 (défauts recommandés, à mesurer sur le Pi 4 : viser < 0,5 s).
- Mise en page exacte de la page de connexion et de la page « Connecté ».
- Tests : unitaires (configuration, empreinte, `next`, limite d'essais) et d'intégration sur l'application axum
  (`tower::ServiceExt`, comme `tests/health.rs`).

## 7. Points à vérifier pendant la construction

- **Les `$` de l'empreinte dans Portainer et dans `.env`** : vérifier comment Compose les interprète dans les deux
  cas, et documenter la bonne écriture (guillemets simples dans `.env`, `$$`, ou autre). Un mauvais échappement doit
  donner un refus de démarrer (« empreinte illisible »), jamais un serveur ouvert : à couvrir par un test.
- Durée réelle d'argon2 sur un Pi 4 (arm64) avec les paramètres choisis.
- **L'adresse source vue par le conteneur** quand NPM Plus le joint par le port publié (vraie IP de NPM, ou passerelle
  Docker selon le proxy de Docker) : à relever sur l'installation réelle pour régler `CUISINEHUB_TRUSTED_PROXY` ; le
  CIDR permet de couvrir les deux cas. Vérifier aussi que NPM Plus envoie bien `X-Forwarded-For` et
  `X-Forwarded-Proto` (c'est sa configuration par défaut).
- Première connexion du Pi en kiosque : il faut pouvoir taper le mot de passe une fois (clavier branché ou clavier
  virtuel) ; ensuite la session de 30 jours glissants suffit tant que l'écran sert au moins une fois par mois.
- Le RP doit transmettre la requête en conservant l'en-tête `Host` ; les cookies `__Host-` exigent `Secure` et HTTPS.
