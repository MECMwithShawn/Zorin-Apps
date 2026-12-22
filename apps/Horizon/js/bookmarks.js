import { $, h, settings, onSettings, setSetting } from './state.js';
import { hasChrome } from './store.js';
import { faviconUrl, openUrl, showMenu, toast, wireLink } from './ui.js';
import { editFavorite, manageUrl, normalizeFavoriteUrl, removeFavorite, restoreFavorite } from './favorites-core.js';

// Mirrors Chrome's bookmarks bar across the top of the page, folders open as menus.

const hasBookmarks = hasChrome && !!chrome.bookmarks;
const isEdge = /\bEdg\//.test(navigator.userAgent);
// The browser's own new tab page. Edge's lives on ntp.msn.com since edge://newtab is overridden by us.
const BROWSER_TAB = isEdge
  ? { title: 'Edge tab', url: 'https://ntp.msn.com/edge/ntp' }
  : { title: 'Browser tab', url: 'chrome://new-tab-page/' };

const SAMPLE = {
  folders: [{ title: 'Other bookmarks', children: [{ title: 'Example', url: 'https://example.com' }] }],
  bar: [
    { title: 'Reading', children: [
      { title: 'Hacker News', url: 'https://news.ycombinator.com' },
      { title: 'Nested', children: [{ title: 'Wikipedia', url: 'https://wikipedia.org' }] },
    ] },
    { title: 'GitHub', url: 'https://github.com' },
    { title: 'Local server', url: 'http://localhost:8090/' },
  ],
};

const FOLDER_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.6l2 2h8.4A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/></svg>';

// Chrome: Bookmarks bar / Other bookmarks / Mobile bookmarks. Edge: Favorites bar / Other favorites / Mobile favorites.
async function getTree() {
  if (!hasBookmarks) return SAMPLE;
  const [root] = await chrome.bookmarks.getTree();
  const bar = root.children.find((c) => c.folderType === 'bookmarks-bar') ?? root.children.find((c) => c.id === '1');
  const extra = root.children.filter((c) => c !== bar && c.children?.length && !/workspace/i.test(c.title));
  return { bar: bar?.children ?? [], folders: extra };
}

// ---------- Managing favorites (right-click) ----------

async function editNode(n) {
  const title = prompt(n.url ? 'Name' : 'Folder name', n.title ?? '');
  if (title == null) return;
  let url;
  if (n.url) {
    url = prompt('Address', n.url);
    if (url == null) return;
    url = normalizeFavoriteUrl(url) || n.url;
  }
  await editFavorite(n.id, { title: title.trim() || n.title, url });
}

async function deleteNode(n) {
  const count = (x) => (x.url ? 1 : (x.children ?? []).reduce((sum, c) => sum + count(c), 0));
  if (!n.url && !confirm(`Delete the folder “${n.title}” and the ${count(n)} favorite(s) in it?`)) return;
  const snapshot = await removeFavorite(n.id);
  toast(`Deleted “${n.title || n.url}”`, { label: 'Undo', onClick: () => restoreFavorite(snapshot) });
}

// Right-click options for a real favorite (the built-in "Edge tab" shortcut has no id and gets none).
function contextFor(n) {
  if (n === BROWSER_TAB) {
    return [{ label: `Hide the “${BROWSER_TAB.title}” shortcut`, onClick: () => setSetting('bookmarks.chromeTab', false) }];
  }
  if (!hasBookmarks || !n.id) return null;
  const items = n.url ? [{ label: 'Open in new tab', onClick: () => openUrl(n.url, true) }] : [];
  items.push(
    { label: n.url ? 'Edit name or address…' : 'Rename folder…', onClick: () => editNode(n) },
    { label: n.url ? 'Delete' : 'Delete folder…', danger: true, onClick: () => deleteNode(n) },
    { label: 'Organize favorites…', onClick: () => import('./organize.js').then((m) => m.openOrganizer()) },
    { label: 'Manage all favorites…', onClick: () => openUrl(manageUrl(), true) },
  );
  return items;
}

function menuItems(nodes) {
  if (!nodes.length) return [{ label: '(empty)', onClick: () => {} }];
  return nodes.map((n) => (n.url
    ? { label: n.title || n.url, icon: faviconUrl(n.url, 16), onClick: () => openUrl(n.url, settings.linksNewTab), context: contextFor(n) }
    : { label: n.title || 'Folder', items: menuItems(n.children ?? []), context: contextFor(n) }));
}

function folderButton(n) {
  const btn = h('button', { class: 'bm-item bm-folder', title: n.title });
  const context = contextFor(n);
  if (context) btn.addEventListener('contextmenu', (e) => { e.preventDefault(); showMenu(btn, context); });
  btn.innerHTML = FOLDER_ICON;
  btn.append(h('span', { class: 'bm-title' }, n.title || 'Folder'));
  btn.addEventListener('click', () => showMenu(btn, menuItems(n.children ?? [])));
  return btn;
}

function itemEl(n) {
  let el;
  if (!n.url) el = folderButton(n);
  else {
    const icon = faviconUrl(n.url, 16);
    el = wireLink(h('a', { class: 'bm-item', href: n.url, title: `${n.title}\n${n.url}` },
      icon ? h('img', { class: 'favicon', src: icon, alt: '' }) : null,
      h('span', { class: 'bm-title' }, n.title || n.url)), n.url);
  }
  el._node = n;
  const context = contextFor(n);
  if (context) {
    el.title = `${el.title}\nRight-click to edit or delete`;
    el.addEventListener('contextmenu', (e) => { e.preventDefault(); showMenu(el, context); });
  }
  return el;
}

function fit() {
  const wrap = $('bookmarkBar').querySelector('.bm-items');
  if (!wrap) return;
  const items = [...wrap.querySelectorAll('.bm-item')];
  const more = wrap.querySelector('.bm-more');
  for (const i of items) i.classList.remove('hidden');
  more.classList.add('hidden');
  if (wrap.scrollWidth <= wrap.clientWidth) return;
  more.classList.remove('hidden');
  const overflow = [];
  for (let i = items.length - 1; i >= 0 && wrap.scrollWidth > wrap.clientWidth; i--) {
    items[i].classList.add('hidden');
    overflow.unshift(items[i]._node);
  }
  more.onclick = () => showMenu(more, menuItems(overflow));
}

async function render() {
  const bar = $('bookmarkBar');
  bar.classList.toggle('icons-only', !!settings.bookmarks.iconsOnly);
  if (!settings.show.bookmarks) return bar.replaceChildren();
  if (hasChrome && !hasBookmarks) {
    // Running files are newer than the granted permissions; a reload grants bookmarks access.
    return bar.replaceChildren(h('span', { class: 'muted small' }, 'Bookmarks need one more step: '),
      h('button', { class: 'link-btn accent', onclick: () => chrome.runtime.reload() }, 'reload the extension'));
  }
  const tree = await getTree();
  const items = tree.bar.map(itemEl);
  if (settings.bookmarks.chromeTab) {
    items.unshift(itemEl(BROWSER_TAB));
  }
  const more = h('button', { class: 'bm-more hidden', title: 'More bookmarks', 'aria-label': 'More bookmarks' }, '»');
  const right = settings.bookmarks.other ? tree.folders.map(folderButton) : [];
  // The website bar is opt-in; point people at it until they turn it on or dismiss the hint.
  const hint = hasChrome && !settings.favbar.enabled && !settings.favbar.hintDismissed
    ? h('span', { class: 'bm-hint' },
      h('button', { class: 'bm-hint-open', onclick: () => window.dispatchEvent(new CustomEvent('open-settings', { detail: 'bookmarks' })) }, 'Show on every site'),
      h('button', { class: 'bm-hint-close', title: 'Dismiss', 'aria-label': 'Dismiss', onclick: () => setSetting('favbar.hintDismissed', true) }, '×'))
    : null;
  bar.replaceChildren(h('div', { class: 'bm-items' }, items, more), ...(hint ? [hint] : []), ...right);
  if (!tree.bar.length && !settings.bookmarks.chromeTab) {
    bar.querySelector('.bm-items').prepend(h('span', { class: 'muted small' }, 'Your bookmarks bar is empty.'));
  }
  fit();
}

export function initBookmarks() {
  let resizeTimer;
  window.addEventListener('resize', () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(fit, 100);
  });
  if (hasBookmarks) {
    for (const ev of ['onCreated', 'onRemoved', 'onChanged', 'onMoved', 'onChildrenReordered']) chrome.bookmarks[ev].addListener(render);
  }
  onSettings((p) => { if (p === 'show.bookmarks' || p.startsWith('bookmarks.') || p.startsWith('favbar.') || p === 'linksNewTab') render(); });
  render();
}
