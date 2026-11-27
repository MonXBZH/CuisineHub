// Interface de la maquette : état dans localStorage (synchronisé entre onglets), données fictives.
(() => {
  const L = window.Logic, D = window.DEMO, DAY = L.DAY, P = D.products;
  // Recettes officielles du Smart, générées par tools/sync-lidl.mjs (absentes tant qu'on n'a pas synchronisé).
  if (window.LIDL_RECIPES) D.recipes.push(...window.LIDL_RECIPES);
  const KEY = 'gardemanger-maquette-v1';
  const ROBOT_MS = 15000; // cuisson accélérée pour la démo
  const R = id => D.recipes.find(r => r.id === id);
  const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const sod = t => { const d = new Date(t); d.setHours(0, 0, 0, 0); return d.getTime(); };
  const iso = t => new Date(t).toLocaleDateString('sv-SE');
  const dayName = d => new Date(d + 'T12:00').toLocaleDateString('fr-FR', { weekday: 'short', day: 'numeric' });
  const q = (p, n) => L.fmt(n, P[p].unit);
  const CATS = [...new Set(Object.values(P).map(p => p.cat))];
  const BASE = new Set(Object.keys(P));
  const PRESETS = { g: [250, 500, 1000, 2000, 5000], pc: [1, 2, 3, 6, 12], ml: [250, 500, 1000, 2000] };
  const UNIT_WORD = { g: 'au poids', pc: 'à la pièce', ml: 'au volume' };
  // Les denrées créées à la main (paniers de légumes…) rejoignent le catalogue.
  const syncProducts = () => { for (const k of Object.keys(P)) if (!BASE.has(k) && !(S.custom || {})[k]) delete P[k]; Object.assign(P, S.custom || {}); };

  function fresh() {
    const today = sod(Date.now()), stock = {};
    for (const [p, [qty, d]] of Object.entries(D.stock)) stock[p] = { qty, exp: d == null ? null : today + d * DAY };
    const old = D.tickets.filter(t => !t.incoming);
    return {
      stock, extras: [], got: {}, cards: [], custom: {}, aliases: { ...D.aliases }, robot: null, seq: 1,
      plan: D.plan.map((e, i) => ({ id: 'p' + i, day: iso(today + e.d * DAY), slot: e.slot, r: e.r, servings: e.servings, done: false })),
      tickets: old.map(t => ({ ...t, received: today + t.date * DAY })),
      imported: Object.fromEntries(old.map(t => [t.id, today + t.date * DAY])),
    };
  }
  const load = () => { let s; try { s = JSON.parse(localStorage.getItem(KEY)) || fresh(); } catch { s = fresh(); } s.cards = s.cards || []; return s; };
  let S = load();
  syncProducts();
  const save = () => { syncProducts(); localStorage.setItem(KEY, JSON.stringify(S)); render(); };
  // Temps réel entre l'écran de la cuisine et un téléphone : chaque onglet relit l'état modifié par l'autre.
  window.addEventListener('storage', e => { if (e.key === KEY) { S = load(); syncProducts(); render(); } });

  let M = null;            // fenêtre ouverte
  const ui = { cat: 'Tout', empty: false, sq: '', rf: 'toutes', rq: '', hl: null };
  let toastT = null;

  const status = (r, n) => L.check(r, n || r.servings, S.stock);
  const route = () => (location.hash.slice(1) || 'maintenant').split('/');
  const upcoming = () => S.plan.filter(e => !e.done && e.day >= iso(Date.now()));
  const shoppingList = () => L.shopping(upcoming(), D.recipes, S.stock, P, S.extras);
  const pendingTickets = () => S.tickets.filter(t => !(t.id in S.imported));

  function expTag(exp) {
    if (!exp) return '';
    const d = Math.round((sod(exp) - sod(Date.now())) / DAY);
    const txt = d < 0 ? 'périmé' : d === 0 ? "à finir aujourd'hui" : d === 1 ? 'à finir demain' : `${d} j`;
    return `<span class="tag ${d <= 1 ? 'bad' : d <= 4 ? 'warn' : ''}">${txt}</span>`;
  }
  const untracked = r => r.ingredients.filter(i => !i.p).length;
  const tracked = r => r.ingredients.some(i => i.p);
  const issues = r => r.steps.reduce((n, s) => n + (s.m ? L.checkMachine(s.m).length : 0), 0);
  // r : la recette, pour signaler qu'une partie des ingrédients n'est pas suivie en stock.
  function stTag(c, short, r) {
    const u = r ? untracked(r) : 0;
    if (c.feasible && u) return `<span class="tag warn">${short ? 'Probable' : `Probable · ${u} à vérifier`}</span>`;
    if (c.feasible) return `<span class="tag ok">${short ? 'Prêt' : 'Faisable maintenant'}</span>`;
    return `<span class="tag ${c.missing.length <= 2 ? 'warn' : 'bad'}">Il manque ${c.missing.length}</span>`;
  }
  const missTxt = c => c.missing.map(m => `${esc(P[m.p].name)} (${q(m.p, m.lack)})`).join(', ');
  // Carte : −/+ changent seulement la quantité mémorisée (pas : 500 g, 500 ml ou 1 pièce) ; seul « Ajouter » touche au stock.
  const cardBtn = (c, extra) => `<div class="card qcard ${M && M.hl === c.id ? 'hl' : ''}" id="card-${c.id}">
      <div class="qadd"><div class="t">${q(c.p, c.q)}</div><div class="s">${esc(P[c.p].name)}</div>${extra || ''}</div>
      <div class="qctl"><button class="btn" data-act="cstep" data-id="${c.id}" data-d="-1" aria-label="Moins ${q(c.p, L.cardStep(P[c.p].unit))}" ${c.q <= L.cardStep(P[c.p].unit) ? 'disabled' : ''}>−</button>
        <button class="btn" data-act="cstep" data-id="${c.id}" data-d="1" aria-label="Plus ${q(c.p, L.cardStep(P[c.p].unit))}">+</button></div>
      <button class="btn primary" data-act="use" data-id="${c.id}" style="min-height:52px">Ajouter</button></div>`;
  const ago = t => { const d = Math.round((sod(Date.now()) - sod(t)) / DAY); return d <= 0 ? "aujourd'hui" : d === 1 ? 'hier' : `il y a ${d} j`; };
  const rcard = (r, c) => `<button class="card" data-act="open" data-id="${r.id}">
      <div class="t">${esc(r.title)}</div>
      <div class="s">${r.minutes} min · ${r.servings} parts${untracked(r) ? ` · ${untracked(r)} ingr. non suivis` : ''}</div>
      <div class="row" style="margin-top:8px">${stTag(c, false, r)}${r.lidl ? '<span class="tag">Lidl</span>' : ''}${issues(r) ? '<span class="tag warn">Réglage à vérifier</span>' : ''}</div>
      ${c.feasible ? '' : `<div class="s">${missTxt(c)}</div>`}</button>`;

  // ---------- vues ----------
  function vNow() {
    // Une recette dont aucun ingrédient n'est suivi en stock ne dit rien de « faisable » : on l'écarte.
    const all = D.recipes.filter(tracked).map(r => ({ r, c: status(r) })).sort((a, b) => untracked(a.r) - untracked(b.r));
    const ok = all.filter(x => x.c.feasible && !untracked(x.r)), maybe = all.filter(x => x.c.feasible && untracked(x.r));
    const near = all.filter(x => !x.c.feasible && x.c.missing.length <= 2);
    const more = (list, f) => list.length > 6 ? `<a class="btn ghost" href="#recettes" data-rf="${f}" style="display:grid;place-items:center;text-decoration:none">+ ${list.length - 6} autres</a>` : '';
    const todays = S.plan.filter(e => e.day === iso(Date.now()));
    const soon = Object.entries(S.stock).filter(([, s]) => s.qty > 0 && s.exp && sod(s.exp) - sod(Date.now()) <= 3 * DAY).sort((a, b) => a[1].exp - b[1].exp);
    const pend = pendingTickets();
    const cards = L.recentCards(S.cards, 6).filter(c => P[c.p]);
    return `<div class="row" style="margin-bottom:10px"><h3 style="margin:0;flex:1">Ajout rapide</h3>
      <button class="btn ghost" data-act="cards" style="min-height:48px">Toutes les cartes (${(S.cards || []).length})</button></div>
    <div class="quick"><button class="btn primary" data-act="add">＋ Ajouter<br>à la main</button>
      ${cards.map(c => cardBtn(c)).join('')}
      ${cards.length ? '' : '<div class="empty" style="align-self:center;grid-column:span 3">Chaque ajout manuel crée une carte réutilisable ici.</div>'}</div>
    ${pend.length ? `<div class="banner">🧾 Ticket Leclerc du ${new Date(pend[0].received).toLocaleDateString('fr-FR')} à relire avant de remplir le stock <a class="btn primary" href="#tickets" style="display:grid;place-items:center;text-decoration:none">Relire</a></div>` : ''}
    <div class="cols"><div>
      <h2>Faisables maintenant (${ok.length})</h2>
      <div class="grid">${ok.slice(0, 6).map(x => rcard(x.r, x.c)).join('') || '<div class="empty">Aucune recette complète avec le stock actuel.</div>'}${more(ok, 'faisables')}</div>
      ${maybe.length ? `<h3>Probablement faisables (ingrédients non suivis à vérifier)</h3>
      <div class="grid">${maybe.slice(0, 6).map(x => rcard(x.r, x.c)).join('')}${more(maybe, 'probables')}</div>` : ''}
      <h3>Il manque un ou deux ingrédients</h3>
      <div class="grid">${near.slice(0, 6).map(x => rcard(x.r, x.c)).join('') || '<div class="empty">Rien.</div>'}${more(near, 'presque')}</div>
    </div><div>
      <h2>Aujourd'hui</h2>
      ${todays.map(e => { const r = R(e.r), c = status(r, e.servings); return `<button class="card" data-act="open" data-id="${r.id}" data-plan="${e.id}" style="margin-bottom:10px">
        <div class="s">${e.slot === 'midi' ? 'Midi' : 'Soir'} · ${e.servings} parts</div><div class="t">${esc(r.title)}</div>
        <div class="row" style="margin-top:8px">${e.done ? '<span class="tag">Cuisiné</span>' : stTag(c, false, r)}</div></button>`; }).join('') || '<div class="empty">Rien de prévu. <a href="#planning" style="color:var(--accent)">Planifier</a></div>'}
      <h3>À consommer vite</h3>
      ${soon.map(([p, s]) => { const uses = D.recipes.filter(r => r.ingredients.some(i => i.p === p));
        return `<div class="card" style="margin-bottom:10px"><div class="row"><span class="t" style="font-size:18px">${esc(P[p].name)}</span> ${q(p, s.qty)} ${expTag(s.exp)}</div>
        <div class="s">${uses.map(r => `<a href="#" data-act="open" data-id="${r.id}" style="color:var(--accent)">${esc(r.title)}</a>`).join(' · ') || 'Aucune recette'}</div></div>`; }).join('') || '<div class="empty">Rien ne presse.</div>'}
    </div></div>`;
  }

  function vStock() {
    const s = L.norm(ui.sq);
    const items = Object.keys(P).filter(p => (ui.cat === 'Tout' || P[p].cat === ui.cat) && (ui.empty || S.stock[p].qty > 0) && (!s || L.norm(P[p].name).includes(s)));
    return `<div class="row" style="margin-bottom:14px"><h2 style="margin:0;flex:1">Stock</h2>
      <button class="btn" data-act="cards">Toutes les cartes</button><button class="btn primary" data-act="add">＋ Ajouter à la main</button></div>
    <div class="row" style="margin-bottom:12px"><input type="search" id="sq" placeholder="Chercher un produit" value="${esc(ui.sq)}">
      <button class="chip ${ui.empty ? 'on' : ''}" data-act="empty">Afficher les épuisés</button></div>
    <div class="chips">${['Tout', ...CATS].map(c => `<button class="chip ${ui.cat === c ? 'on' : ''}" data-act="cat" data-v="${esc(c)}">${esc(c)}</button>`).join('')}</div>
    <div class="grid stock">${items.map(p => { const st = S.stock[p]; return `<div class="card ${st.qty ? '' : 'zero'}">
        <div class="row" style="justify-content:space-between"><span class="t" style="font-size:18px">${esc(P[p].name)}</span>${st.qty ? expTag(st.exp) : '<span class="tag">épuisé</span>'}</div>
        <div class="q">${q(p, st.qty)}</div>
        <div class="ctl"><button class="btn" data-act="inc" data-p="${p}" data-d="-1" aria-label="Moins">−</button><button class="btn" data-act="inc" data-p="${p}" data-d="1" aria-label="Plus">+</button></div></div>`; }).join('') || '<div class="empty">Aucun produit.</div>'}</div>`;
  }

  function vRecipes() {
    const terms = ui.rq.split(',').map(t => L.norm(t)).filter(Boolean);
    const list = D.recipes.map(r => ({ r, c: status(r) })).filter(({ r, c }) =>
      ({ toutes: true, faisables: c.feasible && !untracked(r), probables: c.feasible && tracked(r) && !!untracked(r), presque: !c.feasible && c.missing.length <= 2, lidl: !!r.lidl, miennes: !r.lidl }[ui.rf]) &&
      terms.every(t => L.norm(r.title).includes(t) || r.ingredients.some(i => L.norm(i.p ? P[i.p].name : i.raw).includes(t))));
    const sync = window.LIDL_SYNC;
    return `<div class="row" style="margin-bottom:12px"><h2 style="margin:0;flex:1">Recettes</h2>
      <span class="s" style="color:var(--dim);margin:0">${sync ? `Lidl : ${D.recipes.filter(r => r.lidl).length} / ${sync.total} recettes Smart · synchro du ${new Date(sync.at).toLocaleDateString('fr-FR')}` : 'Recettes Lidl : pas encore synchronisées'}</span>
      <button class="btn" disabled title="Sur le Pi : chaque nuit. Ici : node tools/sync-lidl.mjs">Synchroniser Lidl</button>
      <button class="btn" disabled title="Étape suivante du projet">Importer depuis Marmiton (à venir)</button></div>
    <div class="row" style="margin-bottom:12px"><input type="search" id="rq" placeholder="Titre ou ingrédients : « poulet, curry »" value="${esc(ui.rq)}"></div>
    <div class="chips">${[['toutes', 'Toutes'], ['faisables', 'Faisables maintenant'], ['probables', 'Probables'], ['presque', 'Il manque 1 ou 2'], ['miennes', 'Mes recettes'], ['lidl', 'Lidl Monsieur Cuisine']].map(([k, t]) => `<button class="chip ${ui.rf === k ? 'on' : ''}" data-act="rf" data-v="${k}">${t}</button>`).join('')}</div>
    <div class="grid">${list.map(x => rcard(x.r, x.c)).join('') || '<div class="empty">Aucune recette.</div>'}</div>`;
  }

  function vPlanning() {
    const days = [...Array(7)].map((_, i) => iso(sod(Date.now()) + i * DAY));
    const al = L.allocate(upcoming(), D.recipes, S.stock);
    const cell = (d, slot) => `<div class="slot">${S.plan.filter(e => e.day === d && e.slot === slot).map(e => {
      const r = R(e.r), c = al[e.id] || status(r, e.servings);
      return `<button class="card ${e.done ? 'done' : ''}" data-act="open" data-id="${r.id}" data-plan="${e.id}"><div class="t">${esc(r.title)}</div>
        <div class="s">${e.servings} parts</div><div style="margin-top:6px">${e.done ? '<span class="tag">Cuisiné</span>' : stTag(c, true, r)}</div></button>`; }).join('')}
      <button class="add" data-act="plan" data-day="${d}" data-slot="${slot}" aria-label="Ajouter une recette">+</button></div>`;
    const n = shoppingList().length;
    return `<div class="row" style="margin-bottom:14px"><h2 style="margin:0;flex:1">Planning de la semaine</h2>
      <a class="btn primary" href="#courses" style="display:grid;place-items:center;text-decoration:none">${n} article${n > 1 ? 's' : ''} à acheter</a></div>
    <div class="week"><div></div>${days.map((d, i) => `<div class="hd ${i ? '' : 'today'}">${i ? dayName(d) : "Aujourd'hui"}</div>`).join('')}
      <div class="lbl">Midi</div>${days.map(d => cell(d, 'midi')).join('')}
      <div class="lbl">Soir</div>${days.map(d => cell(d, 'soir')).join('')}</div>`;
  }

  function vCourses(tab) {
    tab = tab || 'liste';
    const tabs = `<div class="tabs">${[['liste', 'À acheter'], ['planifiees', 'Recettes planifiées'], ['liens', 'Ingrédients ↔ recettes']].map(([k, t]) => `<a href="#courses/${k}" class="${tab === k ? 'on' : ''}">${t}</a>`).join('')}</div>`;
    const list = shoppingList();
    const entry = id => S.plan.find(e => e.id === id);
    if (tab === 'liste') {
      const left = list.filter(x => !S.got[x.p]).length;
      return `<h2>Liste de courses</h2>${tabs}
      <div class="row" style="margin-bottom:14px"><select id="xp" aria-label="Produit">${Object.keys(P).map(p => `<option value="${p}">${esc(P[p].name)}</option>`).join('')}</select>
        <button class="btn" data-act="extra">Ajouter un paquet</button><span class="s" style="margin-left:auto;color:var(--dim)">${left} restant${left > 1 ? 's' : ''} · le ticket Leclerc remplira le stock</span></div>
      ${CATS.map(cat => { const its = list.filter(x => P[x.p].cat === cat); if (!its.length) return '';
        return `<h3>${esc(cat)}</h3>${its.map(x => { const pk = P[x.p].pack;
          const why = x.uses.map(u => u.extra ? 'ajout manuel' : esc(R(u.r).title) + ' · ' + dayName(entry(u.entry).day)).join(' · ');
          return `<div class="shop ${S.got[x.p] ? 'got' : ''}" data-act="got" data-p="${x.p}"><span class="box">${S.got[x.p] ? '✓' : ''}</span>
            <div><div class="nm">${esc(P[x.p].name)}</div><div class="why">${why}</div></div>
            <div class="qty"><div>${q(x.p, x.lack)}</div><div class="why">${x.packs} × ${q(x.p, pk)}</div></div>
            ${x.uses.some(u => u.extra) ? `<button class="btn ghost round" data-act="unextra" data-p="${x.p}" aria-label="Retirer l'ajout manuel">×</button>` : ''}</div>`; }).join('')}`; }).join('') || '<div class="empty">Tout est en stock pour les recettes prévues.</div>'}`;
    }
    const ents = upcoming().sort((a, b) => (a.day + a.slot).localeCompare(b.day + b.slot));
    // Chaque recette voit le stock laissé par celles qui la précèdent : c'est le calcul de « À acheter ».
    const al = L.allocate(ents, D.recipes, S.stock);
    if (tab === 'planifiees') return `<h2>Liste de courses</h2>${tabs}
      ${ents.length ? `<div class="banner"><span>${list.length ? `Pour tenir tout le planning, il manque <b>${list.length} article${list.length > 1 ? 's' : ''}</b> : ils sont déjà dans « À acheter ».` : 'Tout le planning est couvert par le stock.'}</span>
        <a class="btn primary" href="#courses/liste" style="display:grid;place-items:center;text-decoration:none">Voir la liste</a></div>
        <p class="s" style="color:var(--dim)">Dans l'ordre des jours : chaque recette compte avec ce que les précédentes auront utilisé.</p>` : ''}
      ${ents.map(e => { const r = R(e.r), c = al[e.id];
      return `<div class="card" style="margin-bottom:12px"><div class="row"><span class="s" style="margin:0">${dayName(e.day)} · ${e.slot}</span>
        <button class="btn ghost" data-act="open" data-id="${r.id}" data-plan="${e.id}" style="min-height:44px;padding:0 10px" aria-label="Ouvrir"><span class="t">${esc(r.title)}</span></button> ${e.servings} parts ${stTag(c, false, r)}</div>
        <div class="s">${L.needs(r, e.servings).map(n => { const m = c.missing.find(x => x.p === n.p);
          return `<span style="color:${m ? 'var(--bad)' : 'var(--ok)'}">${m ? '✗' : '✓'} ${esc(P[n.p].name)} ${q(n.p, n.q)}</span>`; }).join(' · ')}</div></div>`; }).join('') || '<div class="empty">Aucune recette planifiée.</div>'}`;

    const need = L.planNeeds(ents, D.recipes), ps = Object.keys(need);
    const lack = Object.fromEntries(list.map(x => [x.p, x.lack]));
    const hl = ui.hl || {};
    return `<h2>Liste de courses</h2>${tabs}<p class="s" style="color:var(--dim)">Touchez un ingrédient ou une recette pour surligner ses liens.</p>
    <div class="matrix"><table><tr><th>Ingrédient</th>${ents.map(e => `<th data-act="hl" data-e="${e.id}" class="${hl.e === e.id ? 'hl' : ''}">${esc(R(e.r).title)}<div class="why">${dayName(e.day)}</div></th>`).join('')}<th>Total</th><th>Stock</th><th>À acheter</th></tr>
    ${ps.map(p => `<tr><td data-act="hl" data-p="${p}" class="${hl.p === p ? 'hl' : ''}" style="cursor:pointer">${esc(P[p].name)}</td>${ents.map(e => { const u = need[p].uses.find(x => x.entry === e.id);
      return `<td class="${hl.p === p || hl.e === e.id ? (u ? 'hl' : '') : ''}">${u ? q(p, u.q) : ''}</td>`; }).join('')}
      <td>${q(p, need[p].q)}</td><td>${q(p, S.stock[p].qty)}</td><td class="${lack[p] ? 'lack' : ''}">${lack[p] ? q(p, lack[p]) : '✓'}</td></tr>`).join('')}</table></div>`;
  }

  function vTickets() {
    const ts = [...S.tickets].sort((a, b) => b.received - a.received);
    return `<div class="row" style="margin-bottom:14px"><h2 style="margin:0;flex:1">Tickets de caisse</h2>
      <button class="btn primary" data-act="arrive">Simuler l'arrivée du ticket du jour</button></div>
    <p class="s" style="color:var(--dim)">Sur le vrai système, l'appli Android dépose ici le ticket (notification Leclerc ou partage). Chaque ticket n'est importé qu'une fois.</p>
    ${ts.map(t => `<button class="card" data-act="ticket" data-id="${t.id}" style="margin-bottom:10px"><div class="row">
      <span class="t">${esc(t.store)} · ${new Date(t.received).toLocaleDateString('fr-FR', { weekday: 'long', day: 'numeric', month: 'long' })}</span>
      <span class="s" style="margin:0">${t.lines.length} lignes · ${t.total.toFixed(2).replace('.', ',')} €</span>
      <span style="margin-left:auto">${t.id in S.imported ? `<span class="tag ok">Rangé dans le stock</span>` : '<span class="tag warn">À relire</span>'}</span></div></button>`).join('')}`;
  }

  // ---------- fenêtres ----------
  function mRecipe() {
    const r = R(M.id), n = M.servings, c = L.check(r, n, S.stock), rb = S.robot && S.robot.r === r.id ? S.robot : null;
    const cur = rb ? Math.min(r.steps.length - 1, Math.floor((Date.now() - rb.start) / ROBOT_MS * r.steps.length)) : -1;
    M.step = cur;
    const PROG = { petrir: 'Pétrir', vapeur: 'Vapeur', rissoler: 'Rissoler', turbo: 'Turbo' };
    const dur = s => s >= 60 ? String(Math.round(s / 6) / 10).replace('.', ',') + ' min' : s + ' s';
    const dim = t => `<span style="background:var(--panel2);color:var(--dim)">${t}</span>`;
    const mach = s => { const m = s.m;
      if (s.w) return `<div class="mach"><span>Balance ${s.w} g</span></div>`;
      if (!m) return `<div class="mach">${dim(s.manual ? 'à faire à la main' : 'geste manuel')}</div>`;
      const bad = L.checkMachine(m);
      return `<div class="mach">${PROG[m.prog] ? `<span>${PROG[m.prog]}</span>` : ''}<span>${dur(m.s)}</span>${m.prog === 'manuel' && m.c ? `<span>${m.c} °C</span>` : ''}${m.prog === 'manuel' ? `<span>vitesse ${m.v}</span>` : ''}${m.rev && m.prog === 'manuel' ? '<span>inverse</span>' : ''}${s.review ? dim('réglage importé') : ''}${bad.map(b => `<span style="background:#4a2222;color:var(--bad)">${esc(b)}</span>`).join('')}</div>`; };
    const nbad = issues(r);
    const send = S.robot ? (rb ? '' : '<button class="btn" disabled>Robot occupé</button>')
      : `<button class="btn primary" data-act="send">${(!c.feasible || nbad) && M.confirm ? [!c.feasible && `Il manque ${c.missing.length} ingrédient${c.missing.length > 1 ? 's' : ''}`, nbad && `${nbad} réglage${nbad > 1 ? 's' : ''} hors règles du Connect`].filter(Boolean).join(', ') + ' : envoyer quand même ?' : 'Envoyer au robot'}</button>`;
    return `<div class="modal" data-act="close-bg"><div class="box">
      <div class="top"><h2>${esc(r.title)}</h2><button class="btn round ghost" data-act="close" aria-label="Fermer">×</button></div>
      <div class="row" style="margin-bottom:14px">
        <span class="tag">${r.origin === 'own' ? 'Ma recette' : r.lidl ? 'Lidl · Monsieur Cuisine' : esc(r.source.note)}</span><span class="tag">${r.visibility === 'public' ? 'Publique' : 'Privée'}</span>
        <span class="tag">${r.minutes} min</span>${stTag(c, false, r)}
        <span style="margin-left:auto" class="row"><button class="btn round" data-act="srv" data-d="-1" aria-label="Moins de parts">−</button>
        <b style="min-width:90px;text-align:center">${n} parts</b><button class="btn round" data-act="srv" data-d="1" aria-label="Plus de parts">+</button></span></div>
      ${rb ? `<div class="card" style="margin-bottom:14px"><div class="row" style="margin-bottom:8px"><b>Sur le robot · étape ${cur + 1}/${r.steps.length}</b>
        <span style="margin-left:auto" class="row"><button class="btn" data-act="skip">Terminer maintenant (démo)</button><button class="btn" data-act="abort">Annuler l'envoi</button></span></div>
        <div class="progress"><i id="pg" style="width:${Math.min(100, (Date.now() - rb.start) / ROBOT_MS * 100)}%"></i></div>
        <div class="s">À la fin, les ingrédients sont retirés du stock automatiquement.</div></div>` : ''}
      <div class="cols"><div><h3 style="margin-top:0">Étapes</h3>${r.steps.map((s, i) => `<div class="step ${i === cur ? 'cur' : ''}"><span class="n">${i + 1}</span><div>${esc(s.t)}${mach(s)}</div></div>`).join('')}</div>
      <div><h3 style="margin-top:0">Ingrédients</h3>${r.ingredients.map(i => { if (!i.p || !(i.q > 0))
          return `<div class="ing"><span>${esc(i.raw)}${n !== r.servings ? ` <span class="s">(pour ${r.servings} parts)</span>` : ''}</span><span class="st" style="color:var(--dim)">non suivi</span></div>`;
        const need = Math.round(i.q * n / r.servings * 100) / 100, m = c.missing.find(y => y.p === i.p);
        return `<div class="ing"><span>${esc(P[i.p].name)} · ${q(i.p, need)}${i.raw ? `<div class="s">${esc(i.raw)}</div>` : ''}</span><span class="st" style="color:${m ? 'var(--bad)' : 'var(--ok)'}">${m ? 'manque ' + q(i.p, m.lack) : '✓'}</span></div>`; }).join('')}</div></div>
      <div class="actions">${send}
        ${c.feasible ? '' : '<button class="btn" data-act="tolist">Ajouter les manquants aux courses</button>'}
        <button class="btn" data-act="plan" data-r="${r.id}">Planifier</button>
        ${rb ? '' : '<button class="btn ghost" data-act="cooked">Cuisiné sans le robot</button>'}
        ${M.planId ? '<button class="btn ghost" data-act="unplan">Retirer du planning</button>' : ''}</div></div></div>`;
  }

  function mPlan() {
    if (!M.r) return `<div class="modal" data-act="close-bg"><div class="box">
      <div class="top"><h2>${dayName(M.day)} · ${M.slot}</h2><button class="btn round ghost" data-act="close" aria-label="Fermer">×</button></div>
      <div class="grid">${D.recipes.map(r => rcard(r, status(r)).replace('data-act="open"', 'data-act="pick"')).join('')}</div></div></div>`;
    const days = [...Array(7)].map((_, i) => iso(sod(Date.now()) + i * DAY));
    return `<div class="modal" data-act="close-bg"><div class="box small">
      <div class="top"><h2>Planifier : ${esc(R(M.r).title)}</h2><button class="btn round ghost" data-act="close" aria-label="Fermer">×</button></div>
      <div style="display:grid;grid-template-columns:1fr 1fr 1fr;gap:8px">${days.map((d, i) => `<b style="align-self:center">${i ? dayName(d) : "Aujourd'hui"}</b>
        <button class="btn" data-act="when" data-day="${d}" data-slot="midi">Midi</button><button class="btn" data-act="when" data-day="${d}" data-slot="soir">Soir</button>`).join('')}</div></div></div>`;
  }

  function mTicket() {
    const t = S.tickets.find(x => x.id === M.id), done = t.id in S.imported;
    const low = l => l.conf < 0.8;
    const lines = [...M.lines].sort((a, b) => low(b) - low(a));
    const todo = M.lines.filter(l => low(l) && !l.ok).length;
    return `<div class="modal" data-act="close-bg"><div class="box">
      <div class="top"><h2>Ticket ${esc(t.store)} du ${new Date(t.received).toLocaleDateString('fr-FR')}</h2><button class="btn round ghost" data-act="close" aria-label="Fermer">×</button></div>
      ${done ? `<div class="banner">Ticket déjà rangé dans le stock le ${new Date(S.imported[t.id]).toLocaleDateString('fr-FR')} : il ne sera pas importé une deuxième fois.</div>`
        : `<p class="s" style="color:var(--dim)">${todo ? `${todo} ligne${todo > 1 ? 's' : ''} à vérifier (bord orange) : choisissez le produit ou « ignorer », puis OK. Vos corrections sont retenues pour les prochains tickets.` : 'Tout est vérifié.'}</p>`}
      <div class="tline" style="background:none;border:0;color:var(--dim);font-size:15px"><span>Libellé du ticket</span><span>Produit</span><span>Quantité ajoutée</span><span>Sûreté</span><span></span></div>
      ${lines.map(l => `<div class="tline ${low(l) ? 'low' : ''} ${l.ok ? 'okd' : ''}"><div><div class="raw">${esc(l.raw)}</div><div class="why">${l.n > 1 ? l.n + ' × ' : ''}${(l.price || 0).toFixed(2).replace('.', ',')} €${l.ean ? ' · EAN ' + esc(l.ean) : ''}</div></div>
        <select data-line="${l.i}" ${done ? 'disabled' : ''} aria-label="Produit"><option value="">— ignorer (non alimentaire)</option>${Object.keys(P).map(p => `<option value="${p}" ${l.p === p ? 'selected' : ''}>${esc(P[p].name)}</option>`).join('')}</select>
        <span class="row" style="gap:6px;flex-wrap:nowrap">${l.p ? `<input type="number" min="0" data-qty="${l.i}" value="${l.add}" ${done ? 'disabled' : ''} aria-label="Quantité"> ${P[l.p].unit}` : '—'}</span>
        <span class="tag ${l.conf >= 1 ? 'ok' : l.conf >= 0.5 ? 'warn' : 'bad'}">${Math.round(l.conf * 100)} %</span>
        ${low(l) && !done ? `<button class="btn ${l.ok ? 'ok' : ''}" data-act="lok" data-i="${l.i}">OK</button>` : '<span></span>'}</div>`).join('')}
      ${done ? '' : `<div class="actions"><button class="btn primary" data-act="import" ${todo ? 'disabled' : ''}>Ranger dans le stock</button></div>`}</div></div>`;
  }

  function mAdd() {
    const close = '<button class="btn round ghost" data-act="close" aria-label="Fermer">×</button>';
    if (!M.p) {
      const t = L.norm(M.q);
      const found = Object.keys(P).filter(p => !t || L.norm(P[p].name).includes(t))
        .sort((a, b) => (P[b].cat === 'Fruits et légumes') - (P[a].cat === 'Fruits et légumes') || P[a].name.localeCompare(P[b].name));
      const exact = Object.values(P).some(p => L.norm(p.name) === t);
      return `<div class="modal" data-act="close-bg"><div class="box">
        <div class="top"><h2>Ajouter une denrée</h2>${close}</div>
        <div class="row" style="margin-bottom:14px"><input type="search" id="aq" placeholder="Quelle denrée ? (ex. pomme de terre)" value="${esc(M.q)}"></div>
        ${t && !exact ? `<div class="card" style="margin-bottom:14px"><div class="row"><b>Nouvelle denrée : « ${esc(M.q.trim())} »</b>
          ${['g', 'pc', 'ml'].map(u => `<button class="chip ${M.nu === u ? 'on' : ''}" data-act="nu" data-v="${u}">${UNIT_WORD[u]}</button>`).join('')}
          <select id="nc" aria-label="Rayon">${CATS.map(c => `<option ${M.nc === c ? 'selected' : ''}>${esc(c)}</option>`).join('')}</select>
          <button class="btn primary" data-act="create">Créer</button></div></div>` : ''}
        <div class="grid">${found.map(p => `<button class="card" data-act="addp" data-p="${p}"><div class="t" style="font-size:18px">${esc(P[p].name)}</div>
          <div class="s">En stock : ${q(p, S.stock[p] ? S.stock[p].qty : 0)}</div></button>`).join('')}</div></div></div>`;
    }
    const u = P[M.p].unit;
    return `<div class="modal" data-act="close-bg"><div class="box small">
      <div class="top"><h2>${esc(P[M.p].name)}</h2>${close}</div>
      <div class="row" style="justify-content:center;gap:18px;margin:10px 0 18px">
        <button class="btn round" data-act="aqty" data-d="-1" aria-label="Moins">−</button>
        <b style="font-size:40px;min-width:200px;text-align:center">${q(M.p, M.qty)}</b>
        <button class="btn round" data-act="aqty" data-d="1" aria-label="Plus">+</button></div>
      <div class="chips" style="justify-content:center">${PRESETS[u].map(v => `<button class="chip ${M.qty === v ? 'on' : ''}" data-act="aset" data-v="${v}">${q(M.p, v)}</button>`).join('')}</div>
      <div class="actions"><button class="btn ghost" data-act="add">Changer de denrée</button>
        <button class="btn primary" data-act="addgo" style="margin-left:auto" ${M.qty > 0 ? '' : 'disabled'}>Ajouter ${q(M.p, M.qty)} au stock</button></div></div></div>`;
  }
  function addToStock(p, qty, cards) {
    const before = { stock: S.stock, cards: S.cards };
    S.stock = L.addStock(S.stock, P, p, qty, sod(Date.now()));
    S.cards = cards; M = null; save();
    toast(`+ ${q(p, qty)} ${P[p].name}`, 'Annuler', () => { S.stock = before.stock; S.cards = before.cards; save(); });
  }
  function mDup() {
    const old = S.cards.find(c => c.id === M.dup);
    return `<div class="modal" data-act="close-bg"><div class="box small">
      <div class="top"><h2>Carte déjà existante</h2><button class="btn round ghost" data-act="close" aria-label="Fermer">×</button></div>
      <p>Il existe déjà une carte pour <b>${esc(P[M.p].name)}</b>. Une seule carte par denrée :</p>
      <div style="display:grid;grid-template-columns:1fr 1fr;gap:12px">
        <div class="card"><div class="s">Carte existante · utilisée ${ago(old.used)}</div><div class="t">+ ${q(old.p, old.q)}</div></div>
        <div class="card" style="border-color:var(--accent)"><div class="s">Nouvelle</div><div class="t">+ ${q(M.p, M.qty)}</div></div></div>
      <div class="actions"><button class="btn" data-act="dupcancel">Annuler et voir la carte existante</button>
        <button class="btn primary" data-act="dupreplace" style="margin-left:auto">Remplacer et ajouter ${q(M.p, M.qty)}</button></div>
      <p class="s" style="color:var(--dim)">« Annuler » n'ajoute rien au stock.</p></div></div>`;
  }
  function mCards() {
    const t = L.norm(M.q || '');
    const all = L.recentCards(S.cards).filter(c => P[c.p] && (!t || L.norm(P[c.p].name).includes(t)));
    return `<div class="modal" data-act="close-bg"><div class="box">
      <div class="top"><h2>Toutes les cartes (${S.cards.length})</h2><button class="btn round ghost" data-act="close" aria-label="Fermer">×</button></div>
      <div class="row" style="margin-bottom:14px"><input type="search" id="cq" placeholder="Chercher une carte" value="${esc(M.q || '')}"></div>
      <p class="s" style="color:var(--dim)">De la plus récemment utilisée à la plus ancienne. − et + règlent la quantité de la carte, « Ajouter » la met dans le stock.</p>
      <div class="grid">${all.map(c => cardBtn(c, `<div class="s">utilisée ${ago(c.used)}</div>`)).join('') || '<div class="empty">Aucune carte.</div>'}</div></div></div>`;
  }

  // ---------- rendu ----------
  function render() {
    const [view, sub] = route();
    const act = document.activeElement, fid = act && act.id, pos = act && act.selectionStart;
    const nshop = shoppingList().filter(x => !S.got[x.p]).length, nt = pendingTickets().length;
    document.getElementById('nav').innerHTML = [['maintenant', '🍳', 'Maintenant'], ['stock', '🧺', 'Stock'], ['recettes', '📖', 'Recettes'], ['planning', '📅', 'Planning'], ['courses', '🛒', 'Courses', nshop], ['tickets', '🧾', 'Tickets', nt]]
      .map(([k, ic, t, b]) => `<a href="#${k}" class="${view === k ? 'on' : ''}"><span class="ic" aria-hidden="true">${ic}</span>${t}${b ? `<span class="badge">${b}</span>` : ''}</a>`).join('') +
      '<a href="#" data-act="reset" class="reset" style="margin-top:auto;min-height:56px;font-size:13px">↺ Réinit. démo</a>';
    const V = { maintenant: vNow, stock: vStock, recettes: vRecipes, planning: vPlanning, courses: vCourses, tickets: vTickets }[view] || vNow;
    document.getElementById('main').innerHTML = V(sub);
    if (M && M.type === 'recipe' && !R(M.id)) M = null;
    document.getElementById('layer').innerHTML = !M ? '' : M.type === 'recipe' ? mRecipe() : M.type === 'plan' ? mPlan() : M.type === 'add' ? mAdd() : M.type === 'dup' ? mDup() : M.type === 'cards' ? mCards() : mTicket();
    tick();
    if (fid) { const el = document.getElementById(fid); if (el) { el.focus(); if (pos != null && el.setSelectionRange) el.setSelectionRange(pos, pos); } }
  }

  function tick() {
    const now = new Date();
    document.getElementById('clock').textContent = now.toLocaleDateString('fr-FR', { weekday: 'short', day: 'numeric', month: 'short' }) + ' · ' + now.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
    const pill = document.getElementById('robot');
    if (!S.robot) { pill.className = 'pill'; pill.innerHTML = '<span class="dot"></span>Robot prêt (démo)'; return; }
    const pct = (Date.now() - S.robot.start) / ROBOT_MS;
    if (pct >= 1) return finishRobot();
    const r = R(S.robot.r);
    pill.className = 'pill busy';
    pill.innerHTML = `<span class="dot"></span>${esc(r.title)} · étape ${Math.min(r.steps.length, Math.floor(pct * r.steps.length) + 1)}/${r.steps.length}`;
    const pg = document.getElementById('pg'); if (pg) pg.style.width = pct * 100 + '%';
    if (M && M.type === 'recipe' && M.id === S.robot.r && M.step !== Math.min(r.steps.length - 1, Math.floor(pct * r.steps.length))) render();
  }

  function toast(msg, label, fn) {
    clearTimeout(toastT); document.querySelectorAll('.toast').forEach(t => t.remove());
    const el = document.createElement('div'); el.className = 'toast';
    el.innerHTML = `<span>${esc(msg)}</span>${label ? `<button class="btn">${esc(label)}</button>` : ''}`;
    if (label) el.querySelector('button').onclick = () => { el.remove(); fn && fn(); };
    document.body.appendChild(el); toastT = setTimeout(() => el.remove(), 7000);
  }

  function cookDone(rid, n, planId, how) {
    const undo = { stock: S.stock, plan: S.plan };
    S.stock = L.cook(S.stock, R(rid), n);
    S.plan = S.plan.map(e => e.id === planId ? { ...e, done: true } : e);
    S.robot = null; save();
    toast(`${R(rid).title} ${how} : ingrédients retirés du stock`, 'Annuler', () => { S.stock = undo.stock; S.plan = undo.plan; save(); });
  }
  function finishRobot() {
    // shortcut: deux onglets ouverts peuvent finir la même cuisson au même instant ; le vrai serveur tranchera.
    S = load(); if (!S.robot) return render();
    cookDone(S.robot.r, S.robot.servings, S.robot.planId, 'terminé sur le robot');
  }

  // ---------- actions ----------
  const A = {
    // Ouverte hors planning : se rattache à l'entrée du jour pour la même recette, pour la cocher une fois cuisinée.
    open: d => { const e = d.plan ? S.plan.find(x => x.id === d.plan) : S.plan.find(x => x.r === d.id && !x.done && x.day === iso(Date.now())); M = { type: 'recipe', id: d.id, servings: e ? e.servings : R(d.id).servings, planId: e ? e.id : null }; render(); },
    close: () => { M = null; render(); },
    'close-bg': (d, ev) => { if (ev.target.classList.contains('modal')) A.close(); },
    srv: d => { M.servings = Math.max(1, M.servings + +d.d); M.confirm = false;
      if (M.planId) { S.plan = S.plan.map(e => e.id === M.planId ? { ...e, servings: M.servings } : e); save(); } else render(); },
    send: () => { const r = R(M.id), c = L.check(r, M.servings, S.stock);
      if ((!c.feasible || issues(r)) && !M.confirm) { M.confirm = true; return render(); }
      S.robot = { r: M.id, servings: M.servings, planId: M.planId, start: Date.now() }; M.confirm = false; save(); toast('Recette envoyée au robot (simulation)'); },
    skip: () => { S.robot.start = Date.now() - ROBOT_MS; save(); },
    abort: () => { S.robot = null; save(); toast('Envoi annulé, stock inchangé'); },
    cooked: () => { const { id, servings, planId } = M; M = null; cookDone(id, servings, planId, 'cuisiné'); },
    tolist: () => { for (const m of L.check(R(M.id), M.servings, S.stock).missing) S.extras.push({ p: m.p, q: m.lack }); save(); toast('Manquants ajoutés à la liste de courses'); },
    unplan: () => { S.plan = S.plan.filter(e => e.id !== M.planId); M = null; save(); },
    plan: d => { M = d.r ? { type: 'plan', r: d.r } : { type: 'plan', day: d.day, slot: d.slot }; render(); },
    pick: d => { S.plan.push({ id: 'n' + S.seq++, day: M.day, slot: M.slot, r: d.id, servings: R(d.id).servings, done: false }); M = null; save(); },
    when: d => { S.plan.push({ id: 'n' + S.seq++, day: d.day, slot: d.slot, r: M.r, servings: R(M.r).servings, done: false }); toast(`Planifié : ${dayName(d.day)} ${d.slot}`); M = null; save(); },
    inc: d => { const s = S.stock[d.p], step = P[d.p].step; if (!s.qty && +d.d > 0) s.exp = sod(Date.now()) + P[d.p].shelf * DAY;
      s.qty = Math.max(0, s.qty + step * d.d); save(); },
    cat: d => { ui.cat = d.v; render(); }, empty: () => { ui.empty = !ui.empty; render(); }, rf: d => { ui.rf = d.v; render(); },
    got: d => { S.got[d.p] ? delete S.got[d.p] : (S.got[d.p] = true); save(); },
    extra: () => { const p = document.getElementById('xp').value; S.extras.push({ p, q: P[p].pack }); save(); },
    unextra: (d, ev) => { ev.stopPropagation(); S.extras = S.extras.filter(x => x.p !== d.p); save(); },
    hl: d => { const k = d.p ? 'p' : 'e', v = d.p || d.e; ui.hl = ui.hl && ui.hl[k] === v ? null : { [k]: v }; render(); },
    arrive: () => { const t = D.tickets.find(x => x.incoming);
      if (S.tickets.some(x => x.id === t.id)) return toast(`Ticket ${t.id} déjà reçu : doublon ignoré`);
      S.tickets.push({ ...t, received: Date.now() }); save();
      toast(`Nouveau ticket Leclerc : ${t.lines.length} lignes`, 'Relire', () => A.ticket({ id: t.id })); },
    ticket: d => { const t = S.tickets.find(x => x.id === d.id);
      M = { type: 'ticket', id: d.id, lines: L.parseTicket(t, P, S.aliases).map(l => ({ ...l, ok: false })) }; render(); },
    lok: d => { const l = M.lines[d.i]; l.ok = !l.ok; render(); },
    import: () => { const t = S.tickets.find(x => x.id === M.id);
      const res = L.importTicket({ stock: S.stock, products: P, imported: S.imported }, t, M.lines.map(l => ({ p: l.p, add: l.add, skip: !l.p })), Date.now());
      if (res.duplicate) { M = null; return toast('Ticket déjà importé : rien n’a changé'); }
      for (const l of M.lines) if (l.ok && l.p && l.key) S.aliases[l.key] = l.p; // correction mémorisée
      const bought = new Set(M.lines.filter(l => l.p).map(l => l.p));
      S.extras = S.extras.filter(x => !bought.has(x.p)); for (const p of bought) delete S.got[p];
      S.stock = res.state.stock; S.imported = res.state.imported; M = null; save();
      toast(`${res.added} produits rangés dans le stock`); },
    add: () => { M = { type: 'add', q: '', p: null, qty: 0, nu: 'g', nc: 'Fruits et légumes' }; render(); },
    addp: d => { M.p = d.p; M.qty = P[d.p].unit === 'pc' ? 1 : 1000; render(); },
    aqty: d => { M.qty = Math.max(0, M.qty + P[M.p].step * d.d); render(); },
    aset: d => { M.qty = +d.v; render(); },
    addgo: () => { const r = L.saveCard(S.cards, { p: M.p, q: M.qty }, Date.now());
      if (r.dup) { M = { type: 'dup', p: M.p, qty: M.qty, dup: r.dup.id }; return render(); }
      addToStock(M.p, M.qty, r.cards); },
    dupreplace: () => addToStock(M.p, M.qty, L.saveCard(S.cards, { p: M.p, q: M.qty }, Date.now(), true).cards),
    dupcancel: () => { const id = M.dup; M = { type: 'cards', q: '', hl: id }; render();
      const el = document.getElementById('card-' + id); if (el) el.scrollIntoView({ block: 'center' }); },
    cards: () => { M = { type: 'cards', q: '' }; render(); },
    cstep: d => { const c = S.cards.find(x => x.id === d.id); if (c) { S.cards = L.stepCard(S.cards, c.id, +d.d, P[c.p].unit); save(); } },
    use: d => { const c = S.cards.find(x => x.id === d.id); if (c && P[c.p]) addToStock(c.p, c.q, L.useCard(S.cards, c.id, Date.now())); },
    nu: d => { M.nu = d.v; render(); },
    create: () => { const name = M.q.trim(), u = M.nu, cat = document.getElementById('nc').value;
      const id = 'c' + S.seq++ + '-' + L.norm(name).toLowerCase().replace(/ /g, '-');
      S.custom = { ...S.custom, [id]: { name, unit: u, cat, pack: u === 'pc' ? 1 : 1000, shelf: cat === 'Fruits et légumes' ? 10 : 30, step: u === 'pc' ? 1 : 100, tags: [] } };
      S.stock[id] = { qty: 0, exp: null }; syncProducts(); A.addp({ p: id }); },
    reset: () => { if (confirm('Remettre la démo à zéro ?')) { S = fresh(); M = null; save(); } },
  };

  document.addEventListener('click', ev => {
    const el = ev.target.closest('[data-act],[data-rf]'); if (!el) return;
    if (el.tagName === 'A') ev.preventDefault();
    if (el.dataset.rf) { ui.rf = el.dataset.rf; location.hash = '#recettes'; return; }
    A[el.dataset.act] && A[el.dataset.act](el.dataset, ev);
  });
  document.addEventListener('input', ev => {
    const t = ev.target;
    if (t.id === 'sq') { ui.sq = t.value; render(); }
    if (t.id === 'nc' && M) M.nc = t.value;
    if (t.id === 'rq') { ui.rq = t.value; render(); }
    if ((t.id === 'aq' || t.id === 'cq') && M) { M.q = t.value; render(); }
    if (t.dataset.qty != null && M) { const l = M.lines[t.dataset.qty]; l.add = Math.max(0, +t.value || 0); l.ok = true; }
  });
  document.addEventListener('change', ev => {
    const t = ev.target;
    if (t.dataset.line != null && M) { const l = M.lines[t.dataset.line]; l.p = t.value || null; l.ok = true;
      l.add = l.p ? (L.qtyFromLabel(l.raw, P[l.p].unit) || P[l.p].pack) * l.n : 0; render(); }
    if (t.dataset.qty != null) render();
  });
  window.addEventListener('hashchange', () => { ui.hl = null; render(); });
  setInterval(tick, 500);
  render();
})();
