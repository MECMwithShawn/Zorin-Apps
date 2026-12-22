import { $, h, uid } from './state.js';
import { Store, hasChrome } from './store.js';
import { closeModal, faviconUrl, openModal, registerShortcut, toast } from './ui.js';
import { CATEGORIES, DUP_FOLDER, buildPlan, categoryById, hostOf, rootsOf } from './organize-core.js';

// Organize favorites: a preview of where each loose favorite would go and why. Nothing moves until "Move".
//
// Safety rules:
// - Move runs once at a time; the controls lock while it runs, and any error is reported, never silent.
// - The Undo record names each favorite by id AND address/title, and remembers where Organize put it. Undo only
//   moves favorites that are still exactly there, unchanged; anything you've moved or edited since stays put.
// - Undo only removes folders Organize created, only when they still have that name and are empty.
// - The record belongs to this browser profile (favorite ids differ on every PC) and is never backed up.

const UNDO_KEY = 'organizeUndo';
const INSTALL_KEY = 'organizeInstall';
const UNDO_DAYS = 30;

let tree = null;
let plan = null;
let sortFolders = new Set();
let newParent = 'bar';
let gatherDuplicates = false;
let applying = false;
const choice = new Map(); // favorite id -> 'keep' | 'folder:<id>' | 'new:<categoryId>'
const overrides = new Map(); // the user's own picks, kept when the plan is rebuilt
let folderOptions = null; // <optgroup> of your folders, built once per plan and cloned into a select when it's opened

const keyOf = (t) => (!t ? 'keep' : t.kind === 'folder' ? `folder:${t.folderId}` : `new:${t.categoryId}`);
const dupIds = () => new Set(gatherDuplicates ? plan.duplicates.flatMap((g) => g.extras.map((b) => b.id)) : []);

async function installId() {
  let id = await Store.get(INSTALL_KEY, null, 'local');
  if (!id) { id = uid(); await Store.set(INSTALL_KEY, id, 'local'); }
  return id;
}

async function load() {
  tree = await chrome.bookmarks.getTree();
  plan = buildPlan(tree, { sortFolders: [...sortFolders] });
  choice.clear();
  // Confident suggestions start ticked; "not sure" ones start as "don't move". Your own picks win.
  const folderIds = new Set(plan.folders.map((f) => f.id));
  for (const it of plan.items) {
    const own = overrides.get(it.id);
    const ok = own && (!own.startsWith('folder:') || folderIds.has(own.slice(7)));
    choice.set(it.id, ok ? own : it.target && it.target.confidence >= 0.55 ? keyOf(it.target) : 'keep');
  }
  const sorted = [...plan.folders].sort((a, b) => a.path.localeCompare(b.path));
  folderOptions = h('optgroup', { label: 'Your folders' }, sorted.map((f) => h('option', { value: `folder:${f.id}` }, f.path)));
}

function targetLabel(key) {
  if (key === 'keep') return 'Don’t move';
  const [kind, id] = key.split(':');
  if (kind === 'folder') return plan.folders.find((f) => f.id === id)?.path ?? 'Folder';
  return `New folder: ${categoryById(id)?.name ?? id}`;
}

// A select starts with just its current choice; the full list is added the first time it's opened.
function fillSelect(sel) {
  if (sel.dataset.filled) return;
  const value = sel.value;
  const existingCats = new Set(plan.folders.map((f) => f.category).filter(Boolean));
  sel.replaceChildren(
    h('option', { value: 'keep' }, 'Don’t move'),
    folderOptions.cloneNode(true),
    h('optgroup', { label: 'New folder' }, CATEGORIES.filter((c) => !existingCats.has(c.id) || value === `new:${c.id}`)
      .map((c) => h('option', { value: `new:${c.id}` }, c.name))));
  sel.value = value;
  sel.dataset.filled = '1';
}

function row(it, dups) {
  const key = choice.get(it.id);
  const host = hostOf(it.url) || it.url;
  const icon = faviconUrl(it.url, 16);
  const isDup = dups.has(it.id);
  const sel = h('select', {
    class: 'org-target', 'aria-label': `Where to put ${it.title || host}`, disabled: isDup || applying,
    onfocus: (e) => fillSelect(e.target), onpointerdown: (e) => fillSelect(e.target),
    onchange: (e) => {
      choice.set(it.id, e.target.value);
      overrides.set(it.id, e.target.value);
      e.target.closest('.org-row').classList.toggle('keep', e.target.value === 'keep');
      renderFoot();
    },
  }, h('option', { value: key }, isDup ? `${DUP_FOLDER} (duplicate)` : key === 'keep' ? 'Don’t move' : targetLabel(key)));
  return h('li', { class: `org-row${key === 'keep' || isDup ? ' keep' : ''}` },
    icon ? h('img', { class: 'favicon', src: icon, alt: '' }) : h('span', { class: 'favicon' }),
    h('div', { class: 'org-main' },
      h('div', { class: 'org-title', title: it.url }, it.title || host),
      h('div', { class: 'org-why' }, `${host} · from ${it.fromTitle}${isDup ? ' · a second copy: goes to “Duplicates to review”' : it.target ? ` · ${it.target.why}` : ''}`)),
    sel);
}

function render() {
  const dups = dupIds();
  const groups = new Map();
  for (const it of plan.items) {
    const key = choice.get(it.id);
    const g = dups.has(it.id) ? 'dup' : key === 'keep' ? (it.target ? 'keep' : 'unsure') : key;
    if (!groups.has(g)) groups.set(g, []);
    groups.get(g).push(it);
  }
  const order = [...groups.keys()].filter((k) => !['keep', 'unsure', 'dup'].includes(k))
    .sort((a, b) => groups.get(b).length - groups.get(a).length || targetLabel(a).localeCompare(targetLabel(b)));
  const section = (title, note, items) => h('section', { class: 'org-group' },
    h('h3', {}, ...title, h('span', { class: 'muted small' }, ` ${note}`)), h('ul', { class: 'org-list' }, items.map((it) => row(it, dups))));
  const sections = order.map((k) => section(
    [k.startsWith('new:') ? h('span', { class: 'org-new' }, 'New') : null, targetLabel(k).replace(/^New folder: /, '')], `${groups.get(k).length}`, groups.get(k)));
  if (groups.has('unsure')) sections.push(section(['Not sure'], `${groups.get('unsure').length} · these stay where they are unless you pick a folder`, groups.get('unsure')));
  if (groups.has('keep')) sections.push(section(['Staying put'], `${groups.get('keep').length}`, groups.get('keep')));
  if (groups.has('dup')) sections.push(section(['Second copies'], `${groups.get('dup').length} · set aside because “Move extra copies” is ticked`, groups.get('dup')));
  if (!plan.items.length) {
    sections.push(h('p', { class: 'muted' }, 'Everything is already in a folder. Tick a folder above to sort what’s inside it (good for “Imported” or “Misc”).'));
  }
  if (plan.duplicates.length) {
    const extra = plan.duplicates.reduce((n, g) => n + g.extras.length, 0);
    sections.push(h('section', { class: 'org-group' },
      h('h3', {}, 'Duplicates', h('span', { class: 'muted small' }, ` ${plan.duplicates.length} page${plan.duplicates.length === 1 ? '' : 's'} saved more than once`)),
      h('label', { class: 'toggle small' }, h('input', { type: 'checkbox', checked: gatherDuplicates, disabled: applying, onchange: (e) => { gatherDuplicates = e.target.checked; render(); } }),
        ` Move the ${extra} extra ${extra === 1 ? 'copy' : 'copies'} into a “${DUP_FOLDER}” folder in Other favorites (the copy marked “stays” is kept; nothing is deleted)`),
      h('ul', { class: 'org-list dup-list' }, plan.duplicates.map((g) => h('li', { class: 'org-row' },
        h('div', { class: 'org-main' }, h('div', { class: 'org-title' }, g.keep.title || g.keep.url),
          h('div', { class: 'org-why' }, `stays: ${g.keep.path.join(' › ')} — ${g.keep.url}`),
          ...g.extras.map((b) => h('div', { class: 'org-why' }, `extra: ${b.path.join(' › ')} — ${b.url}`))))))));
  }
  $('organizeBody').replaceChildren(...sections);
  renderFoot();
}

function counts() {
  const dups = dupIds();
  const moving = plan.items.filter((it) => choice.get(it.id) !== 'keep' && !dups.has(it.id));
  const targets = new Set(moving.map((it) => choice.get(it.id)));
  return { moving: moving.length, targets: targets.size, fresh: [...targets].filter((k) => k.startsWith('new:')).length, dups: dups.size };
}

function renderFoot() {
  const c = counts();
  const parts = [];
  if (c.moving) parts.push(`${c.moving} favorite${c.moving === 1 ? '' : 's'} into ${c.targets} folder${c.targets === 1 ? '' : 's'}${c.fresh ? ` (${c.fresh} new)` : ''}`);
  if (c.dups) parts.push(`${c.dups} extra cop${c.dups === 1 ? 'y' : 'ies'} aside`);
  $('organizeSummary').textContent = applying ? 'Moving…' : parts.length ? `Move ${parts.join(' and ')}.` : 'Nothing selected to move.';
  $('organizeApply').disabled = applying || !parts.length;
  $('organizeApply').textContent = applying ? 'Moving…' : parts.length ? `Move ${c.moving + c.dups}` : 'Move';
}

function renderOptions() {
  const folders = plan.folders.filter((f) => f.size > 0)
    .sort((a, b) => (a.category ? 1 : 0) - (b.category ? 1 : 0) || b.size - a.size).slice(0, 30);
  $('organizeScope').replaceChildren(
    h('span', { class: 'muted small' }, 'Also sort what’s inside:'),
    ...folders.map((f) => h('label', { class: `chip${sortFolders.has(f.id) ? ' on' : ''}`, title: f.path },
      h('input', { type: 'checkbox', checked: sortFolders.has(f.id), disabled: applying, onchange: async (e) => {
        if (e.target.checked) sortFolders.add(f.id); else sortFolders.delete(f.id);
        await refresh();
      } }), ` ${f.title} (${f.size})`)));
}

async function refresh() {
  await load();
  renderOptions();
  render();
}

// ---------- Applying ----------

// While moving, nothing in the dialog can be changed (the dialog closes when it's done and rebuilds when reopened).
function lock(on) {
  applying = on;
  if (on) for (const el of $('organizeModal').querySelectorAll('select, input')) el.disabled = true;
  renderFoot();
}

async function apply() {
  if (applying) return;
  lock(true);
  const dups = dupIds();
  const moves = plan.items.filter((it) => choice.get(it.id) !== 'keep' && !dups.has(it.id)).map((it) => ({ id: it.id, key: choice.get(it.id) }));
  const asides = [...dups];
  const undo = { at: Date.now(), install: await installId(), moves: [], created: [] };
  const folderCache = new Map();
  let moved = 0;
  let failed = 0;
  let firstError = '';

  const record = async (id) => {
    const [node] = await chrome.bookmarks.get(id).catch(() => []);
    if (!node || !node.url) return null; // gone since the plan was made, or not a favorite
    return { id, parentId: node.parentId, index: node.index, url: node.url, title: node.title, to: null };
  };
  const folderFor = async (key) => {
    if (folderCache.has(key)) return folderCache.get(key);
    const [kind, id] = key.split(':');
    let folderId;
    if (kind === 'folder') {
      const [f] = await chrome.bookmarks.get(id).catch(() => []);
      if (!f || f.url) throw new Error('a folder in the plan no longer exists');
      folderId = f.id;
    } else {
      const name = categoryById(id)?.name ?? id;
      const parentId = newParent === 'other' ? plan.otherId : plan.barId;
      const existing = (await chrome.bookmarks.getChildren(parentId)).find((n) => !n.url && n.title === name);
      if (existing) folderId = existing.id;
      else {
        const f = await chrome.bookmarks.create({ parentId, title: name });
        undo.created.push({ id: f.id, title: name });
        folderId = f.id;
      }
    }
    folderCache.set(key, folderId);
    return folderId;
  };
  // The record is saved after the first successful move (so a failure at the start keeps the previous Undo).
  const save = () => Store.set(UNDO_KEY, undo, 'local');
  const moveOne = async (id, to) => {
    const entry = await record(id);
    if (!entry) { failed++; return; }
    try {
      await chrome.bookmarks.move(id, { parentId: to });
      entry.to = to;
      undo.moves.push(entry);
      moved++;
      if (moved === 1 || moved % 10 === 0) await save();
      $('organizeApply').textContent = `Moving ${moved}/${moves.length + asides.length}`;
    } catch (err) {
      failed++;
      firstError ||= err?.message || String(err);
    }
  };

  try {
    for (const m of moves) {
      let to;
      try { to = await folderFor(m.key); } catch (err) { failed++; firstError ||= err.message; continue; }
      await moveOne(m.id, to);
    }
    if (asides.length) {
      let dupFolder = (await chrome.bookmarks.getChildren(plan.otherId)).find((n) => !n.url && n.title === DUP_FOLDER);
      if (!dupFolder) {
        dupFolder = await chrome.bookmarks.create({ parentId: plan.otherId, title: DUP_FOLDER });
        undo.created.push({ id: dupFolder.id, title: DUP_FOLDER });
      }
      for (const id of asides) await moveOne(id, dupFolder.id);
    }
  } catch (err) {
    firstError ||= err?.message || String(err);
  } finally {
    if (moved || undo.created.length) await save();
    lock(false);
  }
  closeModal();
  const msg = `Organized ${moved} favorite${moved === 1 ? '' : 's'}${failed ? `; ${failed} couldn’t be moved${firstError ? ` (${firstError})` : ''}` : ''}`;
  toast(msg, moved ? { label: 'Undo', onClick: undoLast } : undefined);
  renderUndoButton();
}

// ---------- Undo ----------

async function readUndo() {
  const undo = await Store.get(UNDO_KEY, null, 'local');
  const valid = undo && undo.install === (await Store.get(INSTALL_KEY, null, 'local')) && Array.isArray(undo.moves)
    && undo.moves.every((m) => 'url' in m && 'to' in m) && undo.created.every((c) => typeof c === 'object');
  if (undo && !valid) await Store.remove(UNDO_KEY, 'local'); // from another PC, an older build, or damaged
  if (!valid || Date.now() - undo.at > UNDO_DAYS * 864e5) return null;
  return undo;
}

export async function undoLast() {
  if (applying) return toast('Still organizing…');
  const undo = await readUndo();
  if (!undo) { renderUndoButton(); return toast('Nothing to undo'); }
  // Only favorites still exactly where Organize put them, unchanged, and whose original folder still exists.
  const eligible = [];
  for (const m of undo.moves) {
    const [n] = await chrome.bookmarks.get(m.id).catch(() => []);
    const [parent] = await chrome.bookmarks.get(m.parentId).catch(() => []);
    if (n && n.url === m.url && n.title === m.title && n.parentId === m.to && parent && !parent.url) eligible.push(m);
  }
  const skipped = undo.moves.length - eligible.length;
  if (!eligible.length) {
    await Store.remove(UNDO_KEY, 'local');
    renderUndoButton();
    return toast('Nothing to put back: those favorites have all been moved or changed since.');
  }
  const ask = `Put ${eligible.length} favorite${eligible.length === 1 ? '' : 's'} back where ${eligible.length === 1 ? 'it was' : 'they were'}?`
    + (skipped ? `\n\n${skipped} ${skipped === 1 ? 'has' : 'have'} been moved or changed since and will stay where ${skipped === 1 ? 'it is' : 'they are'}.` : '');
  if (!confirm(ask)) return;
  eligible.sort((a, b) => (a.parentId === b.parentId ? a.index - b.index : a.parentId.localeCompare(b.parentId)));
  let back = 0;
  for (const m of eligible) {
    try {
      const siblings = await chrome.bookmarks.getChildren(m.parentId);
      await chrome.bookmarks.move(m.id, { parentId: m.parentId, index: Math.min(m.index, siblings.length) });
      back++;
    } catch { /* deleted in the meantime */ }
  }
  for (const c of undo.created) {
    try {
      const [n] = await chrome.bookmarks.get(c.id);
      if (n && !n.url && n.title === c.title && !(await chrome.bookmarks.getChildren(n.id)).length) await chrome.bookmarks.remove(n.id);
    } catch { /* already gone */ }
  }
  await Store.remove(UNDO_KEY, 'local');
  toast(`Put ${back} favorite${back === 1 ? '' : 's'} back${skipped ? ` · ${skipped} left where you moved them` : ''}`);
  renderUndoButton();
}

async function renderUndoButton() {
  const btn = $('organizeUndoBtn');
  if (!btn) return;
  const undo = await readUndo();
  btn.classList.toggle('hidden', !undo);
  if (undo) btn.textContent = `Undo the last organize (${new Date(undo.at).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })})`;
}

export async function openOrganizer() {
  if (!hasChrome || !chrome.bookmarks) return toast('Organizing favorites needs the browser’s favorites access.');
  if (applying) return toast('Still organizing…');
  sortFolders = new Set();
  gatherDuplicates = false;
  overrides.clear();
  $('organizeBody').replaceChildren(h('p', { class: 'muted' }, 'Reading your favorites…'));
  $('organizeApply').disabled = true;
  openModal('organizeModal');
  await refresh();
}

export function initOrganize() {
  $('organizeApply').addEventListener('click', apply);
  $('organizeParent').addEventListener('change', (e) => { newParent = e.target.value; });
  $('organizeOpenBtn')?.addEventListener('click', openOrganizer);
  $('organizeUndoBtn')?.addEventListener('click', undoLast);
  renderUndoButton();
  Store.onChange((key) => { if (key === UNDO_KEY) renderUndoButton(); });
  registerShortcut('o', 'Organize favorites', openOrganizer, 'O');
  if (location.hash === '#organize') {
    history.replaceState(null, '', location.pathname);
    openOrganizer();
  }
}
