// chrome.storage wrapper; falls back to localStorage so the page can be previewed outside the extension.
export const hasChrome = typeof chrome !== 'undefined' && !!chrome.storage;

const lsKey = (area, key) => `${area}:${key}`;

export const Store = {
  async get(key, fallback, area = 'local') {
    try {
      if (hasChrome) {
        const r = await chrome.storage[area].get(key);
        return r[key] ?? fallback;
      }
      const raw = localStorage.getItem(lsKey(area, key));
      return raw == null ? fallback : JSON.parse(raw);
    } catch {
      return fallback;
    }
  },
  async set(key, value, area = 'local') {
    if (hasChrome) return chrome.storage[area].set({ [key]: value });
    try { localStorage.setItem(lsKey(area, key), JSON.stringify(value)); } catch (err) { console.warn('Storage write failed:', err); }
  },
  async remove(key, area = 'local') {
    if (hasChrome) return chrome.storage[area].remove(key);
    localStorage.removeItem(lsKey(area, key));
  },
  async getAll(area) {
    if (hasChrome) return chrome.storage[area].get(null);
    const out = {};
    for (let i = 0; i < localStorage.length; i++) {
      const k = localStorage.key(i);
      if (k.startsWith(`${area}:`)) out[k.slice(area.length + 1)] = JSON.parse(localStorage.getItem(k));
    }
    return out;
  },
  async setMany(obj, area) {
    if (hasChrome) return chrome.storage[area].set(obj);
    for (const [k, v] of Object.entries(obj)) localStorage.setItem(lsKey(area, k), JSON.stringify(v));
  },
  async removeMany(keys, area) {
    if (!keys.length) return;
    if (hasChrome) return chrome.storage[area].remove(keys);
    for (const k of keys) localStorage.removeItem(lsKey(area, k));
  },
  async clear(area) {
    if (hasChrome) return chrome.storage[area].clear();
    for (const k of Object.keys(localStorage)) if (k.startsWith(`${area}:`)) localStorage.removeItem(k);
  },
  // fn(key, newValue, area) — fires for writes from any tab or the service worker.
  onChange(fn) {
    if (!hasChrome) return;
    chrome.storage.onChanged.addListener((changes, area) => {
      for (const [k, c] of Object.entries(changes)) fn(k, c.newValue, area);
    });
  },
};

// Uploaded background photos live in IndexedDB as blobs (too big for chrome.storage).
let dbPromise;
function db() {
  dbPromise ??= new Promise((resolve, reject) => {
    // Internal name kept from the pre-release so photos uploaded before the rename stay available.
    // v2 adds "kv" for values chrome.storage can't hold, like the backup folder's FileSystemDirectoryHandle.
    const req = indexedDB.open('stillpoint', 2);
    req.onupgradeneeded = () => {
      const d = req.result;
      if (!d.objectStoreNames.contains('photos')) d.createObjectStore('photos', { keyPath: 'id' });
      if (!d.objectStoreNames.contains('kv')) d.createObjectStore('kv');
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  return dbPromise;
}

async function tx(store, mode, fn) {
  const d = await db();
  return new Promise((resolve, reject) => {
    const t = d.transaction(store, mode);
    const req = fn(t.objectStore(store));
    t.oncomplete = () => resolve(req?.result);
    t.onerror = () => reject(t.error);
  });
}

export const PhotoDB = {
  all: () => tx('photos', 'readonly', (s) => s.getAll()),
  get: (id) => tx('photos', 'readonly', (s) => s.get(id)),
  put: (rec) => tx('photos', 'readwrite', (s) => s.put(rec)),
  // One transaction: every record is written, or none is.
  putMany: (recs) => tx('photos', 'readwrite', (s) => { for (const r of recs) s.put(r); }),
  removeMany: (ids) => tx('photos', 'readwrite', (s) => { for (const id of ids) s.delete(id); }),
  remove: (id) => tx('photos', 'readwrite', (s) => s.delete(id)),
  clear: () => tx('photos', 'readwrite', (s) => s.clear()),
};

export const KV = {
  get: (key) => tx('kv', 'readonly', (s) => s.get(key)),
  set: (key, value) => tx('kv', 'readwrite', (s) => s.put(value, key)),
  remove: (key) => tx('kv', 'readwrite', (s) => s.delete(key)),
};
