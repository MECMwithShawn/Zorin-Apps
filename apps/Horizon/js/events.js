import { $, h, settings, today, uid, onSettings } from './state.js';
import { APP_SLUG } from './version.js';
import { Store, hasChrome } from './store.js';
import { download, registerPanel, registerShortcut, showMenu, toast, togglePanel } from './ui.js';
import {
  EVENT_TYPES, REMIND_OPTIONS, REPEATS, describe, emojiFor, formatTime, headline, parseICS, relativeDays, toICS, fmtDate } from './events-core.js';

// Reminders: birthdays, anniversaries, bills and one-off dates. Each event is its own
// chrome.storage.sync key ("event:<id>") so the list syncs across devices without hitting the per-item quota.

const DEFAULT_REMIND = { birthday: [0, 7], anniversary: [0, 7], holiday: [0], bill: [0, 3], event: [0, 1], reminder: [0] };
const UPCOMING_LIMIT = 15;

let events = [];

async function load() {
  const all = await Store.getAll('sync');
  events = Object.entries(all).filter(([k]) => k.startsWith('event:')).map(([, v]) => v);
}

function pokeServiceWorker() {
  if (hasChrome && chrome.runtime?.id) chrome.runtime.sendMessage({ type: 'reminders:check' }).catch(() => {});
}

async function saveEvent(ev) {
  await Store.set(`event:${ev.id}`, ev, 'sync');
  const i = events.findIndex((e) => e.id === ev.id);
  if (i >= 0) events[i] = ev;
  else events.push(ev);
  pokeServiceWorker();
  renderAll();
}

async function deleteEvent(ev) {
  await Store.remove(`event:${ev.id}`, 'sync');
  events = events.filter((e) => e.id !== ev.id);
  renderAll();
  toast(`Deleted "${ev.title}"`, { label: 'Undo', onClick: () => saveEvent(ev) });
}

const withInfo = () => events.map((ev) => ({ ev, info: describe(ev) })).sort((a, b) => a.info.days - b.info.days);

function whenText(ev, info) {
  const date = info.occ.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' });
  const time = ev.time ? ` · ${formatTime(ev.time, settings.hour24)}` : '';
  return `${date}${time} · ${relativeDays(info.days)}`;
}

// ---------- Dashboard: countdown chips, upcoming badge, reminder strip ----------

function renderChips() {
  const pinned = withInfo().filter(({ ev, info }) => ev.pin && info.days >= 0).slice(0, settings.upcomingChips);
  $('countdowns').replaceChildren(...pinned.map(({ ev, info }) => h('button', {
    class: 'countdown',
    title: `${headline(ev, info)}\n${whenText(ev, info)}`,
    onclick: () => togglePanel('upcoming', true),
  }, h('strong', {}, info.days === 0 ? 'Today' : info.days === 1 ? 'Tomorrow' : `${info.days} days`),
  h('span', {}, `${emojiFor(ev)} ${ev.title}`))));
  const soon = events.filter((ev) => { const d = describe(ev).days; return d >= 0 && d <= 7; }).length;
  $('upcomingBadge').textContent = soon || '';
  $('upcomingBadge').classList.toggle('hidden', !soon);
  $('upcomingBtn').title = soon ? `${soon} coming up this week` : 'Upcoming';
}

async function renderStrip() {
  const dismissed = await Store.get('reminderDismissed', {}, 'local');
  // Occurrences ticked off in the calendar card ("local:<id>:<day>") are finished; don't remind about them.
  const done = (await Store.get('calendarDone', {}, 'sync')) || {};
  const due = withInfo().filter(({ ev, info }) => {
    const offsets = ev.remind?.length ? ev.remind : [0];
    const inWindow = info.days >= 0 && info.days <= Math.max(...offsets);
    return inWindow && !dismissed[`${ev.id}|${info.occ.toDateString()}`] && !done[`local:${ev.id}:${fmtDate(info.occ)}`];
  });
  $('reminders').replaceChildren(...due.slice(0, 3).map(({ ev, info }) => {
    const key = `${ev.id}|${info.occ.toDateString()}`;
    const when = info.days === 0 ? `today${ev.time ? ` at ${formatTime(ev.time, settings.hour24)}` : ''}` : relativeDays(info.days).toLowerCase();
    return h('div', { class: `reminder${info.days === 0 ? ' is-today' : ''}` },
      h('span', { class: 'emoji' }, emojiFor(ev)),
      h('span', {}, `${headline(ev, info)} — ${when}`),
      h('button', {
        class: 'icon-btn tiny', title: 'Dismiss', 'aria-label': 'Dismiss reminder',
        onclick: async () => {
          dismissed[key] = Date.now();
          await Store.set('reminderDismissed', dismissed, 'local');
          renderStrip();
        },
      }, '×'));
  }));
}

// ---------- Upcoming panel ----------

function eventRow(ev, info, { showPast = false, onEdit = openForm } = {}) {
  return h('li', { class: info.days < 0 && !showPast ? 'hidden' : '' },
    h('span', { class: 'ev-emoji' }, emojiFor(ev)),
    h('span', { class: 'grow' },
      h('span', { class: 'ev-title' }, headline(ev, info), ev.pin ? h('span', { class: 'pin', title: 'Shown on dashboard' }, ' 📌') : null),
      h('span', { class: 'ev-when' }, info.days < 0 ? `Past · ${ev.date}` : whenText(ev, info)),
      ev.note ? h('span', { class: 'ev-note' }, ev.note) : null),
    h('button', {
      class: 'icon-btn del', 'aria-label': `Options for ${ev.title}`,
      onclick: (e) => showMenu(e.currentTarget, [
        { label: 'Edit', onClick: () => onEdit(ev) },
        { label: ev.pin ? 'Remove from dashboard' : 'Pin countdown to dashboard', onClick: () => saveEvent({ ...ev, pin: !ev.pin }) },
        { label: 'Delete', danger: true, onClick: () => deleteEvent(ev) },
      ]),
    }, '⋯'));
}

function renderPanel() {
  const upcoming = withInfo().filter(({ info }) => info.days >= 0).slice(0, UPCOMING_LIMIT);
  $('upcomingList').replaceChildren(...upcoming.map(({ ev, info }) => eventRow(ev, info)));
  $('upcomingEmpty').classList.toggle('hidden', upcoming.length > 0);
  $('upcomingForm').replaceChildren();
  $('upcomingForm').classList.add('hidden');
  $('upcomingView').classList.remove('hidden');
}

export function openForm(ev) {
  togglePanel('upcoming', true);
  $('upcomingView').classList.add('hidden');
  $('upcomingForm').classList.remove('hidden');
  $('upcomingForm').replaceChildren(eventForm(ev, renderPanel));
  $('upcomingForm').querySelector('input[name=title]').focus();
}

export function eventForm(ev = {}, onDone) {
  const isNew = !ev.id;
  const typeSel = h('select', { name: 'type', 'aria-label': 'Type' },
    Object.entries(EVENT_TYPES).map(([id, t]) => h('option', { value: id }, `${t.emoji} ${t.label}`)));
  typeSel.value = ev.type || 'birthday';
  const title = h('input', { name: 'title', required: true, value: ev.title || '', autocomplete: 'off' });
  const date = h('input', { name: 'date', type: 'date', required: true, value: ev.date || today() });
  const time = h('input', { name: 'time', type: 'time', value: ev.time || '' });
  const repeat = h('select', { name: 'repeat', 'aria-label': 'Repeat' }, Object.entries(REPEATS).map(([id, label]) => h('option', { value: id }, label)));
  const knownYear = h('input', { type: 'checkbox', checked: ev.knownYear !== false });
  const knownRow = h('label', { class: 'toggle' }, knownYear, 'Year is correct (show age / years)');
  const remindBoxes = REMIND_OPTIONS.map(([days, label]) => [days, h('input', { type: 'checkbox', value: String(days) }), label]);
  const pin = h('input', { type: 'checkbox', checked: !!ev.pin });
  const note = h('input', { name: 'note', value: ev.note || '', placeholder: 'Optional', autocomplete: 'off' });

  const applyType = (fresh) => {
    const t = typeSel.value;
    title.placeholder = t === 'birthday' ? 'Name, e.g. Mom' : t === 'anniversary' ? 'e.g. Sam & Alex' : 'Title';
    knownRow.classList.toggle('hidden', !['birthday', 'anniversary'].includes(t));
    if (!fresh) return;
    repeat.value = EVENT_TYPES[t].repeat;
    const defaults = DEFAULT_REMIND[t];
    for (const [d, box] of remindBoxes) box.checked = defaults.includes(d);
  };
  repeat.value = ev.repeat || EVENT_TYPES[typeSel.value].repeat;
  const remind = ev.remind ?? DEFAULT_REMIND[typeSel.value];
  for (const [d, box] of remindBoxes) box.checked = remind.includes(d);
  applyType(false);
  typeSel.addEventListener('change', () => applyType(isNew));

  return h('form', {
    class: 'event-form',
    onsubmit: async (e) => {
      e.preventDefault();
      const next = {
        ...ev,
        id: ev.id || uid(),
        type: typeSel.value,
        title: title.value.trim(),
        date: date.value,
        time: time.value,
        repeat: repeat.value,
        knownYear: knownYear.checked,
        remind: remindBoxes.filter(([, box]) => box.checked).map(([d]) => d),
        pin: pin.checked,
        note: note.value.trim(),
        created: ev.created || Date.now(),
      };
      if (!next.title || !next.date) return;
      await saveEvent(next);
      toast(isNew ? `Added "${next.title}"` : 'Saved');
      onDone?.();
    },
  },
  h('div', { class: 'form-grid' },
    h('label', { class: 'field' }, 'Type', typeSel),
    h('label', { class: 'field' }, 'Name', title),
    h('label', { class: 'field' }, 'Date', date),
    h('label', { class: 'field' }, 'Time (optional)', time),
    h('label', { class: 'field' }, 'Repeats', repeat),
    h('label', { class: 'field' }, 'Note', note)),
  knownRow,
  h('fieldset', { class: 'remind-set' }, h('legend', {}, 'Remind me'),
    remindBoxes.map(([, box, label]) => h('label', { class: 'toggle' }, box, label))),
  h('label', { class: 'toggle' }, pin, 'Pin countdown to dashboard'),
  h('div', { class: 'form-actions' },
    h('button', { type: 'button', class: 'link-btn', onclick: () => onDone?.() }, 'Cancel'),
    h('button', { class: 'small-btn primary' }, isNew ? 'Add' : 'Save')));
}

// ---------- Settings section ----------

export function renderEventSettings() {
  if (!$('eventList').offsetParent) return;
  const all = withInfo();
  const upcoming = all.filter(({ info }) => info.days >= 0);
  const past = all.filter(({ info }) => info.days < 0);
  // In settings, "Edit" opens the form inline instead of the dashboard panel.
  $('eventList').replaceChildren(...[...upcoming, ...past].map(({ ev, info }) => eventRow(ev, info, { showPast: true, onEdit: editInSettings })));
  $('eventEmpty').classList.toggle('hidden', all.length > 0);
  $('clearPastEvents').classList.toggle('hidden', !past.length);
}

function editInSettings(ev) {
  const holder = $('eventSettingsForm');
  holder.replaceChildren(eventForm(ev, () => { holder.replaceChildren(); renderEventSettings(); }));
  holder.scrollIntoView({ block: 'nearest' });
}

async function importICS(file) {
  const parsed = parseICS(await file.text());
  const existing = new Set(events.map((e) => `${e.title}|${e.date}`));
  let n = 0;
  for (const p of parsed) {
    if (existing.has(`${p.title}|${p.date}`)) continue;
    const ev = { ...p, id: uid(), remind: DEFAULT_REMIND[p.type] ?? [0], pin: false, created: Date.now() };
    await Store.set(`event:${ev.id}`, ev, 'sync');
    events.push(ev);
    n++;
  }
  pokeServiceWorker();
  renderAll();
  toast(n ? `Imported ${n} date${n === 1 ? '' : 's'}` : 'Nothing new to import');
}

function renderAll() {
  renderChips();
  renderStrip();
  if (!$('upcomingPanel').classList.contains('hidden') && $('upcomingForm').classList.contains('hidden')) renderPanel();
  renderEventSettings();
}

export async function initEvents() {
  await load();
  $('upcomingAdd').addEventListener('click', () => openForm({}));
  $('eventAddSettings').addEventListener('click', () => editInSettings({}));
  $('icsImport').addEventListener('change', (e) => {
    const f = e.target.files[0];
    e.target.value = '';
    if (f) importICS(f).catch((err) => toast(`Import failed: ${err.message}`));
  });
  $('icsExport').addEventListener('click', () => download(`${APP_SLUG}-reminders-${today()}.ics`, toICS(events), 'text/calendar'));
  $('clearPastEvents').addEventListener('click', async () => {
    const past = events.filter((ev) => describe(ev).days < 0);
    for (const ev of past) await Store.remove(`event:${ev.id}`, 'sync');
    events = events.filter((ev) => !past.includes(ev));
    renderAll();
    toast(`Removed ${past.length} past date${past.length === 1 ? '' : 's'}`);
  });
  registerPanel('upcoming', 'upcomingBtn', 'upcomingPanel', renderPanel);
  registerShortcut('u', 'Upcoming dates & reminders', () => togglePanel('upcoming'));
  registerShortcut('r', 'Add a reminder / birthday', () => openForm({}));
  window.addEventListener('calendar-done', () => renderStrip());
  Store.onChange((key, value, area) => {
    if (area === 'sync' && key === 'calendarDone') return renderStrip();
    if (area !== 'sync' || !key.startsWith('event:')) return;
    const id = key.slice(6);
    events = events.filter((e) => e.id !== id);
    if (value) events.push(value);
    renderAll();
  });
  onSettings((p) => { if (['upcomingChips', 'hour24'].includes(p)) renderAll(); });
  window.addEventListener('newday', renderAll);
  renderAll();
}
