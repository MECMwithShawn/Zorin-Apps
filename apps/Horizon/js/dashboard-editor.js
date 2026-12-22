import { $, h, settings, getPath, setSetting, onSettings } from './state.js';
import { Store } from './store.js';
import { closePanels, closeModal, registerShortcut, toast } from './ui.js';
import { detachPanel } from './panel-join.js';

// Keep the live widgets in their layout's DOM. Translation preserves their styles,
// listeners and timers; viewport-relative destinations survive a window resize.
// This is device-local so two differently sized computers don't fight over positions.
const STORAGE = 'dashboardArrangement';
const all = selector => [...document.querySelectorAll(selector)];
const anchor = id => $(id)?.closest('.anchor') || $(id);
const action = (name, id, tile = '') => () => [
  ...all(`.dock [data-action="${name}"]${tile ? `, .tile-btn[data-panel="${tile}"]` : ''}`), anchor(id),
].filter(Boolean);
const item = (id, label, select, path, options = {}) => ({ id, label, select: typeof select === 'string' ? () => all(select) : select, path, ...options });
const ITEMS = [
  item('clock', 'Clock', '.ring, #clockWrap', 'show.clock'),
  item('mainCard', 'Main glass card', '.ring-side, .glass-card, .tiles-card'),
  item('shortcuts', 'Shortcut row', '.dock'),
  item('date', 'Date', '[data-dyn^="date-"], #dateLine', 'show.date'),
  item('greeting', 'Greeting', '#greeting', 'show.greeting'),
  item('focus', 'Daily focus', '#focus', 'show.focus'),
  item('quote', 'Quote / verse', '#quote', 'show.quote'),
  item('reminders', 'Reminders', '#reminders', 'show.reminders'),
  item('worldClocks', 'World clocks', '#worldClocks', 'show.worldClocks'),
  item('tagline', 'Tagline', '[data-dyn="tagline"]', 'show.tagline'),
  item('timer', 'Focus timer', '#timerView'),
  item('timerMini', 'Running timer badge', '#timerMini'),
  item('breathe', 'Breathing exercise', '#breatheView'),
  item('modes', 'Clock / timer mode switch', '#modeBar', 'show.modes'),
  item('sites', 'Common sites', '#sitesPanel', 'show.sites', { native: true, reset: 'sitesBounds' }),
  item('calendarCard', 'Calendar card', '#calendarCard', 'calendarVisible', { native: true, reset: 'calendarBounds' }),
  item('newsCard', 'World news card', '#newsCard', 'newsVisible', { native: true, reset: 'newsBounds' }),
  item('bookmarks', 'Bookmarks bar', '#bookmarkBar', 'show.bookmarks'),
  item('search', 'Search', '#searchForm', 'show.search'),
  item('links', 'Links', action('links', 'linksBtn', 'links'), 'show.links'),
  item('board', 'Board', action('board', 'boardBtn'), 'show.board'),
  item('stash', 'Tab stash', () => [anchor('stashBtn')], 'show.stash'),
  item('windows', 'Window', action('window', 'windowBtn'), 'show.windows'),
  item('notes', 'Notes', action('notes', 'notesBtn'), 'show.notes'),
  item('habits', 'Habits', action('habits', 'habitsBtn', 'habits'), 'show.habits'),
  item('todo', 'Todo / tasks', action('tasks', 'todoBtn', 'todo'), 'show.todo'),
  item('calendarMenu', 'Calendar shortcut', action('calendar', 'upcomingBtn'), 'show.upcoming'),
  item('countdowns', 'Upcoming countdowns', '#countdowns'),
  item('weather', 'Weather', () => [...all('[data-dyn="weather-card"], [data-dyn="weather-mini"], .tile-btn[data-panel="weather"]'), anchor('weatherBtn')], 'show.weather'),
  item('upcomingCard', 'Upcoming dates tile', '[data-dyn="upcoming-card"]'),
  item('focusShortcut', 'Focus shortcut', '.dock [data-action="focus"]'),
  item('mailShortcut', 'Mail shortcut', '.dock [data-action="mail"]'),
  item('sound', 'Ambient sounds', () => [anchor('soundBtn')], 'show.sounds'),
  item('music', 'Music menu', () => [anchor('musicBtn')], 'show.music'),
  item('musicPill', 'Now playing', '#musicPill'),
  item('photo', 'Background menu', () => [anchor('photoBtn')]),
  item('layouts', 'Layout menu', () => [anchor('layoutBtn')]),
  item('credit', 'Photo credit', '#credit'),
  item('version', 'Version label', '#versionTag', 'show.version'),
  item('settings', 'Settings', '#settingsBtn'),
];
let data = { layouts: {}, hidden: [], order: [] }, editing = false, gesture = null;
let editor, frames, widgetList, status, widgetsButton, button, scheduled = false, deferred = null;
const placed = new Set(), handles = new Map(), rows = new Map(), originalDocks = new WeakMap();
const resized = new Set();
const placementResize = new ResizeObserver(() => schedule());
const view = () => ({ width: document.documentElement.clientWidth, height: innerHeight });
const key = () => `${document.body.dataset.layout || 'classic'}:${document.body.dataset.mode || 'clock'}`;
const positions = () => data.layouts[key()] || {};
const clamp = (n, low, high) => Math.max(low, Math.min(high, n));
const visible = el => el?.isConnected && el.getClientRects().length && el.getBoundingClientRect().width > 1 && el.getBoundingClientRect().height > 1;
const rect = el => { const r = el.getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; };
const targets = it => it.select().filter(Boolean);
const target = it => targets(it).find(visible);
const enabled = it => it.id === 'apps' ? settings.commandLayout !== 'hidden' : it.path ? getPath(it.path) !== false : !data.hidden.includes(it.id);
const finite = n => Number.isFinite(n);
function clean(value) {
  const out = { layouts: {}, hidden: [], order: [] };
  if (!value || typeof value !== 'object') return out;
  out.hidden = Array.isArray(value.hidden) ? value.hidden.filter(id => ITEMS.some(it => it.id === id)) : [];
  out.order = Array.isArray(value.order) ? [...new Set(value.order.filter(id => typeof id === 'string'))].slice(0, 20) : [];
  if (['floating', 'dock', 'cards'].includes(value.appLayout)) out.appLayout = value.appLayout;
  for (const [layout, entries] of Object.entries(value.layouts || {})) {
    if (!/^(classic|editorial|glass|band|tiles|ring|dashboard):(clock|timer|breathe)$/.test(layout) || !entries) continue;
    out.layouts[layout] = {};
    for (const it of ITEMS) {
      const p = entries[it.id];
      if (p && finite(p.x) && finite(p.y)) out.layouts[layout][it.id] = { x: clamp(p.x, 0, 1), y: clamp(p.y, 0, 1) };
    }
  }
  return out;
}
async function save() {
  status.textContent = 'Saving…';
  try { await Store.set(STORAGE, data); status.textContent = 'Saved on this computer'; }
  catch { status.textContent = 'Could not save'; toast('Dashboard changes could not be saved. Try again.'); }
}
function clearPlacement(el) {
  el.classList.remove('de-placed');
  el.style.removeProperty('--de-x'); el.style.removeProperty('--de-y');
}
function translate(el, x, y) {
  el.style.setProperty('--de-x', `${x}px`); el.style.setProperty('--de-y', `${y}px`);
  el.classList.add('de-placed'); placed.add(el);
}
function destination(p, r) {
  const v = view();
  return { x: 8 + p.x * Math.max(0, v.width - r.width - 16), y: 8 + p.y * Math.max(0, v.height - r.height - 16) };
}
function remember(it, r) {
  const v = view();
  (data.layouts[key()] ??= {})[it.id] = {
    x: clamp((r.x - 8) / Math.max(1, v.width - r.width - 16), 0, 1),
    y: clamp((r.y - 8) / Math.max(1, v.height - r.height - 16), 0, 1),
  };
}
function sortDocks() {
  for (const dock of all('.dock')) {
    const before = [...dock.children], names = before.map(el => el.dataset.action);
    if (!originalDocks.has(dock)) originalDocks.set(dock, names);
    const defaults = [...originalDocks.get(dock).filter(id => names.includes(id)), ...names.filter(id => !originalDocks.get(dock).includes(id))];
    const order = [...data.order.filter(id => names.includes(id)), ...defaults.filter(id => !data.order.includes(id))];
    const sorted = order.map(id => before.find(el => el.dataset.action === id));
    if (sorted.some((el, i) => el !== before[i])) dock.append(...sorted);
  }
}
function paint() {
  scheduled = false;
  if (gesture) { if (!gesture.el.isConnected) finish(false); else return; }
  sortDocks();
  for (const it of ITEMS) for (const el of targets(it)) el.classList.toggle('de-hidden', !enabled(it));
  for (const mark of all('.ring-mark')) mark.classList.toggle('de-hidden', settings.show.quote === false);
  for (const el of placed) clearPlacement(el);
  placed.clear();
  // Parents first: a moved glass card keeps its unpositioned contents with it.
  const entries = ITEMS.map(it => ({ it, el: target(it), p: positions()[it.id] })).filter(e => e.el && e.p && !e.it.native);
  const depth = el => { let d = 0; while (el.parentElement) { d++; el = el.parentElement; } return d; };
  entries.sort((a, b) => depth(a.el) - depth(b.el));
  for (const { el, p } of entries) { const r = rect(el), to = destination(p, r); translate(el, to.x - r.x, to.y - r.y); }
  for (const el of resized) if (!placed.has(el)) { placementResize.unobserve(el); resized.delete(el); }
  for (const el of placed) if (!resized.has(el)) { placementResize.observe(el); resized.add(el); }
  document.body.classList.toggle('de-customized', entries.length > 0);
  syncRows();
}
function schedule() { if (!scheduled) { scheduled = true; requestAnimationFrame(paint); } }
async function setVisible(it, shown) {
  if (gesture) finish(false);
  if (it.id === 'apps') {
    if (!shown && settings.commandLayout !== 'hidden') data.appLayout = settings.commandLayout;
    await setSetting('commandLayout', shown ? data.appLayout || 'dock' : 'hidden');
  } else if (it.path) await setSetting(it.path, shown);
  else data.hidden = shown ? data.hidden.filter(id => id !== it.id) : [...new Set([...data.hidden, it.id])];
  await save(); schedule();
}
function syncRows() {
  for (const it of ITEMS) {
    const row = rows.get(it.id); if (!row) continue;
    row.check.checked = enabled(it);
    const el = target(it);
    row.place.textContent = !enabled(it) ? 'Hidden' : el ? it.native ? 'Drag card header' : el.matches('.dock-btn') && !positions()[it.id] ? 'Reorder or move away' : 'Drag label to move' : 'Not in this view';
    row.reset.disabled = it.native ? !settings[it.reset] : !positions()[it.id];
  }
  for (const b of editor.querySelectorAll('[data-edit-mode]')) b.setAttribute('aria-pressed', String(b.dataset.editMode === document.body.dataset.mode));
}
function resetItem(it) {
  if (it.native) {
    const groupId = { sites: 'sites', apps: 'command', resources: 'resource', calendarCard: 'calendar' }[it.id];
    if (groupId) detachPanel(groupId);
    setSetting(it.reset, null);
  } else { delete (data.layouts[key()] || {})[it.id]; save(); }
  schedule();
}
function start(e, it) {
  if (!editing || gesture || e.button !== 0 || !e.isPrimary) return;
  const el = target(it); if (!el || it.native) return;
  e.preventDefault(); e.stopPropagation(); closePanels();
  const r = rect(el), sx = parseFloat(el.style.getPropertyValue('--de-x')) || 0, sy = parseFloat(el.style.getPropertyValue('--de-y')) || 0;
  gesture = { it, el, r, sx, sy, x: e.clientX, y: e.clientY, pointer: e.pointerId, handle: e.currentTarget, moved: false, dock: el.closest('.dock') && el.matches('.dock-btn') ? el.parentElement : null };
  e.currentTarget.setPointerCapture(e.pointerId); e.currentTarget.focus({ preventScroll: true });
  el.classList.add('de-moving');
}
function move(e) {
  const g = gesture; if (!g || e.pointerId !== g.pointer) return;
  const dx = e.clientX - g.x, dy = e.clientY - g.y;
  if (!g.moved && Math.hypot(dx, dy) < 3) return;
  g.moved = true;
  if (g.dock) {
    const siblings = [...g.dock.children].filter(el => el !== g.el && visible(el));
    g.over = siblings.find(el => { const r = rect(el); return e.clientX >= r.x && e.clientX <= r.x + r.width && e.clientY >= r.y - 25 && e.clientY <= r.y + r.height + 25; });
    for (const el of siblings) el.classList.toggle('de-drop', el === g.over);
    translate(g.el, g.sx + dx, g.sy + dy);
  } else {
    const v = view(), x = clamp(g.r.x + dx, 8, Math.max(8, v.width - g.r.width - 8)), y = clamp(g.r.y + dy, 8, Math.max(8, v.height - g.r.height - 8));
    translate(g.el, g.sx + x - g.r.x, g.sy + y - g.r.y);
  }
}
function reorder(el, other) {
  if (!other) return;
  const siblings = [...el.parentElement.children], from = siblings.indexOf(el), to = siblings.indexOf(other);
  siblings.splice(from, 1); siblings.splice(to, 0, el);
  const names = siblings.map(b => b.dataset.action);
  data.order = [...names, ...data.order.filter(id => !names.includes(id))];
}
function finish(commit) {
  if (!gesture) return;
  const g = gesture; gesture = null;
  if (commit && g.moved) {
    if (g.dock && g.over) { reorder(g.el, g.over); delete (data.layouts[key()] || {})[g.it.id]; }
    else remember(g.it, rect(g.el));
    save();
  }
  g.el.classList.remove('de-moving');
  for (const el of all('.de-drop')) el.classList.remove('de-drop');
  if (g.handle.hasPointerCapture(g.pointer)) g.handle.releasePointerCapture(g.pointer);
  if (deferred) { data = deferred; deferred = null; }
  paint();
}
// Widgets can be dragged straight from the page, without opening Arrange first. A press only becomes a drag
// after a few pixels, so clicks, links and menus keep working. Anything inside the clock or the main card moves
// that whole piece; Arrange is still the way to pull a single line (greeting, verse, date) out on its own.
const CONTAINERS = ['clock', 'mainCard'], NO_DIRECT = ['bookmarks'];
let pending = null;
function directItem(node) {
  for (const id of CONTAINERS) { const it = ITEMS.find(i => i.id === id), el = target(it); if (el?.contains(node)) return { it, el }; }
  let best = null;
  for (const it of ITEMS) {
    if (it.native || NO_DIRECT.includes(it.id)) continue;
    const el = targets(it).find(el => visible(el) && el.contains(node));
    if (el && (!best || best.el.contains(el))) best = { it, el };
  }
  return best;
}
function directDown(e) {
  if (gesture || pending || e.button !== 0 || !e.isPrimary || !(e.target instanceof Element)) return;
  if (e.target.closest('input, textarea, select, [contenteditable], [draggable=true], .panel, .modal, dialog, #dashboardEditor, #dashboardHandles')) return;
  const found = directItem(e.target);
  if (found) pending = { ...found, x: e.clientX, y: e.clientY, pointer: e.pointerId };
}
function directMove(e) {
  if (pending && e.pointerId === pending.pointer && !gesture) {
    if (Math.hypot(e.clientX - pending.x, e.clientY - pending.y) < 6) return;
    const { it, el, x, y, pointer } = pending; pending = null;
    if (!el.isConnected) return;
    const sx = parseFloat(el.style.getPropertyValue('--de-x')) || 0, sy = parseFloat(el.style.getPropertyValue('--de-y')) || 0;
    closePanels();
    gesture = { it, el, r: rect(el), sx, sy, x, y, pointer, handle: el, moved: false, dock: el.closest('.dock') && el.matches('.dock-btn') ? el.parentElement : null, direct: true };
    try { el.setPointerCapture(pointer); } catch { /* the pointer is already gone */ }
    el.classList.add('de-moving'); getSelection()?.removeAllRanges();
  }
  if (gesture?.direct && e.pointerId === gesture.pointer) { e.preventDefault(); move(e); }
}
function directUp(e, commit) {
  if (pending?.pointer === e.pointerId) pending = null;
  if (!gesture?.direct || e.pointerId !== gesture.pointer) return;
  const moved = gesture.moved;
  finish(commit);
  // The release that ends a drag is not a click on whatever is under the pointer.
  if (moved) { const swallow = c => { c.preventDefault(); c.stopPropagation(); }; addEventListener('click', swallow, { capture: true, once: true }); setTimeout(() => removeEventListener('click', swallow, true), 0); }
}
function nudge(e, it) {
  const arrows = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
  if (!arrows[e.key] || gesture) return;
  const el = target(it); if (!el || it.native) return;
  e.preventDefault(); e.stopPropagation();
  const [dx, dy] = arrows[e.key];
  if (el.matches('.dock-btn') && !positions()[it.id]) {
    const siblings = [...el.parentElement.children], index = siblings.indexOf(el);
    reorder(el, siblings[index + (dx || dy)]);
  } else { const r = rect(el), step = e.shiftKey ? 1 : 10; remember(it, { ...r, x: r.x + dx * step, y: r.y + dy * step }); }
  save(); paint();
}
function drawFrames() {
  if (!editing) return;
  for (const it of ITEMS) {
    const frame = handles.get(it.id), el = target(it);
    frame.hidden = !el || !!document.querySelector('.modal:not(.hidden), dialog[open]');
    if (frame.hidden) continue;
    const r = rect(el);
    frame.style.left = `${r.x}px`; frame.style.top = `${r.y}px`;
    frame.style.width = `${r.width}px`; frame.style.height = `${r.height}px`;
    frame.classList.toggle('de-frame-native', !!it.native);
    frame.classList.toggle('de-frame-inside', r.y < 30);
    frame.classList.toggle('de-frame-sort', el.matches('.dock-btn'));
    frame.classList.toggle('de-frame-small', r.width < 140);
    const label = frame.querySelector('.de-handle');
    label.style.left = `${Math.min(0, Math.max(8 - r.x, view().width - r.x - label.offsetWidth - 8))}px`;
  }
  requestAnimationFrame(drawFrames);
}
function toggleEditing(on = !editing) {
  if (gesture) finish(false);
  editing = on; closePanels(); closeModal();
  if (on) document.body.classList.remove('zen');
  editor.hidden = frames.hidden = !on;
  document.body.classList.toggle('de-editing', on);
  button.setAttribute('aria-pressed', String(on));
  if (on) { paint(); drawFrames(); $('dashboardDone').focus(); }
  else button.focus({ preventScroll: true });
}
function build() {
  status = h('span', { class: 'de-status', role: 'status', 'aria-live': 'polite' }, 'Saved on this computer');
  widgetList = h('section', { id: 'dashboardWidgets', class: 'de-widget-list', 'aria-label': 'Dashboard widgets' });
  widgetList.append(h('h3', {}, 'Your dashboard'), h('p', {}, 'Drag an outlined label. Drag shortcuts over one another to reorder, or away to place freely. Arrow keys move; Shift moves one pixel.'));
  widgetList.append(h('input', { type: 'search', class: 'de-search', placeholder: 'Find a widget…', 'aria-label': 'Find a dashboard widget', oninput: e => {
    const query = e.target.value.trim().toLocaleLowerCase();
    for (const it of ITEMS) rows.get(it.id).element.hidden = !it.label.toLocaleLowerCase().includes(query);
  } }));
  for (const it of ITEMS) {
    const check = h('input', { type: 'checkbox', 'aria-label': `Show ${it.label}`, onchange: e => setVisible(it, e.target.checked) });
    const place = h('small');
    const reset = h('button', { type: 'button', class: 'de-reset-item', title: `Reset ${it.label} position`, 'aria-label': `Reset ${it.label} position`, onclick: () => resetItem(it) }, '↺');
    const element = h('div', { class: 'de-widget-row' }, h('label', {}, check, h('span', {}, it.label, place)), reset);
    widgetList.append(element);
    rows.set(it.id, { check, place, reset, element });
  }
  const modes = h('div', { class: 'de-modes', 'aria-label': 'View to arrange' }, ...['clock', 'timer', 'breathe'].map(mode => h('button', { type: 'button', 'data-edit-mode': mode, onclick: () => { if (gesture) finish(false); document.querySelector(`#modeBar [data-mode="${mode}"]`)?.click(); schedule(); } }, mode === 'clock' ? 'Clock' : mode === 'timer' ? 'Timer' : 'Breathe')));
  widgetsButton = h('button', { type: 'button', 'aria-expanded': 'true', 'aria-controls': 'dashboardWidgets', onclick: () => { widgetList.hidden = !widgetList.hidden; widgetsButton.setAttribute('aria-expanded', String(!widgetList.hidden)); } }, 'Widgets');
  editor = h('aside', { id: 'dashboardEditor', class: 'de-editor', hidden: true, 'aria-label': 'Arrange dashboard' },
    h('div', { class: 'de-toolbar' }, h('strong', {}, 'Arrange dashboard'), modes, widgetsButton,
      h('button', { type: 'button', title: 'Reset moved widgets and shortcut order in this view. Cards keep their own size and position.', onclick: () => { if (gesture) finish(false); delete data.layouts[key()]; data.order = []; save(); schedule(); } }, 'Reset positions'),
      h('button', { id: 'dashboardDone', class: 'de-done', type: 'button', onclick: () => toggleEditing(false) }, 'Done'), status), widgetList);
  frames = h('div', { id: 'dashboardHandles', class: 'de-handles', hidden: true });
  for (const it of ITEMS) {
    const label = h(it.native ? 'span' : 'button', { type: it.native ? null : 'button', class: 'de-handle', 'aria-label': it.native ? null : `Move ${it.label}`, title: it.native ? 'Use the card header to move and join' : 'Drag to move. Arrow keys adjust; Escape cancels.', onpointerdown: e => start(e, it), onpointermove: move, onpointerup: e => { if (e.pointerId === gesture?.pointer) finish(true); }, onpointercancel: e => { if (e.pointerId === gesture?.pointer) finish(false); }, onlostpointercapture: e => { if (e.pointerId === gesture?.pointer) finish(false); }, onkeydown: e => nudge(e, it) }, it.native ? it.label : `⠿ ${it.label}`);
    const frame = h('div', { class: 'de-frame', 'data-widget': it.id }, label, h('button', { type: 'button', class: 'de-hide', 'aria-label': `Hide ${it.label}`, title: `Hide ${it.label}`, onclick: () => setVisible(it, false) }, '×'));
    frames.append(frame); handles.set(it.id, frame);
  }
  button = h('button', { id: 'dashboardArrange', type: 'button', class: 'de-entry', 'aria-label': 'Arrange dashboard', 'aria-pressed': 'false', title: 'Arrange dashboard (E)', onclick: () => toggleEditing() }, '✥', h('span', {}, 'Arrange'));
  // A fixed recovery control remains reachable even when all regular widgets are hidden.
  document.body.append(button, frames, editor);
}
export async function initDashboardEditor() {
  data = clean(await Store.get(STORAGE, null)); build(); paint();
  registerShortcut('e', 'Arrange dashboard', () => toggleEditing());
  document.addEventListener('keydown', e => {
    if (e.key !== 'Escape' || !editing) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (gesture) finish(false); else toggleEditing(false);
  }, true);
  document.addEventListener('pointerdown', directDown);
  // Links and images would otherwise start the browser's own drag and cancel ours.
  document.addEventListener('dragstart', e => { if (pending || gesture?.direct) e.preventDefault(); });
  document.addEventListener('pointermove', directMove);
  document.addEventListener('pointerup', e => directUp(e, true));
  document.addEventListener('pointercancel', e => directUp(e, false));
  window.addEventListener('resize', () => { if (gesture) finish(false); schedule(); });
  window.addEventListener('blur', () => { if (gesture) finish(false); });
  document.addEventListener('visibilitychange', () => { if (document.hidden && gesture) finish(false); });
  onSettings(schedule);
  // Layout templates and live tiles recreate their elements. Reapply to those new
  // nodes, excluding our own controls and frequent telemetry/visualizer updates.
  const observer = new MutationObserver(records => {
    if (records.some(r => !r.target.closest?.('#dashboardEditor, #dashboardHandles, #resourceLayer, #commandLauncher, #calendarCard, #mailCard, #clock, #ampm, #timerTime, #timerMini, .ring-viz, .ring-svg') && (r.type !== 'attributes' || r.target === document.body))) schedule();
  });
  observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-mode', 'data-layout'] });
  Store.onChange((name, value, area) => {
    if (name !== STORAGE || area !== 'local' || JSON.stringify(value) === JSON.stringify(data)) return;
    if (gesture) deferred = clean(value); else { data = clean(value); schedule(); }
  });
}
