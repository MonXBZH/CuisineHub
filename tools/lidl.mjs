// Recettes officielles monsieur-cuisine.com (API publique utilisée par Toque, core/recipes/McOnline.kt)
// converties au format du hub. Le Smart correspond au type d'appareil « MC3.0 » (le Connect : « MC2.0»).

export const API = 'https://mc-api.tecpal.com';
export const DEVICE = 'MC3.0';
export const PAGE_SIZE = 100;

export const headers = lang => ({
  Accept: 'application/json', 'Accept-Language': lang, 'device-type': 'web', // « web » : renvoie le nom des ingrédients
  'User-Agent': 'cuisine-hub/0.1 (usage personnel)',
});
export const listUrl = page =>
  `${API}/api/v2/recipes/page/${page}/size/${PAGE_SIZE}?filters%5BdeviceTypes%5D%5B%5D=${DEVICE}&filters%5Bsource%5D%5B%5D=official`;
export const recipeUrl = id => `${API}/api/v2/recipes/${id}`;

const norm = s => String(s || '').toUpperCase().normalize('NFD').replace(/[̀-ͯ]/g, '')
  .replace(/Œ/g, 'OE').replace(/[^A-Z0-9 ]/g, ' ').replace(/\s+/g, ' ').trim();

export function plain(html) {
  if (!html) return '';
  return String(html).replace(/<br\s*\/?>|<\/p>|<\/li>/gi, '\n').replace(/<[^>]+>/g, '')
    .replace(/&nbsp;/g, ' ').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"').replace(/&#39;|&rsquo;/g, '’').replace(/[ \t ]{2,}/g, ' ').replace(/\n{3,}/g, '\n\n').trim();
}

/** Nom d'ingrédient → produit du stock. Le mot principal du produit doit apparaître, sinon rien (mieux vaut « non suivi » que faux). */
export function matchIngredient(name, products) {
  const words = norm(name).split(' ').filter(w => w.length >= 3);
  let best = null, score = 0;
  for (const [id, pr] of Object.entries(products)) {
    const vocab = norm([pr.name, ...(pr.tags || [])].join(' ')).split(' ').filter(v => v.length >= 3);
    const head = norm(pr.name).split(' ')[0];
    const hit = (w, v) => v.startsWith(w) || w.startsWith(v);
    if (!words.some(w => hit(w, head))) continue;
    const s = words.filter(w => vocab.some(v => hit(w, v))).length;
    if (s > score) { score = s; best = id; }
  }
  return best;
}

/**
 * Quantité dans l'unité de base du produit (g, ml, pc), ou null si non convertible (« c. à soupe », « pincée »…).
 * `each` : poids moyen d'une pièce pour un produit compté en grammes (« 1 oignon » → 100 g).
 */
export function toBase(amount, unit, base, each) {
  const a = String(amount || '').replace(',', '.').replace(/½/g, '1/2').replace(/¼/g, '1/4').replace(/¾/g, '3/4').trim();
  const f = a.match(/^(\d+)\s*\/\s*(\d+)$/);
  const n = f ? +f[1] / +f[2] : parseFloat(a);
  if (!(n > 0)) return null;
  const u = norm(unit).toLowerCase();
  const mass = { g: 1, gr: 1, kg: 1000 }[u], vol = { ml: 1, cl: 10, dl: 100, l: 1000 }[u];
  if (base === 'g' && mass) return n * mass;
  if (base === 'ml' && vol) return n * vol;
  // shortcut: 1 g ≈ 1 ml pour les liquides (huile, lait…), à remplacer par une densité par produit si l'écart gêne.
  if (base === 'ml' && mass) return n * mass;
  if (base === 'g' && each && (u === '' || /^(piece|pieces)$/.test(u))) return n * each;
  if (base === 'pc' && (u === '' || /^(piece|pieces|gousse|gousses|unite|unites)$/.test(u))) return n;
  return null;
}

function machine(mode, st, reverse) {
  const s = Math.max(0, st.time || 0);
  if (mode === 'customized') return { prog: 'manuel', s, v: Math.min(10, Math.max(0, Math.ceil(st.speedFloat ?? st.speed ?? 0))), c: Math.max(0, st.temperature || 0), rev: !!reverse };
  if (mode === 'turbo') return { prog: 'turbo', s, v: 10, c: 0, rev: false };
  if (mode === 'steaming') return { prog: 'vapeur', s, v: 0, c: 120, rev: false };
  if (mode === 'roasting') return { prog: 'rissoler', s, v: 1, c: st.temperature || 130, rev: true };
  if (mode.startsWith('kneading')) return { prog: 'petrir', s, v: 4, c: 0, rev: false };
  return null;
}

/**
 * Étapes : comme dans Toque, un réglage machine sans texte est rattaché à l'étape précédente
 * qui décrit le geste. Tout réglage importé est marqué « à vérifier ».
 */
export function steps(raw) {
  const out = [];
  for (const s of [...raw].sort((a, b) => (a.order || 0) - (b.order || 0))) {
    const desc = plain(s.description), name = (s.name || '').trim();
    const ds = s.deviceSetting && Object.keys(s.deviceSetting).length ? s.deviceSetting : null;
    const text = desc || (ds ? '' : name);
    if (!ds) { if (text) out.push({ t: text }); continue; }
    const mode = String(ds.mode || '').toLowerCase();
    const settings = (ds.settings || []).length ? [...ds.settings].sort((a, b) => (a.order || 0) - (b.order || 0)) : [{}];
    settings.forEach((st, k) => {
      const label = k === 0 ? text : '';
      if (mode === 'scale') {
        if (st.weight > 0) out.push({ t: label || `Peser ${st.weight} g`, w: st.weight });
        else if (label) out.push({ t: label });
        return;
      }
      const m = machine(mode, st, ds.reverse);
      if (!m) {
        const note = mode === 'food_processor' ? `Trancheuse-râpe (${name || 'programme Smart'}) : à lancer à la main sur le robot.` : `Programme « ${mode} » non pris en charge : à faire à la main.`;
        out.push({ t: label ? `${label}\n${note}` : note, manual: mode });
        return;
      }
      const prev = out[out.length - 1];
      if (!label && prev && !prev.m && !prev.w && !prev.manual && prev.t) Object.assign(prev, { m, review: true });
      else out.push({ t: label || '', m, review: true });
    });
  }
  return out;
}

/** Fiche de l'API → recette du hub, ou null si inutilisable. */
export function convert(json, products) {
  const r = json?.data?.recipe;
  if (!r || !r.id || !(r.name || '').trim()) return null;
  const sizes = r.servingSizes || [];
  const size = sizes.find(s => s.id === r.defaultServingSizeId) || sizes[0] || {};
  const ingredients = [...(size.ingredients || [])].sort((a, b) => (a.order || 0) - (b.order || 0)).filter(i => (i.name || '').trim()).map(i => {
    const raw = [String(i.amount || '').replace(/\.0$/, ''), i.unit, i.name].filter(x => String(x || '').trim()).join(' ').trim();
    // Certaines fiches mettent la quantité dans le nom (« 3 citrons non traités ») et laissent amount vide.
    const lead = !String(i.amount || '').trim() && String(i.name).match(/^(\d+(?:[.,]\d+)?|½|¼|¾)\s*(kg|g|cl|ml|l)?\s+(.+)$/i);
    const [amount, unit, name] = lead ? [lead[1], lead[2] || i.unit, lead[3]] : [i.amount, i.unit, i.name];
    const p = matchIngredient(name, products);
    const q = p ? toBase(amount, unit, products[p].unit, products[p].each) : null;
    return q ? { p, q: Math.round(q * 100) / 100, raw } : { raw };
  });
  return {
    id: 'lidl-' + r.id, apiId: r.id, updated: r.lastUpdated || '', title: r.name.trim(),
    servings: size.amount > 0 ? size.amount : 4, minutes: r.duration || 0,
    origin: 'third_party', visibility: 'private', lidl: true,
    source: { url: '', note: 'Recette officielle Monsieur Cuisine (Lidl)' },
    deviceTypes: r.deviceTypes || [],
    ingredients, steps: steps(size.steps || []),
  };
}
