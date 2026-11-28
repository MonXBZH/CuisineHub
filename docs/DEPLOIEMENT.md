# CuisineHub — déploiement et cycle de développement

Le hub tourne dans un seul conteneur : le serveur Rust (API et, bientôt, l'interface), avec sa base SQLite dans le
volume `cuisinehub-data`. Images pour **amd64** et **arm64** (Raspberry Pi 4).

```
écran du Pi (Chromium kiosque) ─┐
téléphone (navigateur)  ────────┴─HTTP─> cuisinehub:8080 ──> /data/cuisinehub.db (volume)
```

Aucune authentification pour l'instant : à n'exposer que sur le réseau de la maison.

## 1. Avec Docker Compose (image construite sur place)

```sh
cp .env.example .env        # facultatif : tout a une valeur par défaut
docker compose up -d --build
curl http://localhost:8080/health   # {"status":"ok","database":"ok","version":"…"}
```

| Variable | Rôle | Défaut |
|---|---|---|
| `CUISINEHUB_BIND` | adresse publiée sur l'hôte | `0.0.0.0` |
| `CUISINEHUB_PORT` | port publié sur l'hôte (le conteneur garde 8080) | `8080` |
| `TZ` | fuseau du foyer : péremptions et planning au jour local | `Europe/Paris` |
| `RUST_LOG` | niveau des journaux (`info`, `debug`…) | `info` |
| `CUISINEHUB_VERSION` | build local : version affichée (`git describe --tags`) | vide → `<version>-dev` |

Le conteneur est durci : système de fichiers en lecture seule (seuls `/data` et un `/tmp` en mémoire sont
inscriptibles), aucune capacité Linux, utilisateur non-root, limites de mémoire, de processus et de CPU, journaux
plafonnés à 3 × 10 Mo. Son état de santé (`docker ps`, Portainer) vient de `cuisinehub-server healthcheck`.

## 2. Variante Portainer (images prêtes, aucun build sur le serveur)

Portainer déploie mieux une stack qui **tire** des images qu'une stack qui les construit. Les images sont donc
construites par GitHub et publiées sur son registre (ghcr.io) :

1. À chaque push sur `main`, le workflow `.github/workflows/images.yml` lance les tests puis publie
   `ghcr.io/monxbzh/cuisinehub` (tags `latest`, `sha-xxxxxxx`, et `1.2.0` pour un tag git `v1.2.0`), pour amd64 et arm64.
2. Le dépôt étant privé, l'image l'est aussi : créer un jeton GitHub avec le droit `read:packages`, puis dans
   Portainer → Registries → Add registry → Custom : URL `ghcr.io`, identifiant GitHub, le jeton comme mot de passe.
3. Portainer → Stacks → Add stack → Web editor : coller `docker-compose.portainer.yml` (ou Repository : ce dépôt,
   branche `main`, même fichier), puis dans « Environment variables » :

   | Variable | Valeur |
   |---|---|
   | `CUISINEHUB_IMAGE` | `ghcr.io/monxbzh/cuisinehub` (défaut) |
   | `CUISINEHUB_TAG` | `latest`, ou une version figée (`1.2.0`, `sha-xxxxxxx`) pour maîtriser les mises à jour |
   | `CUISINEHUB_BIND`, `CUISINEHUB_PORT`, `TZ`, `RUST_LOG` | comme dans le tableau ci-dessus |

4. **Mise à jour** : régler `CUISINEHUB_TAG` sur la nouvelle version, puis « Update the stack » en cochant
   « Re-pull image ». Le volume est conservé ; Portainer le préfixe du nom de la stack : `<stack>_cuisinehub-data`
   (c'est lui qu'il faut sauvegarder).

## 3. Cycle de développement

On ne pousse jamais directement sur `main` : tout passe par `dev`, et `main` ne reçoit que des fusions.

1. **Travail sur `dev`** : chaque push lance le workflow `ci` (format, clippy, tous les tests ; aucune publication).
   Dependabot propose chaque semaine ses mises à jour (actions, image de base, crates) sur `dev`.
2. **Mise en production** : pull request `dev` → `main`, fusionnée quand le statut `tests` est vert, en
   « Create a merge commit » (pas de squash ni de rebase, sinon les historiques de `dev` et `main` divergent).
   La fusion sur `main` relance les tests, puis publie les images `latest` et `sha-xxxxxxx`.
3. **Version** : d'abord, sur `dev`, mettre le nouveau numéro dans `Cargo.toml` (`[workspace.package] version`, sans
   le « v ») puis `cargo check` pour mettre `Cargo.lock` à jour. Après la fusion, sur `main` à jour :
   ```sh
   git switch main && git pull
   git tag -a v1.3.0 -m "v1.3.0 : <titre>" && git push origin v1.3.0
   ```
   → images `1.3.0`. La CI refuse un tag qui n'est pas sur `main` ou qui ne correspond pas à la version de
   `Cargo.toml`. Puis la release GitHub, avec les nouveautés en français :
   ```sh
   gh release create v1.3.0 --verify-tag --title "v1.3.0 : <titre>" --notes "## Ajouté
   - …"
   ```
   La version est lue par `git describe` au build et renvoyée par `/health` : « 1.3.0 », ou « 1.3.0-3-gabc1234 »
   pour un commit de `main` postérieur au tag. Un build local renvoie « 1.3.0-dev ».
4. **Portainer** lit le compose sur `main` : un changement du compose n'arrive en production qu'après la fusion.
   Mettre `CUISINEHUB_TAG` sur la nouvelle version, puis « Update the stack » en re-téléchargeant l'image.
5. **Après une fusion**, remettre `dev` à niveau : `git switch dev && git merge main && git push`.

**Protection de `main`** : les règles de branche de GitHub demandent GitHub Pro pour un dépôt privé. En attendant,
des hooks versionnés refusent tout commit sur `main` et tout push vers `main` ; à activer une fois par clone :

```sh
git config core.hooksPath .githooks
```

Avec GitHub Pro (Settings → Rules → Rulesets → New branch ruleset, cible « Include default branch », Active) :
interdire la suppression et le force push, exiger une pull request (0 approbation), exiger le statut `tests`
(il n'apparaît dans la liste qu'après une première exécution du workflow `ci`), fusion autorisée : « Merge » seulement.

## 4. Tests en local

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```
