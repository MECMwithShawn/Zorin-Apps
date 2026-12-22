// Backup checks with no browser dependencies (tested under gjs): what a backup may contain, and whether a parsed
// backup file is safe to restore. Nothing here touches storage.

export const BACKUP_VERSION = 4;

// chrome.storage.sync limits (bytes are the UTF-8 length of each key plus its JSON value).
export const SYNC_QUOTA = { total: 102400, item: 8192, items: 512 };

const isPlain = (v) => !!v && typeof v === 'object' && !Array.isArray(v);

export function utf8Length(s) {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length && (s.charCodeAt(i + 1) & 0xfc00) === 0xdc00) { n += 4; i++; }
    else n += 3;
  }
  return n;
}

const omit = (obj, keys) => Object.fromEntries(Object.entries(obj).filter(([k]) => !keys.includes(k)));

// The settings a backup carries: only names this version knows (an allowlist), never the local-only ones.
export function exportableSettings(saved, known, localOnly) {
  if (!isPlain(saved)) return {};
  return Object.fromEntries(known.filter((k) => !localOnly.includes(k) && k in saved).map((k) => [k, saved[k]]));
}

// Throws with a readable message when the sync data would not fit chrome.storage.sync.
export function checkSyncQuota(sync, quota = SYNC_QUOTA) {
  const entries = Object.entries(sync);
  if (entries.length > quota.items) throw new Error(`The backup has ${entries.length} synced items; the browser allows ${quota.items}`);
  let total = 0;
  for (const [k, v] of entries) {
    const json = JSON.stringify(v);
    if (json === undefined) throw new Error(`Synced item “${k}” has no value`);
    const size = utf8Length(k) + utf8Length(json);
    if (size > quota.item) throw new Error(`Synced item “${k}” is ${size} bytes; the browser allows ${quota.item}`);
    total += size;
  }
  if (total > quota.total) throw new Error(`The backup’s synced data is ${total} bytes; the browser allows ${quota.total}`);
  return total;
}

const B64 = /^[A-Za-z0-9+/]*={0,2}$/;

// Checks a parsed backup from top to bottom and returns the parts to write, cleaned. Throws before anything is
// changed when any part is missing, malformed, from a newer version or too big for synced storage.
export function prepareRestore(data, { apps, appName, skipLocal = [], localSettings = [] }) {
  if (!isPlain(data) || !apps.includes(data.app)) throw new Error(`Not an ${appName} backup`);
  if (data.version != null) {
    if (!Number.isInteger(data.version) || data.version < 1) throw new Error('The backup’s format version is not valid');
    if (data.version > BACKUP_VERSION) throw new Error(`This backup was made by a newer ${appName}. Update ${appName}, then restore it`);
  }
  for (const part of ['sync', 'local']) {
    if (data[part] != null && !isPlain(data[part])) throw new Error(`The backup’s ${part} data is not valid`);
  }
  if (data.photos != null && !Array.isArray(data.photos)) throw new Error('The backup’s photo list is not valid');

  const sync = { ...(data.sync ?? {}) };
  if ('settings' in sync) {
    if (!isPlain(sync.settings)) throw new Error('The backup’s settings are not valid');
    sync.settings = omit(sync.settings, localSettings);
  }
  checkSyncQuota(sync);

  // Backups made by 0.5.0 builds may still contain an organize Undo record; it belongs to another PC's favorites.
  const local = omit(data.local ?? {}, [...skipLocal, ...localSettings, 'organizeUndo', 'organizeInstall']);
  for (const [k, v] of Object.entries(local)) {
    if (v === undefined) throw new Error(`Local item “${k}” has no value`);
  }

  const ids = new Set();
  const photos = (data.photos ?? []).map((p, i) => {
    const n = i + 1;
    if (!isPlain(p)) throw new Error(`Photo ${n} in the backup is not valid`);
    if (!(typeof p.id === 'string' && p.id) && !Number.isFinite(p.id)) throw new Error(`Photo ${n} in the backup has no id`);
    if (ids.has(p.id)) throw new Error(`Photo ${n} in the backup repeats another photo’s id`);
    ids.add(p.id);
    if (typeof p.data !== 'string' || !p.data || p.data.length % 4 !== 0 || !B64.test(p.data)) throw new Error(`Photo ${n} in the backup is incomplete`);
    const type = typeof p.type === 'string' && /^image\/[\w.+-]+$/.test(p.type) ? p.type : 'image/jpeg';
    return { id: p.id, name: typeof p.name === 'string' ? p.name : '', added: p.added, type, data: p.data };
  });

  return { sync, local, photos };
}
