import { $, h, settings, onSettings, setSetting } from './state.js';
import { Store } from './store.js';
import { openUrl, registerPanel, registerShortcut, toast, togglePanel } from './ui.js';
import { wxDesc, wxIcon } from './weather.js';
import { describe, formatTime, headline } from './events-core.js';
import { isDone } from './habits-core.js';
import { DATE_STYLES } from './clock.js';
import { attachRingViz } from './ring-viz.js';

// Layout templates. Each one is a skeleton with slots; the page's live pieces (clock, greeting, focus, quote, ...)
// are moved into the slots, so they keep working exactly as in the Classic layout. Cards, docks and date styles are
// drawn here from the same data the panels use. Switching back puts every piece where it came from.

export const LAYOUTS = [
  { id: 'classic', name: 'Classic', about: 'Everything centered' },
  { id: 'editorial', name: 'Editorial', about: 'Greeting on the left, a big light clock', tagline: 'Make today count' },
  { id: 'glass', name: 'Glass card', about: 'Clock, weather and upcoming dates on one card, with a dock' },
  { id: 'band', name: 'Horizon band', about: 'Day and time across the bottom, the photo above', tagline: 'A new day. A higher purpose.' },
  { id: 'tiles', name: 'Tiles', about: 'A date tile beside the clock, with a dock', tagline: 'Discipline today · A better tomorrow' },
  { id: 'ring', name: 'Ring', about: 'A clock ring that counts the seconds, the verse beside it' },
  { id: 'dashboard', name: 'Dashboard', about: 'Greeting, search and live tiles', tagline: 'A more focused you' },
];
const BY_ID = new Map(LAYOUTS.map((l) => [l.id, l]));

// Slot name -> id of the live element that goes in it.
const MOVABLE = { clock: 'clockWrap', greeting: 'greeting', focus: 'focus', quote: 'quote', reminders: 'reminders', worldClocks: 'worldClocks', search: 'searchForm', sites: 'sitesPanel' };

// ---------- Icons (24 x 24 strokes, like the rest of the page) ----------

const ICONS = {
  mail: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m3.5 7 8.5 6 8.5-6"/>',
  calendar: '<rect x="3" y="5" width="18" height="16" rx="2"/><path d="M3 10h18M8 3v4M16 3v4"/>',
  tasks: '<path d="M10 6h10M10 12h10M10 18h10"/><path d="m3.5 6 1.5 1.5L7.5 5M3.5 12l1.5 1.5 2.5-2.5M3.5 18l1.5 1.5 2.5-2.5"/>',
  notes: '<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6M8 13h8M8 17h5"/>',
  habits: '<circle cx="12" cy="12" r="9"/><path d="m8 12.5 2.8 2.8L16 9.5"/>',
  links: '<path d="M10 14a4.5 4.5 0 0 0 6.4 0l3-3a4.5 4.5 0 0 0-6.4-6.4l-1 1"/><path d="M14 10a4.5 4.5 0 0 0-6.4 0l-3 3a4.5 4.5 0 0 0 6.4 6.4l1-1"/>',
  board: '<rect x="3" y="3" width="8" height="8" rx="1.5"/><rect x="13" y="3" width="8" height="8" rx="1.5"/><rect x="3" y="13" width="8" height="8" rx="1.5"/><rect x="13" y="13" width="8" height="8" rx="1.5"/>',
  window: '<rect x="3" y="8" width="13" height="11" rx="2"/><path d="M8 8V6a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-3"/>',
  focus: '<circle cx="12" cy="13" r="8"/><path d="M12 9v4l2.5 2.5M9.5 2.5h5"/>',
  settings: '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
};

function icon(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('class', 'lay-icon');
  svg.innerHTML = ICONS[name] ?? '';
  return svg;
}

// ---------- Dock and tile actions (they open the same panels as the bars) ----------

const press = (id) => () => $(id)?.click();
const panelOf = (name) => () => togglePanel(name);
// panel: the bar panel the button opens; show: the widget switch (Settings → Appearance) that hides it.
const ACTIONS = {
  mail: { label: 'Mail', run: () => {
    const url = settings.mailUrl || 'https://outlook.live.com/mail/';
    openUrl(url);
  } },
  calendar: { label: 'Calendar', panel: 'upcoming', show: 'upcoming', run: panelOf('upcoming') },
  tasks: { label: 'Tasks', panel: 'todo', show: 'todo', run: panelOf('todo') },
  notes: { label: 'Notes', panel: 'notes', show: 'notes', run: panelOf('notes') },
  habits: { label: 'Habits', panel: 'habits', show: 'habits', run: panelOf('habits') },
  links: { label: 'Links', panel: 'links', show: 'links', run: panelOf('links') },
  board: { label: 'Board', show: 'board', run: press('boardBtn') },
  window: { label: 'Window', panel: 'window', show: 'windows', run: panelOf('window') },
  focus: { label: 'Focus', run: () => document.querySelector('#modeBar [data-mode="timer"]')?.click() },
  settings: { label: 'Settings', run: press('settingsBtn') },
};

// #17: a widget turned off in Settings doesn't get a dock button, tile or card either.
const SHOW_KEY = { 'upcoming-card': 'upcoming', 'weather-card': 'weather', 'weather-mini': 'weather' };
const enabled = (key) => {
  const show = ACTIONS[key]?.show ?? SHOW_KEY[key];
  return !show || settings.show[show] !== false;
};

function dock(names) {
  return names.filter(enabled).map((n) => h('button', {
    class: 'dock-btn', type: 'button', 'data-action': n, 'data-panel': ACTIONS[n].panel ?? null, title: ACTIONS[n].label, onclick: ACTIONS[n].run,
  }, icon(n), h('span', {}, ACTIONS[n].label)));
}

// ---------- Templates ----------

const slot = (name, cls = '') => h('div', { class: `slot slot-${name} ${cls}`.trim(), 'data-slot': name });
const dyn = (kind, cls = '') => h('div', { class: `dyn ${cls}`.trim(), 'data-dyn': kind });
const docked = (names, cls) => h('nav', { class: `dock ${cls}`, 'aria-label': 'Shortcuts' }, ...dock(names));

const TEMPLATES = {
  editorial: () => h('div', { class: 'lay lay-editorial' },
    h('div', { class: 'ed-left' }, slot('greeting'), h('div', { class: 'ed-rule' }), slot('focus'), slot('quote'), slot('reminders')),
    h('div', { class: 'ed-center' }, dyn('date-caps', 'lay-caps'), slot('clock'), dyn('tagline', 'lay-caps lay-tagline'), slot('worldClocks'), slot('sites')),
    h('div', { class: 'ed-right' })),

  glass: () => h('div', { class: 'lay lay-glass' },
    h('div', { class: 'glass-card lay-surface' },
      h('div', { class: 'gl-main' }, slot('greeting'), slot('clock'), dyn('date-full', 'gl-date'), slot('quote'), slot('focus'), slot('reminders')),
      h('div', { class: 'gl-side' }, dyn('weather-card', 'lay-card'), dyn('upcoming-card', 'lay-card')),
      slot('sites', 'gl-sites'),
      docked(['mail', 'tasks', 'notes', 'habits', 'board', 'focus'], 'gl-dock'))),

  band: () => h('div', { class: 'lay lay-band' },
    h('div', { class: 'band-top' }, slot('greeting'), slot('focus'), slot('reminders'), slot('sites')),
    h('div', { class: 'band' },
      h('div', { class: 'band-left' }, dyn('date-split'), dyn('weather-mini', 'band-wx')),
      h('div', { class: 'band-divider' }),
      h('div', { class: 'band-right' }, slot('clock'), dyn('tagline', 'lay-caps lay-tagline'), slot('worldClocks')))),

  tiles: () => h('div', { class: 'lay lay-tiles' },
    h('div', { class: 'tiles-card lay-surface' },
      h('div', { class: 'tiles-head' }, slot('greeting'), dyn('tagline', 'lay-caps lay-tagline')),
      h('div', { class: 'tiles-row' },
        dyn('date-tile', 'date-tile lay-card'),
        h('div', { class: 'tiles-clock lay-card' }, slot('clock'), h('div', { class: 'tiles-rule' }), slot('quote'))),
      slot('focus'), slot('reminders'), slot('sites'),
      docked(['mail', 'calendar', 'tasks', 'notes', 'habits'], 'tiles-dock'))),

  ring: () => h('div', { class: 'lay lay-ring' },
    h('div', { class: 'ring-row' },
      h('div', { class: 'ring' }, h('div', { class: 'ring-disk' }), ringSvg(),
        h('div', { class: 'ring-inner' }, dyn('date-ring', 'lay-caps ring-date'), slot('clock'))),
      h('div', { class: 'ring-side' }, slot('greeting'), h('div', { class: 'ring-mark', 'aria-hidden': 'true' }, '“'), slot('quote'), slot('focus'), slot('reminders'))),
    slot('sites'),
    docked(['links', 'board', 'notes', 'calendar', 'focus'], 'ring-dock')),

  dashboard: () => h('div', { class: 'lay lay-dash' },
    h('div', { class: 'dash-head' }, h('div', { class: 'dash-hello' }, slot('greeting'), dyn('date-caps', 'lay-caps dash-date')), slot('clock')),
    slot('search', 'dash-search'),
    dyn('tiles', 'dash-tiles'),
    slot('sites'),
    h('div', { class: 'dash-foot' }, slot('focus'), slot('reminders'), dyn('tagline', 'lay-caps lay-tagline'))),
};

function ringSvg() {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 200 200');
  svg.setAttribute('class', 'ring-svg');
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = '<circle class="ring-track" cx="100" cy="100" r="94"/><circle class="ring-prog" cx="100" cy="100" r="94" pathLength="60"/>';
  return svg;
}

// ---------- Live content ----------

const fmt = (opts, d) => new Intl.DateTimeFormat(undefined, opts).format(d);
const dateOpts = () => DATE_STYLES[settings.dateStyle] ?? DATE_STYLES.long;

function tagline() {
  if (settings.show.tagline === false) return '';
  return settings.tagline?.trim() || BY_ID.get(active)?.tagline || '';
}

async function loadData() {
  const [weather, todos, sync] = await Promise.all([
    Store.get('weather', null, 'local'), Store.get('todos', [], 'local'), Store.getAll('sync'),
  ]);
  const events = [];
  const habits = [];
  for (const [k, v] of Object.entries(sync)) {
    if (k.startsWith('event:')) events.push(v);
    else if (k.startsWith('habit:')) habits.push(v);
  }
  return { weather, todos, events, habits };
}

function upcoming(events, limit) {
  return events.map((ev) => ({ ev, info: describe(ev) }))
    .filter(({ info }) => info.days >= 0 && info.days <= 60)
    .sort((a, b) => a.info.days - b.info.days || (a.ev.time || '').localeCompare(b.ev.time || ''))
    .slice(0, limit);
}

function whenText({ ev, info }) {
  if (info.days === 0) return ev.time ? formatTime(ev.time, settings.hour24) : 'Today';
  if (info.days === 1) return ev.time ? `Tmrw ${formatTime(ev.time, settings.hour24)}` : 'Tomorrow';
  return info.occ.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

function weatherBits(w) {
  if (!w?.current) return null;
  const c = w.current;
  const d = w.daily?.[0];
  return {
    icon: wxIcon(c.code, c.isDay), temp: `${Math.round(c.temp)}°`, place: w.place || '', desc: wxDesc(c.code),
    hilo: d ? `H ${Math.round(d.max)}°  L ${Math.round(d.min)}°` : '',
  };
}

const RENDER = {
  'date-caps': (now) => [fmt(dateOpts(), now)],
  'date-full': (now) => [fmt(dateOpts(), now)],
  'date-split': (now) => [
    h('div', { class: 'lay-weekday' }, fmt({ weekday: 'long' }, now)),
    h('div', { class: 'lay-fulldate' }, fmt({ month: 'long', day: 'numeric', year: 'numeric' }, now)),
  ],
  'date-tile': (now) => [
    h('div', { class: 'dt-mon' }, fmt({ month: 'short' }, now).toUpperCase()),
    h('div', { class: 'dt-day' }, String(now.getDate())),
    h('div', { class: 'dt-wd' }, fmt({ weekday: 'long' }, now).toUpperCase()),
    h('div', { class: 'dt-yr' }, String(now.getFullYear())),
  ],
  'date-ring': (now) => [fmt(dateOpts(), now)],
  tagline: () => [tagline()],
  'weather-mini': (now, data) => {
    const w = weatherBits(data.weather);
    if (!w) {
      return [h('button', { class: 'wx-mini', type: 'button', 'data-panel': 'weather', onclick: panelOf('weather'), title: 'Choose a city for weather' },
        h('span', { class: 'wx-mini-icon' }, '🌡️'), h('span', { class: 'wx-mini-place' }, 'Set location'))];
    }
    return [h('button', { class: 'wx-mini', type: 'button', 'data-panel': 'weather', onclick: panelOf('weather'), title: w.desc },
      h('span', { class: 'wx-mini-icon' }, w.icon), h('span', { class: 'wx-mini-temp' }, w.temp), h('span', { class: 'wx-mini-place' }, w.place))];
  },
  'weather-card': (now, data) => {
    const w = weatherBits(data.weather);
    if (!w) {
      return [h('button', { class: 'card-btn', type: 'button', 'data-panel': 'weather', onclick: panelOf('weather') },
        h('div', { class: 'card-title' }, 'Weather'), h('div', { class: 'muted small' }, 'Choose a city or allow location'))];
    }
    return [h('button', { class: 'card-btn wx-card', type: 'button', 'data-panel': 'weather', onclick: panelOf('weather'), title: 'Forecast' },
      h('span', { class: 'wx-card-icon' }, w.icon), h('span', { class: 'wx-card-temp' }, w.temp),
      h('span', { class: 'wx-card-meta' }, h('span', {}, w.place), h('span', { class: 'muted' }, w.desc), h('span', { class: 'muted' }, w.hilo)))];
  },
  'upcoming-card': (now, data) => {
    const pinned = data.events.map((ev) => ({ ev, info: describe(ev) })).filter(({ ev, info }) => ev.pin && info.days >= 0)
      .sort((a, b) => a.info.days - b.info.days).slice(0, settings.upcomingChips ?? 3);
    const seen = new Set();
    const list = [...pinned, ...upcoming(data.events, 3)].filter((x) => !seen.has(x.ev.id) && seen.add(x.ev.id))
      .sort((a, b) => a.info.days - b.info.days).slice(0, Math.max(3, pinned.length));
    const when = (x) => (x.ev.pin && x.info.days > 1 ? `${x.info.days} days` : whenText(x));
    return [
      h('div', { class: 'card-head' },
        h('button', { class: 'card-link', type: 'button', 'data-panel': 'upcoming', onclick: panelOf('upcoming') }, icon('calendar'), 'Upcoming'),
        h('button', { class: 'card-add', type: 'button', 'data-panel': 'upcoming', title: 'Add a date', 'aria-label': 'Add a date', onclick: () => { togglePanel('upcoming', true); $('upcomingAdd')?.click(); } }, icon('plus'))),
      list.length
        ? h('ul', { class: 'up-list' }, list.map((x) => h('li', {}, h('span', { class: 'up-when' }, when(x)), h('span', { class: 'up-what' }, headline(x.ev, x.info)))))
        : h('div', { class: 'muted small' }, 'Nothing in the next two months.'),
    ];
  },
  tiles: (now, data) => {
    const w = weatherBits(data.weather);
    const next = upcoming(data.events, 3);
    const todayCount = next.filter((x) => x.info.days === 0).length;
    const open = data.todos.filter((t) => !t.done && !t.doneAt).length;
    const day = now.getDay();
    const due = data.habits.filter((hb) => !hb.days || hb.days.includes(day));
    const done = due.filter((hb) => isDone(hb, now)).length;
    const tile = (key, panel, iconEl, title, sub, onclick) => (enabled(key) ? h('button', { class: 'tile-btn lay-card', type: 'button', 'data-panel': panel, onclick },
      iconEl, h('span', { class: 'tile-text' }, h('span', { class: 'tile-title' }, title), h('span', { class: 'tile-sub' }, sub))) : null);
    return [
      tile('weather-card', 'weather', h('span', { class: 'tile-emoji' }, w?.icon ?? '🌡️'), w ? w.temp : 'Weather', w ? w.place : 'Set location', panelOf('weather')),
      tile('calendar', 'upcoming', icon('calendar'), 'Calendar', todayCount ? `${todayCount} today` : next[0] ? `Next: ${whenText(next[0])}` : 'Nothing soon', ACTIONS.calendar.run),
      tile('tasks', 'todo', icon('tasks'), 'Tasks', open ? `${open} open` : 'All done', ACTIONS.tasks.run),
      tile('habits', 'habits', icon('habits'), 'Habits', due.length ? `${done}/${due.length} today` : 'None today', ACTIONS.habits.run),
      tile('links', 'links', icon('links'), 'Links', 'Your sites', ACTIONS.links.run),
    ].filter(Boolean);
  },
};

// ---------- Applying a layout ----------

let layer;
let active = 'classic';
const homes = new Map(); // element id -> comment node marking where it lives in the Classic layout
let ringTimer;
let refreshTimer;

function remember() {
  for (const id of Object.values(MOVABLE)) {
    const el = $(id);
    if (!el || homes.has(id)) continue;
    const mark = document.createComment(`home of #${id}`);
    el.before(mark);
    homes.set(id, mark);
  }
}

function restore() {
  for (const [id, mark] of homes) {
    const el = $(id);
    if (el && el.dataset.floating !== "true" && el.previousSibling !== mark) mark.after(el);
  }
}

// Templates need a name for the greeting slots; without one the Classic page asks for it first.
const wanted = () => (settings.name && BY_ID.has(settings.layout) ? settings.layout : 'classic');

let previewing = null; // a layout shown while hovering its card in the picker, not saved

export function applyLayout() {
  show(previewing ?? wanted());
  markPicked();
}

// A layout's dock buttons and cards replace the matching buttons in the top and bottom bars instead of repeating
// them. Only the buttons hide: their anchors stay, so the panels still open from the same place.
const TAKES_OVER = {
  links: ['linksBtn'], board: ['boardBtn'], window: ['windowBtn'], notes: ['notesBtn'], tasks: ['todoBtn'],
  habits: ['habitsBtn'], calendar: ['upcomingBtn'], // the settings gear always stays (bottom left)
  'weather-card': ['weatherBtn'], 'weather-mini': ['weatherBtn'], 'upcoming-card': ['upcomingBtn', 'countdowns'],
  tiles: ['weatherBtn', 'upcomingBtn', 'todoBtn', 'habitsBtn', 'linksBtn'],
};

function hideTakenOver(tpl) {
  const keys = [...tpl.querySelectorAll('.dock-btn[data-action]')].map((b) => b.dataset.action)
    .concat([...tpl.querySelectorAll('[data-dyn]')].map((d) => d.dataset.dyn).filter(enabled));
  for (const id of new Set(keys.flatMap((k) => TAKES_OVER[k] ?? []))) $(id)?.classList.add('lay-taken');
}

function show(id) {
  for (const el of document.querySelectorAll('.lay-taken')) el.classList.remove('lay-taken');
  restore();
  layer.replaceChildren();
  clearInterval(ringTimer);
  attachRingViz(null);
  active = id;
  document.body.dataset.layout = id;
  document.body.classList.toggle('layout-on', id !== 'classic');
  if (id === 'classic') return;
  const tpl = TEMPLATES[id]();
  for (const s of tpl.querySelectorAll('[data-slot]')) {
    const el = $(MOVABLE[s.dataset.slot]);
    if (el && el.dataset.floating !== "true") s.append(el);
  }
  layer.append(tpl);
  hideTakenOver(tpl);
  refresh();
  if (id === 'ring') startRing();
}

async function refresh() {
  if (active === 'classic') return;
  const now = new Date();
  const needsData = layer.querySelector('[data-dyn="weather-card"], [data-dyn="weather-mini"], [data-dyn="upcoming-card"], [data-dyn="tiles"]');
  const data = needsData ? await loadData() : {};
  for (const el of layer.querySelectorAll('[data-dyn]')) {
    const hidden = (el.dataset.dyn.startsWith('date-') && settings.show.date === false) || !enabled(el.dataset.dyn);
    const out = hidden ? [] : RENDER[el.dataset.dyn]?.(now, data) ?? [];
    el.replaceChildren(...out);
    el.classList.toggle('empty', !out.length || (out.length === 1 && out[0] === ''));
  }
}

const refreshSoon = () => { clearTimeout(refreshTimer); refreshTimer = setTimeout(refresh, 250); };

function startRing() {
  const prog = layer.querySelector('.ring-prog');
  if (!prog) return;
  attachRingViz(layer.querySelector('.ring'));
  const tick = () => {
    const s = new Date().getSeconds();
    // Jump back to empty at the top of the minute instead of animating backwards.
    prog.style.transition = s === 0 ? 'none' : '';
    prog.style.strokeDashoffset = String(60 - (s === 0 ? 0.001 : s));
  };
  tick();
  ringTimer = setInterval(tick, 1000);
}

// ---------- Picker: preview cards drawn over your own photo ----------

// Wireframe sketches of each layout (160 x 100). "s" shapes are solid text/clock, "p" are frosted panels.
const R = (x, y, w, hh, c = 's', rx = 1.5) => `<rect class="${c}" x="${x}" y="${y}" width="${w}" height="${hh}" rx="${rx}"/>`;
const BARS = R(6, 6, 30, 2.5, 'd') + R(128, 6, 26, 2.5, 'd') + R(6, 92, 16, 2.5, 'd') + R(136, 92, 18, 2.5, 'd');
const THUMBS = {
  classic: BARS + R(56, 26, 48, 17, 's', 3) + R(63, 47, 34, 3) + R(44, 56, 72, 6, 's', 3) + R(56, 67, 48, 3.5) + R(54, 92, 52, 2.5, 'd'),
  editorial: BARS + R(12, 32, 32, 5) + R(12, 40, 26, 9) + R(12, 53, 10, 1.4) + R(12, 58, 36, 3) + R(12, 65, 40, 2.4, 'd') + R(12, 69, 30, 2.4, 'd')
    + R(72, 30, 44, 1.8, 'd') + R(72, 35, 58, 19, 'o', 2) + R(72, 58, 40, 1.8, 'd'),
  glass: BARS + R(16, 17, 128, 68, 'p', 6) + R(24, 25, 40, 14, 's', 2) + R(24, 42, 36, 3) + R(24, 49, 46, 2.4, 'd') + R(24, 54, 34, 3)
    + R(94, 25, 42, 13, 'p', 3) + R(94, 41, 42, 20, 'p', 3) + R(24, 67, 112, 11, 'p', 3)
    + [0, 1, 2, 3, 4, 5].map((i) => R(34 + i * 18, 70.5, 6, 4, 's', 1)).join(''),
  band: BARS + R(0, 54, 160, 46, 'g', 0) + R(12, 60, 40, 9) + R(12, 72, 32, 3) + R(12, 79, 18, 3, 'd') + R(80, 59, 0.8, 26)
    + R(98, 59, 50, 18, 's', 2) + R(104, 81, 44, 1.8, 'd'),
  tiles: BARS + R(20, 15, 120, 72, 'p', 6) + R(26, 21, 36, 4) + R(110, 22, 24, 1.6, 'd') + R(26, 30, 30, 30, 'p', 3) + R(34, 36, 14, 4, 'd')
    + R(32, 42, 18, 10) + R(34, 54, 14, 2, 'd') + R(60, 30, 74, 30, 'p', 3) + R(66, 36, 34, 11) + R(66, 49, 8, 1.2) + R(66, 53, 50, 2.4, 'd')
    + [0, 1, 2, 3, 4].map((i) => R(26 + i * 21.8, 67, 20, 14, 'p', 2)).join(''),
  ring: BARS + '<circle class="p" cx="56" cy="46" r="22"/><path class="arc" d="M56 24 A22 22 0 0 1 77 40"/>' + R(47, 35, 18, 1.8, 'd') + R(44, 41, 24, 9) + R(52, 53, 8, 2, 'd')
    + R(88, 30, 0.8, 34, 'd') + R(94, 31, 8, 6) + R(94, 41, 46, 2.6) + R(94, 46, 38, 2.6) + R(94, 53, 30, 2, 'd')
    + [0, 1, 2, 3, 4].map((i) => `<circle class="s" cx="${44 + i * 18}" cy="80" r="2.6"/>`).join(''),
  dashboard: BARS + R(14, 20, 54, 7) + R(14, 30, 34, 1.8, 'd') + R(112, 18, 34, 13) + R(14, 37, 132, 9, 'p', 3)
    + [0, 1, 2, 3, 4].map((i) => R(14 + i * 26.6, 51, 24.6, 15, 'p', 2.5)).join('') + R(14, 72, 40, 3) + R(110, 73, 36, 1.8, 'd'),
};

function thumb(id) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 160 100');
  svg.setAttribute('class', 'lp-svg');
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = THUMBS[id] ?? '';
  return svg;
}

const pickers = new Set();

function markPicked() {
  for (const el of pickers) {
    for (const b of el.querySelectorAll('.lp-card')) {
      b.setAttribute('aria-pressed', String(b.dataset.layout === (settings.layout || 'classic')));
      b.classList.toggle('previewing', b.dataset.layout === previewing);
    }
  }
}

// Hover (or keyboard focus) shows a layout on the page behind the panel; leaving puts yours back; click keeps it.
function preview(id) {
  if (!settings.name || previewing === id) return;
  previewing = id === wanted() ? null : id;
  show(previewing ?? wanted());
  markPicked();
}

function endPreview() {
  if (previewing === null) return;
  previewing = null;
  show(wanted());
  markPicked();
}

function renderPicker(el, { live }) {
  const photo = getComputedStyle($('bg')).backgroundImage;
  const grid = h('div', { class: 'layout-picker' }, LAYOUTS.map((l) => h('button', {
    class: 'lp-card', type: 'button', 'data-layout': l.id, title: l.about,
    onclick: async () => {
      previewing = null;
      await setSetting('layout', l.id);
      if (!settings.name && l.id !== 'classic') toast(NEED_NAME);
      else if (live) toast(`Layout: ${l.name}`);
    },
    onmouseenter: live ? () => preview(l.id) : null,
    onfocus: live ? () => preview(l.id) : null,
  }, h('div', { class: 'lp-thumb', style: photo && photo !== 'none' ? `background-image: ${photo}` : '' }, thumb(l.id)),
  h('div', { class: 'lp-name' }, l.name), h('div', { class: 'lp-about' }, l.about))));
  if (live) grid.addEventListener('mouseleave', endPreview);
  el.replaceChildren(...(live ? [h('div', { class: 'panel-head' }, h('span', {}, 'Layout'), h('span', { class: 'muted small' }, 'Hover to preview · click to keep · Y')), grid] : [grid]));
  pickers.add(el);
  markPicked();
  if (!settings.name) el.append(h('p', { class: 'muted small' }, NEED_NAME));
}

// The strip opens upward from its button but centers on the window, staying 16 px inside both edges.
function placeStrip(panel) {
  panel.style.left = '0px';
  const anchor = panel.parentElement.getBoundingClientRect();
  const width = panel.offsetWidth;
  const left = Math.min(Math.max(16, (innerWidth - width) / 2), Math.max(16, innerWidth - width - 16));
  panel.style.left = `${left - anchor.left}px`;
}

const NEED_NAME = 'Layouts greet you by name: type your name on the new tab (or in Settings → General) first.';

function cycle() {
  if (!settings.name) return toast(NEED_NAME);
  const i = LAYOUTS.findIndex((l) => l.id === settings.layout);
  const next = LAYOUTS[(i + 1) % LAYOUTS.length];
  setSetting('layout', next.id);
  toast(`Layout: ${next.name}`);
}

export function initLayouts() {
  layer = $('layoutLayer');
  remember();
  applyLayout();
  // The picker on the landing page (bottom-left button) previews live; the one in Settings just picks.
  const panel = $('layoutPanel');
  if (panel) {
    registerPanel('layouts', 'layoutBtn', 'layoutPanel', () => { renderPicker(panel, { live: true }); placeStrip(panel); });
    window.addEventListener('resize', () => { if (!panel.classList.contains('hidden')) placeStrip(panel); });
    new MutationObserver(() => { if (panel.classList.contains('hidden')) endPreview(); }).observe(panel, { attributes: true, attributeFilter: ['class'] });
  }
  if ($('layoutPicker')) renderPicker($('layoutPicker'), { live: false });
  let lastMinute = new Date().getMinutes();
  setInterval(() => {
    const m = new Date().getMinutes();
    if (m !== lastMinute) { lastMinute = m; refresh(); }
  }, 5000);
  window.addEventListener('newday', refresh);
  onSettings((path) => {
    // Widget switches change which dock buttons and tiles exist, so the template is rebuilt.
    if (path === 'layout' || path === 'name' || (path.startsWith('show.') && !['show.tagline', 'show.date', 'show.version'].includes(path))) applyLayout();
    else if (['tagline', 'show.tagline', 'show.date', 'dateStyle', 'hour24', 'unit', 'mailUrl', 'upcomingChips'].includes(path)) refresh();
  });
  Store.onChange((key) => {
    if (key === 'weather' || key === 'todos' || key.startsWith('event:') || key.startsWith('habit:')) refreshSoon();
  });
  registerShortcut('y', 'Next layout', cycle, 'Y');
}
