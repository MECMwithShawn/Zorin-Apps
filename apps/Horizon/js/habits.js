import { $, h, uid } from './state.js';
import { Store, hasChrome } from './store.js';
import { registerPanel, registerShortcut, toast, togglePanel } from './ui.js';
import {
  ALL_DAYS, DAY_LETTERS, DAY_NAMES, bestStreak, completionRate, currentStreak, dueToday, fmt, isDone, isScheduled, scheduleText, toggleDay,
} from './habits-core.js';

// Habits sync across devices, one chrome.storage.sync key per habit ("habit:<id>").

const SUGGESTIONS = [['🧘', 'Meditate'], ['📚', 'Read'], ['🚶', 'Walk'], ['💧', 'Drink water'], ['💪', 'Exercise'], ['✍️', 'Journal']];
const HEATMAP_WEEKS = 18;

let habits = [];
let view = { name: 'list' };

const sorted = () => [...habits].sort((a, b) => (a.order ?? a.created) - (b.order ?? b.created));
const daysAgo = (n) => { const d = new Date(); d.setHours(0, 0, 0, 0); d.setDate(d.getDate() - n); return d; };

async function load() {
  const all = await Store.getAll('sync');
  habits = Object.entries(all).filter(([k]) => k.startsWith('habit:')).map(([, v]) => v);
}

function pokeServiceWorker() {
  if (hasChrome && chrome.runtime?.id) chrome.runtime.sendMessage({ type: 'reminders:check' }).catch(() => {});
}

async function save(habit) {
  await Store.set(`habit:${habit.id}`, habit, 'sync');
  const i = habits.findIndex((x) => x.id === habit.id);
  if (i >= 0) habits[i] = habit;
  else habits.push(habit);
  render();
}

async function remove(habit) {
  await Store.remove(`habit:${habit.id}`, 'sync');
  habits = habits.filter((x) => x.id !== habit.id);
  view = { name: 'list' };
  render();
  toast(`Deleted "${habit.name}"`, { label: 'Undo', onClick: () => save(habit) });
}

async function toggle(habit, date) {
  const next = toggleDay(habit, date);
  await save(next);
  if (isDone(next, date) && fmt(date) === fmt(new Date())) {
    const s = currentStreak(next);
    if (s > 1) toast(`${next.emoji} ${s}-day streak!`);
  }
}

function dayCell(habit, date, { label } = {}) {
  const done = isDone(habit, date);
  const today = fmt(date) === fmt(new Date());
  const off = !isScheduled(habit, date);
  return h('button', {
    class: `cell${done ? ' done' : ''}${off ? ' off' : ''}${today ? ' today' : ''}`,
    title: `${date.toLocaleDateString(undefined, { weekday: 'long', month: 'short', day: 'numeric' })}${done ? ' · done' : off ? ' · day off' : ''}`,
    'aria-pressed': String(done),
    onclick: () => toggle(habit, date),
  }, label ?? '');
}

function renderBadge() {
  const today = new Date();
  const scheduled = habits.filter((x) => isScheduled(x, today));
  const done = scheduled.filter((x) => isDone(x, today)).length;
  $('habitsBtn').textContent = scheduled.length ? `Habits · ${done}/${scheduled.length}` : 'Habits';
  $('habitsBtn').classList.toggle('all-done', scheduled.length > 0 && done === scheduled.length);
}

function listView() {
  const today = new Date();
  const scheduled = habits.filter((x) => isScheduled(x, today));
  const doneCount = scheduled.filter((x) => isDone(x, today)).length;
  const week = Array.from({ length: 7 }, (_, i) => daysAgo(6 - i));
  const rows = sorted().map((habit) => {
    const streak = currentStreak(habit);
    return h('li', { class: `habit-row${dueToday(habit) ? ' due' : ''}` },
      h('button', { class: 'habit-name', title: 'Details', onclick: () => { view = { name: 'detail', id: habit.id }; render(); } },
        h('span', { class: 'habit-emoji' }, habit.emoji || '✅'),
        h('span', { class: 'grow' }, habit.name, h('span', { class: 'habit-sub' }, streak ? `🔥 ${streak}` : scheduleText(habit)))),
      h('div', { class: 'week' }, week.map((d) => dayCell(habit, d))));
  });
  return [
    h('div', { class: 'panel-head' },
      h('span', {}, 'Habits ', h('span', { class: 'muted small' }, scheduled.length ? `${doneCount}/${scheduled.length} today` : '')),
      h('button', { class: 'small-btn', onclick: () => { view = { name: 'form' }; render(); } }, '+ New')),
    habits.length
      ? h('div', { class: 'week-head' }, h('span', {}), h('div', { class: 'week' }, week.map((d) => h('span', { class: 'cell-label' }, DAY_LETTERS[d.getDay()]))))
      : null,
    h('ul', { class: 'habit-list' }, rows),
    habits.length ? null : h('div', { class: 'habit-empty' },
      h('p', { class: 'muted' }, 'Pick a habit to start a streak:'),
      h('div', { class: 'chips' }, SUGGESTIONS.map(([emoji, name]) => h('button', {
        class: 'chip',
        onclick: () => save({ id: uid(), name, emoji, days: ALL_DAYS, remind: '', done: [], created: Date.now(), order: Date.now() }),
      }, `${emoji} ${name}`)))),
  ];
}

function detailView(habit) {
  const end = daysAgo(0);
  const start = daysAgo(end.getDay() + (HEATMAP_WEEKS - 1) * 7); // Sunday, HEATMAP_WEEKS weeks back
  const cells = [];
  for (let d = new Date(start); d <= end; d.setDate(d.getDate() + 1)) cells.push(dayCell(habit, new Date(d)));
  const stat = (value, label) => h('div', { class: 'stat' }, h('strong', {}, value), h('span', {}, label));
  return [
    h('div', { class: 'panel-head' },
      h('button', { class: 'link-btn', onclick: () => { view = { name: 'list' }; render(); } }, '‹ Back'),
      h('div', { class: 'row-wrap' },
        h('button', { class: 'small-btn', onclick: () => { view = { name: 'form', id: habit.id }; render(); } }, 'Edit'),
        h('button', { class: 'small-btn danger', onclick: () => remove(habit) }, 'Delete'))),
    h('h3', { class: 'habit-title' }, `${habit.emoji || '✅'} ${habit.name}`),
    h('p', { class: 'muted small' }, `${scheduleText(habit)}${habit.remind ? ` · reminder at ${habit.remind}` : ''}`),
    h('div', { class: 'stats' },
      stat(`🔥 ${currentStreak(habit)}`, 'current streak'),
      stat(bestStreak(habit), 'best streak'),
      stat(`${Math.round(completionRate(habit) * 100)}%`, 'last 30 days'),
      stat(habit.done.length, 'check-ins')),
    h('div', { class: 'heatmap-wrap' },
      h('div', { class: 'heatmap-days' }, DAY_LETTERS.map((l, i) => h('span', {}, i % 2 ? l : ''))),
      h('div', { class: 'heatmap' }, cells)),
    h('p', { class: 'muted small' }, 'Click any day to fill in or clear it.'),
  ];
}

function formView(habit) {
  const isNew = !habit;
  const name = h('input', { value: habit?.name ?? '', placeholder: 'e.g. Read 20 pages', required: true, autocomplete: 'off', 'aria-label': 'Habit name' });
  const emoji = h('input', { value: habit?.emoji ?? '✅', maxLength: 8, class: 'emoji-input', 'aria-label': 'Emoji' });
  const days = new Set(habit?.days?.length ? habit.days : ALL_DAYS);
  const dayBtns = ALL_DAYS.map((d) => {
    const b = h('button', { type: 'button', class: `day-chip${days.has(d) ? ' on' : ''}`, title: DAY_NAMES[d], 'aria-pressed': String(days.has(d)) }, DAY_LETTERS[d]);
    b.addEventListener('click', () => {
      if (days.has(d) && days.size > 1) days.delete(d);
      else days.add(d);
      b.classList.toggle('on', days.has(d));
      b.setAttribute('aria-pressed', String(days.has(d)));
    });
    return b;
  });
  const remind = h('input', { type: 'time', value: habit?.remind ?? '', 'aria-label': 'Reminder time' });
  const back = () => { view = habit ? { name: 'detail', id: habit.id } : { name: 'list' }; render(); };
  const form = h('form', {
    class: 'habit-form',
    onsubmit: async (e) => {
      e.preventDefault();
      if (!name.value.trim()) return;
      const next = {
        ...(habit ?? { id: uid(), done: [], created: Date.now(), order: Date.now() }),
        name: name.value.trim(),
        emoji: emoji.value.trim() || '✅',
        days: [...days].sort(),
        remind: remind.value,
      };
      await save(next);
      pokeServiceWorker();
      view = { name: 'detail', id: next.id };
      render();
    },
  },
  h('div', { class: 'panel-head' }, h('span', {}, isNew ? 'New habit' : 'Edit habit')),
  h('div', { class: 'row-form' }, emoji, name),
  h('div', { class: 'field' }, 'Days', h('div', { class: 'day-chips' }, dayBtns)),
  h('label', { class: 'field' }, 'Daily reminder (optional)', remind),
  h('p', { class: 'muted small' }, 'You get a notification at this time if it’s not done yet.'),
  h('div', { class: 'form-actions' },
    h('button', { type: 'button', class: 'link-btn', onclick: back }, 'Cancel'),
    h('button', { class: 'small-btn primary' }, isNew ? 'Add habit' : 'Save')));
  setTimeout(() => name.focus());
  return form;
}

function render() {
  renderBadge();
  const habit = habits.find((x) => x.id === view.id);
  if (view.name === 'detail' && !habit) view = { name: 'list' };
  const body = view.name === 'form' ? [formView(habit)] : view.name === 'detail' ? detailView(habit) : listView();
  $('habitsPanel').replaceChildren(...body.filter(Boolean));
}

export async function initHabits() {
  await load();
  registerPanel('habits', 'habitsBtn', 'habitsPanel', () => { view = { name: 'list' }; render(); });
  registerShortcut('H', 'Habits', () => togglePanel('habits'), 'Shift+H');
  Store.onChange((key, value, area) => {
    if (area !== 'sync' || !key.startsWith('habit:')) return;
    const id = key.slice(6);
    habits = habits.filter((x) => x.id !== id);
    if (value) habits.push(value);
    if ($('habitsPanel').contains(document.activeElement) && view.name === 'form') return renderBadge();
    render();
  });
  window.addEventListener('newday', render);
  render();
}
