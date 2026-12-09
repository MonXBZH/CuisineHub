# Journal des versions

Ce qui a changé dans CuisineHub, écrit pour le foyer et non pour les développeurs. L'écran le montre une
fois après une mise à jour, et le bouton de l'en-tête le rouvre à la demande.

Une entrée par version, la plus récente en premier. Elle s'écrit sur `dev` **avant** de poser le tag : le
numéro est libre, il doit seulement correspondre au tag sans son « v ». Rien dans la CI ne le vérifie, mais
un test refuse deux fois la même version ou un ordre cassé. Les titres reconnus sont `### Ajouté`,
`### Modifié` et `### Corrigé`, et chaque ligne est une puce `- ` tenant sur UNE ligne, sans indentation ni
mise en forme (`**gras**`, backticks) : l'écran l'afficherait telle quelle.

## 0.3.0 — 2026-12-09

### Ajouté
- L'écran de la cuisine, avec trois onglets derrière la connexion du foyer : Stock, Recettes et Courses.
- Stock : les produits, leurs quantités et leurs rayons, plus des cartes rapides pour les gestes de tous les jours.
- Recettes saisies à la main, avec le nombre de parts réglable : les quantités suivent. « J'ai cuisiné » retire les ingrédients du stock, et laisse quelques secondes pour annuler.
- Liste de courses : les lignes se proposent d'après les minimums du stock, se cochent au magasin, et un achat se défait.
- Un éditeur de produit : minimum, format du paquet, rayon.
- Ce qu'un appareil change apparaît sur les autres sans recharger la page.

### Corrigé
- Le « + » du sélecteur de parts d'une recette ne répondait pas, et laissait du texte parasite à l'écran.
- « 1 parts » s'écrit maintenant « 1 part ».
- Les quantités suivent exactement le format du paquet au lieu d'être arrondies.

## 0.2.0 — 2026-12-08

### Ajouté
- Connexion du foyer : un identifiant, un mot de passe, et une session qui dure trois mois sur un appareil déjà reconnu.
- Le mot de passe est tiré au sort au premier démarrage et affiché dans le journal ; une commande le remet à zéro.

### Modifié
- Les tickets Leclerc imprimés sont lus comme ceux de Lidl.
- Connexion et serveur durcis : tentatives limitées par appareil, en-têtes de sécurité, secrets effacés de la mémoire après usage.

### Corrigé
- « pommes » ne tombait plus sur « pommes de terre ».

## 0.1.0 — 2026-11-28

### Ajouté
- Première version : la logique du hub en Rust, le serveur, et le déploiement en conteneur.
- Reprise de la maquette et de la synchronisation des recettes Lidl.
