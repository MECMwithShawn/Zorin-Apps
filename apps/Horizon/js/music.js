import { $, h, settings, onSettings, setSetting } from './state.js';
import { Store, hasChrome } from './store.js';
import { registerPanel, registerShortcut, toast } from './ui.js';
import { COPIES, DEFAULT_PINNED, artworkFor, copyId, describeItem, fmtTime, itemKey, itemUrl, parseMusicUrl, sourceName } from './music-core.js';
import { MAX_FILE_BYTES, deleteFile, fileArtwork, getFile, pruneFiles, putFile, saveFile } from './music-files.js';

// Music: play YouTube, YouTube Music, Spotify, audio-file links or files from this computer, from the new tab. The
// player itself runs in the background (an offscreen document, see background.js), so music keeps playing after this
// tab closes; this page shows what's playing and sends commands. Saved stations sync with your other settings; files
// you add stay on this computer (music-files.js).

const STATIONS_KEY = 'musicStations';
const PINNED_KEY = 'musicPinned';
const MAX_STATIONS = 24;
// The pinned station: first in the list, one click when nothing is playing, and what K plays when nothing is loaded.
const STARTERS = [
  { url: DEFAULT_PINNED, title: 'Clear Mind Intense Focus | Ambient Techno' },
  { url: 'https://www.youtube.com/watch?v=lTRiuFIWV54', title: '1 A.M Study Session – lofi hip hop' },
  { url: 'https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M', title: 'Today’s Top Hits' },
];
let pinned = null; // itemKey of the pinned station; '' once you unpin (stored, so the default doesn't come back)

let music = null; // what's playing (chrome.storage.session 'music')
let stations = [];
let dragging = false; // a slider in the card is being dragged: don't rebuild the card under it

const send = (cmd, extra = {}) => (hasChrome ? chrome.runtime.sendMessage({ type: 'music:cmd', cmd, ...extra }).catch(() => false) : Promise.resolve(false));
// Controls that need a running player: say so if the command went nowhere.
async function act(cmd, extra) {
  if (!(await send(cmd, extra))) toast('The player has stopped. Press play to start it again.');
}

const ICON = {
  play: '<path d="M8 5v14l11-7z" fill="currentColor" stroke="none"/>',
  pause: '<path d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z" fill="currentColor" stroke="none"/>',
  prev: '<path d="M6 5v14M19 5 9 12l10 7z"/>',
  next: '<path d="M18 5v14M5 5l10 7-10 7z"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="1.5"/>',
  save: '<path d="m12 3.5 2.6 5.3 5.9.9-4.3 4.1 1 5.8-5.2-2.7-5.2 2.7 1-5.8-4.3-4.1 5.9-.9z"/>',
  pin: '<path d="M9 4h6l-1 5 3 3v2H7v-2l3-3zM12 14v6"/>',
  download: '<path d="M12 3v12m-5-5 5 5 5-5M5 16v5h14v-5"/>',
  open: '<path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>',
};
function svg(name) {
  const el = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  el.setAttribute('viewBox', '0 0 24 24');
  el.setAttribute('aria-hidden', 'true');
  el.innerHTML = ICON[name];
  return el;
}
// The pinned song's copy on this computer (see COPIES): its size by station key, once known.
const copyHere = {};
async function refreshCopies() {
  const before = JSON.stringify(copyHere);
  for (const key of Object.keys(COPIES)) copyHere[key] = (await getFile(copyId(key)))?.size ?? 0;
  if (JSON.stringify(copyHere) !== before) renderPanel();
}
// A station plays from this computer when it's a stored file, or the pinned song with its copy here.
const sourceLabel = (s) => (copyHere[itemKey(s)] ? 'On this computer' : sourceName(s));

// Make a file you already have the pinned song's copy (no download needed).
async function useAsCopy(key, file) {
  if (!file) return;
  try {
    await putFile({ id: copyId(key), name: file.name, type: file.type || 'audio/mpeg', size: file.size, blob: file, art: null, title: COPIES[key].title, artist: '', added: Date.now() });
  } catch { return toast('Couldn’t store that file. Is the disk full?'); }
  if (settings.keepPinnedCopy === false) await setSetting('keepPinnedCopy', true);
  toast('Done: the pinned song now plays from this computer');
  refreshCopies();
}

const openLabel = (it) => (it.kind === 'audio' ? 'Open the file in a tab' : `Open in ${sourceName(it)}`);
// data-ctl names a control so keyboard focus can return to it when the card is rebuilt.
const ctl = (name, label, onclick, extra = {}) => h('button', { class: 'icon-btn mu-ctl', type: 'button', title: label, 'aria-label': label, 'data-ctl': name, onclick, ...extra }, svg(name));
// Plain http files: Edge tries https instead and blocks the file if that fails (Horizon pages are secure).
const insecureFile = (it) => it.kind === 'audio' && /^http:/i.test(it.url) && !/^http:\/\/(localhost|127\.0\.0\.1|\[::1\])[:/]/i.test(it.url);

// Cover art stored inside added files: loaded once, then shown from memory.
const artCache = new Map(); // file id -> object URL, or null (no art / not on this computer)
function artOf(it, state) {
  if (it?.kind !== 'local') return it ? artworkFor(it, state) : null;
  if (artCache.has(it.id)) return artCache.get(it.id);
  artCache.set(it.id, null);
  fileArtwork(it.id, it.sourceVideoId).then((art) => {
    if (!art) return;
    artCache.set(it.id, URL.createObjectURL(art));
    shownKey = null;
    renderPanel();
  }).catch(()=>{});
  return null;
}

// Stations are one synced item: keep entries small, and only report success once the write has worked.
const slim = (it) => ({ ...it, title: (it.title || '').slice(0, 120) });
async function saveStations(next, okMessage) {
  try {
    await Store.set(STATIONS_KEY, next, 'sync');
  } catch {
    toast('Couldn’t save your stations: the list is too big to sync. Remove a station and try again.');
    return false;
  }
  stations = next;
  if (okMessage) toast(okMessage);
  return true;
}

async function play(input) {
  const item = typeof input === 'string' ? parseMusicUrl(input) : input;
  if (!item) return toast('Paste a YouTube, YouTube Music or Spotify link, or a link to an audio file (.mp3, .m4a…)');
  if (insecureFile(item)) toast('That file link is http, not https. Your browser will try https and block the file if your server doesn’t offer it.');
  const saved = stations.find((s) => itemKey(s) === itemKey(item));
  const ok = await send('load', { item: saved ? { ...item, ...saved } : item });
  if (!ok) toast('Couldn’t start the player');
}

async function addFile(file) {
  if (!file) return;
  if (file.size > MAX_FILE_BYTES) return toast('That file is too big (over 2 GB)');
  if (stations.length >= MAX_STATIONS) return toast(`You have ${MAX_STATIONS} stations. Remove one to add a file.`);
  toast(`Adding ${file.name}…`);
  let item;
  try { item = await saveFile(file); } catch { return toast('Couldn’t store that file. Is the disk full?'); }
  if (!(await saveStations([slim(item), ...stations]))) { await deleteFile(item.id); return; }
  toast(`Added “${item.title}”. It plays from this computer, no internet needed.`);
  await play(item);
  renderPanel();
}

async function saveStation() {
  if (!music?.item) return;
  const key = itemKey(music.item);
  const existing = stations.find((s) => itemKey(s) === key);
  if (existing) {
    if (existing.kind === 'local') return removeStation(existing); // also removes the stored file, and says so
    await saveStations(stations.filter((s) => s !== existing), 'Removed from your stations');
  } else {
    if (stations.length >= MAX_STATIONS) return toast(`You have ${MAX_STATIONS} stations. Remove one to save another.`);
    if (music.item.kind === 'local' && !(await getFile(music.item.id))) return toast('That file was removed. Add it again with “Add a music file”.');
    const info = music.item.title ? {} : await describeItem(music.item);
    await saveStations([slim({ ...music.item, title: music.item.title || info.title || music.title, artwork: music.item.artwork ?? info.artwork ?? null }), ...stations], 'Saved to your stations');
  }
  renderPanel();
}

const pinnedStation = () => stations.find((s) => itemKey(s) === pinned) ?? null;
const orderedStations = () => { const p = pinnedStation(); return p ? [p, ...stations.filter((s) => s !== p)] : stations; };

async function pinStation(st) {
  const next = pinned === itemKey(st) ? '' : itemKey(st);
  try { await Store.set(PINNED_KEY, next, 'sync'); } catch { return toast('Couldn’t save the pin'); }
  pinned = next;
  toast(pinned ? `Pinned “${st.title || 'station'}”` : 'Unpinned');
  renderPanel();
}

async function removeStation(st) {
  if (!(await saveStations(stations.filter((s) => itemKey(s) !== itemKey(st))))) return;
  if (itemKey(st) === pinned) { pinned = ''; await Store.set(PINNED_KEY, '', 'sync').catch(() => {}); }
  if (st.kind === 'local') { // the stored copy goes too; your original file is untouched
    await deleteFile(st.id);
    if (artCache.get(st.id)) URL.revokeObjectURL(artCache.get(st.id));
    artCache.delete(st.id);
    toast(`Removed “${st.title || 'file'}” from Horizon. Your original file is untouched.`);
  }
  renderPanel();
}

const timeText = (pos, dur) => `${fmtTime(pos)} of ${fmtTime(dur)}`;
const endDrag = () => { dragging = false; };

function nowPlayingCard() {
  if (!music?.item) {
    const p = pinnedStation();
    return h('div', { class: 'mu-empty' },
      p ? h('div', { class: 'mu-play-pinned' },
        artOf(p) ? h('img', { src: artOf(p), alt: '' }) : null,
        h('span', { class: 'mu-play-pinned-text' }, h('span', { class: 'muted small' }, copyHere[itemKey(p)] ? 'Play your pinned song (on this computer)' : 'Play your pinned station'), h('span', {}, p.title || itemUrl(p))),
        h('button', { class:'mu-play-pinned-action', type:'button', 'aria-label':`Play ${p.title || 'pinned song'}`, title:'Play pinned song (K)', onclick:()=>play(p) }, svg('play'), h('span',{},'Play'))) : null,
      h('div', { class: 'muted small' }, p ? 'Or paste a link below, or pick another station.' : 'Nothing playing. Paste a link below or pick a station.'));
  }
  const it = music.item;
  const yt = it.kind === 'youtube';
  const own = it.kind === 'audio' || it.kind === 'local';
  const art = artOf(it, music);
  const saved = stations.some((s) => itemKey(s) === itemKey(it));
  const pct = music.duration ? Math.min(100, (music.position / music.duration) * 100) : 0;
  const bar = h('input', {
    type: 'range', class: 'mu-seek', 'data-ctl': 'seek', min: 0, max: Math.max(1, Math.floor(music.duration || 0)), step: 1, value: Math.floor(music.position || 0),
    'aria-label': 'Position', disabled: !music.duration,
    onpointerdown: (e) => { if (!e.currentTarget.disabled) dragging = true; }, onpointerup: endDrag, onpointercancel: endDrag, onblur: endDrag,
    oninput: (e) => {
      e.target.setAttribute('aria-valuetext', timeText(Number(e.target.value), music.duration));
      e.target.style.setProperty('--pct', `${(Number(e.target.value) / Math.max(1, music.duration)) * 100}%`);
    },
    onchange: (e) => { dragging = false; act('seek', { seconds: Number(e.target.value) }); },
  });
  bar.style.setProperty('--pct', `${pct}%`);
  bar.setAttribute('aria-valuetext', music.duration ? timeText(music.position, music.duration) : 'Live');
  const problem = {
    embedding: 'YouTube won’t play this one outside its own site (the owner may not allow it, or it’s an ended live stream).',
    unavailable: 'This video is unavailable (removed, private or an ended live stream).',
    'cannot-play': 'YouTube couldn’t play this one here.',
    file: it.kind === 'local' ? 'Couldn’t play this file. Your browser may not support its format (MP3, M4A, OGG, FLAC, WAV and WebM work).' : 'Couldn’t play this file. Check the link opens in a tab; files must be on https (or this computer).',
    missing: 'This file isn’t stored on this computer. Stations sync between computers, files don’t: add it here too.',
  }[music.error];
  return h('div', { class: 'mu-now' },
    problem ? h('div', { class: 'mu-error small' }, problem, ' ', itemUrl(it) ? h('a', { href: itemUrl(it), target: '_blank', rel: 'noopener' }, openLabel(it)) : null) : null,
    art ? h('img', { class: 'mu-art', src: art, alt: '' }) : h('div', { class: 'mu-art' }),
    h('div', { class: 'mu-meta' },
      h('div', { class: 'mu-title', title: music.title || it.title || '' }, music.title || it.title || 'Loading…'),
      h('div', { class: 'mu-sub muted small' }, [music.source === 'copy' ? 'Your copy on this computer' : sourceName(it), music.artist].filter(Boolean).join(' · ')),
      h('div', { class: 'mu-time muted small' }, music.duration ? `${fmtTime(music.position)} / ${fmtTime(music.duration)}` : music.playing ? 'Live' : '')),
    bar,
    h('div', { class: 'mu-controls' },
      ctl('prev', yt && it.list ? 'Previous' : 'Start over', () => act('prev')),
      ctl(music.playing ? 'pause' : 'play', music.playing ? 'Pause (K)' : 'Play (K)', () => send('toggle'), { class: 'icon-btn mu-ctl mu-main', 'data-ctl': 'toggle' }),
      yt && it.list ? ctl('next', 'Next', () => act('next')) : null,
      ctl('stop', 'Stop and close the player', () => send('clear')),
      ctl('save', saved ? 'Remove from stations' : 'Save as a station', saveStation, { class: `icon-btn mu-ctl${saved ? ' on' : ''}` }),
      itemUrl(it) ? ctl('open', openLabel(it), () => window.open(itemUrl(it), '_blank', 'noopener')) : null,
      yt || own ? h('input', {
        type: 'range', class: 'mu-vol', 'data-ctl': 'vol', min: 0, max: 100, step: 1, value: music.volume ?? 100, 'aria-label': 'Volume', title: 'Volume',
        onpointerdown: () => { dragging = true; }, onpointerup: endDrag, onpointercancel: endDrag, onblur: endDrag,
        onchange: (e) => { dragging = false; music.volume = Number(e.target.value); send('volume', { value: music.volume }); },
      }) : null));
}

// Under the stations: where the pinned song plays from, and a way to use a file you already have.
function pinnedCopyLine() {
  const key = pinned && COPIES[pinned] ? pinned : null;
  if (!key || settings.keepPinnedCopy === false) return h('div', { class: 'mu-copy hidden' });
  const dl = music?.item && itemKey(music.item) === key ? music.copy : null;
  if (dl?.state === 'downloading' && !copyHere[key]) {
    const pct = dl.total ? Math.floor((dl.loaded / dl.total) * 100) : 0;
    const bar = h('div', { class: 'mu-copy-bar' }, h('span'));
    bar.firstChild.style.width = `${pct}%`;
    return h('div', { class: 'mu-copy muted small' },
      dl.total ? `Saving the pinned song to this computer… ${pct}% (${Math.round(dl.loaded / 1e6)} of ${Math.round(dl.total / 1e6)} MB). It switches over when done.` : 'Saving the pinned song to this computer…', bar);
  }
  const failed = dl?.state === 'failed' && !copyHere[key];
  const picker = h('input', { type: 'file', class: 'hidden', accept: 'audio/*,.mp3,.m4a,.ogg,.flac,.wav', onchange: (e) => useAsCopy(key, e.target.files?.[0]) });
  const size = copyHere[key];
  return h('div', { class: 'mu-copy muted small' },
    size ? `Pinned song: saved on this computer (${Math.round(size / 1e6)} MB), plays offline.`
      : failed ? 'Couldn’t reach the server to save the pinned song; it tries again next time it plays.'
        : 'Pinned song: saved to this computer the first time it plays.',
    ' ', size ? null : h('button', { class: 'linkish', type: 'button', 'data-focus': 'use-copy', onclick: () => picker.click() }, 'Use a file I already have…'), picker);
}

function applyMusicGlass(value = settings.musicGlass) {
  const panel = $('musicPanel'); if (!panel) return;
  const opacity = Math.max(0,Math.min(100,Number.isFinite(Number(value)) ? Number(value) : 80));
  panel.style.setProperty('--music-glass',String(opacity / 100));
  panel.style.setProperty('--music-blur',`${18 * opacity / 100}px`);
  panel.dataset.clear = String(opacity === 0);
  const range = panel.querySelector('#musicGlass'); if (range) range.value = opacity;
  const output = panel.querySelector('[data-music-opacity]'); if (output) output.textContent = `${opacity}%`;
}
function musicAppearance() {
  return h('div',{class:'mu-appearance'},
    h('label',{htmlFor:'musicGlass'},'Background opacity'),
    h('input',{id:'musicGlass',type:'range',min:0,max:100,step:1,value:settings.musicGlass,
      oninput:e=>applyMusicGlass(Number(e.target.value)),
      onchange:e=>setSetting('musicGlass',Number(e.target.value)).catch(()=>toast('Couldn’t save the Music appearance.'))}),
    h('output',{htmlFor:'musicGlass','data-music-opacity':''},`${settings.musicGlass}%`));
}

function renderPanel({ opening = false } = {}) {
  const panel = $('musicPanel');
  if (!panel || panel.classList.contains('hidden')) return;
  dragging = false;
  // Rebuilds (a sync from another computer, cover art arriving, pin/remove) keep your place and anything half-typed.
  const typed = opening ? '' : panel.querySelector('.mu-form input')?.value ?? '';
  const active = panel.contains(document.activeElement) ? document.activeElement : null;
  const focusKey = active?.dataset.focus ?? null;
  const input = h('input', { placeholder: 'Paste a YouTube, YouTube Music, Spotify or audio-file link', 'aria-label': 'Music link', autocomplete: 'off', value: typed, 'data-focus': 'link' });
  const picker = h('input', { type: 'file', class: 'hidden', accept: 'audio/*,.mp3,.m4a,.aac,.ogg,.oga,.opus,.flac,.wav,.weba,.webm', onchange: (e) => addFile(e.target.files?.[0]) });
  panel.replaceChildren(
    h('div', { class: 'panel-head' }, h('span', {}, 'Music'), h('span', { class: 'muted small' }, 'K to play or pause')),
    musicAppearance(),
    h('div', { class: 'mu-now-wrap' }, nowPlayingCard()),
    h('form', { class: 'row-form mu-form', onsubmit: (e) => { e.preventDefault(); play(input.value); input.value = ''; } }, input, h('button', { class: 'small-btn primary' }, 'Play')),
    h('button', { class: 'small-btn mu-add-file', 'data-focus': 'add-file', type: 'button', title: 'Stored in Horizon on this computer: plays offline, even if the original video or site goes away', onclick: () => picker.click() }, 'Add a music file from this computer…'), picker,
    stations.length ? h('div', { class: 'mu-stations' }, orderedStations().map((s) => {
      const isPinned = itemKey(s) === pinned;
      const name = s.title || 'station';
      return h('div', { class: `mu-station${music?.item && itemKey(music.item) === itemKey(s) ? ' on' : ''}${isPinned ? ' pinned' : ''}` },
        h('button', { class: 'mu-station-play', 'data-focus': `play:${itemKey(s)}`, type: 'button', title: itemUrl(s) || `${s.title || 'File'} (on this computer)`, onclick: () => play(s) },
          artOf(s) ? h('img', { src: artOf(s), alt: '' }) : h('span', { class: 'mu-dot' }),
          h('span', { class: 'mu-station-name' }, s.title || itemUrl(s)), h('span', { class: 'muted small' }, sourceLabel(s))),
        h('button', { class: `icon-btn tiny mu-pin${isPinned ? ' on' : ''}`, 'data-focus': `pin:${itemKey(s)}`, type: 'button', title: isPinned ? 'Unpin' : 'Pin: plays first, and with K when nothing is loaded', 'aria-label': isPinned ? `Unpin ${name}` : `Pin ${name}`, onclick: () => pinStation(s) }, svg('pin')),
        h('button', { class: 'icon-btn tiny', 'data-focus': `remove:${itemKey(s)}`, type: 'button', title: 'Remove', 'aria-label': `Remove ${name}`, onclick: () => removeStation(s) }, '×'));
    })) : null,
    pinnedCopyLine(),
    h('p', { class: 'muted small' }, 'Keeps playing when you close this tab, and shows in your browser’s media controls. Spotify plays 30-second previews unless you’re signed in to Spotify in this browser. Files you add stay on this computer and aren’t included in backups.'));
  applyMusicGlass();
  shownKey = cardKey();
  const ctlName = active?.dataset.ctl;
  const again = (focusKey && [...panel.querySelectorAll('[data-focus]')].find((el) => el.dataset.focus === focusKey))
    || (ctlName && panel.querySelector(`[data-ctl="${ctlName}"]`));
  if (again) again.focus();
  else if (opening || active) setTimeout(() => panel.querySelector('.mu-form input')?.focus(), 0);
}

// The small pill on the page while something is loaded. Built once and updated in place, so a click or keyboard focus
// on it survives the once-a-second state updates.
let pillEls = null;
let pillKey = null;
function renderPill() {
  const pill = $('musicPill');
  if (!pill) return;
  if (!music?.item) { pill.classList.add('hidden'); pillKey = null; return; }
  pill.classList.remove('hidden');
  const name = music.title || music.item.title || sourceName(music.item);
  const key = `${music.playing}|${name}`;
  if (key === pillKey && pillEls) return;
  pillKey = key;
  if (!pillEls) {
    const toggle = h('button', { class: 'mu-pill-toggle', type: 'button', onclick: () => send('toggle') });
    const eq = h('span', { class: 'mu-eq', 'aria-hidden': 'true' }, h('i'), h('i'), h('i'));
    const label = h('span', { class: 'mu-pill-name' });
    const open = h('button', { class: 'mu-pill-title', type: 'button', 'data-panel': 'music', title: 'Music', onclick: () => $('musicBtn').click() }, eq, label);
    pillEls = { toggle, eq, label, open };
    pill.replaceChildren(toggle, open);
  }
  const { toggle, eq, label, open } = pillEls;
  toggle.replaceChildren(svg(music.playing ? 'pause' : 'play'));
  toggle.title = music.playing ? 'Pause (K)' : 'Play (K)';
  toggle.setAttribute('aria-label', music.playing ? 'Pause' : 'Play');
  eq.hidden = !music.playing;
  label.textContent = name;
  open.setAttribute('aria-label', `Music: ${name}`);
}

let shownCopy = null; // the download progress the copy line shows
let shownKey = null; // what the now-playing card currently shows (item + play state + title + error + volume)
const cardKey = () => (music?.item ? `${itemKey(music.item)}|${music.playing}|${music.title}|${music.error}|${music.videoId}|${music.volume}|${!!music.duration}|${music.item.artwork ?? ''}|${music.artist ?? ''}|${music.source ?? ''}` : 'none');

function update(next) {
  music = next ?? null;
  renderPill();
  const panel = $('musicPanel');
  const wrap = panel?.querySelector('.mu-now-wrap');
  if (!wrap || panel.classList.contains('hidden') || dragging) return;
  const key = cardKey();
  if (key !== shownKey) {
    // Rebuild the card, keeping keyboard focus on the same control.
    const focused = wrap.contains(document.activeElement) ? document.activeElement.dataset.ctl : null;
    wrap.replaceChildren(nowPlayingCard());
    shownKey = key;
    if (focused) wrap.querySelector(`[data-ctl="${focused}"]`)?.focus();
    const order = orderedStations();
    panel.querySelectorAll('.mu-station').forEach((el, i) => el.classList.toggle('on', !!music?.item && itemKey(order[i] ?? {}) === itemKey(music.item)));
    return;
  }
  // The pinned song's download progress.
  const copyKey = JSON.stringify(music?.copy ?? null);
  if (copyKey !== shownCopy) {
    shownCopy = copyKey;
    if (music?.copy?.state === 'saved') refreshCopies();
    panel.querySelector('.mu-copy')?.replaceWith(pinnedCopyLine());
  }
  // Otherwise just tick the time and the position bar.
  const time = wrap.querySelector('.mu-time');
  if (time && music?.duration) time.textContent = `${fmtTime(music.position)} / ${fmtTime(music.duration)}`;
  const bar = wrap.querySelector('.mu-seek');
  if (bar && music?.duration) {
    bar.max = Math.floor(music.duration);
    bar.value = Math.floor(music.position);
    bar.style.setProperty('--pct', `${Math.min(100, (music.position / music.duration) * 100)}%`);
    bar.setAttribute('aria-valuetext', timeText(music.position, music.duration));
  }
}

// Stored files whose station is gone (removed on another computer, a restore, a sync conflict) are deleted here too.
// Waits for changes to settle and re-reads the synced list itself: a restore clears it for a moment first, and a
// missing list must never be read as "no stations".
let sweepTimer = null;
function sweepFiles() {
  clearTimeout(sweepTimer);
  sweepTimer = setTimeout(async () => {
    let list;
    try { list = (await chrome.storage.sync.get(STATIONS_KEY))[STATIONS_KEY]; } catch { return; }
    if (!Array.isArray(list)) return;
    const gone = await pruneFiles(list.filter((s) => s.kind === 'local').map((s) => s.id));
    for (const id of gone) { if (artCache.get(id)) URL.revokeObjectURL(artCache.get(id)); artCache.delete(id); }
  }, 2000);
}

export async function initMusic() {
  if (!$('musicBtn')) return;
  stations = await Store.get(STATIONS_KEY, null, 'sync');
  if (!stations) stations = STARTERS.map((s) => ({ ...parseMusicUrl(s.url), title: s.title })).filter((s) => s.kind);
  pinned = await Store.get(PINNED_KEY, undefined, 'sync');
  if (pinned == null) {
    // Never chosen: pin the default station, and make sure it's in the list (stations saved before pins existed).
    // Saved right away, so unpinning or pinning another station later doesn't make it vanish.
    pinned = itemKey(parseMusicUrl(DEFAULT_PINNED));
    if (!pinnedStation()) stations = [{ ...parseMusicUrl(DEFAULT_PINNED), title: STARTERS[0].title }, ...stations].slice(0, MAX_STATIONS);
    if (hasChrome) {
      await Store.set(STATIONS_KEY, stations, 'sync').catch(() => {});
      await Store.set(PINNED_KEY, pinned, 'sync').catch(() => {});
    }
  }
  registerPanel('music', 'musicBtn', 'musicPanel', () => { renderPanel({ opening: true }); refreshCopies(); });
  registerShortcut('k', 'Play or pause music', () => {
    if (settings.show?.music === false) return;
    if (music?.item) return send('toggle');
    const p = pinnedStation();
    return p ? play(p) : $('musicBtn').click();
  }, 'K');
  onSettings(path=>{if(path === 'musicGlass') applyMusicGlass();});
  applyMusicGlass();
  if (!hasChrome) return;
  // A slider released off the page (or over a disabled bar) never sends pointerup to it.
  document.addEventListener('pointerup', endDrag, true);
  update((await chrome.storage.session.get('music')).music);
  sweepFiles();
  refreshCopies();
  // Turning off "Keep a copy of the pinned song" removes the copies already kept.
  onSettings((path) => {
    if (path !== 'keepPinnedCopy' || settings.keepPinnedCopy !== false) return;
    Promise.all(Object.keys(COPIES).map((k) => deleteFile(copyId(k)))).then(() => { toast('Removed the copy of the pinned song from this computer'); refreshCopies(); });
  });
  Store.onChange((key, value, area) => {
    if (key === 'music' && area === 'session') { update(value); if (value?.source === 'copy' && !copyHere[itemKey(value.item)]) refreshCopies(); }
    if (key === STATIONS_KEY && area === 'sync') { stations = value ?? []; renderPanel(); sweepFiles(); }
    if (key === PINNED_KEY && area === 'sync') { pinned = value ?? ''; renderPanel(); }
  });
}
