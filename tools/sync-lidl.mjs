// Synchro des recettes officielles du Monsieur Cuisine Smart depuis monsieur-cuisine.com.
//   node tools/sync-lidl.mjs [--max N] [--lang fr-FR]
// Incrémentale : seules les fiches nouvelles ou modifiées sont retéléchargées, requêtes espacées.
// Écrit data/lidl-recipes.json (cache) et maquette/lidl-recipes.js (lu par la maquette).
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { headers, listUrl, recipeUrl, convert } from './lidl.mjs';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const CACHE = path.join(ROOT, 'data', 'lidl-recipes.json');
const OUT = path.join(ROOT, 'maquette', 'lidl-recipes.js');
const products = createRequire(import.meta.url)('../maquette/data.js').products;
const L = createRequire(import.meta.url)('../maquette/logic.js');

const arg = (k, d) => { const i = process.argv.indexOf(k); return i > 0 ? process.argv[i + 1] : d; };
const max = +arg('--max', Infinity), lang = arg('--lang', 'fr-FR');
const sleep = ms => new Promise(r => setTimeout(r, ms));

async function get(url) {
  for (let attempt = 1; ; attempt++) {
    const r = await fetch(url, { headers: headers(lang) });
    if (r.ok) return r.json();
    if (attempt >= 3 || ![429, 500, 502, 503, 504].includes(r.status)) throw new Error(`${r.status} sur ${url}`);
    await sleep(5000 * attempt);
  }
}

const cache = fs.existsSync(CACHE) ? JSON.parse(fs.readFileSync(CACHE, 'utf8')) : { lang, recipes: {} };
if (cache.lang !== lang) cache.recipes = {};

// 1. Liste complète (identifiant + date de mise à jour), 100 par page.
const listed = [];
for (let page = 1, pages = 1; page <= pages; page++) {
  const d = (await get(listUrl(page))).data;
  pages = Math.min(d.totalPage || 1, 1000);
  listed.push(...d.recipes.map(r => ({ id: r.id, updated: r.lastUpdated || '' })));
  process.stdout.write(`\rListe : page ${page}/${pages}`);
  await sleep(1000);
}
console.log(` — ${listed.length} recettes Smart sur le site`);

// 2. Fiches nouvelles ou modifiées (limitées par --max), une par seconde.
const todo = listed.filter(e => cache.recipes['lidl-' + e.id]?.updated !== e.updated).slice(0, max);
let done = 0, failed = 0;
for (const e of todo) {
  try {
    const r = convert(await get(recipeUrl(e.id)), products);
    if (r) cache.recipes[r.id] = { ...r, updated: e.updated };
  } catch (err) { failed++; console.error(`\n${err.message}`); }
  process.stdout.write(`\rFiches : ${++done}/${todo.length}`);
  await sleep(1000);
}
// Recettes retirées du site : retirées du cache.
const live = new Set(listed.map(e => 'lidl-' + e.id));
for (const id of Object.keys(cache.recipes)) if (!live.has(id)) delete cache.recipes[id];

cache.lang = lang; cache.synced = new Date().toISOString();
fs.mkdirSync(path.dirname(CACHE), { recursive: true });
fs.writeFileSync(CACHE, JSON.stringify(cache));
const all = Object.values(cache.recipes);
// Les « < » partent en \u003c : une recette contenant « </script> » ne peut pas clore le script qui l'inclut.
const js = v => JSON.stringify(v).replaceAll('<', '\\u003c');
fs.writeFileSync(OUT, `// Généré par tools/sync-lidl.mjs le ${cache.synced} : ne pas modifier.\nwindow.LIDL_SYNC = ${js({ at: cache.synced, total: listed.length })};\nwindow.LIDL_RECIPES = ${js(all)};\n`);

// 3. Bilan : compatibilité avec les règles du robot et suivi des ingrédients.
const issues = {}; let machineSteps = 0, ingr = 0, tracked = 0;
for (const r of all) {
  for (const s of r.steps) if (s.m) { machineSteps++; for (const v of L.checkMachine(s.m)) issues[v] = (issues[v] || 0) + 1; }
  for (const i of r.ingredients) { ingr++; if (i.p) tracked++; }
}
console.log(`\n${all.length} recettes en cache (${todo.length - failed} mises à jour, ${failed} échecs).`);
console.log(`Réglages machine : ${machineSteps}, hors règles de Toque :`, Object.keys(issues).length ? issues : 'aucun');
console.log(`Ingrédients suivis en stock : ${tracked}/${ingr} (${Math.round(100 * tracked / Math.max(1, ingr))} %)`);
