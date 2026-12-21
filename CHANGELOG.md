# Journal des versions

Ce qui a changé dans CuisineHub, écrit pour le foyer et non pour les développeurs. L'écran le montre une
fois après une mise à jour, et le bouton de l'en-tête le rouvre à la demande.

Une entrée par version, la plus récente en premier. Elle s'écrit sur `dev` **avant** de poser le tag : le
numéro est libre, il doit seulement correspondre au tag sans son « v ». Rien dans la CI ne le vérifie, mais
un test refuse deux fois la même version ou un ordre cassé. Les titres reconnus sont `### Ajouté`,
`### Modifié` et `### Corrigé`, et chaque ligne est une puce `- ` tenant sur UNE ligne, sans indentation ni
mise en forme (`**gras**`, backticks) : l'écran l'afficherait telle quelle.

## 0.7.1 — 2026-12-21

### Ajouté
- Une ligne de recette couverte par le stock a son bouton + : le produit passe dans les courses pour un pas de plus, et le − le ramène sous Couvert par le stock.

## 0.7.0 — 2026-12-21

### Ajouté
- Chaque ligne de la liste de courses a ses boutons − et + : la quantité à acheter change du pas de la fiche (100 g par défaut), pour tout le foyer, jusqu'à ce qu'on coche Pris.
- Le détail d'une ligne montre ce qui a été réglé au − et au +. Un réglage s'oublie quand on coche Pris ou quand la ligne quitte la liste.

## 0.6.1 — 2026-12-21

### Ajouté
- L'IA peut créer la fiche d'un ingrédient qui manque au stock, pour le relier à la recette qu'elle envoie. La fiche démarre sans stock.

### Corrigé
- Une recette envoyée par l'IA n'est plus refusée quand un ingrédient non suivi a sa quantité à part : la quantité rejoint son libellé.

## 0.6.0 — 2026-12-20

### Ajouté
- Le bouton Lancer la recette affiche d'abord les ingrédients, puis une étape à la fois, en grand.
- À la dernière étape, le bouton J'ai cuisiné retire les ingrédients du stock, et Annuler reste possible juste après.
- L'écran du téléphone ou de la tablette reste allumé pendant qu'on suit une recette, si le navigateur le permet.
- Une IA comme Mammouth peut envoyer des recettes au hub, une fois une clé posée dans les réglages du serveur. Elles se modifient et se cuisinent comme les autres.

## 0.5.1 — 2026-12-19

### Ajouté
- Une carte rapide du stock se supprime avec son bouton Supprimer, après confirmation : le produit et sa quantité en stock restent.

### Corrigé
- Sur téléphone, la barre d'onglets du bas reste visible et les listes défilent jusqu'au dernier élément : elles passaient sous le bord de l'écran.
- Sur un petit écran de téléphone, l'en-tête ne déborde plus sur le côté.

## 0.5.0 — 2026-12-17

### Ajouté
- Le bouton Scanner de l'onglet Stock lit le code-barres d'un article avec la caméra du téléphone Android.
- Un code déjà connu ajoute un paquet au stock, et le téléphone vibre pour le confirmer.
- Un bouton Annuler le dernier défait le dernier scan pendant quinze minutes.
- Le code se saisit aussi à la main quand la caméra ne le lit pas.
- Un code inconnu ouvre une fiche déjà remplie par Open Food Facts : le nom, l'unité, le paquet et le rayon se corrigent avant de créer le produit, et la marque est rappelée à titre d'information.
- Un article déjà dans le stock peut être relié à son code, et un code sans intérêt s'ignore.
- Seul le numéro du code part vers Open Food Facts, rien du foyer, et la recherche peut être coupée dans les réglages du serveur.

## 0.4.0 — 2026-12-10

### Ajouté
- Les recettes officielles du Monsieur Cuisine s'importent depuis l'onglet Recettes : un bouton va les chercher sur le site et les enregistre sur le hub, où elles restent, privées.
- La resynchro ne retélécharge que les fiches nouvelles ou modifiées, et retire celles qui ont disparu du site : elle prend une minute là où le premier import prend près d'une heure.
- Une recherche dans les recettes, accents et casse ignorés, parce que le catalogue en compte des milliers.
- Les réglages du robot des recettes importées s'affichent sur chaque étape : programme, durée, vitesse, température et sens.
- Un réglage venu d'une fiche est marqué « à vérifier », et ce qui sort des règles connues du robot est dit en clair sous l'étape.
- Chaque recette importée affiche la source de sa fiche.

### Modifié
- La liste des recettes ne renvoie plus que les cent premières et dit combien répondent en tout : au-delà, la recherche prend le relais.
- Une recette importée ne se modifie pas dans le formulaire : la saisie ne sait pas dire un réglage du robot, et la resynchro écraserait la modification.
- Le plafond de cinq cents recettes ne compte plus que celles saisies à la main : un catalogue importé ne prend pas la place.
- La durée d'une recette s'écrit en heures quand elle en fait plus d'une : « 3 h 45 » au lieu de « 225 min ».
- Une recette importée qui annonce plus de vingt-quatre heures est gardée, sa durée ramenée à vingt-quatre heures : ses étapes disent le vrai temps de repos. Les pains au levain, confits et cannelés entraient sinon dans aucun import.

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
