import { $, h, settings, today, onSettings } from './state.js';
import { Store, hasChrome } from './store.js';
import * as P from './pomodoro-core.js';
import { chime, primeAudio } from './sounds.js';
import { registerShortcut } from './ui.js';

// The service worker advances the timer via chrome.alarms when installed as an extension;
// the page only takes over if the alarm is late (or in plain-page preview).
const hasAlarms = hasChrome && !!chrome.alarms;
const GRACE_MS = 2500;

let state;
let completing = false;

function receive(next) {
  const finished = state?.running && next.phase !== state.phase && Date.now() >= state.endsAt - 1000;
  if (finished && settings.pomo.sound) chime();
  state = next;
  render();
}

async function commit(next) {
  receive(next);
  await Store.set('pomo', state, 'local');
  if (!hasAlarms) return;
  if (state.running) chrome.alarms.create('pomo', { when: state.endsAt });
  else chrome.alarms.clear('pomo');
}

function notifyLocally(next) {
  const { title, message } = P.finishedMessage(next);
  if (hasChrome && chrome.notifications) {
    chrome.notifications.create(`pomo-${Date.now()}`, { type: 'basic', iconUrl: 'icons/128.png', title, message });
  }
}

function tick() {
  const now = Date.now();
  if (P.expired(state, now) && !completing && (!hasAlarms || now - state.endsAt > GRACE_MS)) {
    completing = true;
    const next = P.advance(state, settings.pomo, now, true);
    commit(next).finally(() => { completing = false; });
    notifyLocally(next);
  }
  renderTime();
}

const fmt = (ms) => {
  const s = Math.ceil(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
};

function renderTime() {
  const text = fmt(P.remaining(state, Date.now()));
  $('timerTime').textContent = text;
  $('timerMini').textContent = `${P.PHASE_LABELS[state.phase]} · ${text}`;
  $('timerMini').classList.toggle('hidden', !state.running);
  document.title = state.running ? `${text} · ${P.PHASE_LABELS[state.phase]}` : 'New Tab';
}

function render() {
  for (const b of document.querySelectorAll('[data-phase]')) b.classList.toggle('active', b.dataset.phase === state.phase);
  const full = P.duration(state.phase, settings.pomo);
  $('timerStart').textContent = state.running ? 'Pause' : state.remaining < full ? 'Resume' : 'Start';
  const every = Math.max(1, Number(settings.pomo.every) || 4);
  const filled = state.done % every === 0 && state.done > 0 && state.phase === 'long' ? every : state.done % every;
  $('timerDots').replaceChildren(...Array.from({ length: every }, (_, i) => h('span', { class: `dot${i < filled ? ' on' : ''}` })));
  $('timerDots').title = `${state.done} focus session${state.done === 1 ? '' : 's'} today`;
  renderTime();
}

export function toggleTimer() {
  primeAudio();
  const now = Date.now();
  commit(state.running ? P.pause(state, now) : P.start(state, now));
}

export async function initTimer() {
  state = await Store.get('pomo', null, 'local');
  if (!state) state = P.fresh(settings.pomo, today());
  else if (state.date !== today()) state = { ...state, done: 0, date: today() };

  $('timerStart').addEventListener('click', toggleTimer);
  $('timerReset').addEventListener('click', () => commit(P.setPhase(state, state.phase, settings.pomo)));
  $('timerSkip').addEventListener('click', () => commit(P.advance(state, settings.pomo, Date.now(), false)));
  for (const b of document.querySelectorAll('[data-phase]')) {
    b.addEventListener('click', () => commit(P.setPhase(state, b.dataset.phase, settings.pomo)));
  }

  Store.onChange((key, value, area) => {
    if (key === 'pomo' && area === 'local' && value) receive(value);
  });
  onSettings((path) => {
    if (path.startsWith('pomo.') && !state.running) commit(P.setPhase(state, state.phase, settings.pomo));
  });
  window.addEventListener('newday', () => commit({ ...state, done: 0, date: today() }));

  registerShortcut(' ', 'Start / pause focus timer', () => {
    if (document.body.dataset.mode === 'timer' || state.running) toggleTimer();
  }, 'Space');

  render();
  setInterval(tick, 250);
}
