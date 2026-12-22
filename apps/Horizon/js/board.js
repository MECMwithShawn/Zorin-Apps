import { h, uid, loadSettings, settings, setSetting, onSettings } from './state.js';
import { Store, hasChrome } from './store.js';
import { faviconUrl, toast } from './ui.js';
import { openInTab, tabOnlyApp, toEmbed } from './embed.js';

// The Board: a grid of "mini browsers" in its own (pinned) tab, so media keeps playing while you browse elsewhere.
// Tiles are iframes. With "Load almost any site" on, the service worker strips X-Frame-Options/CSP from frames in
// Board tabs only (declarativeNetRequest session rule keyed to those tab IDs).

const LAYOUTS = {
  1: { label: 'One', rows: ['t0'] },
  2: { label: 'Two columns', rows: ['t0 t1'] },
  3: { label: 'Three columns', rows: ['t0 t1 t2'] },
  '2x2': { label: 'Two by two', rows: ['t0 t1', 't2 t3'] },
  feature: { label: 'One large, two small', rows: ['t0 t0 t1', 't0 t0 t2'] },
  '2x3': { label: 'Two rows of three', rows: ['t0 t1 t2', 't3 t4 t5'] },
};
const capacity = (layout) => new Set(LAYOUTS[layout].rows.join(' ').split(' ')).size;

const QUICK = [
  ['YouTube', 'https://www.youtube.com/'],
  ['Spotify', 'https://open.spotify.com/'],
  ['Outlook', 'https://outlook.live.com/mail/'],
  ['Gmail', 'https://mail.google.com/'],
  ['Calendar', 'https://calendar.google.com/'],
  ['Twitch', 'https://www.twitch.tv/'],
  ['Reddit', 'https://www.reddit.com/'],
  ['Weather', 'https://www.msn.com/en-us/weather/forecast'],
];

const DEFAULT = () => ({ active: 'main', list: [{ id: 'main', name: 'Main', layout: '2x2', tiles: [] }] });

let boards;
let unblock = true;
const tileEls = new Map(); // tile id -> element (kept across renders so iframes don't reload)
let saveTimer;

const save = () => {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => Store.set('boards', boards, 'sync'), 300);
};
const board = () => boards.list.find((b) => b.id === boards.active) ?? boards.list[0];

// ---------- URLs ----------

function normalize(input) {
  const s = input.trim();
  if (!s) return '';
  if (/^[a-z][a-z0-9+.-]*:/i.test(s)) return s;
  if (/^[\w-]+(\.[\w-]+)+|^localhost/i.test(s)) return `https://${s}`;
  return `https://www.bing.com/search?q=${encodeURIComponent(s)}`;
}

const hostOf = (url) => { try { return new URL(url).hostname.replace(/^www\./, ''); } catch { return url; } };

// ---------- Tiles ----------

function emptyBody(tile) {
  const input = h('input', { placeholder: 'Paste a link, or type a site or search', 'aria-label': 'Site for this tile', autocomplete: 'off' });
  const form = h('form', {
    onsubmit: (e) => {
      e.preventDefault();
      const url = normalize(input.value);
      if (url) setTileUrl(tile, url);
    },
  }, input, h('button', { class: 'go' }, 'Open'));
  return h('div', { class: 'empty' },
    form,
    h('div', { class: 'chips' }, QUICK.filter(([, url]) => !tabOnlyApp(url)).map(([name, url]) => h('button', { class: 'chip', type: 'button', onclick: () => setTileUrl(tile, url) },
      faviconUrl(url, 16) ? h('img', { src: faviconUrl(url, 16), alt: '' }) : null, name))),
    h('p', { class: 'hint' }, 'Tip: paste a YouTube video or playlist, or a Spotify album or playlist link, to get its player here.'));
}

// Web apps such as Outlook refuse to load in a tile once the browser has saved them for offline use (see embed.js).
function appNotice(app, tile) {
  return h('div', { class: 'empty' },
    h('p', {}, `${app} won't load inside the Board once your browser has saved it for offline use.`),
    h('button', { class: 'go', type: 'button', onclick: () => openInTab(tile.url) }, `Open ${app} in a tab`),
    h('button', { class: 'link-btn', type: 'button', onclick: () => setTileUrl(tile, '') }, 'Use this tile for something else'));
}

function frameFor(tile) {
  return h('iframe', {
    src: toEmbed(tile.url),
    // Only what players need: a permission granted here would belong to Horizon and apply to every tile.
    allow: 'autoplay; encrypted-media; fullscreen; picture-in-picture; clipboard-write',
    allowFullscreen: true,
    referrerPolicy: 'strict-origin-when-cross-origin',
    title: hostOf(tile.url),
  });
}

function fillTile(el, tile) {
  const body = el.querySelector('.tbody');
  const icon = tile.url ? faviconUrl(tile.url, 16) : null;
  el.querySelector('.thead img')?.remove();
  if (icon) el.querySelector('.thead').prepend(h('img', { src: icon, alt: '' }));
  el.querySelector('.ttitle').textContent = tile.url ? hostOf(tile.url) : 'Empty tile';
  el.querySelector('.ttitle').title = tile.url || '';
  for (const b of el.querySelectorAll('[data-needs-url]')) b.classList.toggle('hidden', !tile.url);
  const app = tile.url && tabOnlyApp(tile.url);
  body.replaceChildren(app ? appNotice(app, tile) : tile.url ? frameFor(tile) : emptyBody(tile));
  el.dataset.url = tile.url || '';
}

function setTileUrl(tile, url) {
  tile.url = url;
  save();
  const el = tileEls.get(tile.id);
  if (el) fillTile(el, tile);
}

function tileEl(tile) {
  const btn = (label, title, onclick, needsUrl = true) =>
    h('button', { class: 'tbtn', title, 'aria-label': title, onclick, 'data-needs-url': needsUrl ? '' : null }, label);
  const el = h('section', { class: 'tile', 'data-id': tile.id },
    h('div', { class: 'thead', draggable: true },
      h('span', { class: 'ttitle' }),
      btn('↻', 'Reload', () => { const f = el.querySelector('iframe'); if (f) f.src = f.src; }),
      btn('✎', 'Change site', () => setTileUrl(tile, '')),
      btn('⧉', 'Open in a full tab', () => (hasChrome ? chrome.tabs.create({ url: tile.url }) : window.open(tile.url, '_blank'))),
      btn('⤢', 'Maximize / restore', () => toggleMax(el), false),
      btn('×', 'Close', () => setTileUrl(tile, ''))),
    h('div', { class: 'tbody' }));
  const head = el.querySelector('.thead');
  head.addEventListener('dblclick', (e) => { if (!e.target.closest('button')) toggleMax(el); });
  head.addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/x-tile', tile.id); e.dataTransfer.effectAllowed = 'move'; });
  el.addEventListener('dragover', (e) => { if (e.dataTransfer.types.includes('text/x-tile')) { e.preventDefault(); el.classList.add('drop'); } });
  el.addEventListener('dragleave', () => el.classList.remove('drop'));
  el.addEventListener('drop', (e) => {
    e.preventDefault();
    el.classList.remove('drop');
    swap(e.dataTransfer.getData('text/x-tile'), tile.id);
  });
  fillTile(el, tile);
  return el;
}

function toggleMax(el) {
  const grid = document.getElementById('grid');
  const on = !el.classList.contains('is-max');
  for (const t of grid.querySelectorAll('.tile.is-max')) t.classList.remove('is-max');
  el.classList.toggle('is-max', on);
  grid.classList.toggle('has-max', on);
}

// Swapping changes which grid area each tile occupies; the DOM order (and the iframes) stay put.
function swap(fromId, toId) {
  const tiles = board().tiles;
  const a = tiles.findIndex((t) => t.id === fromId);
  const b = tiles.findIndex((t) => t.id === toId);
  if (a < 0 || b < 0 || a === b) return;
  [tiles[a], tiles[b]] = [tiles[b], tiles[a]];
  save();
  placeTiles();
}

function placeTiles() {
  const b = board();
  const n = capacity(b.layout);
  const grid = document.getElementById('grid');
  grid.style.gridTemplateAreas = LAYOUTS[b.layout].rows.map((r) => `"${r}"`).join(' ');
  const cols = LAYOUTS[b.layout].rows[0].split(' ').length;
  grid.style.gridTemplateColumns = `repeat(${cols}, minmax(0, 1fr))`;
  grid.style.gridTemplateRows = `repeat(${LAYOUTS[b.layout].rows.length}, minmax(0, 1fr))`;
  b.tiles.forEach((t, i) => {
    const el = tileEls.get(t.id);
    if (!el) return;
    el.style.gridArea = i < n ? `t${i}` : '';
    el.classList.toggle('hidden', i >= n);
  });
}

function renderGrid() {
  const b = board();
  const n = capacity(b.layout);
  while (b.tiles.length < n) b.tiles.push({ id: uid(), url: '' });
  const grid = document.getElementById('grid');
  const wanted = new Set(b.tiles.map((t) => t.id));
  for (const [id, el] of tileEls) if (!wanted.has(id)) { el.remove(); tileEls.delete(id); }
  for (const t of b.tiles) {
    if (!tileEls.has(t.id)) {
      const el = tileEl(t);
      tileEls.set(t.id, el);
      grid.append(el);
    }
  }
  grid.classList.remove('has-max');
  placeTiles();
}

// ---------- Top bar ----------

function renderTabs() {
  const nav = document.getElementById('boardTabs');
  nav.replaceChildren(
    ...boards.list.map((b) => h('button', {
      class: `btab${b.id === boards.active ? ' active' : ''}`,
      title: 'Right-click to rename or delete',
      onclick: () => { if (b.id !== boards.active) { boards.active = b.id; save(); render(); } },
      oncontextmenu: (e) => { e.preventDefault(); boardMenu(b); },
    }, b.name)),
    h('button', { class: 'btab', title: 'New board', 'aria-label': 'New board', onclick: addBoard }, '+'),
  );
}

function addBoard() {
  const name = prompt('Name for the new board', 'Board')?.trim();
  if (!name) return;
  const b = { id: uid(), name, layout: '2x2', tiles: [] };
  boards.list.push(b);
  boards.active = b.id;
  save();
  render();
}

function boardMenu(b) {
  const choice = prompt(`Rename “${b.name}” (or type DELETE to remove it)`, b.name);
  if (choice == null) return;
  if (choice.trim() === 'DELETE') {
    if (boards.list.length === 1) return toast('You need at least one board.');
    boards.list = boards.list.filter((x) => x !== b);
    if (boards.active === b.id) boards.active = boards.list[0].id;
  } else if (choice.trim()) {
    b.name = choice.trim();
  }
  save();
  render();
}

function renderLayouts() {
  const box = document.getElementById('layoutPicker');
  box.replaceChildren(...Object.entries(LAYOUTS).map(([id, l]) => {
    const btn = h('button', { class: `layout-btn${board().layout === id ? ' active' : ''}`, title: l.label, 'aria-label': l.label, 'aria-pressed': String(board().layout === id) });
    btn.style.gridTemplateAreas = l.rows.map((r) => `"${r}"`).join(' ');
    for (const area of new Set(l.rows.join(' ').split(' '))) btn.append(Object.assign(h('span'), { style: `grid-area:${area}` }));
    btn.addEventListener('click', () => { board().layout = id; save(); render(); });
    return btn;
  }));
}

async function renderPin() {
  const pin = document.getElementById('pinBtn');
  if (!hasChrome || !chrome.tabs?.getCurrent) return;
  const tab = await chrome.tabs.getCurrent();
  pin.hidden = false;
  pin.disabled = !!tab?.pinned;
  pin.textContent = tab?.pinned ? '📌 Pinned' : 'Pin this board';
  pin.title = tab?.pinned ? 'This board stays open in a pinned tab' : 'Keep the board in a pinned tab so tiles keep playing';
  pin.onclick = async () => { await chrome.tabs.update(tab.id, { pinned: true }); renderPin(); };
}

function render() {
  renderTabs();
  renderLayouts();
  renderGrid();
}

// ---------- Boot ----------

async function boot() {
  await loadSettings();
  unblock = settings.boardUnblock !== false;
  boards = await Store.get('boards', null, 'sync') ?? DEFAULT();
  // Make sure the service worker has unblocked framing for this tab before any tile loads.
  if (hasChrome) await chrome.runtime.sendMessage({ type: 'board:frames' }).catch(() => {});
  render();
  renderPin();
  const mode = document.getElementById('modeSel');
  mode.value = unblock ? 'any' : 'embed';
  mode.addEventListener('change', () => setSetting('boardUnblock', mode.value === 'any'));
  if (hasChrome) chrome.tabs.onUpdated.addListener((id, info) => { if ('pinned' in info) renderPin(); });
  onSettings((p) => {
    if (p !== 'boardUnblock') return;
    unblock = settings.boardUnblock !== false;
    document.getElementById('modeSel').value = unblock ? 'any' : 'embed';
    chrome.runtime.sendMessage({ type: 'board:frames' }).then(() => {
      for (const t of board().tiles) { const el = tileEls.get(t.id); if (el && t.url) fillTile(el, t); }
      toast(unblock ? 'Loading almost any site' : 'Embed-friendly sites only');
    });
  });
}

boot();
