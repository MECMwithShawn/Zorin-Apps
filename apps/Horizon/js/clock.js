import { $, h, settings, today, onSettings, setSetting } from './state.js';
import { MANTRAS } from './data.js';
import { showMenu } from './ui.js';
import { VIZ_STYLES } from './ring-viz.js';

let lastMinute = -1;
let currentDay = today();
let mantra = null;
let editingName = false;

function renderClock(now) {
  let hr = now.getHours();
  let suffix = '';
  if (!settings.hour24) {
    suffix = hr < 12 ? 'AM' : 'PM';
    hr = hr % 12 || 12;
  }
  const mm = String(now.getMinutes()).padStart(2, '0');
  const ss = settings.showSeconds ? `:${String(now.getSeconds()).padStart(2, '0')}` : '';
  $('clock').textContent = `${hr}:${mm}${ss}`;
  $('clockWrap').classList.toggle('secs', !!ss);
  $('ampm').textContent = suffix;
}

export function formatZoneTime(now, tz) {
  try {
    return new Intl.DateTimeFormat('en-US', {
      hour: 'numeric', minute: '2-digit', hourCycle: settings.hour24 ? 'h23' : 'h12', timeZone: tz,
    }).format(now);
  } catch {
    return '—';
  }
}

export const DATE_STYLES = {
  long: { weekday: 'long', month: 'long', day: 'numeric' },
  full: { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' },
  short: { weekday: 'short', month: 'short', day: 'numeric' },
  numeric: { weekday: 'short', month: 'numeric', day: 'numeric' },
};

// "Monday, January 5" in the browser's language, with the weekday in bold.
function renderDate(now) {
  const el = $('dateLine');
  if (!el) return;
  const parts = new Intl.DateTimeFormat(undefined, DATE_STYLES[settings.dateStyle] ?? DATE_STYLES.long).formatToParts(now);
  el.replaceChildren(...parts.map((p) => (p.type === 'weekday' ? h('span', { class: 'date-day' }, p.value) : p.value)));
  el.title = now.toLocaleDateString(undefined, DATE_STYLES.full);
}

function renderWorldClocks(now) {
  $('worldClocks').replaceChildren(...settings.worldClocks.map((c) => h('span', { class: 'world-clock', title: c.tz },
    h('span', { class: 'wc-label' }, c.label), h('span', { class: 'wc-time' }, formatZoneTime(now, c.tz)))));
}

function chooseMantra() {
  const pool = [...MANTRAS, ...settings.mantras];
  const mode = settings.greetingMode;
  const use = mode === 'mantra' || (mode === 'mix' && Math.random() < 0.35);
  mantra = use ? pool[Math.floor(Math.random() * pool.length)] : null;
}

export function renderGreeting() {
  document.body.classList.toggle('no-name', !settings.name);
  if (editingName) return;
  const g = $('greeting');
  if (mantra) {
    g.replaceChildren(mantra);
    return;
  }
  const hr = new Date().getHours();
  const part = hr < 5 ? 'evening' : hr < 12 ? 'morning' : hr < 17 ? 'afternoon' : 'evening';
  const name = h('span', { class: 'name', title: 'Double-click to edit', ondblclick: editName }, settings.name);
  // Two spans so layouts can style them apart (Editorial puts the name on its own line, in bold).
  g.replaceChildren(h('span', { class: 'greet-hello' }, `Good ${part},`), ' ', h('span', { class: 'greet-who' }, name, '.'));
}

function editName(e) {
  const span = e.currentTarget;
  editingName = true;
  span.contentEditable = 'plaintext-only';
  span.focus();
  getSelection().selectAllChildren(span);
  const finish = async () => {
    span.contentEditable = 'false';
    editingName = false;
    const v = span.textContent.trim();
    if (v && v !== settings.name) await setSetting('name', v);
    renderGreeting();
  };
  span.addEventListener('blur', finish, { once: true });
  span.addEventListener('keydown', (k) => {
    if (k.key === 'Enter') { k.preventDefault(); span.blur(); }
    if (k.key === 'Escape') { span.textContent = settings.name; }
  });
}

export function initClock() {
  chooseMantra();
  const tick = () => {
    const now = new Date();
    renderClock(now);
    if (now.getMinutes() === lastMinute) return;
    lastMinute = now.getMinutes();
    renderDate(now);
    renderWorldClocks(now);
    renderGreeting();
    if (today() !== currentDay) {
      currentDay = today();
      window.dispatchEvent(new Event('newday'));
    }
  };
  tick();
  setInterval(tick, 1000);

  $('nameInput').addEventListener('keydown', async (e) => {
    if (e.key !== 'Enter') return;
    const name = e.target.value.trim();
    if (!name) return;
    await setSetting('name', name);
    $('focusInput').focus();
  });

  // Click (or Enter on) the time, in any layout: seconds, 24-hour and the date format, right there.
  const wrap = $('clockWrap');
  Object.assign(wrap, { tabIndex: 0, title: 'Clock options' });
  wrap.setAttribute('role', 'button');
  wrap.setAttribute('aria-haspopup', 'menu');
  wrap.addEventListener('click', () => clockMenu(wrap));
  wrap.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); clockMenu(wrap); } });

  onSettings((path) => {
    if (['hour24', 'showSeconds', 'worldClocks', 'dateStyle'].includes(path)) { lastMinute = -1; tick(); }
    if (path === 'greetingMode' || path === 'mantras') { chooseMantra(); renderGreeting(); }
    if (path === 'name') renderGreeting();
  });
}

const DATE_LABELS = { long: 'Wednesday, October 14', full: 'With the year', short: 'Wed, Oct 14', numeric: 'Wed, 10/14' };
const mark = (on, label) => `${on ? '✓' : ' '} ${label}`;

// The clock's quick options. Each choice applies at once and the menu stays open on the same page.
function clockMenu(anchor, page = null) {
  const toggle = (path, value) => async () => { await setSetting(path, value); clockMenu(anchor, page); };
  const dateOn = settings.show?.date !== false;
  const back = { back: () => clockMenu(anchor) };
  if (page === 'date') return showMenu(anchor, dateItems(anchor, dateOn, toggle), back);
  if (page === 'viz') return showMenu(anchor, vizItems(anchor), back);
  showMenu(anchor, [
    { label: mark(settings.showSeconds, 'Show seconds'), onClick: toggle('showSeconds', !settings.showSeconds) },
    { label: mark(settings.hour24, '24-hour clock'), onClick: toggle('hour24', !settings.hour24) },
    { label: 'Date ›', onClick: () => clockMenu(anchor, 'date') },
    { label: 'Music visualizer (Ring) ›', onClick: () => clockMenu(anchor, 'viz') },
    { label: 'More clock settings…', onClick: () => document.getElementById('settingsBtn')?.click() },
  ]);
}

const dateItems = (anchor, dateOn, toggle) => [
  ...Object.entries(DATE_LABELS).map(([style, label]) => ({
    label: mark(dateOn && settings.dateStyle === style, label),
    onClick: async () => { if (!dateOn) await setSetting('show.date', true); await setSetting('dateStyle', style); clockMenu(anchor, 'date'); },
  })),
  { label: mark(!dateOn, 'Hide the date'), onClick: toggle('show.date', false) },
];

const vizItems = (anchor) => Object.entries(VIZ_STYLES).map(([id, name]) => ({
  label: mark((settings.vizStyle || 'wave') === id, name),
  onClick: async () => { await setSetting('vizStyle', id); clockMenu(anchor, 'viz'); },
}));
