// Logique pure de la maquette (sans DOM) : testée par logic.check.js.
(function (root) {
  const DAY = 86400000;

  /**
   * Besoins d'une recette pour n parts, dans l'unité de base du produit. Les ingrédients sans
   * produit du stock (« 1 pincée de sel », herbes…) ne sont pas suivis et ne bloquent rien.
   */
  function needs(recipe, servings) {
    const k = (servings || recipe.servings) / recipe.servings;
    return recipe.ingredients.filter(i => i.p && i.q > 0).map(i => ({ p: i.p, q: Math.round(i.q * k * 100) / 100 }));
  }

  /** Faisable maintenant ? Renvoie ce qui manque (quantité à acheter). */
  function check(recipe, servings, stock) {
    const missing = [], ok = [];
    for (const n of needs(recipe, servings)) {
      const have = stock[n.p] ? stock[n.p].qty : 0;
      (have >= n.q ? ok : missing).push({ p: n.p, need: n.q, have, lack: Math.max(0, n.q - have) });
    }
    return { feasible: missing.length === 0, missing, ok };
  }

  /**
   * Recettes planifiées, dans l'ordre chronologique, face au même stock : chacune consomme ce
   * dont elle a besoin, la suivante voit ce qui reste. Renvoie le check de chaque entrée.
   */
  function allocate(entries, recipes, stock) {
    let left = JSON.parse(JSON.stringify(stock));
    const out = {};
    for (const e of [...entries].sort((a, b) => (a.day + (a.slot === 'soir' ? 1 : 0)).localeCompare(b.day + (b.slot === 'soir' ? 1 : 0)))) {
      const r = recipes.find(x => x.id === e.r);
      if (!r) continue;
      out[e.id] = check(r, e.servings, left);
      left = cook(left, r, e.servings);
    }
    return out;
  }

  /** Somme des besoins des recettes planifiées non cuisinées, avec les recettes concernées. */
  function planNeeds(plan, recipes) {
    const out = {};
    for (const e of plan) {
      if (e.done) continue;
      const r = recipes.find(x => x.id === e.r);
      if (!r) continue;
      for (const n of needs(r, e.servings)) {
        const o = out[n.p] || (out[n.p] = { q: 0, uses: [] });
        o.q += n.q;
        o.uses.push({ entry: e.id, r: r.id, q: n.q });
      }
    }
    return out;
  }

  /** Liste de courses = besoins planifiés − stock (+ ajouts manuels), arrondie au conditionnement. */
  function shopping(plan, recipes, stock, products, extras) {
    const pn = planNeeds(plan, recipes);
    const extra = {};
    for (const x of extras || []) {
      extra[x.p] = (extra[x.p] || 0) + x.q;
      const o = pn[x.p] || (pn[x.p] = { q: 0, uses: [] });
      o.uses.push({ extra: true, q: x.q });
    }
    const list = [];
    for (const p of Object.keys(pn)) {
      const need = pn[p].q, have = stock[p] ? stock[p].qty : 0;
      // Un ajout manuel s'achète en plus de ce que demande le planning.
      const lack = Math.max(0, need - have) + (extra[p] || 0);
      if (lack <= 0) continue;
      const pack = (products[p] && products[p].pack) || 1;
      list.push({ p, need, have, lack, packs: Math.ceil(lack / pack - 1e-9), uses: pn[p].uses });
    }
    return list;
  }

  /** Retire du stock ce qu'a consommé une recette (jamais sous zéro). */
  function cook(stock, recipe, servings) {
    const s = JSON.parse(JSON.stringify(stock));
    for (const n of needs(recipe, servings)) {
      if (!s[n.p]) continue;
      s[n.p].qty = Math.max(0, Math.round((s[n.p].qty - n.q) * 100) / 100);
    }
    return s;
  }

  /** Quantité lue dans un libellé de ticket : "PDT 2.5KG", "LAIT 6X1L", "OEUFS X12". */
  function qtyFromLabel(raw, unit) {
    const t = raw.toUpperCase().replace(',', '.');
    const m = t.match(/(?:(\d+)\s*X\s*)?(\d+(?:\.\d+)?)\s*(KG|G|CL|ML|L)\b/);
    if (m) {
      const n = m[1] ? +m[1] : 1, v = +m[2], u = m[3];
      const base = { KG: 1000, G: 1, L: 1000, CL: 10, ML: 1 }[u];
      const isMass = u === 'KG' || u === 'G';
      if ((unit === 'g' && isMass) || (unit === 'ml' && !isMass)) return n * v * base;
    }
    const x = t.match(/\bX\s*(\d+)\b/);
    if (x && unit === 'pc') return +x[1];
    return null;
  }

  const norm = s => s.toUpperCase().normalize('NFD').replace(/[̀-ͯ]/g, '').replace(/[^A-Z0-9 ]/g, ' ').replace(/\s+/g, ' ').trim();

  /**
   * Libellé abrégé → produit canonique. Correspondance exacte (table + corrections mémorisées) = 1,
   * sinon mots communs avec le nom/les alias.
   * shortcut: recouvrement de mots seulement, le vrai pipeline mettra un LLM en repli.
   */
  function match(raw, products, aliases) {
    const key = norm(raw.toUpperCase().replace(/,/g, '.')
      .replace(/(\d+\s*X\s*)?\d+(\.\d+)?\s*(KG|G|CL|ML|L)\b/g, ' ').replace(/\bX\s*\d+\b/g, ' '));
    if (aliases[key]) return { p: aliases[key], conf: 1, key };
    const words = key.split(' ').filter(w => w.length >= 3);
    let best = null, score = 0;
    for (const id of Object.keys(products)) {
      const pr = products[id];
      const vocab = norm([pr.name].concat(pr.tags || []).join(' ')).split(' ');
      let s = 0;
      for (const w of words) if (vocab.some(v => v.length >= 3 && (v.startsWith(w) || w.startsWith(v)))) s++;
      if (s > score) { score = s; best = id; }
    }
    if (!best) return { p: null, conf: 0, key };
    return { p: best, conf: Math.min(0.75, 0.35 + 0.2 * score), key };
  }

  /** Lignes d'un ticket prêtes à relire. */
  function parseTicket(ticket, products, aliases) {
    return ticket.lines.map((l, i) => {
      const m = match(l.raw, products, aliases);
      const pr = m.p && products[m.p];
      const each = pr ? (qtyFromLabel(l.raw, pr.unit) || pr.pack || 1) : 0;
      return { i, raw: l.raw, n: l.n || 1, price: l.price, ean: l.ean || '', p: m.p, conf: m.conf, key: m.key, add: each * (l.n || 1) };
    });
  }

  /**
   * Range un ticket relu dans le stock. Idempotent : un ticket déjà importé ne change rien.
   * `lines` : [{p, add, skip}] ; la date de péremption estimée vient de la durée de conservation du produit.
   */
  function importTicket(state, ticket, lines, now) {
    if (ticket.id in state.imported) return { state, added: 0, duplicate: true };
    const s = JSON.parse(JSON.stringify(state));
    let added = 0;
    for (const l of lines) {
      if (l.skip || !l.p || !(l.add > 0)) continue;
      s.stock = addStock(s.stock, s.products, l.p, l.add, now);
      added++;
    }
    s.imported[ticket.id] = now ?? Date.now();
    return { state: s, added, duplicate: false };
  }

  /**
   * Ajoute q au stock d'un produit (ticket ou ajout manuel). La péremption retenue est la plus proche,
   * sauf si le produit était épuisé : l'ancienne date ne concerne plus rien.
   */
  function addStock(stock, products, p, q, now) {
    const s = JSON.parse(JSON.stringify(stock));
    const cur = s[p] || (s[p] = { qty: 0, exp: null });
    const pr = products[p];
    if (pr && pr.shelf) {
      const exp = (now ?? Date.now()) + pr.shelf * DAY;
      cur.exp = cur.qty > 0 && cur.exp ? Math.min(cur.exp, exp) : exp;
    }
    cur.qty = Math.round((cur.qty + q) * 100) / 100;
    return s;
  }

  /**
   * Cartes d'ajout rapide : toutes conservées, une seule par denrée.
   * Sans `replace`, une carte existante pour la même denrée est renvoyée dans `dup` et rien ne change.
   */
  function saveCard(cards, item, now, replace) {
    const dup = (cards || []).find(c => c.p === item.p);
    if (dup && !replace) return { cards, dup };
    const rest = (cards || []).filter(c => c.p !== item.p);
    const card = { id: dup ? dup.id : item.p + '-' + now, p: item.p, q: item.q, created: now, used: now };
    return { cards: rest.concat(card), dup: null };
  }

  const useCard = (cards, id, now) => cards.map(c => c.id === id ? { ...c, used: now } : c);

  /** Pas des boutons −/+ d'une carte : 500 g ou 500 ml, une pièce pour ce qui se compte. */
  const cardStep = unit => unit === 'pc' ? 1 : 500;

  /** Change la quantité d'une carte d'un pas ; jamais sous un pas (une carte à 0 n'ajouterait rien). */
  function stepCard(cards, id, dir, unit) {
    const st = cardStep(unit);
    return cards.map(c => c.id === id ? { ...c, q: Math.max(st, dir > 0 ? Math.floor(c.q / st) * st + st : Math.ceil(c.q / st) * st - st) } : c);
  }

  /** Cartes de la plus récemment utilisée à la plus ancienne (n premières si n est donné). */
  const recentCards = (cards, n) => [...(cards || [])].sort((a, b) => b.used - a.used).slice(0, n || undefined);

  // Règles machine reprises de Toque (core/machine/Safety.kt, mesurées sur le Connect).
  // shortcut: limites du Connect ; celles du Smart restent à confirmer sur le robot.
  const TEMPS = [0, 37, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100, 105, 110, 115, 120, 125, 130];
  const PROGS = ['manuel', 'petrir', 'vapeur', 'rissoler', 'turbo'];

  /** Problèmes d'un réglage d'étape { prog, s, v, c, rev } ; liste vide = exécutable par le robot. */
  function checkMachine(m) {
    const v = [];
    if (!PROGS.includes(m.prog)) return ['Programme « ' + m.prog + ' » inconnu de Toque : à faire à la main'];
    if (m.prog === 'turbo') return v;
    if (!(m.s > 0)) v.push('Durée nulle');
    if (m.prog === 'manuel') {
      if (!(m.v >= 1 && m.v <= 10)) v.push('Vitesse hors plage (1 à 10)');
      if (!TEMPS.includes(m.c || 0)) v.push(`Température ${m.c} °C absente de la machine`);
      if (m.c > 0 && m.v > 3) v.push('En chauffe, vitesse 3 maximum');
      if (m.rev && m.v > 3) v.push('En sens inverse, vitesse 3 maximum');
      if (m.v > 6 && m.s > 15 * 60) v.push('Au-delà de la vitesse 6 : 15 min maximum');
    }
    if (m.s > 99 * 60) v.push('Durée maximale : 99 min');
    if (m.prog === 'petrir' && m.s > 120) v.push('Pétrir : 2 min maximum');
    if (m.prog === 'rissoler' && m.s > 14 * 60) v.push('Rissoler : 14 min maximum');
    return v;
  }

  /** Format lisible : 1500 g → 1,5 kg ; 6 pc → 6. */
  function fmt(q, unit) {
    const r = v => (Math.round(v * 10) / 10).toString().replace('.', ',');
    if (unit === 'g') return q >= 1000 ? r(q / 1000) + ' kg' : r(q) + ' g';
    if (unit === 'ml') return q >= 1000 ? r(q / 1000) + ' L' : q >= 100 ? r(q / 10) + ' cl' : r(q) + ' ml';
    return r(q) + (unit === 'pc' ? '' : ' ' + unit);
  }

  const api = { needs, check, planNeeds, shopping, cook, qtyFromLabel, match, parseTicket, importTicket, allocate, checkMachine, addStock, saveCard, useCard, stepCard, cardStep, recentCards, fmt, norm, DAY };
  if (typeof module !== 'undefined') module.exports = api; else root.Logic = api;
})(this);
