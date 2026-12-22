import { $, h, settings, onSettings } from './state.js';
import { Store, hasChrome } from './store.js';
import { faviconUrl, registerPanel, registerShortcut, showMenu, togglePanel, wireLink } from './ui.js';

const DEFAULT_LINKS = [
  { title: 'Gmail', url: 'https://mail.google.com' },
  { title: 'Calendar', url: 'https://calendar.google.com' },
  { title: 'GitHub', url: 'https://github.com' },
];

export const ENGINES = {
  google: ['Google', 'https://www.google.com/search?q='],
  bing: ['Bing', 'https://www.bing.com/search?q='],
  ddg: ['DuckDuckGo', 'https://duckduckgo.com/?q='],
  ecosia: ['Ecosia', 'https://www.ecosia.org/search?q='],
  brave: ['Brave', 'https://search.brave.com/search?q='],
};

let links = [];
let dragIdx = null;

const isPrivateHost = (host) =>
  /^(localhost|127\.|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.|\[::1\]|\[f[cd])/i.test(host)
  || /\.(local|lan|home|internal|localhost|test|arpa)$/i.test(host)
  || !host.includes('.');

// Accepts URLs, bare domains, Windows paths (C:\site\index.html), UNC paths and LAN addresses.
export function normalizeUrl(input) {
  const u = input.trim();
  let url;
  if (/^[a-z]:[\\/]/i.test(u)) url = `file:///${u.replace(/\\/g, '/')}`;
  else if (u.startsWith('\\\\')) url = `file:${u.replace(/\\/g, '/')}`;
  else if (/^[a-z][a-z0-9+.-]*:/i.test(u) && !/^[^/]+:\d+/.test(u)) url = u;
  else if (u.startsWith('/')) url = `file://${u}`;
  else {
    const host = u.split(/[/:]/)[0];
    url = `${isPrivateHost(host) ? 'http' : 'https'}://${u}`;
  }
  try { return new URL(url).href; } catch { return url; }
}

export function isLocalUrl(url) {
  try {
    const u = new URL(url);
    if (u.protocol === 'file:') return true;
    return /^https?:$/.test(u.protocol) && isPrivateHost(u.hostname);
  } catch {
    return false;
  }
}

// Ask once per LAN host so the extension can read page titles and check that the server is up.
export function requestHostAccess(url) {
  if (!hasChrome || !chrome.permissions) return;
  let u;
  try { u = new URL(url); } catch { return; }
  if (!/^https?:$/.test(u.protocol) || ['localhost', '127.0.0.1'].includes(u.hostname)) return;
  if (!isPrivateHost(u.hostname)) return;
  chrome.permissions.request({ origins: [`${u.protocol}//${u.hostname}/*`] }).catch(() => {});
}

async function ping(url) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 3000);
  try {
    await fetch(url, { mode: 'no-cors', cache: 'no-store', signal: ctrl.signal });
    return true;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

async function guessTitle(url) {
  try {
    const u = new URL(url);
    if (u.protocol === 'file:') return decodeURIComponent(u.pathname.split('/').filter(Boolean).pop() || url);
    const ctrl = new AbortController();
    setTimeout(() => ctrl.abort(), 2500);
    const res = await fetch(url, { signal: ctrl.signal });
    const title = (await res.text()).match(/<title[^>]*>([^<]*)<\/title>/i)?.[1]?.trim();
    return title || u.host;
  } catch {
    try { return new URL(url).host || url; } catch { return url; }
  }
}

const save = () => Store.set('links', links, 'sync');

function render() {
  $('linksList').replaceChildren(...links.map(itemEl));
  $('linksEmpty').classList.toggle('hidden', links.length > 0);
}

function itemEl(l, i) {
  const icon = faviconUrl(l.url);
  const local = isLocalUrl(l.url);
  const a = wireLink(h('a', { class: 'grow', href: l.url, title: l.url }, l.title), l.url);
  const li = h('li', { draggable: true },
    icon ? h('img', { class: 'favicon', src: icon, alt: '' }) : h('span', { class: 'favicon letter' }, (l.title[0] || '?').toUpperCase()),
    a,
    local && !l.url.startsWith('file:') ? h('span', { class: 'status-dot', 'data-url': l.url, title: 'Checking…' }) : null,
    local && l.url.startsWith('file:') ? h('span', { class: 'tag' }, 'file') : null,
    h('button', {
      class: 'icon-btn del',
      'aria-label': `Options for ${l.title}`,
      onclick: (e) => showMenu(e.currentTarget, [
        { label: 'Edit', onClick: () => edit(li, i) },
        { label: 'Delete', danger: true, onClick: () => { links.splice(i, 1); save(); render(); } },
      ]),
    }, '⋯'));
  li.addEventListener('dragstart', () => { dragIdx = i; li.classList.add('dragging'); });
  li.addEventListener('dragend', () => { dragIdx = null; li.classList.remove('dragging'); });
  li.addEventListener('dragover', (e) => { if (dragIdx != null && dragIdx !== i) { e.preventDefault(); li.classList.add('drop'); } });
  li.addEventListener('dragleave', () => li.classList.remove('drop'));
  li.addEventListener('drop', (e) => {
    e.preventDefault();
    li.classList.remove('drop');
    const [moved] = links.splice(dragIdx, 1);
    links.splice(i, 0, moved);
    save();
    render();
  });
  return li;
}

function edit(li, i) {
  const l = links[i];
  const title = h('input', { value: l.title, placeholder: 'Name', 'aria-label': 'Name' });
  const url = h('input', { value: l.url, placeholder: 'URL or file path', 'aria-label': 'URL' });
  li.draggable = false;
  li.replaceChildren(h('form', {
    class: 'row-form edit-form',
    onsubmit: (e) => {
      e.preventDefault();
      const next = normalizeUrl(url.value || l.url);
      requestHostAccess(next);
      links[i] = { title: title.value.trim() || l.title, url: next };
      save();
      render();
    },
  }, title, url, h('button', { class: 'small-btn' }, 'Save')));
  title.focus();
}

async function checkStatuses() {
  for (const dot of $('linksList').querySelectorAll('.status-dot')) {
    dot.className = 'status-dot';
    ping(dot.dataset.url).then((up) => {
      dot.classList.add(up ? 'up' : 'down');
      dot.title = up ? 'Server is up' : 'Not reachable';
    });
  }
}

function initSearch() {
  const placeholder = () => {
    const e = ENGINES[settings.search];
    $('searchInput').placeholder = e ? `Search ${e[0]}` : 'Search';
  };
  placeholder();
  onSettings((p) => { if (p === 'search') placeholder(); });
  $('searchForm').addEventListener('submit', (e) => {
    e.preventDefault();
    const text = $('searchInput').value.trim();
    if (!text) return;
    if (settings.search === 'default' && hasChrome && chrome.search?.query) {
      chrome.search.query({ text, disposition: 'CURRENT_TAB' }); // the browser's default engine
    } else {
      location.href = (ENGINES[settings.search] ?? ENGINES.google)[1] + encodeURIComponent(text);
    }
  });
  registerShortcut('/', 'Search', () => $('searchInput').focus());
}

export async function initLinks() {
  links = await Store.get('links', DEFAULT_LINKS, 'sync');
  $('linkForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    const fd = new FormData(e.target);
    const url = normalizeUrl(String(fd.get('url')));
    requestHostAccess(url); // must run before any await to keep the user gesture
    const typed = String(fd.get('title')).trim();
    e.target.reset();
    links.push({ title: typed || (await guessTitle(url)), url });
    save();
    render();
    checkStatuses();
  });
  registerPanel('links', 'linksBtn', 'linksPanel', checkStatuses);
  registerShortcut('l', 'Links', () => togglePanel('links'));
  onSettings((p) => { if (p === 'linksNewTab') render(); });
  Store.onChange((key, value, area) => {
    if (key === 'links' && area === 'sync' && value) { links = value; render(); }
  });
  render();
  initSearch();
}
