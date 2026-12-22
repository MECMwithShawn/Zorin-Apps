// Pure date logic for reminders (birthdays, anniversaries, one-off events), shared with the service worker.

export const EVENT_TYPES = {
  birthday: { label: 'Birthday', emoji: '🎂', repeat: 'yearly' },
  anniversary: { label: 'Anniversary', emoji: '💍', repeat: 'yearly' },
  holiday: { label: 'Holiday', emoji: '🎉', repeat: 'yearly' },
  event: { label: 'Event', emoji: '📅', repeat: 'none' },
  reminder: { label: 'Reminder', emoji: '🔔', repeat: 'none' },
  bill: { label: 'Bill / renewal', emoji: '💳', repeat: 'monthly' },
};

export const REPEATS = { none: 'Does not repeat', yearly: 'Every year', monthly: 'Every month', weekly: 'Every week' };

export const REMIND_OPTIONS = [
  [0, 'On the day'], [1, '1 day before'], [3, '3 days before'],
  [7, '1 week before'], [14, '2 weeks before'], [30, '1 month before'],
];

const DAY = 86400000;

export const parseDate = (s) => {
  const [y, m, d] = s.split('-').map(Number);
  return new Date(y, m - 1, d);
};
export const fmtDate = (d) =>
  `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
const midnight = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
const daysIn = (y, m) => new Date(y, m + 1, 0).getDate();
// Feb 29 birthdays land on Feb 28 in non-leap years; the 31st lands on the month's last day.
const clampDay = (y, m, d) => {
  const first = new Date(y, m, 1);
  return new Date(first.getFullYear(), first.getMonth(), Math.min(d, daysIn(first.getFullYear(), first.getMonth())));
};

export function nextOccurrence(ev, from = new Date()) {
  // Month/day come from the string: new Date(1990, 1, 29) would silently roll over to Mar 1.
  const [, month, day] = ev.date.split('-').map(Number);
  const start = parseDate(ev.date);
  const today = midnight(from);
  if (!ev.repeat || ev.repeat === 'none' || start >= today) return start;
  if (ev.repeat === 'yearly') {
    const d = clampDay(today.getFullYear(), month - 1, day);
    return d >= today ? d : clampDay(today.getFullYear() + 1, month - 1, day);
  }
  if (ev.repeat === 'monthly') {
    const d = clampDay(today.getFullYear(), today.getMonth(), day);
    return d >= today ? d : clampDay(today.getFullYear(), today.getMonth() + 1, day);
  }
  if (ev.repeat === 'weekly') {
    const diff = (start.getDay() - today.getDay() + 7) % 7;
    return new Date(today.getFullYear(), today.getMonth(), today.getDate() + diff);
  }
  return start;
}

export const daysUntil = (date, from = new Date()) => Math.round((midnight(date) - midnight(from)) / DAY);

export function describe(ev, from = new Date()) {
  const occ = nextOccurrence(ev, from);
  const days = daysUntil(occ, from);
  const years = ev.repeat === 'yearly' && ev.knownYear !== false ? occ.getFullYear() - parseDate(ev.date).getFullYear() : 0;
  return { occ, days, years };
}

export function ordinal(n) {
  const s = ['th', 'st', 'nd', 'rd'];
  const v = n % 100;
  return n + (s[(v - 20) % 10] || s[v] || s[0]);
}

export function relativeDays(days) {
  if (days === 0) return 'Today';
  if (days === 1) return 'Tomorrow';
  if (days === -1) return 'Yesterday';
  return days > 0 ? `in ${days} days` : `${-days} days ago`;
}

export const emojiFor = (ev) => (EVENT_TYPES[ev.type] || EVENT_TYPES.event).emoji;

// "Mom turns 60", "Mom's birthday", "Sam & Alex · 10th anniversary"
export function headline(ev, info) {
  if (ev.type === 'birthday') {
    const name = ev.title.replace(/['’]s birthday$/i, '').replace(/\s+birthday$/i, '');
    return info.years > 0 ? `${name} turns ${info.years}` : `${name}'s birthday`;
  }
  if (ev.type === 'anniversary' && info.years > 0) return `${ev.title} · ${ordinal(info.years)} anniversary`;
  return ev.title;
}

export function formatTime(hhmm, hour24) {
  if (!hhmm) return '';
  const [h, m] = hhmm.split(':').map(Number);
  if (hour24) return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}`;
  return `${h % 12 || 12}:${String(m).padStart(2, '0')} ${h < 12 ? 'AM' : 'PM'}`;
}

// ---------- iCalendar import/export ----------

const icsUnescape = (v) => v.replace(/\\n/gi, '\n').replace(/\\([,;\\])/g, '$1');
const icsEscape = (v) => v.replace(/\\/g, '\\\\').replace(/\n/g, '\\n').replace(/([,;])/g, '\\$1');

export function parseICS(text) {
  const lines = text.replace(/\r?\n[ \t]/g, '').split(/\r?\n/);
  const found = [];
  let cur = null;
  for (const line of lines) {
    if (line === 'BEGIN:VEVENT') cur = {};
    else if (line === 'END:VEVENT') {
      if (cur?.title && cur.date) found.push(cur);
      cur = null;
    } else if (cur) {
      const i = line.indexOf(':');
      if (i < 0) continue;
      const head = line.slice(0, i);
      const name = head.split(';')[0].toUpperCase();
      const value = line.slice(i + 1);
      if (name === 'SUMMARY') cur.title = icsUnescape(value).trim();
      if (name === 'DESCRIPTION') cur.note = icsUnescape(value).trim();
      if (name === 'RRULE') {
        const freq = value.match(/FREQ=(\w+)/i)?.[1]?.toUpperCase();
        cur.repeat = { YEARLY: 'yearly', MONTHLY: 'monthly', WEEKLY: 'weekly' }[freq] || 'none';
      }
      if (name === 'DTSTART') {
        const m = value.match(/^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2}))?/);
        if (!m) continue;
        if (m[4] && value.endsWith('Z')) {
          const d = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5]));
          cur.date = fmtDate(d);
          cur.time = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
        } else {
          cur.date = `${m[1]}-${m[2]}-${m[3]}`;
          if (m[4]) cur.time = `${m[4]}:${m[5]}`;
        }
      }
    }
  }
  return found.map((e) => {
    const repeat = e.repeat || 'none';
    const type = /birthday/i.test(e.title) ? 'birthday'
      : /anniversary/i.test(e.title) ? 'anniversary'
      : repeat === 'yearly' ? 'holiday' : 'event';
    const year = Number(e.date.slice(0, 4));
    // Apple uses 1604 and some exports use 1900 or earlier for "year unknown".
    const knownYear = year > 1900;
    return { title: e.title, date: e.date, time: e.time || '', repeat, type, note: e.note || '', knownYear };
  });
}

export function toICS(events) {
  const stamp = new Date().toISOString().replace(/[-:]/g, '').replace(/\.\d+/, '');
  const out = ['BEGIN:VCALENDAR', 'VERSION:2.0', 'PRODID:-//Axentra//Horizon Reminders//EN', 'CALSCALE:GREGORIAN'];
  for (const ev of events) {
    const d = ev.date.replace(/-/g, '');
    out.push('BEGIN:VEVENT', `UID:${ev.id}@axentra-horizon`, `DTSTAMP:${stamp}`);
    out.push(ev.time ? `DTSTART:${d}T${ev.time.replace(':', '')}00` : `DTSTART;VALUE=DATE:${d}`);
    out.push(`SUMMARY:${icsEscape(ev.title)}`);
    if (ev.note) out.push(`DESCRIPTION:${icsEscape(ev.note)}`);
    if (ev.repeat && ev.repeat !== 'none') out.push(`RRULE:FREQ=${ev.repeat.toUpperCase()}`);
    out.push('END:VEVENT');
  }
  out.push('END:VCALENDAR');
  return out.join('\r\n');
}
