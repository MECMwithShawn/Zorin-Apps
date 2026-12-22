import { BOUNDS_KEYS, stampBounds, stampLegacy, viewSize } from './bounds-fit.js';
import { Store } from './store.js';
import { DEFAULT_POMO } from './pomodoro-core.js';

export const $ = (id) => document.getElementById(id);

export const today = () => new Date().toLocaleDateString('en-CA'); // local YYYY-MM-DD

export const uid = () => Date.now().toString(36) + Math.random().toString(36).slice(2, 6);

export function hash(str) {
  let h = 2166136261;
  for (let i = 0; i < str.length; i++) { h ^= str.charCodeAt(i); h = Math.imul(h, 16777619); }
  return h >>> 0;
}

// Tiny element builder: h('button', { class: 'x', onclick }, 'label', child)
export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2), v);
    else if (k in el && !k.includes('-')) el[k] = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  el.append(...children.flat().filter((c) => c != null && c !== false));
  return el;
}

export const DEFAULTS = {
  settingsVersion: 5,
  name: '',
  greetingMode: 'greeting', // greeting | mantra | mix
  mantras: [],
  hour24: false,
  showSeconds: false,
  layout: 'ring', // classic | editorial | glass | band | tiles | ring | dashboard (js/layouts.js)
  tagline: '', // empty: the layout's own
  mailUrl: 'https://outlook.live.com/mail/',
  commandBounds: null,
  dashboardStack: false,
  dashboardStackFirst: 'command',
  dashboardPanelOrder: null,
  sitesBounds: null,
  calendarVisible: true,
  calendarBounds: null,
  calendarGlass: 25,
  newsVisible: true, // World news headlines card
  newsBounds: null,
  newsGlass: 25,
  newsSources: ['bbc', 'npr', 'nyt', 'guardian', 'aljazeera'], // ids in js/news-card.js
  commandHiddenApps: [],
  commandAppOrder: [],
  commandLayout: 'floating',
  commandMailAlerts: true,
  mailCardVisible: false,
  mailCardBounds: null,
  mailCardGlass: 35,
  mailCardSummaries: true, // floating | dock | cards | hidden
  resourceStyle: 'nebula',
  resourceDetailViews: {disks:'list',activity:'list',network:'list',sensors:'list'},
  resourcePosition: 'right',
  resourceBounds: null, // preferred floating position and size in pixels
  resourceGlass: null, // follows greeting glass until adjusted; 0 removes the surface
  sitesCount: '8', // common sites row: how many icons
  sitesSource: 'both', // both (my Links, then most visited) | links
  musicGlass: 80, // Music panel background opacity; 0 removes the glass surface
  keepPinnedCopy: true, // keep a copy of the pinned song on this computer after its first play
  vizStyle: 'wave', // Ring layout music visualizer: wave | bars | ripples | particles | off
  dateStyle: 'long', // day and date under the clock: long | full | short | numeric
  clockSize: 'm',
  font: 'sans',
  dim: 20,
  cardGlass: 22, // the glass card behind text on photos (Ring layout): 0 = off, up to 60
  unit: 'F',
  city: null, // { name, lat, lon }; null = geolocation
  background: 'timeofday', // timeofday | bing | spotlight | daily (Unsplash) | favorites | mine | gradient
  rotate: 'day', // day | tab
  quoteSource: 'bible', // all | builtin | custom | favorites | bible (verse of the day) | mix
  bibleVersion: 'KJV',
  esvKey: '',
  boardUnblock: true, // Board tiles: true = load almost any site, false = embed-friendly sites only
  search: 'default',
  linksNewTab: false,
  stashClose: true, // close tabs after stashing them
  stashKeep: false, // keep a stash after restoring it
  centerMode: 'clock',
  breathe: 'box',
  remindHour: 9,
  upcomingChips: 3,
  worldClocks: [],
  bookmarks: { chromeTab: true, other: true, iconsOnly: false },
  favbar: { enabled: false, mode: 'pinned', look: 'glass', sites: {} }, // favorites bar on websites; sites: { host: 'pinned' | 'reveal' | 'off' }
  pomo: { ...DEFAULT_POMO },
  sound: { type: 'rain', volume: 0.5 },
  show: {
    bookmarks: true, links: false, search: true, weather: true, upcoming: true,
    modes: true, clock: true, worldClocks: true, greeting: true, focus: true,
    reminders: true, quote: true, todo: true, notes: true, sounds: true, habits: true, stash: true, board: false, windows: true, version: true, date: true, tagline: true, music: true, sites: true, resources: false,
  },
};
const NESTED = ['show', 'pomo', 'sound', 'bookmarks', 'favbar'];

// Settings that stay on this computer. They live under their own name in chrome.storage.local, never in the synced
// settings object (Brave Sync copies that to every signed-in device) and never in backups (js/backup.js).
export const LOCAL_SETTINGS = ['esvKey'];
const omitLocal = (s) => Object.fromEntries(Object.entries(s).filter(([k]) => !LOCAL_SETTINGS.includes(k)));
const saveSynced = () => Store.set('settings', omitLocal(settings), 'sync');

// Reads the local-only settings. Values that older versions wrote into the synced object move here (when this
// computer has none of its own) and are then removed from sync. Returns { values, moved }.
async function loadLocalSettings(saved) {
  const values = {};
  let moved = false;
  for (const k of LOCAL_SETTINGS) {
    let v = await Store.get(k, undefined, 'local');
    if (k in saved) {
      const synced = saved[k];
      try {
        if ((v === undefined || v === '') && synced != null && synced !== '') { await Store.set(k, synced, 'local'); v = synced; }
        delete saved[k];
        moved = true;
      } catch (err) {
        console.warn(`Couldn't move ${k} to this computer:`, err); // leave it in sync and try again next time
        if (v === undefined) v = synced;
      }
    }
    if (v !== undefined) values[k] = v;
  }
  return { values, moved };
}

export let settings = structuredClone(DEFAULTS);
const listeners = new Set();

export async function loadSettings() {
  const saved = await Store.get('settings', {}, 'sync');
  // Before 0.3 the only online source (Unsplash) was the default rather than a choice; 0.3 defaults to Bing.
  if ((saved.settingsVersion ?? 0) < 3) {
    if (['photo', 'daily', undefined].includes(saved.background)) saved.background = 'bing';
    saved.settingsVersion = 3;
  }
  // 0.5 themes photos by time of day (sunrise, daylight = Bing's image, sunset, night); Bing was the default before.
  if ((saved.settingsVersion ?? 0) < 4) {
    if (saved.background === 'bing') saved.background = 'timeofday';
    saved.settingsVersion = 4;
  }
  // 0.6.5 brings back the daily Bible verse as the default; profiles still on the old default (quotes) switch to it.
  if ((saved.settingsVersion ?? 0) < 5) {
    if ([undefined, 'all'].includes(saved.quoteSource)) saved.quoteSource = 'bible';
    saved.settingsVersion = 5;
  }
  const local = await loadLocalSettings(saved);
  settings = { ...structuredClone(DEFAULTS), ...saved, ...local.values };
  for (const k of NESTED) settings[k] = { ...DEFAULTS[k], ...saved[k] };
  let resave = local.moved;
  // Card positions from before 0.6.16 have no window size. While this window holds them all it is, as far as
  // anyone can tell, the one they were arranged in: record it so other screens can scale from it exactly.
  if (typeof document !== 'undefined' && document.documentElement.clientWidth > 200) {
    const view = viewSize(), stamps = stampLegacy(settings, view), list = Object.values(stamps);
    if (list.length && list.every(b => b.vw === view.width && b.vh === view.height)) {
      Object.assign(settings, stamps);
      resave = true;
    }
  }
  if (resave) await saveSynced();
}

export const getPath = (path) => path.split('.').reduce((o, k) => o?.[k], settings);

export async function setSetting(path, value) {
  if (LOCAL_SETTINGS.includes(path)) {
    settings[path] = value;
    await Store.set(path, value, 'local');
    for (const fn of listeners) fn(path, value);
    return;
  }
  // Card positions remember the window size they were saved in (js/bounds-fit.js).
  if (BOUNDS_KEYS.includes(path) && value && typeof value === 'object' && typeof document !== 'undefined') {
    Object.assign(settings, stampLegacy(settings));
    value = stampBounds(value);
  }
  const keys = path.split('.');
  const last = keys.pop();
  keys.reduce((o, k) => o[k], settings)[last] = value;
  await saveSynced();
  for (const fn of listeners) fn(path, value);
}

export const onSettings = (fn) => listeners.add(fn);

// Settings changed in another tab (or on another synced device): adopt them and notify per changed path.
Store.onChange((key, value, area) => {
  if (area === 'local' && LOCAL_SETTINGS.includes(key)) {
    const v = value ?? DEFAULTS[key];
    if (JSON.stringify(v) === JSON.stringify(settings[key])) return; // our own write echoing back
    settings = { ...settings, [key]: v };
    for (const fn of listeners) fn(key, v);
    return;
  }
  if (key !== 'settings' || area !== 'sync' || !value) return;
  const old = settings;
  const next = { ...structuredClone(DEFAULTS), ...value };
  for (const k of NESTED) next[k] = { ...DEFAULTS[k], ...value[k] };
  // Local-only settings never come from sync, even if a device on an older version still writes them there.
  for (const k of LOCAL_SETTINGS) next[k] = old[k];
  const changed = [];
  for (const k of Object.keys(next)) {
    if (NESTED.includes(k)) {
      for (const sub of Object.keys(next[k])) {
        if (JSON.stringify(next[k][sub]) !== JSON.stringify(old[k]?.[sub])) changed.push(`${k}.${sub}`);
      }
    } else if (JSON.stringify(next[k]) !== JSON.stringify(old[k])) changed.push(k);
  }
  if (!changed.length) return; // our own write echoing back
  settings = next;
  for (const path of changed) for (const fn of listeners) fn(path, getPath(path));
});
