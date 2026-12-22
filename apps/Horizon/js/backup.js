import { $, h, today, DEFAULTS, LOCAL_SETTINGS } from './state.js';
import { Store, PhotoDB, KV, hasChrome } from './store.js';
import { BACKUP_VERSION, exportableSettings, prepareRestore } from './backup-core.js';
import { download, toast } from './ui.js';
import { APP_NAME, APP_SLUG, VERSION } from './version.js';

// Backups: a full snapshot (sync + local storage + uploaded photos) as one JSON file.
// Automatic backups go to a folder the user picks once, typically their OneDrive or Google Drive folder, whose
// desktop app then uploads them. Browsers don't let extensions see the disk, so the cloud provider is recognised
// from the folder the user picks.

const FOLDER_KEY = 'backupFolder';
const SUBFOLDER = 'Axentra Horizon Backups';
const KEEP = 30;
const FILE_RE = /^horizon-backup-(\d{4}-\d{2}-\d{2})\.json$/;
// organizeUndo/organizeInstall refer to this profile's favorite IDs, which differ on every PC: never back them up.
// Local-only settings (the ESV key) are credentials: they stay on this computer and out of every backup.
const SKIP_LOCAL = new Set(['photo', 'photoNext', 'weather', 'notified', 'favbarStamp', 'reopenAfterUpdate', 'organizeUndo', 'organizeInstall', ...LOCAL_SETTINGS]);
// The undo copy kept in IndexedDB while a restore runs (see restore()).
const PENDING_KEY = 'restorePending';

const PROVIDERS = [
  [/^onedrive( - .+)?$/i, 'OneDrive'],
  [/^(my drive|google drive)$/i, 'Google Drive'],
  [/^dropbox( \(.+\))?$/i, 'Dropbox'],
  [/^icloud ?drive$/i, 'iCloud Drive'],
];

const supported = () => typeof window.showDirectoryPicker === 'function';

// ---------- Snapshot ----------

function blobToBase64(blob) {
  return new Promise((resolve, reject) => {
    const fr = new FileReader();
    fr.onload = () => resolve(String(fr.result).split(',')[1]);
    fr.onerror = reject;
    fr.readAsDataURL(blob);
  });
}

export async function snapshot() {
  const sync = await Store.getAll('sync');
  // Only settings this version knows go into the file (an allowlist), so a credential can't ride along.
  if ('settings' in sync) sync.settings = exportableSettings(sync.settings, Object.keys(DEFAULTS), LOCAL_SETTINGS);
  const local = Object.fromEntries(Object.entries(await Store.getAll('local')).filter(([k]) => !SKIP_LOCAL.has(k)));
  const photos = [];
  // A photo database that can't be read fails the backup instead of quietly saving one with no photos.
  let stored;
  try { stored = await PhotoDB.all(); } catch (err) { throw new Error(`Couldn’t read your uploaded photos (${err?.message || err})`); }
  for (const p of stored ?? []) {
    photos.push({ id: p.id, name: p.name, added: p.added, type: p.blob.type, data: await blobToBase64(p.blob) });
  }
  const count = (prefix) => Object.keys(sync).filter((k) => k.startsWith(prefix)).length;
  return {
    app: APP_SLUG,
    version: BACKUP_VERSION,
    appVersion: VERSION,
    exported: new Date().toISOString(),
    summary: {
      todos: (local.todos ?? []).length,
      notes: (local.notes ?? []).length,
      habits: count('habit:'),
      reminders: count('event:'),
      stashes: (local.stashes ?? []).length,
      photos: photos.length,
    },
    sync,
    local,
    photos,
  };
}

const summaryText = (s) => (s
  ? [['todos', 'todo'], ['notes', 'note'], ['habits', 'habit'], ['reminders', 'reminder'], ['stashes', 'stash'], ['photos', 'photo']]
    .filter(([k]) => s[k]).map(([k, word]) => `${s[k]} ${word}${s[k] === 1 ? '' : k === 'stashes' ? 'es' : 's'}`).join(' · ') || 'settings only'
  : 'older backup');

// Restoring happens in two steps. planRestore() checks the whole file and decodes every photo while nothing has
// changed yet; a problem anywhere stops it there. applyRestore() first saves an undo copy of everything it will
// touch, then writes photos, local data and synced data. If any write fails it puts the previous data back, and if
// the page closes part way, the next new tab finds the undo copy and puts it back (recoverInterruptedRestore()).

function decodePhoto(p, n) {
  let bytes;
  try { bytes = Uint8Array.from(atob(p.data), (c) => c.charCodeAt(0)); } catch { throw new Error(`Photo ${n} in the backup is damaged`); }
  return { id: p.id, name: p.name, added: p.added, blob: new Blob([bytes], { type: p.type }) };
}

export function planRestore(data) {
  const plan = prepareRestore(data, { apps: [APP_SLUG, 'stillpoint'], appName: APP_NAME, skipLocal: [...SKIP_LOCAL], localSettings: LOCAL_SETTINGS });
  plan.photos = plan.photos.map((p, i) => decodePhoto(p, i + 1));
  return plan;
}

// Held while a restore runs so another open new tab never mistakes it for an interrupted one. The browser releases
// a lock when its tab closes or crashes. Without the Web Locks API the work simply runs.
const LOCK = 'axentra-horizon-restore';
const withLock = (fn, opts = {}) => (navigator.locks?.request ? navigator.locks.request(LOCK, opts, fn) : fn(true));

async function rollBack(undo) {
  const syncKeys = Object.keys(undo.sync);
  await Store.removeMany(Object.keys(await Store.getAll('sync')).filter((k) => !syncKeys.includes(k)), 'sync');
  await Store.setMany(undo.sync, 'sync');
  await Store.removeMany(undo.localAbsent, 'local');
  await Store.setMany(undo.local, 'local');
  await PhotoDB.removeMany(undo.photosAdded);
  await PhotoDB.putMany(undo.photosReplaced);
}

export async function applyRestore(plan, { reload = true } = {}) {
  await withLock(() => writeRestore(plan));
  if (reload) location.reload();
}

async function writeRestore(plan) {
  // Undo copy: all synced data (it's replaced), the local keys and photos this restore overwrites.
  const priorSync = await Store.getAll('sync');
  const priorLocal = await Store.getAll('local');
  const localKeys = Object.keys(plan.local);
  const undo = {
    at: Date.now(),
    sync: priorSync,
    local: Object.fromEntries(localKeys.filter((k) => k in priorLocal).map((k) => [k, priorLocal[k]])),
    localAbsent: localKeys.filter((k) => !(k in priorLocal)),
    photosReplaced: [],
    photosAdded: [],
  };
  for (const p of plan.photos) {
    const old = await PhotoDB.get(p.id);
    if (old) undo.photosReplaced.push(old); else undo.photosAdded.push(p.id);
  }
  try { await KV.set(PENDING_KEY, undo); } catch (err) {
    throw new Error(`Couldn’t save a copy of your current data first, so nothing was changed (${err?.message || err})`);
  }

  try {
    if (plan.photos.length) await PhotoDB.putMany(plan.photos);
    await Store.setMany(plan.local, 'local');
    // Remove synced items the backup doesn't have first, so the new set fits the sync quota on its own.
    const keep = Object.keys(plan.sync);
    await Store.removeMany(Object.keys(priorSync).filter((k) => !keep.includes(k)), 'sync');
    await Store.setMany(plan.sync, 'sync');
  } catch (err) {
    const why = err?.message || String(err);
    try {
      await rollBack(undo);
      await KV.remove(PENDING_KEY);
    } catch (undoErr) {
      console.warn('Restore undo failed:', undoErr);
      throw new Error(`${why}. Putting your previous data back also failed; ${APP_NAME} will try again the next time it opens`);
    }
    throw new Error(`${why}. Nothing was changed: your previous data is back`);
  }
  await KV.remove(PENDING_KEY).catch((err) => console.warn('Couldn’t clear the restore undo copy:', err));
}

// A restore that never finished (the tab closed or crashed mid-way) leaves its undo copy behind: put it back.
export function recoverInterruptedRestore() {
  // ifAvailable: when another tab holds the lock its restore is still running, so leave it alone.
  return withLock((lock) => (lock ? undoInterrupted() : false), { ifAvailable: true });
}

async function undoInterrupted() {
  let undo;
  try { undo = await KV.get(PENDING_KEY); } catch { return false; }
  if (!undo) return false;
  try {
    await rollBack(undo);
    await KV.remove(PENDING_KEY);
  } catch (err) {
    console.warn('Undoing an interrupted restore failed:', err);
    toast(`A restore didn’t finish and putting your previous data back failed: ${err?.message || err}`);
    return false;
  }
  toast('A restore didn’t finish, so your previous data was put back. Try the restore again.');
  setTimeout(() => location.reload(), 2500);
  return true;
}

async function restore(data, question) {
  const plan = planRestore(data); // throws before anything changes
  if (!confirm(question)) return;
  await applyRestore(plan);
}

// ---------- Manual export / import ----------

export async function exportBackup() {
  download(`horizon-backup-${today()}.json`, JSON.stringify(await snapshot()));
}

export async function importBackup(file) {
  let data;
  try { data = JSON.parse(await file.text()); } catch { throw new Error(`That file isn’t an ${APP_NAME} backup`); }
  const when = new Date(data?.exported);
  await restore(data, `Replace your current ${APP_NAME} data with this backup${Number.isNaN(when.getTime()) ? '' : ` from ${when.toLocaleString()}`}?`);
}

// ---------- Backup folder ----------

async function folder() {
  try { return (await KV.get(FOLDER_KEY)) ?? null; } catch { return null; }
}

async function hasPermission(handle, ask = false) {
  const opts = { mode: 'readwrite' };
  if ((await handle.queryPermission(opts)) === 'granted') return true;
  return ask && (await handle.requestPermission(opts)) === 'granted';
}

async function listBackups(dir) {
  const files = [];
  for await (const [name, entry] of dir.entries()) {
    const m = name.match(FILE_RE);
    if (m && entry.kind === 'file') files.push({ name, date: m[1], entry });
  }
  return files.sort((a, b) => b.date.localeCompare(a.date));
}

export async function chooseFolder() {
  if (!supported()) return toast('This browser can’t save backups to a folder. Use Export instead.');
  let picked;
  try {
    picked = await window.showDirectoryPicker({ id: 'axentra-horizon-backup', mode: 'readwrite', startIn: 'documents' });
  } catch (err) {
    if (err.name !== 'AbortError') toast(`Couldn’t use that folder: ${err.message}`);
    return;
  }
  const provider = PROVIDERS.find(([re]) => re.test(picked.name))?.[1] ?? null;
  // Picking the cloud drive itself puts backups in their own subfolder rather than loose in the drive's root.
  const dir = provider ? await picked.getDirectoryHandle(SUBFOLDER, { create: true }) : picked;
  const label = provider ? `${provider} › ${SUBFOLDER}` : picked.name;
  await KV.set(FOLDER_KEY, { handle: dir, label, provider, chosen: Date.now() });
  await Store.set('backupLast', null, 'local');
  await runBackup({ force: true });
  if (!provider) toast(`Backing up to “${picked.name}”. Tip: choose your OneDrive or Google Drive folder so backups reach the cloud.`);
}

export async function forgetFolder() {
  await KV.remove(FOLDER_KEY);
  renderBackupSettings();
  toast('Automatic backups turned off. Existing backup files were left in place.');
}

// Writes today's backup if one hasn't been written yet (or force). Returns true when a file was written.
export async function runBackup({ force = false, ask = false } = {}) {
  const f = await folder();
  if (!force && (await Store.get('backupLast', null, 'local'))?.date === today()) return false;
  if (!f) return false;
  if (!(await hasPermission(f.handle, ask || force))) {
    showAllowPrompt(f);
    return false;
  }
  try {
    const name = `horizon-backup-${today()}.json`;
    const file = await f.handle.getFileHandle(name, { create: true });
    const w = await file.createWritable();
    await w.write(JSON.stringify(await snapshot()));
    await w.close();
    for (const old of (await listBackups(f.handle)).slice(KEEP)) await f.handle.removeEntry(old.name);
    await Store.set('backupLast', { date: today(), at: Date.now(), name }, 'local');
    if (force) toast(`Backed up to ${f.provider ?? f.label}`);
    renderBackupSettings();
    return true;
  } catch (err) {
    console.warn('Backup failed:', err);
    toast(`Backup failed: ${err.message}. Choose the backup folder again in Settings → Backup.`);
    return false;
  }
}

// Browsers may ask again for folder access after a restart; that needs a click.
function showAllowPrompt(f) {
  toast(`Allow ${APP_NAME} to save today's backup to ${f.provider ?? f.label}`, {
    label: 'Allow backups',
    onClick: () => runBackup({ force: true, ask: true }),
  });
}

// ---------- Settings section ----------

export async function renderBackupSettings() {
  const status = $('backupStatus');
  if (!status || $('settingsModal').classList.contains('hidden') || status.closest('section').classList.contains('hidden')) return;
  const list = $('backupList');
  if (!supported()) {
    status.textContent = 'Brave doesn’t let extensions save to a folder by themselves. Use Export to save a backup and Import to restore one.';
    $('backupChoose').classList.add('hidden');
    $('backupHint').classList.add('hidden');
    return;
  }
  const f = await folder();
  const last = await Store.get('backupLast', null, 'local');
  $('backupNow').classList.toggle('hidden', !f);
  $('backupForget').classList.toggle('hidden', !f);
  $('backupChoose').textContent = f ? 'Change backup folder' : 'Choose backup folder';
  if (!f) {
    status.replaceChildren('Not set up. Choose your ', h('strong', {}, 'OneDrive'), ' or ', h('strong', {}, 'Google Drive'),
      ' folder and Horizon saves a backup there every day; the drive’s app uploads it to the cloud.');
    list.replaceChildren();
    return;
  }
  const when = last?.at ? new Date(last.at).toLocaleString(undefined, { weekday: 'short', hour: 'numeric', minute: '2-digit' }) : 'not yet';
  status.replaceChildren(h('span', { class: 'backup-provider' }, `${f.provider ? '☁' : '📁'} ${f.label}`),
    ` · last backup ${when}`);
  if (!(await hasPermission(f.handle))) {
    list.replaceChildren(h('li', {}, h('span', { class: 'grow muted' }, 'Folder access needs to be allowed again.'),
      h('button', { class: 'small-btn', onclick: () => runBackup({ force: true, ask: true }) }, 'Allow')));
    return;
  }
  const files = await listBackups(f.handle);
  list.replaceChildren(...files.map((b) => {
    const row = h('li', {}, h('span', { class: 'grow' }, h('strong', {}, new Date(`${b.date}T12:00`).toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric' })),
      h('span', { class: 'muted small backup-summary' }, ' …')),
    h('button', {
      class: 'small-btn',
      onclick: async () => {
        try {
          const data = JSON.parse(await (await b.entry.getFile()).text());
          await restore(data, `Restore the backup from ${b.date}? This replaces your current ${APP_NAME} data.`);
        } catch (err) {
          toast(`Restore failed: ${err.message}`);
        }
      },
    }, 'Restore'));
    b.entry.getFile().then(async (file) => {
      let summary = null;
      try { summary = JSON.parse(await file.text()).summary; } catch { /* unreadable */ }
      row.querySelector('.backup-summary').textContent = ` · ${summaryText(summary)} · ${Math.max(1, Math.round(file.size / 1024))} KB`;
    });
    return row;
  }));
  if (!files.length) list.replaceChildren(h('li', {}, h('span', { class: 'muted' }, 'No backups in this folder yet.')));
}

export function initBackup() {
  $('backupChoose').addEventListener('click', chooseFolder);
  $('backupNow').addEventListener('click', () => runBackup({ force: true, ask: true }));
  $('backupForget').addEventListener('click', forgetFolder);
  $('exportBtn').addEventListener('click', exportBackup);
  $('importFile').addEventListener('change', (e) => {
    const f = e.target.files[0];
    e.target.value = '';
    if (f) importBackup(f).catch((err) => toast(`Import failed: ${err.message}`));
  });
  // Daily automatic backup, a few seconds after the new tab settles; never over an interrupted restore.
  recoverInterruptedRestore().then((recovered) => {
    if (!recovered && hasChrome) setTimeout(() => runBackup(), 4000);
  });
}
