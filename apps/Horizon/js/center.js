import { $, settings, setSetting } from './state.js';
import { startBreathe, stopBreathe } from './breathe.js';
import { registerShortcut } from './ui.js';

// The center of the page shows one of: clock, focus timer, breathing exercise.
export function setMode(mode) {
  document.body.dataset.mode = mode;
  for (const b of document.querySelectorAll('#modeBar [data-mode]')) b.classList.toggle('active', b.dataset.mode === mode);
  if (mode === 'breathe') startBreathe();
  else stopBreathe();
  // Breathing is a moment, not a home screen; don't reopen new tabs in it.
  const persist = mode === 'breathe' ? 'clock' : mode;
  if (settings.centerMode !== persist) setSetting('centerMode', persist);
}

export function toggleZen(on = !document.body.classList.contains('zen')) {
  document.body.classList.toggle('zen', on);
}

export function initCenter() {
  for (const b of document.querySelectorAll('#modeBar [data-mode]')) b.addEventListener('click', () => setMode(b.dataset.mode));
  $('zenBtn').addEventListener('click', () => toggleZen(true));
  $('zenHint').addEventListener('click', () => toggleZen(false));
  $('timerMini').addEventListener('click', () => setMode('timer'));
  setMode(['clock', 'timer'].includes(settings.centerMode) ? settings.centerMode : 'clock');

  registerShortcut('c', 'Clock', () => setMode('clock'));
  registerShortcut('f', 'Focus timer', () => setMode('timer'));
  registerShortcut('b', 'Breathing exercise', () => setMode(document.body.dataset.mode === 'breathe' ? 'clock' : 'breathe'));
  registerShortcut('z', 'Zen mode (hide everything else)', () => toggleZen());
}
