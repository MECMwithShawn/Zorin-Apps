import { $, h, today } from './state.js';
import { Store } from './store.js';

const PRAISE = ['Nice work.', 'Way to go!', 'Great job.', 'Done and dusted.', 'Well done.'];
const MAX_STEPS = 12;

// Today's focus: { date, text, done, steps: [{ id, text, done }] }. Steps are optional subtasks; finishing the last
// one finishes the focus.
const getFocus = () => Store.get('focus', null, 'sync');
const saveFocus = (f) => Store.set('focus', f, 'sync');
const praise = () => PRAISE[Math.floor(Math.random() * PRAISE.length)];
let adding = false; // the "add a step" box is open

function stepRow(f, s) {
  const check = h('input', { type: 'checkbox', class: 'check', checked: !!s.done, 'aria-label': `Mark “${s.text}” done` });
  check.addEventListener('change', async () => {
    const cur = await getFocus();
    const step = cur?.steps?.find((x) => x.id === s.id);
    if (!step) return;
    step.done = check.checked;
    const all = cur.steps.every((x) => x.done);
    // The last step done finishes the focus; un-ticking a step re-opens it.
    if (all && !cur.done) { cur.done = true; $('focusPraise').textContent = praise(); }
    if (!all && cur.done) { cur.done = false; $('focusPraise').textContent = ''; }
    await saveFocus(cur);
    render();
  });
  const remove = h('button', { class: 'icon-btn ghost tiny', type: 'button', 'aria-label': `Remove step “${s.text}”`, title: 'Remove step' }, '×');
  remove.addEventListener('click', async () => {
    const cur = await getFocus();
    if (!cur) return;
    cur.steps = (cur.steps ?? []).filter((x) => x.id !== s.id);
    await saveFocus(cur);
    render();
  });
  return h('li', { class: `focus-step${s.done ? ' done' : ''}` }, check, h('span', { class: 'focus-step-text' }, s.text), remove);
}

function addBox() {
  const input = h('input', { class: 'line-input focus-step-input', placeholder: 'Add a step, then Enter', 'aria-label': 'New step', maxlength: 120, autocomplete: 'off' });
  input.addEventListener('keydown', async (e) => {
    if (e.key === 'Escape') { adding = false; render(); return; }
    if (e.key !== 'Enter') return;
    const text = input.value.trim();
    if (!text) { adding = false; render(); return; }
    input.value = ''; // cleared before the redraw, which keeps whatever is still typed in the box
    const cur = await getFocus();
    if (!cur) return;
    cur.steps = [...(cur.steps ?? []), { id: Date.now().toString(36), text, done: false }].slice(0, MAX_STEPS);
    if (cur.done) { cur.done = false; $('focusPraise').textContent = ''; } // a new step means there's more to do
    await saveFocus(cur);
    await render();
    $('focusSteps').querySelector('.focus-step-input')?.focus(); // keep adding
  });
  // Clicking away from an empty box closes it; the redraw after adding a step (which replaces this box) doesn't.
  input.addEventListener('blur', () => setTimeout(() => {
    if (!input.isConnected || input.value.trim() || document.activeElement?.classList.contains('focus-step-input')) return;
    adding = false;
    render();
  }, 150));
  return input;
}

async function render() {
  const f = await getFocus();
  const active = f && f.date === today() && f.text;
  $('focusAsk').classList.toggle('hidden', !!active);
  $('focusShow').classList.toggle('hidden', !active);
  if (!active) {
    $('focusPraise').textContent = '';
    $('focusSteps').replaceChildren();
    adding = false;
    return;
  }
  $('focusText').textContent = f.text;
  $('focusText').classList.toggle('done', !!f.done);
  $('focusDone').checked = !!f.done;
  const steps = f.steps ?? [];
  const doneCount = steps.filter((s) => s.done).length;
  $('focusCount').textContent = steps.length ? `${doneCount} of ${steps.length}` : '';
  const kept = adding ? $('focusSteps').querySelector('.focus-step-input')?.value ?? '' : '';
  const list = steps.length ? h('ul', { class: 'focus-steps-list' }, steps.map((s) => stepRow(f, s))) : null;
  let tail;
  if (adding) {
    tail = addBox();
    tail.value = kept;
  } else if (steps.length < MAX_STEPS) {
    tail = h('button', { class: 'focus-add-step', type: 'button' }, steps.length ? '+ Add a step' : '+ Break it into steps');
    tail.addEventListener('click', () => { adding = true; render().then(() => $('focusSteps').querySelector('.focus-step-input')?.focus()); });
  }
  $('focusSteps').replaceChildren(...[list, tail].filter(Boolean));
}

export function initFocus() {
  $('focusInput').addEventListener('keydown', async (e) => {
    if (e.key !== 'Enter') return;
    const text = e.target.value.trim();
    if (!text) return;
    await saveFocus({ date: today(), text, done: false, steps: [] });
    e.target.value = '';
    render();
  });
  $('focusDone').addEventListener('change', async (e) => {
    const f = await getFocus();
    if (!f) return;
    f.done = e.target.checked;
    // Ticking the focus ticks its steps too; un-ticking leaves them as they are.
    if (f.done) for (const s of f.steps ?? []) s.done = true;
    await saveFocus(f);
    $('focusPraise').textContent = f.done ? praise() : '';
    render();
  });
  $('focusClear').addEventListener('click', async () => {
    await saveFocus(null);
    await render();
    $('focusInput').focus();
  });
  window.addEventListener('newday', render);
  Store.onChange((key) => { if (key === 'focus') render(); });
  render();
}
