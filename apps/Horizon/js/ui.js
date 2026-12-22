import { $, h, settings } from './state.js';
import { hasChrome } from './store.js';

// ---------- Popover panels (todo, notes, links, ...) ----------

const panels = new Map();

export function registerPanel(name, btnId, panelId, onOpen) {
  const btn = $(btnId);
  const panel = $(panelId);
  panels.set(name, { btn, panel, onOpen });
  btn.setAttribute('aria-expanded', 'false');
  btn.addEventListener('click', () => togglePanel(name));
}

function setOpen(p, open) {
  p.panel.classList.toggle('hidden', !open);
  p.btn.setAttribute('aria-expanded', String(open));
  if (!open) p.panel.style.removeProperty('translate');
}

export function togglePanel(name, open) {
  const p = panels.get(name);
  open ??= p.panel.classList.contains('hidden');
  closePanels();
  if (!open) return;
  setOpen(p, true);
  p.onOpen?.();
  // A rearranged menu can be on any edge. Keep its popover inside the viewport.
  if (p.btn.closest('.de-placed')) requestAnimationFrame(() => {
    if (p.panel.classList.contains('hidden')) return;
    const r = p.panel.getBoundingClientRect();
    const x = Math.max(8, Math.min(r.left, innerWidth - r.width - 8)) - r.left;
    const y = Math.max(8, Math.min(r.top, innerHeight - r.height - 8)) - r.top;
    p.panel.style.translate = `${x}px ${y}px`;
  });
}

export function closePanels() {
  for (const p of panels.values()) setOpen(p, false);
}

// Clicking outside a panel closes it, except on its own button or another trigger for it ([data-panel="name"]),
// which then toggles it.
document.addEventListener('pointerdown', (e) => {
  if (menuEl && !menuEl.contains(e.target)) closeMenu();
  if (e.target.closest('.menu, .modal')) return;
  const trigger = e.target.closest('[data-panel]')?.dataset.panel;
  for (const [name, p] of panels) {
    if (!p.panel.classList.contains('hidden') && !p.panel.contains(e.target) && !p.btn.contains(e.target) && trigger !== name) setOpen(p, false);
  }
}, true);

// ---------- Modals ----------

export function openModal(id) {
  closePanels();
  $(id).classList.remove('hidden');
}

export function closeModal() {
  for (const m of document.querySelectorAll('.modal')) m.classList.add('hidden');
}

export const modalOpen = () => !!document.querySelector('.modal:not(.hidden)');

document.addEventListener('click', (e) => {
  if (e.target.classList.contains('modal') || e.target.closest('[data-close]')) closeModal();
});

// ---------- Context menus ----------

let menuEl = null;

// items: [{ label, onClick, danger }] — an item with `items` instead of onClick opens a submenu in place.
export function showMenu(anchor, items, { back } = {}) {
  closeMenu();
  const rows = items.map((it) => h('button', {
    class: `menu-item${it.danger ? ' danger' : ''}`,
    role: 'menuitem',
    onclick: () => {
      if (it.items) return showMenu(anchor, it.items, { back: () => showMenu(anchor, items, { back }) });
      closeMenu();
      it.onClick();
    },
    oncontextmenu: it.context ? (e) => { e.preventDefault(); showMenu(e.currentTarget, it.context); } : null,
  }, it.icon ? h('img', { class: 'favicon', src: it.icon, alt: '' }) : null, h('span', { class: 'menu-label' }, it.label), it.items ? h('span', { class: 'menu-chev' }, '›') : null));
  if (back) rows.unshift(h('button', { class: 'menu-item muted', onclick: back }, '‹ Back'));
  menuEl = h('div', { class: 'menu glass', role: 'menu' }, rows);
  document.body.append(menuEl);
  const r = anchor.getBoundingClientRect();
  const m = menuEl.getBoundingClientRect();
  menuEl.style.left = `${Math.max(8, Math.min(r.left, innerWidth - m.width - 8))}px`;
  const below = r.bottom + 6;
  menuEl.style.top = `${below + m.height > innerHeight - 8 ? Math.max(8, r.top - m.height - 6) : below}px`;
}

export function closeMenu() {
  menuEl?.remove();
  menuEl = null;
}

// ---------- Toasts ----------

let toastTimer;

export function toast(msg, action) {
  const t = $('toast');
  t.replaceChildren(h('span', {}, msg));
  if (action) {
    t.append(h('button', {
      class: 'link-btn accent',
      onclick: () => { t.classList.add('hidden'); action.onClick(); },
    }, action.label));
  }
  t.classList.remove('hidden');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.add('hidden'), action ? 7000 : 3500);
}

// ---------- Keyboard shortcuts ----------

export const shortcuts = [];

export function registerShortcut(key, label, fn, display = key) {
  shortcuts.push({ key, label, fn, display });
}

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    if (menuEl) return closeMenu();
    if (modalOpen()) return closeModal();
    closePanels();
    if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();
    return;
  }
  if (e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return;
  const t = e.target;
  if (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)) return;
  if (e.key === ' ' && t.tagName === 'BUTTON') return;
  if (modalOpen() && e.key !== '?') return;
  const s = shortcuts.find((x) => x.key === e.key);
  if (!s) return;
  e.preventDefault();
  s.fn();
});

export function renderShortcutList(el) {
  el.replaceChildren(...shortcuts.flatMap((s) => [h('dt', {}, h('kbd', {}, s.display)), h('dd', {}, s.label)]));
}

// ---------- Opening URLs ----------

// Pages can't link to chrome://, file:// etc. directly; those go through the tabs API.
const SPECIAL = /^(chrome|file|edge|brave|about|chrome-extension|view-source):/i;
export const isSpecialUrl = (url) => SPECIAL.test(url);

export async function openUrl(url, newTab = false) {
  if (!hasChrome || !chrome.tabs) {
    if (newTab) window.open(url, '_blank', 'noopener');
    else location.href = url;
    return;
  }
  if (/^file:/i.test(url) && !(await chrome.extension.isAllowedFileSchemeAccess())) {
    toast('Local files need "Allow access to file URLs".', { label: 'Turn it on', onClick: openExtensionSettings });
    return;
  }
  if (WINDOWS_FILE.test(url) && /Linux/.test(navigator.userAgent)) {
    const local = await linuxCopy(url);
    if (local === null) {
      toast(`That file is on your Windows PC (${decodeURIComponent(new URL(url).pathname.slice(1))}). There’s no copy of it on this computer.`);
      return;
    }
    if (local) url = local;
  }
  if (newTab) chrome.tabs.create({ url, active: false });
  else chrome.tabs.update({ url });
}

// The Board lives in its own pinned tab; reuse it if it's already open.
export function openBoard() {
  if (hasChrome && chrome.runtime?.id) chrome.runtime.sendMessage({ type: 'board:open' }).catch(() => {});
  else window.open('board.html', '_blank');
}

export function openExtensionSettings() {
  const url = `chrome://extensions/?id=${chrome.runtime.id}`;
  chrome.tabs.create({ url });
}

// Wire an <a> so special URLs work and the "open links in new tab" setting applies.
export function wireLink(a, url) {
  const special = isSpecialUrl(url);
  if (settings.linksNewTab && !special) {
    a.target = '_blank';
    a.rel = 'noopener';
  }
  if (!special) return a;
  a.addEventListener('click', (e) => {
    e.preventDefault();
    openUrl(url, settings.linksNewTab || e.ctrlKey || e.metaKey || e.shiftKey);
  });
  a.addEventListener('auxclick', (e) => {
    if (e.button !== 1) return;
    e.preventDefault();
    openUrl(url, true);
  });
  return a;
}

export function faviconUrl(pageUrl, size = 32) {
  if (!hasChrome || !chrome.runtime?.id) return null;
  const u = new URL(chrome.runtime.getURL('/_favicon/'));
  u.searchParams.set('pageUrl', pageUrl);
  u.searchParams.set('size', String(size));
  return u.toString();
}

export function download(filename, text, type = 'application/json') {
  const url = URL.createObjectURL(new Blob([text], { type }));
  h('a', { href: url, download: filename }).click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
