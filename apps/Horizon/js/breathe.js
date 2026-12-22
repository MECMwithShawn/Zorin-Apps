import { $, h, settings, setSetting, onSettings } from './state.js';

export const PATTERNS = {
  box: { name: 'Box · 4-4-4-4', steps: [['in', 4], ['hold', 4], ['out', 4], ['hold', 4]] },
  relax: { name: 'Relax · 4-7-8', steps: [['in', 4], ['hold', 7], ['out', 8]] },
  coherent: { name: 'Coherent · 5-5', steps: [['in', 5], ['out', 5]] },
  calm: { name: 'Calm · 4-6', steps: [['in', 4], ['out', 6]] },
};

const LABELS = { in: 'Breathe in', hold: 'Hold', out: 'Breathe out' };

let timers = [];
let active = false;

const clearTimers = () => {
  timers.forEach(clearTimeout);
  timers = [];
};

export function startBreathe() {
  stopBreathe();
  active = true;
  const steps = (PATTERNS[settings.breathe] || PATTERNS.box).steps;
  const circle = $('breatheCircle');
  let i = 0;
  let cycles = 0;
  circle.style.setProperty('--d', '0s');
  circle.style.setProperty('--s', '0.45');
  $('breatheCount').textContent = '';

  const run = () => {
    if (!active) return;
    timers = [];
    const [kind, secs] = steps[i];
    circle.style.setProperty('--d', `${secs}s`);
    if (kind === 'in') circle.style.setProperty('--s', '1');
    if (kind === 'out') circle.style.setProperty('--s', '0.45');
    $('breatheLabel').textContent = LABELS[kind];
    for (let k = 0; k < secs; k++) {
      timers.push(setTimeout(() => { $('breatheNum').textContent = String(secs - k); }, k * 1000));
    }
    timers.push(setTimeout(() => {
      i = (i + 1) % steps.length;
      if (i === 0) {
        cycles++;
        $('breatheCount').textContent = `${cycles} breath${cycles === 1 ? '' : 's'}`;
      }
      run();
    }, secs * 1000));
  };
  // Flush the 0s reset so the first expansion animates from small.
  void circle.offsetWidth;
  run();
}

export function stopBreathe() {
  active = false;
  clearTimers();
}

export function initBreathe() {
  const select = $('breathePattern');
  select.replaceChildren(...Object.entries(PATTERNS).map(([id, p]) => h('option', { value: id }, p.name)));
  select.value = settings.breathe;
  select.addEventListener('change', () => setSetting('breathe', select.value));
  onSettings((path) => {
    if (path !== 'breathe') return;
    select.value = settings.breathe;
    if (active) startBreathe();
  });
}
