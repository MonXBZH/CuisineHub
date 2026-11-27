// Données fictives de la maquette. Quantités dans l'unité de base du produit (g, ml, pc).
// each = poids moyen d'une pièce (recettes qui disent « 1 oignon »), pack = conditionnement acheté, shelf = conservation estimée en jours, step = pas des boutons ±.
(function (root) {
  const P = (name, unit, cat, pack, shelf, step, tags) => ({ name, unit, cat, pack, shelf, step, tags: tags || [] });
  const products = {
    potiron: P('Potiron', 'g', 'Fruits et légumes', 1500, 30, 100, ['courge']),
    oignon: { ...P('Oignon', 'g', 'Fruits et légumes', 1000, 30, 50), each: 100 },
    ail: P('Ail (gousses)', 'pc', 'Fruits et légumes', 10, 60, 1),
    pdt: { ...P('Pomme de terre', 'g', 'Fruits et légumes', 2500, 30, 100, ['pdt']), each: 150 },
    poireau: P('Poireau', 'pc', 'Fruits et légumes', 3, 10, 1, ['poireaux']),
    champignon: P('Champignon de Paris', 'g', 'Fruits et légumes', 500, 5, 50, ['paris']),
    carotte: { ...P('Carotte', 'g', 'Fruits et légumes', 1000, 21, 100), each: 100 },
    pomme: { ...P('Pomme', 'g', 'Fruits et légumes', 1500, 30, 100, ['golden']), each: 150 },
    citron: P('Citron', 'pc', 'Fruits et légumes', 4, 21, 1),
    lait: P('Lait demi-écrémé', 'ml', 'Crèmerie', 1000, 60, 250, ['ecreme']),
    beurre: P('Beurre doux', 'g', 'Crèmerie', 250, 45, 25),
    creme: P('Crème liquide', 'ml', 'Crèmerie', 200, 20, 50, ['liquide', 'fleurette']),
    parmesan: P('Parmesan', 'g', 'Crèmerie', 200, 30, 20, ['parmigiano', 'reggiano']),
    gruyere: P('Gruyère râpé', 'g', 'Crèmerie', 200, 21, 20, ['emmental', 'rape']),
    oeuf: P('Œuf', 'pc', 'Crèmerie', 12, 28, 1, ['oeufs']),
    farine: P('Farine T55', 'g', 'Épicerie', 1000, 300, 100, ['ble']),
    riz: P('Riz arborio', 'g', 'Épicerie', 1000, 365, 100, ['risotto']),
    pates: P('Pâtes (coquillettes)', 'g', 'Épicerie', 500, 365, 100, ['coquillettes']),
    sucre: P('Sucre', 'g', 'Épicerie', 1000, 999, 100),
    sel: P('Sel fin', 'g', 'Épicerie', 1000, 999, 100),
    huile: P("Huile d'olive", 'ml', 'Épicerie', 750, 365, 50, ['olive']),
    bouillon: P('Bouillon (cubes)', 'pc', 'Épicerie', 10, 365, 1, ['cube']),
    curry: P('Curry en poudre', 'g', 'Épicerie', 50, 365, 5, ['epice']),
    lait_coco: P('Lait de coco', 'ml', 'Épicerie', 400, 365, 100, ['coco']),
    tomate: P('Tomates concassées', 'g', 'Épicerie', 400, 365, 100, ['concassees']),
    pois_chiches: P('Pois chiches', 'g', 'Épicerie', 400, 365, 100, ['chiches']),
    tahini: P('Tahini', 'g', 'Épicerie', 250, 180, 20, ['sesame']),
    levure: P('Levure boulangère (sachet)', 'pc', 'Épicerie', 3, 365, 1, ['levure']),
    vin: P('Vin blanc sec', 'ml', 'Épicerie', 750, 365, 50),
    poulet: P('Filet de poulet', 'g', 'Viandes et poissons', 600, 4, 50, ['filet']),
    lardons: P('Lardons fumés', 'g', 'Viandes et poissons', 200, 10, 50, ['fumes']),
  };

  // Stock de départ : exp = dans combien de jours (converti en date au chargement).
  const stock = {
    potiron: [1200, 12], oignon: [500, 25], ail: [6, 40], pdt: [1500, 20], poireau: [0], champignon: [0],
    carotte: [600, 9], pomme: [600, 6], citron: [2, 10], lait: [1200, 4], beurre: [180, 18], creme: [150, 2],
    parmesan: [0], gruyere: [120, 3], oeuf: [5, 11], farine: [900], riz: [700], pates: [500], sucre: [800],
    sel: [900], huile: [400], bouillon: [6], curry: [40], lait_coco: [0], tomate: [800], pois_chiches: [400],
    tahini: [0], levure: [2], vin: [500], poulet: [0], lardons: [200, 1],
  };

  const M = (s, v, c, rev) => ({ prog: 'manuel', s, v, c: c || 0, rev: !!rev });
  const recipes = [
    { id: 'veloute-potiron', title: 'Velouté de potiron', servings: 4, minutes: 40, origin: 'own', visibility: 'private',
      ingredients: [{ p: 'potiron', q: 800 }, { p: 'oignon', q: 100 }, { p: 'bouillon', q: 1 }, { p: 'creme', q: 100 }, { p: 'huile', q: 10 }, { p: 'sel', q: 3 }],
      steps: [
        { t: "Mettre l'oignon coupé en quartiers dans le bol et le hacher.", m: M(5, 5) },
        { t: "Ajouter l'huile, faire revenir sans couvercle verseur.", m: M(180, 1, 120) },
        { t: 'Ajouter le potiron en dés, 600 ml d’eau et le cube de bouillon.', m: M(1500, 1, 100) },
        { t: 'Laisser tiédir un peu, ajouter la crème, puis mixer progressivement.', m: M(60, 8) },
        { t: 'Rectifier l’assaisonnement et servir.' }] },
    { id: 'risotto-champignons', title: 'Risotto aux champignons', servings: 4, minutes: 35, origin: 'third_party', visibility: 'private',
      source: { url: 'https://www.marmiton.org/…', note: 'inspiré de Marmiton' },
      ingredients: [{ p: 'riz', q: 300 }, { p: 'champignon', q: 250 }, { p: 'oignon', q: 80 }, { p: 'parmesan', q: 60 }, { p: 'beurre', q: 30 }, { p: 'vin', q: 100 }, { p: 'bouillon', q: 2 }, { p: 'huile', q: 15 }],
      steps: [
        { t: "Hacher l'oignon.", m: M(5, 5) },
        { t: "Ajouter l'huile et le riz, nacrer en sens inverse.", m: M(120, 1, 120, true) },
        { t: 'Verser le vin blanc, laisser s’évaporer.', m: M(60, 1, 100, true) },
        { t: 'Ajouter 800 ml d’eau, le bouillon et les champignons émincés.', m: M(1080, 1, 100, true) },
        { t: 'Incorporer beurre et parmesan, laisser reposer 2 minutes.' }] },
    { id: 'curry-poulet', title: 'Curry de poulet au lait de coco', servings: 4, minutes: 35, origin: 'own', visibility: 'public',
      ingredients: [{ p: 'poulet', q: 600 }, { p: 'lait_coco', q: 400 }, { p: 'oignon', q: 100 }, { p: 'curry', q: 10 }, { p: 'tomate', q: 400 }, { p: 'ail', q: 2 }, { p: 'huile', q: 15 }],
      steps: [
        { t: "Hacher oignon et ail.", m: M(5, 5) },
        { t: "Ajouter l'huile et le curry, faire revenir.", m: M(180, 1, 120) },
        { t: 'Ajouter le poulet en morceaux, tomates et lait de coco.', m: M(1200, 1, 100, true) },
        { t: 'Servir avec du riz.' }] },
    { id: 'pate-crepes', title: 'Pâte à crêpes', servings: 6, minutes: 10, origin: 'own', visibility: 'public',
      ingredients: [{ p: 'farine', q: 250 }, { p: 'lait', q: 500 }, { p: 'oeuf', q: 3 }, { p: 'sucre', q: 30 }, { p: 'beurre', q: 50 }, { p: 'sel', q: 1 }],
      steps: [
        { t: 'Faire fondre le beurre.', m: M(120, 1, 60) },
        { t: 'Ajouter tous les autres ingrédients et mixer.', m: M(30, 5) },
        { t: 'Laisser reposer 1 h avant la cuisson à la poêle.' }] },
    { id: 'puree', title: 'Purée maison', servings: 4, minutes: 35, origin: 'own', visibility: 'private',
      ingredients: [{ p: 'pdt', q: 1000 }, { p: 'lait', q: 250 }, { p: 'beurre', q: 50 }, { p: 'sel', q: 5 }],
      steps: [
        { t: 'Mettre les pommes de terre en morceaux, le lait, 250 ml d’eau et le sel.', m: M(1500, 1, 100, true) },
        { t: 'Ajouter le beurre et écraser avec le fouet monté.', m: M(30, 3) }] },
    { id: 'gratin-pates', title: 'Gratin de pâtes aux lardons', servings: 4, minutes: 45, origin: 'own', visibility: 'private',
      ingredients: [{ p: 'pates', q: 400 }, { p: 'lait', q: 500 }, { p: 'farine', q: 40 }, { p: 'beurre', q: 40 }, { p: 'gruyere', q: 100 }, { p: 'lardons', q: 200 }],
      steps: [
        { t: 'Cuire les pâtes à part, les égoutter dans un plat à gratin.' },
        { t: 'Mettre lait, farine et beurre dans le bol pour la béchamel.', m: M(420, 3, 90) },
        { t: 'Ajouter les lardons revenus, napper les pâtes, parsemer de gruyère et gratiner 20 min au four.' }] },
    { id: 'houmous', title: 'Houmous', servings: 6, minutes: 5, origin: 'third_party', visibility: 'private',
      source: { url: 'https://www.marmiton.org/…', note: 'inspiré de Marmiton' },
      ingredients: [{ p: 'pois_chiches', q: 400 }, { p: 'tahini', q: 60 }, { p: 'citron', q: 1 }, { p: 'ail', q: 1 }, { p: 'huile', q: 30 }, { p: 'sel', q: 3 }],
      steps: [{ t: 'Tout mettre dans le bol (pois chiches égouttés) et mixer.', m: M(60, 7) }, { t: 'Racler les parois, ajuster avec un peu d’eau.', m: M(20, 7) }] },
    { id: 'compote', title: 'Compote de pommes', servings: 4, minutes: 25, origin: 'own', visibility: 'private',
      ingredients: [{ p: 'pomme', q: 1000 }, { p: 'sucre', q: 40 }, { p: 'citron', q: 1 }],
      steps: [{ t: 'Pommes en quartiers, sucre, jus de citron et 50 ml d’eau.', m: M(1200, 1, 100, true) }, { t: 'Mixer selon la texture voulue.', m: M(20, 5) }] },
    { id: 'veloute-poireaux', title: 'Velouté poireaux pommes de terre', servings: 4, minutes: 35, origin: 'own', visibility: 'private',
      ingredients: [{ p: 'poireau', q: 2 }, { p: 'pdt', q: 400 }, { p: 'bouillon', q: 1 }, { p: 'creme', q: 100 }, { p: 'beurre', q: 20 }],
      steps: [{ t: 'Faire revenir les poireaux émincés dans le beurre.', m: M(240, 1, 120) }, { t: 'Ajouter les pommes de terre, 700 ml d’eau et le bouillon.', m: M(1500, 1, 100) }, { t: 'Ajouter la crème et mixer progressivement.', m: M(60, 8) }] },
    { id: 'pate-pizza', title: 'Pâte à pizza', servings: 2, minutes: 10, origin: 'own', visibility: 'public',
      ingredients: [{ p: 'farine', q: 350 }, { p: 'levure', q: 1 }, { p: 'huile', q: 20 }, { p: 'sel', q: 6 }],
      steps: [{ t: 'Tiédir 200 ml d’eau avec la levure.', m: M(120, 2, 37) }, { t: 'Ajouter farine, huile et sel, puis pétrir.', m: { prog: 'petrir', s: 120, v: 4, c: 0, rev: false } }, { t: 'Laisser lever 1 h.' }] },
  ];

  // Planning de départ : d = jours à partir d'aujourd'hui.
  const plan = [
    { d: 0, slot: 'soir', r: 'veloute-potiron', servings: 4 },
    { d: 1, slot: 'midi', r: 'curry-poulet', servings: 4 },
    { d: 2, slot: 'soir', r: 'risotto-champignons', servings: 2 },
    { d: 3, slot: 'soir', r: 'gratin-pates', servings: 4 },
    { d: 5, slot: 'midi', r: 'pate-crepes', servings: 6 },
  ];

  // Table de correspondance des libellés abrégés (clé = libellé normalisé sans quantité).
  const aliases = {
    'PDT CONSO': 'pdt', 'LAIT 1 2 ECR UHT': 'lait', 'OEUFS PA': 'oeuf', 'BEURRE DX': 'beurre',
    'RIZ ARBORIO': 'riz', 'POULET FILET': 'poulet', 'FARINE BLE T55': 'farine',
  };

  // Tickets fictifs : le premier est « déjà importé », le second arrive pendant la démo.
  const tickets = [
    { id: 'T-2026-11-20-0412', date: -7, store: 'Leclerc', total: 21.37, lines: [
      { raw: 'FARINE BLE T55 1KG', price: 0.89 }, { raw: 'OEUFS PA X12', price: 3.49 }, { raw: 'PDT CONSO 2.5KG', price: 2.99 }] },
    { id: 'T-2026-11-27-0187', date: 0, store: 'Leclerc', total: 48.62, incoming: true, lines: [
      { raw: 'PDT CONSO 2.5KG', price: 2.99, ean: '3560070000011' },
      { raw: 'LAIT 1/2 ECR UHT 6X1L', price: 5.94 },
      { raw: 'OEUFS PA X12', price: 3.49 },
      { raw: 'BEURRE DX 250G', price: 2.35 },
      { raw: 'CR LIQ 30% 20CL', n: 2, price: 2.18 },
      { raw: 'CHAMP PARIS BLC 500G', price: 2.49 },
      { raw: 'POIREAUX BTE', price: 2.20 },
      { raw: 'RIZ ARBORIO 1KG', price: 2.79 },
      { raw: 'PARMIG REGG 200G', price: 4.15 },
      { raw: 'LAIT COCO 40CL', n: 2, price: 3.38 },
      { raw: 'POULET FILET 600G', price: 7.90 },
      { raw: 'POMMES GOLDEN 1.5KG', price: 2.65 },
      { raw: 'ESSUIE TOUT X6', price: 3.99 },
      { raw: 'TAHINE SESAME 250G', price: 2.12 }] },
  ];

  root.DEMO = { products, stock, recipes, plan, aliases, tickets };
  if (typeof module !== 'undefined') module.exports = root.DEMO;
})(typeof window !== 'undefined' ? window : globalThis);
