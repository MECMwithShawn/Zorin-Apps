import { $, h, uid, settings } from './state.js';
import { Store, hasChrome } from './store.js';
import { faviconUrl, registerPanel, registerShortcut, toast, togglePanel } from './ui.js';
import { openInTab, tabOnlyApp, toEmbed } from './embed.js';

export { openInTab };

// Floating "mini browser" windows on the new tab: drag, resize, minimize, maximize, pop out to an
// always-on-top Picture-in-Picture window. Positions are saved as fractions of the viewport.

const QUICK = [
  ['YouTube', 'https://www.youtube.com/'],
  ['Spotify', 'https://open.spotify.com/'],
  ['Outlook', 'https://outlook.live.com/mail/'],
  ['Gmail', 'https://mail.google.com/'],
  ['Calendar', 'https://calendar.google.com/'],
  ['Twitch', 'https://www.twitch.tv/'],
];
const MIN_W = 260;
const MIN_H = 160;
const HEAD = 30;

let wins = [];
let zTop = 1;
let saveTimer;
const els = new Map();

const save = () => {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => Store.set('floatWindows', wins, 'local'), 250);
};
const hostOf = (url) => { try { return new URL(url).hostname.replace(/^www\./, ''); } catch { return url; } };

function normalize(input) {
  const s = input.trim();
  if (!s) return '';
  if (/^[a-z][a-z0-9+.-]*:/i.test(s)) return s;
  if (/^[\w-]+(\.[\w-]+)+|^localhost/i.test(s)) return `https://${s}`;
  return `https://www.bing.com/search?q=${encodeURIComponent(s)}`;
}

// Shown instead of a frame for web apps that only run in a real browser page (see embed.js).
const appNotice = (app, url) => h('div', { class: 'fw-app' },
  h('p', {}, `${app} won't load inside a page once your browser has saved it for offline use.`),
  h('button', { class: 'small-btn primary', type: 'button', onclick: () => openInTab(url) }, `Open ${app} in a tab`));

const frame = (url) => h('iframe', {
  src: toEmbed(url),
  // Only what players need: a permission granted here would belong to Horizon and apply to every framed site.
  allow: 'autoplay; encrypted-media; fullscreen; picture-in-picture; clipboard-write',
  allowFullscreen: true,
  referrerPolicy: 'strict-origin-when-cross-origin',
  title: hostOf(url),
});

// ---------- Geometry ----------

function place(el, w) {
  const vw = innerWidth;
  const vh = innerHeight;
  const width = Math.max(MIN_W, Math.min(w.w * vw, vw - 16));
  const left = Math.min(Math.max(8, w.x * vw), vw - width - 8);
  const top = Math.min(Math.max(8, w.y * vh), vh - HEAD - 8);
  const height = w.min ? HEAD : Math.max(Math.min(MIN_H, vh - top - 8), Math.min(w.h * vh, vh - top - 8));
  if (w.max && !w.min) {
    // Maximized fills the space between the top bars (favorites, Links…) and the bottom bar, so the window's own
    // controls and the page's bars both stay reachable. In Zen mode the bars are hidden: use the whole page.
    const zen = document.body.classList.contains('zen');
    const barsBottom = zen ? 0 : Math.max(0, ...['bookmarkBar', 'top'].map((id) => (id === 'top' ? document.querySelector('header.top') : $(id)))
      .filter((b) => b && b.getClientRects().length).map((b) => b.getBoundingClientRect().bottom));
    const footer = document.querySelector('footer.bottom');
    const footTop = !zen && footer?.getClientRects().length ? footer.getBoundingClientRect().top : vh;
    const maxTop = Math.min(barsBottom + 6, vh - MIN_H - 8);
    Object.assign(el.style, { left: '8px', top: `${maxTop}px`, width: `${vw - 16}px`, height: `${Math.max(MIN_H, footTop - maxTop - 6)}px` });
    return;
  }
  Object.assign(el.style, { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` });
}

function raise(el, w) {
  el.style.zIndex = String(++zTop);
  w.z = zTop;
}

// Drag/resize with pointer capture; iframes are made non-interactive meanwhile so they don't swallow the pointer.
function track(e, el, onMove, onEnd) {
  e.preventDefault();
  const target = e.currentTarget;
  target.setPointerCapture(e.pointerId);
  document.body.classList.add('fw-dragging');
  const start = { x: e.clientX, y: e.clientY, rect: el.getBoundingClientRect() };
  const move = (ev) => onMove(ev.clientX - start.x, ev.clientY - start.y, start.rect);
  const up = () => {
    target.removeEventListener('pointermove', move);
    target.removeEventListener('pointerup', up);
    document.body.classList.remove('fw-dragging');
    onEnd();
  };
  target.addEventListener('pointermove', move);
  target.addEventListener('pointerup', up);
}

// ---------- Windows ----------

function windowEl(w) {
  const btn = (label, title, onclick) => h('button', { class: 'fw-btn', title, 'aria-label': title, onclick }, label);
  const icon = faviconUrl(w.url, 16);
  const app = tabOnlyApp(w.url);
  const body = h('div', { class: 'fw-body' }, app ? appNotice(app, w.url) : frame(w.url));
  const el = h('section', { class: 'fw', role: 'dialog', 'aria-label': hostOf(w.url), tabindex: '-1' },
    h('div', { class: 'fw-head' },
      icon ? h('img', { src: icon, alt: '' }) : null,
      h('span', { class: 'fw-title', title: w.url }, hostOf(w.url)),
      btn('↻', 'Reload', () => { const f = el.querySelector('iframe'); if (f) f.src = f.src; }),
      btn('⧉', 'Pop out (always on top)', () => popOut(w, el)),
      btn('–', 'Minimize', () => { w.min = !w.min; w.max = false; el.classList.toggle('min', w.min); place(el, w); save(); }),
      btn('⤢', 'Maximize', () => { w.max = !w.max; w.min = false; el.classList.remove('min'); place(el, w); save(); }),
      btn('×', 'Close', () => closeWindow(w))),
    body,
    h('div', { class: 'fw-grip', 'aria-hidden': 'true' }),
    h('div', { class: 'fw-resize', title: 'Resize' }));
  el.classList.toggle('min', !!w.min);
  const head = el.querySelector('.fw-head');
  head.addEventListener('pointerdown', (e) => {
    raise(el, w);
    if (e.target.closest('button') || w.max) return;
    track(e, el, (dx, dy, r) => { el.style.left = `${r.left + dx}px`; el.style.top = `${r.top + dy}px`; },
      () => { const r = el.getBoundingClientRect(); w.x = r.left / innerWidth; w.y = r.top / innerHeight; place(el, w); save(); });
  });
  head.addEventListener('dblclick', (e) => { if (!e.target.closest('button')) { w.max = !w.max; w.min = false; el.classList.remove('min'); place(el, w); save(); } });
  el.querySelector('.fw-resize').addEventListener('pointerdown', (e) => {
    raise(el, w);
    track(e, el, (dx, dy, r) => { el.style.width = `${Math.max(MIN_W, r.width + dx)}px`; el.style.height = `${Math.max(MIN_H, r.height + dy)}px`; },
      () => { const r = el.getBoundingClientRect(); w.w = r.width / innerWidth; w.h = r.height / innerHeight; w.max = false; place(el, w); save(); });
  });
  el.addEventListener('pointerdown', () => raise(el, w));
  place(el, w);
  el.style.zIndex = String(w.z || ++zTop);
  return el;
}

export async function openWindow(url) {
  // Make sure the frame rules are in place before the site loads (they're lost if Edge turned Horizon off and on).
  if (hasChrome) await chrome.runtime.sendMessage({ type: 'board:frames' }).catch(() => {});
  const n = wins.length;
  const w = { id: uid(), url, x: 0.05 + (n % 5) * 0.03, y: 0.1 + (n % 5) * 0.04, w: 0.3, h: 0.32, z: ++zTop };
  // Start players at their natural shape: Spotify's embed is 352 px tall, YouTube videos are 16:9.
  const embed = toEmbed(url);
  if (/open\.spotify\.com\/embed\//.test(embed)) w.h = 352 / innerHeight;
  else if (/youtube\.com\/embed\//.test(embed)) w.h = (w.w * innerWidth * 9 / 16) / innerHeight;
  wins.push(w);
  save();
  const el = windowEl(w);
  els.set(w.id, el);
  $('floatLayer').append(el);
}

function closeWindow(w) {
  els.get(w.id)?.remove();
  els.delete(w.id);
  wins = wins.filter((x) => x !== w);
  save();
}

// Document Picture-in-Picture: an always-on-top window that floats over other apps while this tab is open.
async function popOut(w, el) {
  if (!('documentPictureInPicture' in window)) return toast('Pop-out windows need Brave, Edge or Chrome 116 or later.');
  const rect = el.getBoundingClientRect();
  const pip = await window.documentPictureInPicture.requestWindow({ width: Math.round(rect.width), height: Math.round(rect.height - HEAD) });
  pip.document.body.style.cssText = 'margin:0;background:#000;overflow:hidden';
  const f = frame(w.url);
  f.style.cssText = 'border:0;width:100vw;height:100vh;display:block';
  pip.document.body.append(f);
  pip.document.title = hostOf(w.url);
  closeWindow(w); // it lives in the pop-out now
  pip.addEventListener('pagehide', () => toast('Pop-out closed'));
}

// ---------- Picker ----------

function renderPicker() {
  const input = h('input', { placeholder: 'Paste a link, or type a site or search', 'aria-label': 'Site for the window', autocomplete: 'off' });
  const go = (url) => {
    if (!url) return;
    const app = tabOnlyApp(url);
    if (app) openInTab(url);
    else openWindow(url);
    if (app) toast(`${app} opened in a tab: it won't run inside a page.`);
    $('windowPanel').classList.add('hidden');
  };
  $('windowPanel').replaceChildren(
    h('div', { class: 'panel-head' }, h('span', {}, 'New window'), h('span', { class: 'muted small' }, 'Shift+W')),
    h('form', { class: 'row-form', onsubmit: (e) => { e.preventDefault(); go(normalize(input.value)); } }, input, h('button', { class: 'small-btn primary' }, 'Open')),
    h('div', { class: 'chips' }, QUICK.map(([name, url]) => h('button', { class: 'chip', type: 'button', onclick: () => go(url),
      title: tabOnlyApp(url) ? 'Opens in a tab' : null }, tabOnlyApp(url) ? `${name} ↗` : name))),
    h('p', { class: 'muted small' }, 'Windows float over this page: drag the top edge, resize from the corner, ⧉ to pop out on top of everything.'),
  );
  setTimeout(() => input.focus());
}

export async function initWindows() {
  wins = await Store.get('floatWindows', [], 'local');
  zTop = Math.max(1, ...wins.map((w) => w.z || 1));
  // Let first loads of these frames through sites' framing protection, the same way the Board does.
  if (hasChrome && wins.length) await chrome.runtime.sendMessage({ type: 'board:frames' }).catch(() => {});
  for (const w of wins) {
    const el = windowEl(w);
    els.set(w.id, el);
    $('floatLayer').append(el);
  }
  registerPanel('window', 'windowBtn', 'windowPanel', renderPicker);
  registerShortcut('W', 'New floating window', () => togglePanel('window'), 'Shift+W');
  let t;
  const relayout = () => {
    clearTimeout(t);
    t = setTimeout(() => {
      if (document.body.classList.contains('fw-dragging')) return relayout(); // try again once the drag ends
      for (const w of wins) { const el = els.get(w.id); if (el) place(el, w); }
    }, 80);
  };
  window.addEventListener('resize', relayout);
  // Maximized windows also follow the bars: the favorites bar appearing or growing, the footer changing, Zen mode.
  const bars = new ResizeObserver(() => { if (wins.some((w) => w.max)) relayout(); });
  for (const b of [$('bookmarkBar'), document.querySelector('header.top'), document.querySelector('footer.bottom')]) if (b) bars.observe(b);
  // Body classes change for other reasons too (a drag in progress): only Zen mode turning on or off matters here.
  let zen = document.body.classList.contains('zen');
  new MutationObserver(() => {
    const z = document.body.classList.contains('zen');
    if (z === zen) return;
    zen = z;
    if (wins.some((w) => w.max)) relayout();
  }).observe(document.body, { attributes: true, attributeFilter: ['class'] });
}
