// Pure habit logic, shared with the service worker (habit reminders).

export const DAY_LETTERS = ['S', 'M', 'T', 'W', 'T', 'F', 'S'];
export const DAY_NAMES = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
export const ALL_DAYS = [0, 1, 2, 3, 4, 5, 6];
export const KEEP_DAYS = 400; // check-ins older than this are dropped to stay under the sync item quota

export const fmt = (d) =>
  `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
const midnight = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
const addDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);

export const isScheduled = (habit, date) => (habit.days?.length ? habit.days : ALL_DAYS).includes(date.getDay());

export const isDone = (habit, date) => habit.done.includes(fmt(date));

// First day that counts: creation day, or the earliest back-filled check-in.
function startDay(habit) {
  const created = midnight(new Date(habit.created || Date.now()));
  const earliest = habit.done.length ? new Date(`${[...habit.done].sort()[0]}T00:00`) : created;
  return earliest < created ? earliest : created;
}

// Consecutive scheduled days done, ending today (or yesterday if today isn't done yet).
// Days off the schedule don't break a streak; doing it on a day off still counts.
export function currentStreak(habit, today = new Date()) {
  const done = new Set(habit.done);
  const start = startDay(habit);
  let d = midnight(today);
  if (!done.has(fmt(d))) d = addDays(d, -1);
  let n = 0;
  while (d >= start) {
    if (done.has(fmt(d))) n++;
    else if (isScheduled(habit, d)) break;
    d = addDays(d, -1);
  }
  return n;
}

export function bestStreak(habit, today = new Date()) {
  const done = new Set(habit.done);
  const end = midnight(today);
  let best = 0;
  let run = 0;
  for (let d = startDay(habit); d <= end; d = addDays(d, 1)) {
    if (done.has(fmt(d))) best = Math.max(best, ++run);
    else if (isScheduled(habit, d) && d < end) run = 0;
  }
  return best;
}

// Share of scheduled days completed over the last `days` days (today only counts once done).
export function completionRate(habit, days = 30, today = new Date()) {
  const done = new Set(habit.done);
  const start = startDay(habit);
  const end = midnight(today);
  let scheduled = 0;
  let hit = 0;
  for (let d = addDays(end, -(days - 1)); d <= end; d = addDays(d, 1)) {
    if (d < start || !isScheduled(habit, d)) continue;
    if (d.getTime() === end.getTime() && !done.has(fmt(d))) continue;
    scheduled++;
    if (done.has(fmt(d))) hit++;
  }
  return scheduled ? hit / scheduled : 0;
}

export const dueToday = (habit, today = new Date()) => isScheduled(habit, today) && !isDone(habit, today);

export function toggleDay(habit, date, today = new Date()) {
  const key = fmt(date);
  const cutoff = fmt(addDays(midnight(today), -KEEP_DAYS));
  const done = habit.done.includes(key) ? habit.done.filter((d) => d !== key) : [...habit.done, key];
  return { ...habit, done: done.filter((d) => d >= cutoff).sort() };
}

export function scheduleText(habit) {
  const days = habit.days?.length ? [...habit.days].sort() : ALL_DAYS;
  if (days.length === 7) return 'Every day';
  if (days.join() === '1,2,3,4,5') return 'Weekdays';
  if (days.join() === '0,6') return 'Weekends';
  return days.map((d) => DAY_NAMES[d]).join(', ');
}
