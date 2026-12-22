import { $, h, settings, setSetting, uid } from './state.js';
import { Store, hasChrome } from './store.js';
import { faviconUrl, registerPanel, registerShortcut, showMenu, toast, togglePanel, wireLink } from './ui.js';
import { defaultName, isStashable, stashTabs } from './stash-core.js';

// Tab stash: park a window's tabs, restore them later. Stashes stay on this computer (chrome.storage.local).

const hasTabs = hasChrome && !!chrome.tabs?.query;
const SAMPLE_TABS = [
  { id: 1, url: 'https://github.com/MECMwithShawn', title: 'MECMwithShawn · GitHub' },
  { id: 2, url: 'https://developer.chrome.com/docs/extensions', title: 'Chrome Extensions docs' },
  { id: 3, url: 'http://localhost:8090/', title: 'LAN Explorer' },
];

let stashes = [];
let picking = null; // open tabs being chosen, or null
let query = '';
const expanded = new Set();

const save = () => Store.set('stashes', stashes, 'local');
const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

async function windowTabs() {
  if (!hasTabs) return SAMPLE_TABS;
  const win = await chrome.windows.getCurrent();
  return (await chrome.tabs.query({ windowId: win.id })).filter(isStashable);
}

async function stashNow(tabs) {
  if (!tabs.length) return toast('No tabs to stash in this window');
  let stash;
  if (hasTabs) {
    stash = await stashTabs(tabs, { close: settings.stashClose });
    stashes = await Store.get('stashes', [], 'local');
  } else { // plain-page preview
    stash = { id: uid(), name: defaultName(tabs), created: Date.now(), tabs: tabs.map(({ url, title }) => ({ url, title, favIconUrl: '' })) };
    stashes = [stash, ...stashes];
    await save();
  }
  if (!stash) return toast('No tabs to stash in this window');
  picking = null;
  render();
  toast(`Stashed ${plural(stash.tabs.length, 'tab')}${hasTabs && settings.stashClose ? ' and closed them' : ''}`);
}

async function restore(stash, { newWindow = false, keep = settings.stashKeep } = {}) {
  const urls = stash.tabs.map((t) => t.url);
  if (!hasTabs) urls.forEach((u) => window.open(u, '_blank', 'noopener'));
  else if (newWindow) await chrome.windows.create({ url: urls, focused: true });
  else for (const url of urls) await chrome.tabs.create({ url, active: false });
  if (keep) return toast(`Opened ${plural(urls.length, 'tab')}`);
  const idx = stashes.findIndex((s) => s.id === stash.id);
  stashes.splice(idx, 1);
  await save();
  render();
  toast(`Restored ${plural(urls.length, 'tab')}`, {
    label: 'Keep in stash',
    onClick: async () => { stashes.splice(idx, 0, stash); await save(); render(); },
  });
}

async function update(stash, changes) {
  Object.assign(stash, changes);
  if (!stash.tabs.length) stashes = stashes.filter((s) => s !== stash);
  await save();
  render();
}

async function removeStash(stash) {
  const idx = stashes.indexOf(stash);
  stashes.splice(idx, 1);
  await save();
  render();
  toast(`Deleted "${stash.name}"`, { label: 'Undo', onClick: async () => { stashes.splice(idx, 0, stash); await save(); render(); } });
}

function rename(stash) {
  const name = prompt('Rename stash', stash.name)?.trim();
  if (name) update(stash, { name });
}

function copyLinks(stash) {
  const text = stash.tabs.map((t) => `- [${t.title}](${t.url})`).join('\n');
  navigator.clipboard?.writeText(text).then(() => toast(`Copied ${plural(stash.tabs.length, 'link')}`));
}

function matches(stash) {
  if (!query) return true;
  const q = query.toLowerCase();
  return stash.name.toLowerCase().includes(q) || stash.tabs.some((t) => `${t.title} ${t.url}`.toLowerCase().includes(q));
}

function tabRow(stash, t) {
  const icon = t.favIconUrl || faviconUrl(t.url, 16);
  return h('li', {},
    icon ? h('img', { class: 'favicon', src: icon, alt: '' }) : h('span', { class: 'favicon letter' }, (t.title[0] || '?').toUpperCase()),
    wireLink(h('a', { class: 'grow', href: t.url, title: t.url }, t.title), t.url),
    h('button', {
      class: 'icon-btn del', 'aria-label': `Remove ${t.title} from stash`,
      onclick: () => update(stash, { tabs: stash.tabs.filter((x) => x !== t) }),
    }, '×'));
}

function stashCard(stash) {
  const open = expanded.has(stash.id) || (query && matches(stash));
  const when = new Date(stash.created).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
  const shown = query ? stash.tabs.filter((t) => `${t.title} ${t.url} ${stash.name}`.toLowerCase().includes(query.toLowerCase())) : stash.tabs;
  return h('li', { class: 'stash' },
    h('div', { class: 'stash-head' },
      h('button', {
        class: `caret${open ? ' open' : ''}`, 'aria-expanded': String(open), 'aria-label': 'Show tabs',
        onclick: () => { if (expanded.has(stash.id)) expanded.delete(stash.id); else expanded.add(stash.id); render(); },
      }, '›'),
      h('div', { class: 'grow', ondblclick: () => rename(stash) },
        h('span', { class: 'stash-name' }, stash.name),
        h('span', { class: 'stash-meta' }, `${plural(stash.tabs.length, 'tab')} · ${when}`)),
      h('button', { class: 'small-btn', onclick: () => restore(stash) }, 'Restore'),
      h('button', {
        class: 'icon-btn', 'aria-label': 'Stash options',
        onclick: (e) => showMenu(e.currentTarget, [
          { label: 'Restore in a new window', onClick: () => restore(stash, { newWindow: true }) },
          { label: settings.stashKeep ? 'Restore and remove from stash' : 'Restore and keep in stash', onClick: () => restore(stash, { keep: !settings.stashKeep }) },
          { label: 'Rename', onClick: () => rename(stash) },
          { label: 'Copy links', onClick: () => copyLinks(stash) },
          { label: 'Delete', danger: true, onClick: () => removeStash(stash) },
        ]),
      }, '⋯')),
    open ? h('ul', { class: 'list stash-tabs' }, (shown.length ? shown : stash.tabs).map((t) => tabRow(stash, t))) : null);
}

function pickerView() {
  const chosen = new Set(picking.map((t) => t.id));
  const btn = h('button', { class: 'small-btn primary' }, `Stash ${plural(chosen.size, 'tab')}`);
  const refresh = () => { btn.textContent = `Stash ${plural(chosen.size, 'tab')}`; btn.disabled = !chosen.size; };
  btn.addEventListener('click', () => stashNow(picking.filter((t) => chosen.has(t.id))));
  return [
    h('p', { class: 'muted small' }, 'Choose tabs from this window:'),
    h('ul', { class: 'list picker' }, picking.map((t) => {
      const cb = h('input', { type: 'checkbox', class: 'check', checked: true });
      cb.addEventListener('change', () => { if (cb.checked) chosen.add(t.id); else chosen.delete(t.id); refresh(); });
      const icon = t.favIconUrl || faviconUrl(t.url, 16);
      return h('li', {}, h('label', { class: 'pick' }, cb, icon ? h('img', { class: 'favicon', src: icon, alt: '' }) : null, h('span', { class: 'grow' }, t.title || t.url)));
    })),
    h('div', { class: 'form-actions' }, h('button', { class: 'link-btn', onclick: () => { picking = null; render(); } }, 'Cancel'), btn),
  ];
}

function render() {
  const panel = $('stashPanel');
  const searchFocused = document.activeElement?.id === 'stashSearch';
  const close = h('input', { type: 'checkbox', checked: settings.stashClose });
  close.addEventListener('change', () => setSetting('stashClose', close.checked));
  const search = h('input', { id: 'stashSearch', placeholder: 'Search stashed tabs', value: query, autocomplete: 'off', 'aria-label': 'Search stashed tabs' });
  search.addEventListener('input', () => { query = search.value.trim(); render(); });
  const visible = stashes.filter(matches);
  const total = stashes.reduce((n, s) => n + s.tabs.length, 0);
  panel.replaceChildren(...[
    h('div', { class: 'panel-head' }, h('span', {}, 'Tab stash'), h('span', { class: 'muted small' }, total ? plural(total, 'tab') : '')),
    ...(picking ? pickerView() : [
      h('div', { class: 'row-wrap' },
        h('button', { class: 'small-btn primary', onclick: async () => stashNow(await windowTabs()) }, 'Stash all tabs'),
        h('button', { class: 'small-btn', onclick: async () => { picking = await windowTabs(); if (!picking.length) { picking = null; toast('No tabs to stash in this window'); } render(); } }, 'Choose tabs…')),
      h('label', { class: 'toggle small-toggle' }, close, 'Close tabs after stashing'),
      stashes.length > 2 ? search : null,
      visible.length
        ? h('ul', { class: 'stash-list' }, visible.map(stashCard))
        : h('p', { class: 'muted empty' }, stashes.length
          ? 'No stashed tabs match.'
          : 'Nothing stashed yet. Stash a window’s tabs to clear your tab bar and pick them up later. You can also use the toolbar button or Alt+Shift+S from any page.'),
    ]),
  ].filter(Boolean)); // replaceChildren(null) would insert the text "null"
  if (searchFocused) {
    const s = $('stashSearch');
    s?.focus();
    s?.setSelectionRange(s.value.length, s.value.length);
  }
}

export async function initStash() {
  stashes = await Store.get('stashes', [], 'local');
  registerPanel('stash', 'stashBtn', 'stashPanel', () => { picking = null; render(); });
  registerShortcut('s', 'Tab stash', () => togglePanel('stash'));
  Store.onChange((key, value, area) => {
    if (key !== 'stashes' || area !== 'local') return;
    stashes = value ?? [];
    if (!$('stashPanel').classList.contains('hidden') && !picking) render();
  });
  render();
}
