// Pure pomodoro state transitions, shared by the new-tab page and the service worker.

export const DEFAULT_POMO = { work: 25, short: 5, long: 15, every: 4, auto: false, sound: true };

export const PHASE_LABELS = { work: 'Focus', short: 'Short break', long: 'Long break' };

export const duration = (phase, cfg) => Math.max(1, Number(cfg[phase]) || DEFAULT_POMO[phase]) * 60000;

export const fresh = (cfg, date) => ({
  phase: 'work', running: false, endsAt: null, remaining: duration('work', cfg), done: 0, date,
});

export const remaining = (s, now) => (s.running ? Math.max(0, s.endsAt - now) : s.remaining);

export const expired = (s, now) => s.running && now >= s.endsAt;

export const start = (s, now) => (s.running ? s : { ...s, running: true, endsAt: now + s.remaining });

export const pause = (s, now) => (s.running ? { ...s, running: false, endsAt: null, remaining: remaining(s, now) } : s);

export const setPhase = (s, phase, cfg) => ({ ...s, phase, running: false, endsAt: null, remaining: duration(phase, cfg) });

// completed=false means the user skipped; skipped focus sessions don't count toward a long break.
export function advance(s, cfg, now, completed) {
  const done = s.phase === 'work' && completed ? s.done + 1 : s.done;
  const every = Math.max(1, Number(cfg.every) || DEFAULT_POMO.every);
  let phase = 'work';
  if (s.phase === 'work') phase = completed && done % every === 0 ? 'long' : 'short';
  const next = { ...setPhase(s, phase, cfg), done };
  return completed && cfg.auto ? start(next, now) : next;
}

// Notification text for the state we just advanced into.
export function finishedMessage(next) {
  if (next.phase === 'work') return { title: 'Break is over', message: 'Ready for another focus session?' };
  const kind = next.phase === 'long' ? 'a long break' : 'a short break';
  return { title: 'Focus session complete', message: `Nice work. Time for ${kind}.` };
}
