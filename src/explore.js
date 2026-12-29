// Explore: browse stages, runs and notes while you are not driving. Opened from live.html, which
// has the shared parts: maps (`world`, `land`), runs (`timeAt`, `rowAt`, `posAt`) and drawing.
'use strict';
const COUNTRY = { AR: 'Argentina', AU: 'Australia', DE: 'Germany', ES: 'Spain', FI: 'Finland', GR: 'Greece', MC: 'Monaco', NZ: 'New Zealand', PL: 'Poland', RX: 'Rallycross', SE: 'Sweden', UK: 'United Kingdom', US: 'USA' };
const groupOf = name => { const p = name.split(', '); return p.length < 2 ? 'Other' : p[0] === 'RX' ? COUNTRY.RX : (COUNTRY[p[0]] || p[0]) + (p.length > 2 ? ', ' + p[1] : ''); };
const shortName = name => { const p = name.split(', '); return p[p.length - 1]; };
const when = id => { const m = /^(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)/.exec(id); return m ? new Date(+m[1], m[2] - 1, +m[3], +m[4], +m[5]).toLocaleString([], { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : id; };
const day = d => { const [y, m, n] = d.split('-').map(Number); return y ? new Date(y, m - 1, n).toLocaleDateString([], { day: 'numeric', month: 'short', year: 'numeric' }) : d; };
const el = (tag, props = {}, ...children) => { const e = Object.assign(document.createElement(tag), props); e.append(...children.filter(c => c != null)); return e; };

const explore = {
  open: false, list: null, stage: null, world: null, base: null,
  shape: null,                        // a finished run to take the road from, if neither of these two is
  run: null, other: null,             // the run being looked at, and the one it is compared with
  at: 0, view: null, color: 'plain', // metres along the stage, map position, map colours
  drafts: {},                         // note text not saved yet, by note id
  playing: false, rate: 4, clock: 0, last: 0, dirty: true, asked: 0, editing: null, undo: null,
};
const X = explore;
const canvas = $('xmap'), chart = $('xchart');
const runCache = {};
// A run still being driven grows, so what we have is only good for as long as its length is.
const getRun = async id => { const k = id + '/' + X.list.runs.find(r => r.id === id)?.dist; return runCache[k] ||= await fetch('run?' + id).then(r => { if (!r.ok) throw 0; return r.json(); }).then(readRun); };
const redraw = () => { X.dirty = true; };

async function loadList() {
  try {
    const l = await (await fetch('stages')).json();
    X.list = l;
    notes = await (await fetch('notes')).json();
    offline(false);
    if (X.stage) { const s = l.stages.find(s => s.name === X.stage.name); if (s) { const had = X.stage.map; X.stage = s; if (!had && s.map) return choose(s, true); } }
    side();
  } catch { offline(true); }
}
function offline(yes) { X.off = yes; $('xoff').hidden = !yes; }

const madeBy = r => r.ghost ? 'In-game ghost, ' + (r.date ? 'saved ' + day(r.date) : 'date unknown') : 'Your run, ' + when(r.id);
// The runs of a stage: finished ones by time, then the others by how far they got.
const runsOf = name => X.list.runs.filter(r => r.stage === name).sort((a, b) => b.fin - a.fin || (a.fin ? a.time - b.time : b.dist - a.dist));

function openExplore() {
  if (X.open) return;
  X.open = true;
  $('explore').hidden = false;
  document.body.classList.add('exploring');
  redraw();
  loadList().then(() => {
    // Start with the stage just driven, or else the last one.
    const drove = cur && cur.len > 0 ? cur.run : 0;
    if (!X.list || X.stage && X.drove === drove) return;
    X.drove = drove;
    const last = X.list.runs[X.list.runs.length - 1], name = drove && stage && stage.track || last && last.stage;
    const s = X.list.stages.find(s => s.name === name);
    if (s) choose(s);
  });
}
function closeExplore() {
  if (!X.open) return;
  saveEditor();
  X.open = X.playing = false;
  $('explore').hidden = true;
  document.body.classList.remove('exploring');
}

async function choose(s, keep) {
  saveEditor();
  X.stage = s;
  X.playing = false;
  if (!keep) { X.run = X.other = X.shape = null; X.at = X.clock = 0; }
  const turn = ++X.asked, runs = runsOf(s.name);
  // Look at the newest run, against the best one in the same class of car.
  const newest = runs.filter(r => !r.ghost).sort((a, b) => a.id < b.id ? 1 : -1)[0] || runs[0], best = newest && runs.find(r => !r.rough && r.cls === newest.cls), whole = runs.find(r => r.fin);
  side();
  const load = id => id ? getRun(id).catch(() => null) : null;
  const [w, run, other, shape] = await Promise.all([s.map ? world(s.map.place) : null, keep ? X.run : load(newest && newest.id), keep ? X.other : load(best && best !== newest && !newest.rough ? best.id : null), load(whole && whole.id)]);
  if (turn !== X.asked) return;
  X.world = w;
  X.run = run; X.other = other; X.shape = shape;
  setBase();
  fitView();
  side();
}

// What distances along the stage are measured on: the game's road, or the run that got furthest.
function setBase() {
  const s = X.stage, far = [X.run, X.other, X.shape].filter(Boolean).sort((a, b) => b.dist - a.dist)[0];
  let r = X.world && s.map ? X.world.routes[s.map.route] : null;
  if (r && X.world.drawn) {
    // Traced from a picture: only for as long as nobody has reached the finish.
    if (far && far.fin) r = null;
    else {
      r = drawnRoad(r);
      if (far) { startAt(r, far.pts[0]); for (let i = 40; i < far.pts.length + 40; i += 40) { const n = Math.min(i, far.pts.length); align(r, far.pts.slice(Math.max(0, n - 100), n), (n - 1) * far.step); } r.sp = far.sp.map(p => p[1]); }
    }
  }
  X.base = r ? { drawn: r.drawn, d: r.sd, pts: r.pts, path: r.path, sp: r.sp, len: r.len }
    : far ? { d: far.pts.map((_, i) => i * far.step), pts: far.pts, path: far.path, sp: far.sp.map(p => p[1]), len: s.len } : null;
}
function fitView() {
  const w = canvas.clientWidth, h = canvas.clientHeight;
  X.view = null;
  if (!X.base || !w) return redraw();
  const b = bounds(X.base.pts);
  // Room at the top for the buttons.
  const k = Math.min((w - 80) / Math.max(200, b[1] - b[0]), (h - 110) / Math.max(200, b[3] - b[2]));
  X.view = { x: (b[0] + b[1]) / 2, y: (b[2] + b[3]) / 2 - 15 / k, k };
  redraw();
}
const place = d => { const b = X.base; let lo = 0, hi = b.d.length - 1; if (d <= b.d[0]) return b.pts[0]; if (d >= b.d[hi]) return b.pts[hi]; while (hi - lo > 1) { const m = (lo + hi) >> 1; if (b.d[m] <= d) lo = m; else hi = m; } const k = (d - b.d[lo]) / (b.d[hi] - b.d[lo]); return [lerp(b.pts[lo][0], b.pts[hi][0], k), lerp(b.pts[lo][1], b.pts[hi][1], k)]; };
function nearest(p) {
  const b = X.base; let best = [Infinity, 0];
  for (let i = 1; i < b.pts.length; i++) {
    const a = b.pts[i - 1], c = b.pts[i], vx = c[0] - a[0], vz = c[1] - a[1];
    const k = Math.max(0, Math.min(1, ((p[0] - a[0]) * vx + (p[1] - a[1]) * vz) / (vx * vx + vz * vz || 1)));
    const far = Math.hypot(a[0] + vx * k - p[0], a[1] + vz * k - p[1]);
    if (far < best[0]) best = [far, lerp(b.d[i - 1], b.d[i], k)];
  }
  return best;
}

// ---- sidebar ----
function side() {
  if (!X.list) return;
  const box = $('xside'), top = box.scrollTop, same = box._for === (X.stage && X.stage.name);
  box._for = X.stage && X.stage.name;
  const typing = document.activeElement, note = typing && typing._note, [from, to] = note ? [typing.selectionStart, typing.selectionEnd] : [];
  box.replaceChildren(...(X.stage ? stageSide() : listSide()));
  // Keep typing where you were.
  const again = note && [...box.querySelectorAll('textarea')].find(t => t._note === note);
  if (again) { again.focus(); again.setSelectionRange(from, to); }
  box.scrollTop = same ? top : 0;
  readout();
  redraw();
}
function listSide() {
  const best = {};
  for (const r of X.list.runs) (best[r.stage] ||= runsOf(r.stage)[0]);
  const row = (s, name) => { const b = best[s.name]; return el('button', { className: 'row' + (b || s.map ? '' : ' none'), onclick: () => choose(s) }, el('span', { textContent: name }), el('small', { title: b ? b.car : '', textContent: b ? b.fin ? clock(b.time) + (b.cls ? ', ' + b.cls : '') : 'not finished' : (s.len / 1000).toFixed(1) + ' km' })); };
  const driven = X.list.stages.filter(s => best[s.name]), groups = {};
  for (const s of X.list.stages) (groups[groupOf(s.name)] ||= []).push(s);
  const all = el('div');
  const fill = q => {
    const hit = s => (groupOf(s.name) + ' ' + s.name).toLowerCase().includes(q);
    all.replaceChildren(
      ...(driven.some(hit) ? [el('h3', { textContent: 'Your stages' }), ...driven.filter(hit).map(s => row(s, shortName(s.name) + ', ' + groupOf(s.name).split(',')[0]))] : []),
      el('h3', { textContent: 'All stages' }),
      ...Object.keys(groups).sort().filter(g => groups[g].some(hit)).map(g => el('details', { open: !!q }, el('summary', { textContent: g }), ...groups[g].filter(hit).map(s => row(s, shortName(s.name))))));
  };
  const find = el('input', { type: 'search', value: X.search || '', placeholder: 'Find a stage', ariaLabel: 'Find a stage', oninput: () => { X.search = find.value; fill(find.value.trim().toLowerCase()); } });
  fill(find.value.trim().toLowerCase());
  return [...raceState(), el('h2', { textContent: 'Stages' }), find, all];
}
// ---- racing a ghost in the game itself ----
async function race(id) {
  try { const r = await fetch('race', { method: 'POST', body: id }); if (!r.ok) throw 0; } catch { $('xsaved').textContent = 'Not saved'; return; }
  await loadList();
}
async function pickCar(id, car) {
  try { const r = await fetch('car', { method: 'POST', body: id + '\t' + car }); if (!r.ok) throw 0; } catch { $('xsaved').textContent = 'Not saved'; return; }
  await loadList();
}
// The question under a run whose car the game's numbers leave open.
function whichCar(r) {
  if (!r.maybe || !r.maybe.length) return [];
  const chosen = m => r.car !== r.maybe.join(' or ') && (m === r.car || m === r.car + ', ' + r.cls);
  return [el('div', { className: 'pick' }, 'Which car was it?', ...r.maybe.map(m => el('button', { className: 'versus' + (chosen(m) ? ' on' : ''), ariaPressed: String(chosen(m)), textContent: m, onclick: () => pickCar(r.id, m) })),
    el('small', { textContent: 'The game sends the same numbers for these cars. Your answer also counts for the runs after this one.' }))];
}
const ghostName = id => { const r = X.list.runs.find(r => r.id === id); return r ? r.car + ', ' + clock(r.time) + ' at ' + shortName(r.stage) : 'A ghost'; };
// What is set up, whichever stage you are looking at.
function raceState() {
  const r = X.list.race;
  if (!r) return [];
  const out = [];
  if (r.now && r.message === 'ok') out.push(el('p', { className: 'race' }, el('b', { textContent: ghostName(r.last) }), ' is in the game now. The game stays offline until you close it, and then your own ghost comes back.'));
  else if (r.message && r.message !== 'ok') out.push(el('p', { className: 'race' }, r.last ? 'The ghost was not put in: ' + r.message + '.' : r.message + '.'));
  if (r.next) out.push(el('p', { className: 'race' }, el('b', { textContent: ghostName(r.next) }), (r.now ? ' is next. Close the game' : ' is ready. Close the game if it is open') + ' and start it from Steam. That start is offline, so times will not reach the leaderboard. ', el('button', { className: 'link', textContent: 'Cancel', onclick: () => race('') })));
  return out;
}
function stageSide() {
  const s = X.stage, runs = runsOf(s.name), id = r => r && r.id;
  const mine = notes.filter(n => n.stage === s.name), spots = mine.filter(n => !n.run).sort((a, b) => a.d - b.d);
  const back = el('button', { className: 'link', textContent: '\u2039 All stages', onclick: () => { saveEditor(); X.stage = null; X.world = X.base = X.run = X.other = X.shape = null; X.asked++; X.playing = false; side(); } });
  const out = [back, ...raceState(), el('h2', { textContent: shortName(s.name) }), el('p', { className: 'muted', textContent: groupOf(s.name) + ', ' + (s.len / 1000).toFixed(1) + ' km' + (runs.length ? '' : '. You have not driven it yet.') })];
  if (X.base && X.base.drawn) out.push(el('p', { className: 'muted', textContent: 'This map is traced from a picture, so it is only roughly right. Finish the stage once and your own line takes its place.' }));
  if (!s.map && !runs.length) out.push(el('p', { className: 'muted', textContent: 'No map of this stage yet. Drive it once and it appears here.' }));
  // By class of car, the one you drove last on top. Times are compared within a class.
  const classes = {};
  for (const r of runs) (classes[r.cls || 'Other cars'] ||= []).push(r);
  const lastRun = list => list.reduce((id, r) => !r.ghost && r.id > id ? r.id : id, '');
  const newer = (a, b) => a < b ? 1 : a > b ? -1 : 0;
  for (const [name, list] of Object.entries(classes).sort(([, a], [, b]) => newer(lastRun(a), lastRun(b)))) out.push(el('h3', { textContent: name }), ...list.flatMap(r => {
    const first = list[0], best = list.find(r => r.fin && !r.rough);
    const gap = r.fin && r !== first ? signed(r.time - first.time) : '', noted = mine.some(n => n.run === r.id);
    const pick = async () => { saveEditor(); const run = await getRun(r.id).catch(() => null); if (!run || X.stage !== s) return; X.run = run; const o = id(X.other); if (r.rough || !list.some(r => r.id === o && o !== run.id)) X.other = null; if (!X.other && !r.rough && best && best.id !== r.id) X.other = await getRun(best.id).catch(() => null); setBase(); X.clock = timeAt(run, X.at) || 0; side(); };
    const versus = async () => { const o = id(X.other) === r.id ? null : await getRun(r.id).catch(() => null); if (X.stage === s) { X.other = o; setBase(); side(); } };
    return [el('div', { className: 'run' + (id(X.run) === r.id ? ' on' : '') },
      el('button', { className: 'row', onclick: pick, ariaPressed: String(id(X.run) === r.id) },
        el('span', {}, el('b', { textContent: r.fin ? clock(r.time) : (r.dist / 1000).toFixed(1) + ' km' }), ' ', el('small', { textContent: r.fin ? gap || 'best' : 'not finished' })),
        el('span', { className: 'car', textContent: r.car || 'Unknown car' }),
        el('small', { textContent: madeBy(r) + (noted ? ', has a note' : '') })),
      id(X.run) === r.id || r.rough || X.run && X.run.rough ? null : el('button', { className: 'versus' + (id(X.other) === r.id ? ' on' : ''), title: 'Compare with this run', ariaPressed: String(id(X.other) === r.id), textContent: 'vs', onclick: versus })), ...(id(X.run) === r.id ? whichCar(r) : [])];
  }));
  if (X.run && X.run.ghost) out.push(el('p', { className: 'muted', textContent: X.run.rough ? 'This ghost from the game has the right path and stage time, but its times along the way are not reliable, so it cannot be replayed or compared.' : 'A ghost from the game has the path and the times, but no speed, gears or pedals.' }));
  const chosen = X.run && X.list.runs.find(r => r.id === X.run.id);
  if (chosen && chosen.can && X.list.race.next !== chosen.id) out.push(el('button', { className: 'add', textContent: 'Race this ghost in the game', onclick: () => race(chosen.id) }), el('p', { className: 'muted', textContent: 'The next start of the game shows it in every car whose own ghost here is faster.' }));
  if (X.run) {
    const n = mine.find(n => n.run === X.run.id);
    out.push(el('h3', { textContent: 'Note on this run' }), noteBox({ id: n ? n.id : 'run-' + X.run.id, stage: s.name, run: X.run.id, d: '', x: '', z: '', text: n ? n.text : '' }, 'What went well, what to try next'));
  }
  if (X.base) {
    out.push(el('h3', { textContent: 'Notes on the road' }));
    if (X.editing) out.push(el('div', { className: 'edit' }, el('small', { textContent: 'At ' + (X.editing.d / 1000).toFixed(2) + ' km' }), noteBox(X.editing, 'For example: tightens, brake at the tree')));
    out.push(...spots.filter(n => !X.editing || n.id !== X.editing.id).map(n => el('div', { className: 'run' },
      el('button', { className: 'row', onclick: () => { edit(n); lookAt(+n.d); } }, el('span', { textContent: n.text }), el('small', { textContent: (n.d / 1000).toFixed(2) + ' km' })),
      el('button', { className: 'versus', textContent: '\u00d7', title: 'Delete note', ariaLabel: 'Delete note', onclick: () => drop(n) }))));
    if (!X.editing) out.push(el('button', { className: 'add', textContent: '+ Note at ' + (X.at / 1000).toFixed(2) + ' km (N)', id: 'xadd', onclick: addNote }));
    out.push(el('label', { className: 'check' }, el('input', { type: 'checkbox', checked: localStorage.getItem('notes') === '1', onchange: e => localStorage.setItem('notes', e.target.checked ? '1' : '0') }), ' Show these while driving'));
  }
  if (X.undo) out.push(el('p', { className: 'muted' }, 'Note deleted. ', el('button', { className: 'link', textContent: 'Undo', onclick: async () => { const n = X.undo; X.undo = null; await store(n); side(); } })));
  return out;
}

// ---- notes ----
const newId = () => Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 8);
// Saves a note as it is now; without text it is removed. The page keeps it only if the app did.
async function store(n) {
  const esc = v => String(v).replace(/\\/g, '\\\\').replace(/\n/g, '\\n').replace(/\t/g, '\\t');
  try {
    const r = await fetch('note', { method: 'POST', body: [n.id, n.stage, n.run, n.d, n.x, n.z, n.text].map(esc).join('\t') });
    if (!r.ok) throw 0;
  } catch { $('xsaved').textContent = 'Note not saved'; return false; }
  notes = notes.filter(o => o.id !== n.id);
  if (n.text.trim()) notes.push({ ...n });
  $('xsaved').textContent = n.text.trim() ? 'Note saved' : '';
  setTimeout(() => { $('xsaved').textContent = ''; }, 2500);
  redraw();
  return true;
}
function noteBox(n, hint) {
  const t = el('textarea', { value: X.drafts[n.id] ?? n.text, placeholder: hint, ariaLabel: 'Note', rows: 2, maxLength: 900 });
  t._note = n.id;
  const save = async () => { clearTimeout(t._timer); if (t.value === n.text) return; const before = n.text, now = t.value; n.text = now; if (!await store(n)) n.text = before; else if (X.drafts[n.id] === now) delete X.drafts[n.id]; };
  if (n.id in X.drafts && !X.off) t._timer = setTimeout(save, 600);
  t.oninput = () => { X.drafts[n.id] = t.value; clearTimeout(t._timer); t._timer = setTimeout(save, 600); };
  t.onblur = save;
  t._save = save;
  if (n === X.editing) {
    t.id = 'xedit';
    const done = el('button', { textContent: 'Done', onclick: async () => { await save(); X.editing = null; side(); } });
    t.onkeydown = e => { if (e.key === 'Escape' || e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); done.click(); } };
    return el('div', {}, t, done);
  }
  return t;
}
function saveEditor() { for (const t of $('xside').querySelectorAll('textarea')) if (t._save) t._save(); X.editing = null; }
function edit(n) { saveEditor(); X.editing = { ...n }; side(); const t = $('xedit'); if (t) t.focus(); }
function addNote() { if (!X.base || X.off) return; X.playing = false; const p = place(X.at); edit({ id: newId(), stage: X.stage.name, run: '', d: X.at.toFixed(1), x: p[0].toFixed(1), z: p[1].toFixed(1), text: '' }); }
async function drop(n) { if (await store({ ...n, text: '' })) X.undo = n; side(); }

// ---- moving along the stage ----
function go(d) {
  X.at = Math.max(0, Math.min(X.base ? X.base.len : 0, d));
  if (X.run) { const t = timeAt(X.run, X.at); if (t != null) X.clock = t; }
  readout();
  redraw();
}
function lookAt(d) {
  go(d);
  const p = place(X.at);
  X.view = { x: -p[0], y: -p[1], k: Math.max(X.view.k, 1) };
  redraw();
}
function play() {
  if (!X.run || X.run.rough) return;
  X.playing = !X.playing;
  if (X.playing && X.clock >= X.run.t[X.run.t.length - 1] - 0.1) X.clock = 0;
  X.last = performance.now();
  readout();
}
function readout() {
  const r = X.run, o = X.other, i = r ? X.at / r.step : 0, there = r && i <= r.t.length - 1;
  $('xplay').disabled = !r || r.rough;
  $('xplay').textContent = X.playing ? 'Pause' : 'Play';
  const color = $('xcolor');
  color.disabled = !r;
  color.options[1].disabled = r && r.ghost;
  color.options[2].disabled = !o;
  $('xkey').hidden = !r || X.color === 'plain';
  if (!X.base) { $('xread').textContent = X.stage ? '' : 'Pick a stage'; return; }
  const parts = [(X.at / 1000).toFixed(2) + ' km'];
  if (there) {
    const k = Math.round(i), t = X.playing ? X.clock : timeAt(r, X.at) ?? r.t[k], g = r.g[k];
    if (!r.rough) parts.push(clock(t));
    if (!r.ghost) parts.push(r.v[k] + ' km/h', g < 0 ? 'reverse' : g < 1 ? 'neutral' : 'gear ' + g);
    const u = o && timeAt(o, X.at);
    if (u != null) { const gap = (timeAt(r, X.at) ?? r.t[k]) - u; parts.push(Math.abs(gap).toFixed(1) + ' s ' + (gap < 0 ? 'ahead' : 'behind')); }
  }
  $('xread').textContent = parts.join('   ');
  const add = $('xadd');
  if (add) add.textContent = '+ Note at ' + (X.at / 1000).toFixed(2) + ' km (N)';
}

// ---- drawing ----
const SPEEDS = ['#3b6fd6', '#3fa3d8', '#49c7a5', '#b9d35a', '#ffd23f', '#ff9e4a'];
// Pieces of the run by colour: how fast it was, or where it lost and won time against the other run.
function pieces() {
  const r = X.run, o = X.other;
  if (X._pieces && X._pieces.r === r && X._pieces.o === o && X._pieces.c === X.color) return X._pieces.list;
  const list = {}, top = Math.max(60, ...r.v), n = Math.round(50 / r.step);
  for (let i = 1; i < r.pts.length; i++) {
    let c;
    if (r.ghost && X.color === 'speed') c = css.muted;
    else if (X.color === 'speed') c = SPEEDS[Math.min(5, Math.floor(r.v[i] / top * 6))];
    else {
      const a = Math.max(0, i - n), b = Math.min(r.t.length - 1, i + n);
      if (!o || b >= o.t.length) c = css.muted;
      else { const lost = (r.t[b] - r.t[a] - o.t[b] + o.t[a]) / ((b - a) * r.step) * 100; c = lost > 0.4 ? css.behind : lost < -0.4 ? css.ahead : '#8d98a3'; }
    }
    const p = list[c] ||= new Path2D();
    p.moveTo(-r.pts[i - 1][0], -r.pts[i - 1][1]);
    p.lineTo(-r.pts[i][0], -r.pts[i][1]);
  }
  X._pieces = { r, o, c: X.color, list };
  return list;
}
function drawMap() {
  const [g, w, h] = fit(canvas), v = X.view;
  if (!v || !X.base) return;
  const ox = w / 2 - v.x * v.k, oy = h / 2 - v.y * v.k, k = v.k, to = p => [ox - p[0] * k, oy - p[1] * k];
  const box = [v.x - w / 2 / k, v.x + w / 2 / k, v.y - h / 2 / k, v.y + h / 2 / k];
  g.save(); g.translate(ox, oy); g.scale(k, k);
  if (X.world && !X.world.drawn) land(g, X.world, k, box, X.stage.map.route);
  g.lineWidth = Math.max(5 / k, 6); g.strokeStyle = css.road; g.stroke(X.base.path);
  if (X.other) { g.lineWidth = 1.5 / k; g.strokeStyle = css.best; g.stroke(X.other.path); }
  if (X.run && X.color === 'plain') { g.lineWidth = 2.5 / k; g.strokeStyle = css.you; g.stroke(X.run.path); }
  if (X.run && X.color !== 'plain') for (const [c, p] of Object.entries(pieces())) { g.lineWidth = 4 / k; g.strokeStyle = c; g.stroke(p); }
  g.restore();
  marks(g, to, X.base.sp.map(place), place(0), X.base.len ? place(X.base.len) : null, false);
  for (const n of notes) if (n.stage === X.stage.name && !n.run) pin(g, to(place(+n.d)), k > 0.35 ? n.text : '', X.editing && X.editing.id === n.id);
  if (X.other && X.run) dot(g, to(posAt(X.other, rowAt(X.other, X.clock))), 6, css.best);
  dot(g, to(X.playing && X.run ? posAt(X.run, rowAt(X.run, X.clock)) : place(X.at)), 8, css.you);
}
function drawChart() {
  const [g, w, h] = fit(chart), r = X.run, o = X.other;
  if (!X.base) return;
  const L = 40, R = 12, len = X.base.len, x = d => L + (w - L - R) * d / len, low = o && r ? h - 44 : h - 16;
  g.font = '11px system-ui, "Segoe UI", sans-serif'; g.textBaseline = 'middle';
  const every = [500, 1000, 2000, 5000].find(e => len / e <= w / 90) || 10000;
  g.fillStyle = css.muted; g.textAlign = 'center';
  for (let d = 0; d <= len; d += every) g.fillText(d / 1000 + (d ? '' : ' km'), x(d), h - 6);
  if (r) {
    const top = Math.max(60, ...r.v, ...(o ? o.v : [])), y = v => low - 4 - (low - 12) * v / top;
    g.textAlign = 'right';
    for (let v = 0; v <= top; v += top > 130 ? 100 : 50) { g.strokeStyle = css.line; g.lineWidth = 1; g.beginPath(); g.moveTo(L, y(v)); g.lineTo(w - R, y(v)); g.stroke(); g.fillText(v, L - 6, y(v)); }
    const draw = (run, color, width) => { g.beginPath(); run.v.forEach((v, i) => g[i ? 'lineTo' : 'moveTo'](x(i * run.step), y(v))); g.strokeStyle = color; g.lineWidth = width; g.stroke(); };
    if (r.ghost) { g.textAlign = 'center'; g.fillText('No speeds in this ghost', L + (w - L - R) / 2, 14); g.textAlign = 'right'; }
    if (o) draw(o, css.best, 1);
    draw(r, css.you, 1.5);
    if (o) {
      // The gap: above the line is behind.
      const n = Math.min(r.t.length, o.t.length), gap = i => r.t[i] - o.t[i], mid = h - 28, most = Math.max(1, ...Array.from({ length: n }, (_, i) => Math.abs(gap(i))));
      for (const [sign, color] of [[1, css.behind], [-1, css.ahead]]) { g.beginPath(); g.moveTo(x(0), mid); for (let i = 0; i < n; i++) g.lineTo(x(i * r.step), mid - Math.max(0, gap(i) * sign) * sign / most * 12); g.lineTo(x((n - 1) * r.step), mid); g.fillStyle = color; g.fill(); }
      g.fillStyle = css.muted; g.fillText('gap', L - 6, mid);
    }
  }
  else g.fillText('No runs here yet', L + (w - L - R) / 2, h / 2 - 8);
  g.textAlign = 'left';
  for (const d of X.base.sp) { g.fillStyle = css.line; g.fillRect(x(d), 4, 1, h - 18); }
  for (const n of notes) if (n.stage === X.stage.name && !n.run) { g.fillStyle = css.note; g.beginPath(); g.arc(x(+n.d), 5, 3.5, 0, 7); g.fill(); }
  g.fillStyle = css.text; g.fillRect(x(X.at) - 0.75, 2, 1.5, h - 16);
}
X.frame = now => {
  if (X.playing && X.run) {
    const r = X.run, end = r.t[r.t.length - 1];
    X.clock = Math.min(end, X.clock + (now - X.last) / 1000 * X.rate);
    X.at = Math.min(X.base.len, rowAt(r, X.clock) * r.step);
    if (X.clock >= end) X.playing = false;
    // Keep the car in view.
    const v = X.view, p = posAt(r, rowAt(r, X.clock)), dx = -p[0] - v.x, dy = -p[1] - v.y;
    const mx = canvas.clientWidth / v.k * 0.35, my = canvas.clientHeight / v.k * 0.35;
    if (Math.abs(dx) > mx) v.x += dx - Math.sign(dx) * mx;
    if (Math.abs(dy) > my) v.y += dy - Math.sign(dy) * my;
    readout();
    X.dirty = true;
  }
  X.last = now;
  if (X.dirty) { X.dirty = false; if (!X.view) fitView(); X.dirty = false; drawMap(); drawChart(); }
};

// ---- input ----
const zoomAt = (px, py, f) => { const v = X.view; if (!v) return; const w = canvas.clientWidth, h = canvas.clientHeight, x = v.x + (px - w / 2) / v.k, y = v.y + (py - h / 2) / v.k; v.k = Math.max(0.01, Math.min(12, v.k * f)); v.x = x - (px - w / 2) / v.k; v.y = y - (py - h / 2) / v.k; redraw(); };
canvas.addEventListener('wheel', e => { e.preventDefault(); zoomAt(e.offsetX, e.offsetY, Math.exp(-e.deltaY / 500)); }, { passive: false });
let grab = null;
canvas.addEventListener('pointerdown', e => { grab = { x: e.offsetX, y: e.offsetY, moved: false }; canvas.setPointerCapture(e.pointerId); });
canvas.addEventListener('pointermove', e => {
  if (!grab || !X.view) return;
  const dx = e.offsetX - grab.x, dy = e.offsetY - grab.y;
  if (!grab.moved && Math.hypot(dx, dy) < 4) return;
  grab.moved = true;
  X.view.x -= dx / X.view.k; X.view.y -= dy / X.view.k; grab.x = e.offsetX; grab.y = e.offsetY;
  redraw();
});
canvas.addEventListener('pointercancel', () => { grab = null; });
canvas.addEventListener('pointerup', e => {
  const click = grab && !grab.moved;
  grab = null;
  if (!click || !X.view || !X.base) return;
  const v = X.view, w = canvas.clientWidth, h = canvas.clientHeight, p = [-(v.x + (e.offsetX - w / 2) / v.k), -(v.y + (e.offsetY - h / 2) / v.k)];
  const n = notes.find(n => { const q = place(+n.d); return n.stage === X.stage.name && !n.run && Math.hypot(q[0] - p[0], q[1] - p[1]) * v.k < 14; });
  if (n) { go(+n.d); return edit(n); }
  const [far, d] = nearest(p);
  if (far * v.k < 40) { X.playing = false; go(d); }
});
const scrub = e => { if (e.buttons & 1 && X.base) { X.playing = false; go((e.offsetX - 40) / (chart.clientWidth - 52) * X.base.len); } };
chart.addEventListener('pointerdown', e => { chart.setPointerCapture(e.pointerId); scrub(e); });
chart.addEventListener('pointermove', scrub);
$('xplay').onclick = play;
$('xrate').onchange = e => { X.rate = +e.target.value; };
$('xcolor').onchange = e => { X.color = e.target.value; $('xkey').replaceChildren(...(X.color === 'speed' ? [el('span', { textContent: 'slow ' }), ...SPEEDS.map(c => { const s = el('i'); s.style.background = c; return s; }), el('span', { textContent: ' fast' })] : [[css.behind, 'lost time'], [css.ahead, 'won time']].map(([c, t]) => { const s = el('span', { className: 'key', textContent: t }); s.style.setProperty('--c', c); return s; }))); readout(); redraw(); };
$('xin').onclick = () => zoomAt(canvas.clientWidth / 2, canvas.clientHeight / 2, 1.5);
$('xout').onclick = () => zoomAt(canvas.clientWidth / 2, canvas.clientHeight / 2, 1 / 1.5);
$('xfit').onclick = fitView;
addEventListener('resize', redraw);
addEventListener('keydown', e => {
  if (!X.open || e.ctrlKey || e.altKey || e.metaKey || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)) return;
  if (e.key === ' ' && e.target.tagName !== 'BUTTON') { e.preventDefault(); play(); }
  else if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') { X.playing = false; go(X.at + (e.key === 'ArrowRight' ? 1 : -1) * (e.shiftKey ? 100 : 20)); }
  else if (e.key === 'n' || e.key === 'N') { e.preventDefault(); addNote(); }
});
