// node logic.check.js : vérifie la logique de la maquette sur les données de démo.
const assert = require('assert');
const L = require('./logic.js');
const D = require('./data.js');

const stock = {};
for (const [p, [qty]] of Object.entries(D.stock)) stock[p] = { qty, exp: null };
const R = id => D.recipes.find(r => r.id === id);

// Faisabilité
assert.ok(L.check(R('pate-crepes'), 6, stock).feasible, 'crêpes faisables');
const h = L.check(R('houmous'), 6, stock);
assert.deepStrictEqual(h.missing.map(m => m.p), ['tahini'], 'houmous : manque le tahini');
const c = L.check(R('compote'), 4, stock);
assert.strictEqual(c.missing[0].lack, 400, 'compote : manque 400 g de pommes');
assert.ok(!L.check(R('pate-crepes'), 12, stock).feasible, 'double portion de crêpes : plus assez');
assert.deepStrictEqual(L.needs(R('pate-crepes'), 3).find(n => n.p === 'oeuf').q, 1.5);

// Courses = planning − stock, arrondi au conditionnement, recettes liées
const plan = [{ id: 'a', r: 'risotto-champignons', servings: 4 }, { id: 'b', r: 'veloute-poireaux', servings: 4 }, { id: 'c', r: 'puree', servings: 4, done: true }];
const list = L.shopping(plan, D.recipes, stock, D.products, []);
const champ = list.find(x => x.p === 'champignon');
assert.strictEqual(champ.lack, 250); assert.strictEqual(champ.packs, 1);
assert.ok(!list.some(x => x.p === 'oignon'), 'oignon en stock : pas à acheter');
assert.ok(!list.some(x => x.p === 'pdt'), 'purée déjà cuisinée et 400 g dispo : pas de pdt');
const creme = list.find(x => x.p === 'creme');
assert.ok(!creme, '100 ml de crème demandés, 150 en stock');
const withExtra = L.shopping(plan, D.recipes, stock, D.products, [{ p: 'creme', q: 200 }]);
assert.strictEqual(withExtra.find(x => x.p === 'creme').lack, 200, 'un ajout manuel s’achète en plus');
assert.strictEqual(L.planNeeds(plan, D.recipes).bouillon.uses.length, 2, 'bouillon lié à 2 recettes');

// Cuisiner décrémente sans passer sous zéro
const after = L.cook(stock, R('pate-crepes'), 6);
assert.strictEqual(after.oeuf.qty, 2); assert.strictEqual(stock.oeuf.qty, 5, 'stock d’origine intact');
assert.strictEqual(L.cook({ oeuf: { qty: 1 } }, R('pate-crepes'), 6).oeuf.qty, 0);

// Libellés de ticket
assert.strictEqual(L.qtyFromLabel('PDT CONSO 2.5KG', 'g'), 2500);
assert.strictEqual(L.qtyFromLabel('LAIT 1/2 ECR UHT 6X1L', 'ml'), 6000);
assert.strictEqual(L.qtyFromLabel('OEUFS PA X12', 'pc'), 12);
assert.strictEqual(L.qtyFromLabel('CR LIQ 30% 20CL', 'ml'), 200);
assert.strictEqual(L.qtyFromLabel('PDT CONSO 2.5KG', 'ml'), null, 'kg pour un liquide : refusé');
assert.deepStrictEqual(L.match('PDT CONSO 2.5KG', D.products, D.aliases), { p: 'pdt', conf: 1, key: 'PDT CONSO' });
assert.strictEqual(L.match('LAIT 1/2 ECR UHT 6X1L', D.products, D.aliases).p, 'lait');
assert.strictEqual(L.match('LAIT COCO 40CL', D.products, D.aliases).p, 'lait_coco');
assert.strictEqual(L.match('POMMES GOLDEN 1.5KG', D.products, D.aliases).p, 'pomme');
assert.strictEqual(L.match('CHAMP PARIS BLC 500G', D.products, D.aliases).p, 'champignon');
assert.strictEqual(L.match('ESSUIE TOUT X6', D.products, D.aliases).p, null);
assert.ok(L.match('CHAMP PARIS BLC 500G', D.products, D.aliases).conf < 0.8, 'devinette = à relire');

// Import idempotent
const t = D.tickets[1];
const lines = L.parseTicket(t, D.products, D.aliases);
assert.strictEqual(lines.find(l => l.raw.startsWith('CR LIQ')).add, 400, '2 × 20 cl');
const state = { stock: JSON.parse(JSON.stringify(stock)), products: D.products, imported: {} };
const r1 = L.importTicket(state, t, lines, 0);
assert.strictEqual(r1.state.stock.pdt.qty, 4000);
assert.strictEqual(r1.state.stock.poulet.exp, 4 * L.DAY, 'péremption estimée');
const r2 = L.importTicket(r1.state, t, lines, 0);
assert.ok(r2.duplicate); assert.strictEqual(r2.state.stock.pdt.qty, 4000, 'pas de double import');

// Ajout manuel et cartes d'ajout rapide
const a1 = L.addStock({ pdt: { qty: 0, exp: 5 } }, D.products, 'pdt', 2000, 0);
assert.deepStrictEqual(a1.pdt, { qty: 2000, exp: 30 * L.DAY }, 'produit épuisé : nouvelle date');
const a2 = L.addStock({ pdt: { qty: 500, exp: 5 } }, D.products, 'pdt', 2000, 0);
assert.deepStrictEqual(a2.pdt, { qty: 2500, exp: 5 }, 'reste en stock : date la plus proche');
assert.strictEqual(L.addStock({}, D.products, 'neuf', 3, 0).neuf.qty, 3, 'produit absent du stock');
let cards = [];
for (const [p, q, t] of [['pdt', 2000, 1], ['carotte', 1000, 2], ['oignon', 500, 3], ['pomme', 1500, 4], ['potiron', 1500, 5], ['poireau', 3, 6], ['citron', 4, 7]])
  cards = L.saveCard(cards, { p, q }, t).cards;
assert.strictEqual(cards.length, 7, 'toutes les cartes sont gardées');
assert.deepStrictEqual(L.recentCards(cards, 6).map(c => c.p)[5], 'carotte', 'la plus ancienne sort des 6 récentes');
const d1 = L.saveCard(cards, { p: 'pdt', q: 5000 }, 8);
assert.strictEqual(d1.dup.q, 2000, 'doublon signalé : même denrée'); assert.strictEqual(d1.cards, cards, 'rien ne change');
const d2 = L.saveCard(cards, { p: 'pdt', q: 5000 }, 8, true);
assert.strictEqual(d2.cards.length, 7); assert.strictEqual(d2.cards.find(c => c.p === 'pdt').q, 5000, 'remplacée');
assert.strictEqual(d2.cards.find(c => c.p === 'pdt').id, cards.find(c => c.p === 'pdt').id, 'même carte');
cards = L.useCard(cards, cards.find(c => c.p === 'pdt').id, 9);
assert.strictEqual(L.recentCards(cards, 6)[0].p, 'pdt', 'une carte utilisée remonte');

const pc = cards.find(c => c.p === 'pdt').id;
assert.strictEqual(L.stepCard(cards, pc, 1, 'g').find(c => c.id === pc).q, 2500, '+500 g');
assert.strictEqual(L.stepCard(cards, pc, -1, 'g').find(c => c.id === pc).q, 1500, '−500 g');
assert.strictEqual(L.stepCard([{ id: 'x', q: 500 }], 'x', -1, 'g')[0].q, 500, 'jamais sous 500 g');
assert.strictEqual(L.stepCard([{ id: 'x', q: 250 }], 'x', 1, 'g')[0].q, 500, '250 g + → 500 g (aligné sur le pas)');
assert.strictEqual(L.stepCard([{ id: 'x', q: 3 }], 'x', 1, 'pc')[0].q, 4, 'à la pièce : +1');

// Planning cumulé : la 2e recette ne voit que ce que la 1re a laissé
const plan2 = [{ id: 'b', day: '2026-12-02', slot: 'midi', r: 'puree', servings: 4 }, { id: 'a', day: '2026-12-01', slot: 'soir', r: 'veloute-poireaux', servings: 4 }];
const st2 = { ...stock, poireau: { qty: 2 }, pdt: { qty: 1200 } };
const al = L.allocate(plan2, D.recipes, st2);
assert.ok(al.a.feasible, 'velouté (1er) : 400 g de pdt sur 1,2 kg');
assert.deepStrictEqual(al.b.missing.map(m => [m.p, m.lack]), [['pdt', 200]], 'purée (2e) : il reste 800 g, il en faut 1 kg');
assert.ok(L.check(R('puree'), 4, st2).feasible, 'seule, la purée était faisable');
// Ingrédient non suivi : ne bloque rien
assert.deepStrictEqual(L.needs({ servings: 2, ingredients: [{ raw: '1 pincée de sel' }, { p: 'oeuf', q: 2 }] }, 4), [{ p: 'oeuf', q: 4 }]);
// Règles machine
assert.deepStrictEqual(L.checkMachine({ prog: 'manuel', s: 300, v: 2, c: 100 }), []);
assert.ok(L.checkMachine({ prog: 'manuel', s: 300, v: 5, c: 100 }).includes('En chauffe, vitesse 3 maximum'));
assert.ok(L.checkMachine({ prog: 'manuel', s: 60, v: 1, c: 42 })[0].includes('42 °C'));
assert.ok(L.checkMachine({ prog: 'petrir', s: 300 }).length === 1);
assert.ok(L.checkMachine({ prog: 'trancheuse', s: 60 })[0].includes('à la main'));
for (const r of D.recipes) for (const st of r.steps) if (st.m) assert.deepStrictEqual(L.checkMachine(st.m), [], r.title + ' : ' + st.t);

assert.strictEqual(L.fmt(1500, 'g'), '1,5 kg'); assert.strictEqual(L.fmt(250, 'ml'), '25 cl');
console.log('logic.check.js : OK');
