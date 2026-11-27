// node tools/lidl.check.mjs : conversion d'une fiche de l'API (fiche synthétique, pas une vraie recette Lidl).
import assert from 'node:assert';
import { createRequire } from 'node:module';
import { convert, toBase, matchIngredient, listUrl } from './lidl.mjs';
const require = createRequire(import.meta.url);
const D = require('../maquette/data.js');
const L = require('../maquette/logic.js');

const fiche = { data: { recipe: {
  id: 42, name: ' Velouté test ', duration: 30, lastUpdated: '2026-11-01', deviceTypes: ['MC3.0'], defaultServingSizeId: 7,
  servingSizes: [{ id: 7, amount: 4, ingredients: [
    { order: 1, amount: '500', unit: 'g', name: 'pommes de terre' },
    { order: 0, amount: '1', unit: '', name: 'oignon' },
    { order: 2, amount: '2', unit: '', name: "gousses d'ail" },
    { order: 3, amount: '20', unit: 'cl', name: 'lait de coco' },
    { order: 4, amount: '1', unit: 'pincée', name: 'sel' },
    { order: 5, amount: '1/2', unit: 'kg', name: 'farine' },
    { order: 6, amount: '100', unit: 'g', name: 'saumon fumé' },
    { order: 7, amount: '', unit: '', name: '3 citrons non traités (de 100 g)' },
  ], steps: [
    { order: 0, description: '<p>Mettre l’oignon dans le bol.</p>' },
    { order: 1, name: 'Mode', deviceSetting: { mode: 'customized', reverse: false, settings: [{ order: 0, time: 5, speedFloat: 4.5, temperature: 0 }] } },
    { order: 2, name: 'Balance', deviceSetting: { mode: 'scale', settings: [{ weight: 30 }] } },
    { order: 3, description: 'Cuire', deviceSetting: { mode: 'customized', reverse: true, settings: [{ order: 0, time: 600, speed: 1, temperature: 100 }, { order: 1, time: 60, speed: 2, temperature: 90 }] } },
    { order: 4, name: 'Trancheuse-rape', deviceSetting: { mode: 'food_processor', settings: [{ time: 300 }] } },
    { order: 5, deviceSetting: { mode: 'turbo', settings: [{ time: 2 }] } },
  ] }],
} } };

const r = convert(fiche, D.products);
assert.strictEqual(r.id, 'lidl-42'); assert.strictEqual(r.title, 'Velouté test'); assert.strictEqual(r.servings, 4);
const ing = Object.fromEntries(r.ingredients.map(i => [i.raw, i]));
assert.deepStrictEqual([ing['500 g pommes de terre'].p, ing['500 g pommes de terre'].q], ['pdt', 500]);
assert.strictEqual(r.ingredients[0].raw, '1 oignon', 'ordre de la fiche');
assert.deepStrictEqual([ing['1 oignon'].p, ing['1 oignon'].q], ['oignon', 100], '1 oignon → 100 g (poids moyen)');
assert.deepStrictEqual([ing["2 gousses d'ail"].p, ing["2 gousses d'ail"].q], ['ail', 2]);
assert.deepStrictEqual([ing['20 cl lait de coco'].p, ing['20 cl lait de coco'].q], ['lait_coco', 200]);
assert.strictEqual(ing['1 pincée sel'].p, undefined, 'pincée : non suivi');
assert.strictEqual(ing['1/2 kg farine'].q, 500);
assert.strictEqual(ing['100 g saumon fumé'].p, undefined, 'pas confondu avec les lardons fumés');

assert.deepStrictEqual([ing['3 citrons non traités (de 100 g)'].p, ing['3 citrons non traités (de 100 g)'].q], ['citron', 3], 'quantité dans le nom');
assert.strictEqual(r.steps[0].t, 'Mettre l’oignon dans le bol.');
assert.deepStrictEqual(r.steps[0].m, { prog: 'manuel', s: 5, v: 5, c: 0, rev: false }, 'réglage rattaché à l’étape précédente, vitesse 4,5 → 5');
assert.ok(r.steps[0].review);
assert.deepStrictEqual([r.steps[1].t, r.steps[1].w], ['Peser 30 g', 30]);
assert.deepStrictEqual([r.steps[2].t, r.steps[2].m.c, r.steps[2].m.rev], ['Cuire', 100, true]);
assert.deepStrictEqual([r.steps[3].t, r.steps[3].m.c], ['', 90], '2e réglage de la même étape');
assert.ok(r.steps[4].t.includes('Trancheuse-râpe') && r.steps[4].manual === 'food_processor');
assert.strictEqual(r.steps[5].m.prog, 'turbo');
for (const s of r.steps) if (s.m) assert.deepStrictEqual(L.checkMachine(s.m), []);

assert.strictEqual(toBase('2-3', '', 'pc'), 2); assert.strictEqual(toBase('20', 'g', 'ml'), 20); assert.strictEqual(toBase('½', 'kg', 'g'), 500); assert.strictEqual(toBase('', 'g', 'g'), null);
assert.strictEqual(matchIngredient('crème fraîche épaisse', D.products), 'creme');
assert.strictEqual(convert({ data: { recipe: { id: 1, name: '  ' } } }, D.products), null);
assert.ok(listUrl(3).includes('/page/3/') && listUrl(3).includes('MC3.0'));
console.log('lidl.check.mjs : OK');
