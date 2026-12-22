// Music files you add from this computer: kept inside Horizon (IndexedDB, this browser profile only), so they play
// offline and don't depend on any website. Shared by the new tab (adding, artwork) and the hidden player (playing).
// Stations sync between your computers; the files themselves never leave this one, and aren't part of backups.

const DB = 'horizon-music';
const STORE = 'files';
export const MAX_FILE_BYTES = 2 * 1024 ** 3; // 2 GB, far above any album-length MP3

function open() {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB, 1);
    req.onupgradeneeded = () => req.result.createObjectStore(STORE, { keyPath: 'id' });
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

async function run(mode, fn) {
  const db = await open();
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, mode);
      const result = fn(tx.objectStore(STORE));
      tx.oncomplete = () => resolve(result?.result);
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error ?? new Error('aborted'));
    });
  } finally {
    db.close();
  }
}

export const getFile = (id) => run('readonly', (s) => s.get(id)).then((r) => r ?? null).catch(() => null);
export const deleteFile = (id) => run('readwrite', (s) => s.delete(id)).catch(() => {});

// Delete stored files no station refers to any more (removed on another computer, replaced by a restore…). Files added
// in the last few minutes are left alone, in case another tab is still saving its station.
export async function pruneFiles(keepIds) {
  const keep = new Set(keepIds);
  const cutoff = Date.now() - 5 * 60 * 1000;
  try {
    return await run('readwrite', (s) => {
      const req = s.openCursor();
      const gone = [];
      req.onsuccess = () => {
        const c = req.result;
        if (!c) return;
        // Copies of the pinned song (copy:…) belong to no station; they're managed by their own setting.
        if (!keep.has(c.value.id) && !String(c.value.id).startsWith('copy:') && (c.value.added ?? 0) < cutoff) { gone.push(c.value.id); c.delete(); }
        c.continue();
      };
      return { get result() { return gone; } };
    });
  } catch {
    return [];
  }
}

// Store a downloaded copy (the pinned song) under its fixed id.
export const putFile = (rec) => run('readwrite', (s) => s.put(rec));

// Remove every stored file (Settings → Erase all).
export const clearFiles = () => new Promise((resolve) => {
  const req = indexedDB.deleteDatabase(DB);
  req.onsuccess = req.onerror = req.onblocked = () => resolve();
});

// Title, artist and cover art from an MP3's ID3v2.3/2.4 tag. Anything else (or no tag): just the file name.
export async function readTags(file) {
  const head = new Uint8Array(await file.slice(0, 10).arrayBuffer());
  if (head[0] !== 0x49 || head[1] !== 0x44 || head[2] !== 0x33 || ![3, 4].includes(head[3])) return {};
  const ver = head[3];
  const flags = head[5];
  const syncsafe = (b, o) => ((b[o] & 0x7f) << 21) | ((b[o + 1] & 0x7f) << 14) | ((b[o + 2] & 0x7f) << 7) | (b[o + 3] & 0x7f);
  const be32 = (b, o) => ((b[o] << 24) | (b[o + 1] << 16) | (b[o + 2] << 8) | b[o + 3]) >>> 0;
  // Unsynchronisation: a 0x00 was inserted after every 0xFF; take them out again.
  const unsync = (b) => { const out = []; for (let k = 0; k < b.length; k++) { out.push(b[k]); if (b[k] === 0xff && b[k + 1] === 0) k++; } return Uint8Array.from(out); };
  let tag = new Uint8Array(await file.slice(10, 10 + Math.min(syncsafe(head, 6), 8 * 1024 ** 2)).arrayBuffer());
  if (ver === 3 && flags & 0x80) tag = unsync(tag);
  const out = {};
  const decoders = ['latin1', 'utf-16le', 'utf-16be', 'utf-8'];
  // UTF-16 with a byte-order mark (encoding 1) can be either endianness: the mark says which.
  const text = (bytes, enc) => {
    const name = enc === 1 && bytes[0] === 0xfe && bytes[1] === 0xff ? 'utf-16be' : decoders[enc] ?? 'latin1';
    return new TextDecoder(name).decode(bytes).replace(/^﻿/, '').replace(/\0+$/, '').split('\0')[0].trim();
  };
  // Where a NUL-terminated string ends (two-byte NULs for UTF-16), counted from `from`.
  const strEnd = (bytes, from, enc) => {
    if (enc === 1 || enc === 2) { for (let i = from; i + 1 < bytes.length; i += 2) if (!bytes[i] && !bytes[i + 1]) return i + 2; return bytes.length; }
    const i = bytes.indexOf(0, from);
    return i < 0 ? bytes.length : i + 1;
  };
  // An extended header comes before the frames.
  let i = flags & 0x40 ? (ver === 4 ? syncsafe(tag, 0) : 4 + be32(tag, 0)) : 0;
  while (i + 10 <= tag.length && tag[i]) {
    const id = String.fromCharCode(...tag.subarray(i, i + 4));
    const size = ver === 4 ? syncsafe(tag, i + 4) : be32(tag, i + 4);
    if (!/^[A-Z0-9]{4}$/.test(id) || !size) break;
    const fflags = tag[i + 9];
    let body = tag.subarray(i + 10, i + 10 + size);
    i += 10 + size;
    // Frame flags: skip compressed or encrypted frames (better the file name than garbage), drop grouping and
    // length bytes, and undo per-frame unsynchronisation (v2.4).
    if (ver === 3) {
      if (fflags & 0xc0) continue;
      if (fflags & 0x20) body = body.subarray(1);
    } else {
      if (fflags & 0x0c) continue;
      if (fflags & 0x40) body = body.subarray(1);
      if (fflags & 0x01) body = body.subarray(4);
      if (fflags & 0x02 || flags & 0x80) body = unsync(body);
    }
    if (id === 'TIT2') out.title = text(body.subarray(1), body[0]);
    if (id === 'TPE1') out.artist = text(body.subarray(1), body[0]);
    if (id === 'APIC' && !out.art) {
      const enc = body[0];
      const mimeEnd = strEnd(body, 1, 0);
      const mime = text(body.subarray(1, mimeEnd), 0) || 'image/jpeg';
      const dataStart = strEnd(body, mimeEnd + 1, enc); // skip the picture type byte, then the description
      if (dataStart < body.length) out.art = new Blob([body.slice(dataStart)], { type: mime.includes('/') ? mime : `image/${mime.toLowerCase()}` });
    }
  }
  return out;
}

// Fetch only YouTube's known thumbnail host, with a bounded response and timeout.
// Kept as a Blob, so the cover remains available with the offline audio.
export async function youtubeCover(videoId) {
  if (!/^[A-Za-z0-9_-]{11}$/.test(videoId || '')) return null;
  try {
    const response = await fetch(`https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`, {signal:AbortSignal.timeout(10000),credentials:'omit'});
    if (!response.ok || !/^image\/(jpeg|png|webp)(;|$)/i.test(response.headers.get('content-type') || '')) return null;
    const reader = response.body.getReader(), parts = []; let size = 0;
    while (true) {
      const {value,done} = await reader.read(); if (done) break;
      size += value.length;
      if (size > 2 * 1024 ** 2) { await reader.cancel(); return null; }
      parts.push(value);
    }
    return size ? new Blob(parts,{type:response.headers.get('content-type').split(';')[0]}) : null;
  } catch { return null; }
}

// Repair covers on downloads made before artwork was included. Updating inside
// one transaction avoids resurrecting a station removed while the cover loads.
export async function fileArtwork(id, sourceVideoId) {
  const rec = await getFile(id);
  if (!rec) return null;
  if (rec.art) return rec.art;
  const tags = rec.blob ? await readTags(rec.blob).catch(()=>({})) : {};
  const art = tags.art || await youtubeCover(sourceVideoId);
  if (!art) return null;
  await run('readwrite', store => {
    const request = store.get(id);
    request.onsuccess = () => { if (request.result && !request.result.art) store.put({...request.result,art}); };
  });
  return art;
}

// Save a picked file. Returns the station item: { kind: 'local', id, title, artist }.
export async function saveFile(file) {
  if (file.size > MAX_FILE_BYTES) throw new Error('too-big');
  const tags = await readTags(file).catch(() => ({}));
  const id = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const name = file.name.replace(/\.[^.]+$/, '').replace(/[_]+/g, ' ').replace(/\s+/g, ' ').trim();
  const rec = { id, name: file.name, type: file.type || 'audio/mpeg', size: file.size, blob: file, art: tags.art ?? null, title: tags.title || name, artist: tags.artist || '', added: Date.now() };
  await run('readwrite', (s) => s.put(rec));
  return { kind: 'local', id, title: rec.title, ...(rec.artist ? { artist: rec.artist } : {}) };
}
