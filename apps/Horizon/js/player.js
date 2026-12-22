import { embedUrl, itemKey } from './music-core.js';
import { getFile, putFile } from './music-files.js';

// The hidden music player (an offscreen document). It hosts one embedded YouTube or Spotify player, or an audio element
// for audio files (links, or files stored in Horizon from this computer). It takes commands from the service worker and
// reports what's playing back to it. Offscreen documents can only use chrome.runtime.

let frame = null;
let item = null;
let spotifyStart = false; // press play once the Spotify player says it's ready
let spotifyResumeAt = 0; // seconds to seek to once Spotify starts playing (resuming a track or episode)
let lastSent = 0;
let vol = 100; // the volume you chose, applied to every new player
let timedOut = false; // the watchdog set the error (cleared if playback starts after all)
let ytHello = null; // repeats the YouTube 'listening' handshake until the player answers
let ytAnswered = false;
let ytAfter = null; // 'next' | 'prev': skip once the resumed playlist is playing (asked for while the player was closed)
const st = { playing: false, position: 0, duration: 0, title: '', videoId: null, index: -1, ended: false, error: null };

// Every report names the item it describes, so a late report about the previous item can't overwrite a new one.
const report = (force = false) => {
  const now = Date.now();
  if (!force && now - lastSent < 900) return;
  lastSent = now;
  chrome.runtime.sendMessage({ type: 'music:state', state: { ...st, key: item ? itemKey(item) : null } }).catch(() => {});
};

const toYouTube = (func, args = []) => frame?.contentWindow?.postMessage(JSON.stringify({ event: 'command', func, args, id: 1, channel: 'widget' }), 'https://www.youtube.com');
const toSpotify = (command, extra = {}) => frame?.contentWindow?.postMessage({ command, ...extra }, 'https://open.spotify.com');

let watchdog = null; // if nothing starts playing, say so rather than sit silent
function arm(error) {
  clearTimeout(watchdog);
  timedOut = false;
  watchdog = setTimeout(() => {
    if (!st.playing && !st.duration && !st.error) {
      if (error === 'cannot-play' && fallBack()) return;
      st.error = error; timedOut = true; report(true);
    }
  }, 12000);
}
// Playback started: stop the watchdog, and take back an error that only the watchdog reported.
function started() {
  clearTimeout(watchdog);
  if (timedOut) { timedOut = false; st.error = null; return true; }
  return false;
}

let audio = null;
let objectUrl = null; // a stored file being played
let loadSeq = 0; // the newest load wins when a stored file is still being read
let copy = null; // { id, url, title } for the pinned song: a copy kept on this computer
let copyBusy = false;

function dropAudio() {
  if (!audio) return;
  const old = audio;
  audio = null; // its late events are ignored from here on
  old.pause();
  old.removeAttribute('src'); // stop downloading it
  old.load();
  if (objectUrl) { URL.revokeObjectURL(objectUrl); objectUrl = null; }
}

// ---------- Levels for the visualizer ----------
// For files stored on this computer (blob: URLs are ours, so the sound can be measured), an analyser reads the
// frequency bands and sends them to new tabs that ask (a 'viz' connection), about 30 times a second. Embedded
// YouTube and Spotify players can't be measured; the page animates those itself.
let actx = null;
let analyser = null;
const vizPorts = new Set();
let vizTimer = null;

async function listen(a) {
  try {
    actx ??= new AudioContext();
    if (actx.state !== 'running') await Promise.race([actx.resume(), new Promise((r) => setTimeout(r, 500))]);
    if (actx.state !== 'running' || a !== audio) return; // a suspended context would silence the music: skip it
    if (!analyser) {
      analyser = actx.createAnalyser();
      analyser.fftSize = 512;
      analyser.smoothingTimeConstant = 0.45; // quick enough to follow drums
      analyser.connect(actx.destination);
    }
    actx.createMediaElementSource(a).connect(analyser);
    a.dataset.viz = '1';
  } catch { /* plays normally, just without levels */ }
}

function sendLevels() {
  if (!vizPorts.size) { clearInterval(vizTimer); vizTimer = null; return; }
  if (!analyser || !audio?.dataset.viz || audio.paused) return;
  const bins = new Uint8Array(analyser.frequencyBinCount);
  analyser.getByteFrequencyData(bins);
  // 36 bands spaced like hearing (about 90 Hz to 16 kHz): narrow in the bass, wide in the highs.
  const bands = [];
  for (let i = 0; i < 36; i++) {
    const lo = Math.floor(1 + 0.6 * Math.pow(170 / 0.6, i / 36));
    const hi = Math.max(lo + 1, Math.floor(1 + 0.6 * Math.pow(170 / 0.6, (i + 1) / 36)));
    let peak = 0;
    for (let k = lo; k < hi && k < bins.length; k++) peak = Math.max(peak, bins[k]);
    bands.push(peak);
  }
  for (const port of vizPorts) port.postMessage({ bands });
}

chrome.runtime.onConnect.addListener((port) => {
  if (port.name !== 'viz') return;
  vizPorts.add(port);
  port.onDisconnect.addListener(() => vizPorts.delete(port));
  vizTimer ??= setInterval(sendLevels, 33);
});

function loadAudio(url, start) {
  const a = new Audio(url);
  audio = a;
  a.preload = 'auto';
  a.volume = vol / 100;
  if (url.startsWith('blob:')) listen(a); // our own file: the ring visualizer can follow the real sound
  const sync = (important) => {
    if (a !== audio) return;
    // 'play' fires as soon as playback is asked for, before any sound: only count it as playing once data is flowing.
    st.playing = !a.paused && !a.ended && a.readyState >= 3;
    st.position = a.currentTime;
    st.duration = Number.isFinite(a.duration) ? a.duration : 0;
    st.ended = a.ended;
    report(important);
  };
  a.addEventListener('loadedmetadata', () => { if (a === audio && start > 0) a.currentTime = start; sync(true); });
  a.addEventListener('playing', () => { if (a === audio) started(); sync(true); });
  a.addEventListener('timeupdate', () => sync(false));
  // 'seeked' too: a seek while paused fires no other event, and its position must still be saved.
  for (const ev of ['pause', 'ended', 'waiting', 'seeked']) a.addEventListener(ev, () => sync(true));
  const fail = () => { if (a !== audio) return; clearTimeout(watchdog); st.error = 'file'; st.playing = false; report(true); };
  a.addEventListener('error', fail);
  a.play().catch((e) => { if (e?.name !== 'AbortError') fail(); });
  document.body.replaceChildren(a);
}

// Download the copy while the video plays (this page stays open while music plays). Stored only when complete.
// Progress goes out with the state reports (st.copy), so the panel can show it; when done, playback moves to the copy.
async function saveCopy(c, seq) {
  if (copyBusy || await getFile(c.id)) return;
  copyBusy = true;
  st.copy = { state: 'downloading', loaded: 0, total: 0 };
  report(true);
  try {
    const ctl = new AbortController();
    const timer = setTimeout(() => ctl.abort(), 20000); // no answer from the server in 20 s: give up for now
    const res = await fetch(c.url, { signal: ctl.signal });
    clearTimeout(timer);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const total = Number(res.headers.get('content-length')) || 0;
    const reader = res.body.getReader();
    const parts = [];
    let loaded = 0;
    let last = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      parts.push(value);
      loaded += value.length;
      if (Date.now() - last > 500) { last = Date.now(); st.copy = { state: 'downloading', loaded, total }; report(true); }
    }
    const blob = new Blob(parts, { type: res.headers.get('content-type') || 'audio/mpeg' });
    if (blob.size < 100_000) throw new Error('not the song'); // an error page
    await putFile({ id: c.id, name: c.url.split('/').pop(), type: blob.type, size: blob.size, blob, art: null, title: c.title || '', artist: '', added: Date.now() });
    st.copy = { state: 'saved', loaded: blob.size, total: blob.size };
    switchToCopy(blob, seq);
  } catch {
    st.copy = { state: 'failed' }; // server unreachable: tried again next time
  } finally {
    copyBusy = false;
    report(true);
  }
}

// The copy just finished while the video plays: carry on from the same second, from the file.
function switchToCopy(blob, seq) {
  if (seq !== loadSeq || !frame || st.source === 'copy') return;
  const wasPlaying = st.playing;
  const at = st.position;
  frame.remove();
  frame = null;
  clearInterval(ytHello);
  st.source = 'copy';
  st.videoId = null;
  objectUrl = URL.createObjectURL(blob);
  loadAudio(objectUrl, at);
  if (!wasPlaying) audio.pause();
  report(true);
}

// The video can't play (removed, blocked, YouTube down): play the copy instead, stored or straight from the server.
function fallBack() {
  if (!copy || st.source === 'copy') return false;
  const c = copy;
  const seq = loadSeq;
  frame?.remove();
  frame = null;
  clearInterval(ytHello);
  Object.assign(st, { error: null, source: 'copy', videoId: null });
  getFile(c.id).then((rec) => {
    if (seq !== loadSeq) return;
    if (rec?.blob) objectUrl = URL.createObjectURL(rec.blob);
    loadAudio(objectUrl ?? c.url, st.position || 0);
    arm('file');
    report(true);
  });
  return true;
}

function load(next, { start = 0, index = -1, videoId = null, volume, after = null, keep = null } = {}) {
  frame?.remove();
  frame = null;
  dropAudio();
  clearInterval(ytHello);
  item = next;
  if (Number.isFinite(volume)) vol = volume;
  const seq = ++loadSeq;
  spotifyStart = false;
  spotifyResumeAt = 0;
  ytAfter = next.kind === 'youtube' ? after : null;
  copy = keep;
  Object.assign(st, {
    playing: false, position: start, duration: 0, title: '', index, ended: false, error: null, source: null, copy: null,
    videoId: next.kind === 'youtube' ? videoId ?? next.id ?? null : null,
  });
  if (next.kind === 'local') {
    clearTimeout(watchdog);
    report(true);
    getFile(next.id).then((rec) => {
      if (seq !== loadSeq) return;
      if (!rec?.blob) { st.error = 'missing'; report(true); return; }
      objectUrl = URL.createObjectURL(rec.blob);
      loadAudio(objectUrl, start);
      arm('file');
    });
    return;
  }
  if (next.kind === 'audio') {
    loadAudio(next.url, start);
    arm('file');
    report(true);
    return;
  }
  if (copy) {
    // The pinned song: once its copy is on this computer, play that (instant, offline, no YouTube needed).
    getFile(copy.id).then((rec) => {
      if (seq !== loadSeq) return;
      if (rec?.blob) {
        st.source = 'copy';
        st.videoId = null;
        objectUrl = URL.createObjectURL(rec.blob);
        loadAudio(objectUrl, start);
        arm('file');
        report(true);
      } else {
        embed(next, { start, index, videoId });
        saveCopy(copy, seq);
      }
    });
    report(true);
    return;
  }
  embed(next, { start, index, videoId });
}

function embed(next, { start, index, videoId }) {
  frame = document.createElement('iframe');
  frame.allow = 'autoplay; encrypted-media';
  frame.src = embedUrl(next, { start, index, videoId });
  if (next.kind === 'youtube') {
    // Ask the YouTube player to send its state (the iframe API's postMessage protocol). Like YouTube's own API, keep
    // asking until it answers: the frame's load event can come before the player inside is listening.
    ytAnswered = false;
    const hello = () => frame?.contentWindow?.postMessage(JSON.stringify({ event: 'listening', id: 1, channel: 'widget' }), 'https://www.youtube.com');
    frame.addEventListener('load', hello);
    let tries = 0;
    ytHello = setInterval(() => { if (ytAnswered || ++tries > 60) clearInterval(ytHello); else hello(); }, 250);
  } else {
    spotifyStart = true;
    // Spotify reports no track number, so only a single track or episode can resume mid-way.
    if (start > 3 && ['track', 'episode'].includes(next.type)) spotifyResumeAt = start;
  }
  document.body.replaceChildren(frame);
  arm('cannot-play');
  report(true);
}

window.addEventListener('message', (e) => {
  if (!frame || e.source !== frame.contentWindow) return;
  if (e.origin === 'https://www.youtube.com') {
    let d;
    try { d = typeof e.data === 'string' ? JSON.parse(e.data) : e.data; } catch { return; }
    if (!ytAnswered && d?.event) {
      // The player is listening: ask for errors and apply your volume.
      ytAnswered = true;
      clearInterval(ytHello);
      toYouTube('addEventListener', ['onError']);
      toYouTube('setVolume', [vol]);
    }
    if (d?.event === 'onError') {
      // 2 bad link, 5 can't play here, 100 removed or private, 101/150 the owner doesn't allow embedding
      if (fallBack()) return;
      clearTimeout(watchdog);
      timedOut = false;
      st.error = [101, 150].includes(d.info) ? 'embedding' : d.info === 100 ? 'unavailable' : 'cannot-play';
      st.playing = false;
      report(true);
      return;
    }
    const info = d?.info;
    if (d?.event !== 'infoDelivery' || !info) return;
    let important = false;
    if (info.playerState !== undefined) {
      const playing = info.playerState === 1 || info.playerState === 3;
      if (playing && started()) important = true;
      important ||= playing !== st.playing || info.playerState === 0;
      st.playing = playing;
      st.ended = info.playerState === 0;
      if (ytAfter && info.playerState === 1) { toYouTube(ytAfter === 'next' ? 'nextVideo' : 'previousVideo'); ytAfter = null; }
    }
    if (typeof info.currentTime === 'number') st.position = info.currentTime;
    if (typeof info.duration === 'number' && info.duration > 0) st.duration = info.duration;
    if (info.videoData?.title) { important ||= info.videoData.title !== st.title; st.title = info.videoData.title; }
    if (info.videoData?.video_id) st.videoId = info.videoData.video_id;
    if (typeof info.playlistIndex === 'number') st.index = info.playlistIndex;
    report(important);
  } else if (e.origin === 'https://open.spotify.com') {
    const d = e.data;
    if (d?.type === 'ready' && spotifyStart) { spotifyStart = false; toSpotify('toggle'); }
    if (d?.type === 'playback_update' && d.payload) {
      const playing = !d.payload.isPaused;
      let important = playing !== st.playing;
      if (playing && started()) important = true;
      const duration = (d.payload.duration ?? 0) / 1000;
      if (spotifyResumeAt && playing && duration > 0) {
        // Seek once it's really playing (a seek sent before that is dropped); keep the saved spot until then.
        toSpotify('seek', { timestamp: Math.floor(spotifyResumeAt) });
        spotifyResumeAt = 0;
      } else if (!spotifyResumeAt) {
        st.position = (d.payload.position ?? 0) / 1000;
      }
      st.playing = playing;
      st.duration = duration;
      st.ended = !playing && st.duration > 0 && st.position >= st.duration - 1;
      report(important);
    }
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, send) => {
  if (msg?.target !== 'player') return false;
  const yt = item?.kind === 'youtube';
  if (msg.cmd === 'volume') vol = Math.max(0, Math.min(100, Number(msg.value) || 0));
  if (audio && msg.cmd !== 'load' && msg.cmd !== 'ping') {
    if (msg.cmd === 'play') audio.play().catch(() => {});
    if (msg.cmd === 'pause') audio.pause();
    // Toggle from what the page shows (st.playing): while a file is still buffering it shows Play, so don't pause it.
    if (msg.cmd === 'toggle') { if (st.playing) audio.pause(); else audio.play().catch(() => {}); }
    if (msg.cmd === 'prev') audio.currentTime = 0;
    if (msg.cmd === 'seek') audio.currentTime = msg.seconds;
    if (msg.cmd === 'volume') audio.volume = vol / 100;
    send({ ok: true, item, state: st });
    return false;
  }
  switch (msg.cmd) {
    case 'ping': break;
    case 'load': load(msg.item, { start: msg.start ?? 0, index: msg.index ?? -1, videoId: msg.videoId ?? null, volume: msg.volume, after: msg.after ?? null, keep: msg.keep ?? null }); break;
    case 'play': if (yt) toYouTube('playVideo'); else toSpotify('resume'); break;
    case 'pause': if (yt) toYouTube('pauseVideo'); else toSpotify('pause'); break;
    case 'toggle': if (yt) toYouTube(st.playing ? 'pauseVideo' : 'playVideo'); else toSpotify('toggle'); break;
    case 'next': if (yt && item.list) toYouTube('nextVideo'); break;
    // A single video has no previous one: start it over.
    case 'prev': if (yt && item.list) toYouTube('previousVideo'); else if (yt) toYouTube('seekTo', [0, true]); else toSpotify('seek', { timestamp: 0 }); break;
    case 'seek': if (yt) toYouTube('seekTo', [msg.seconds, true]); else toSpotify('seek', { timestamp: msg.seconds }); break;
    case 'volume': if (yt) toYouTube('setVolume', [vol]); break;
    default: break;
  }
  send({ ok: true, item, state: st });
  return false;
});

// A line to the service worker: when the browser closes this page (a silent player), the line drops and the worker
// marks the music paused. If the worker itself restarts, reconnect.
function link() { chrome.runtime.connect({ name: 'player' }).onDisconnect.addListener(() => setTimeout(link, 0)); }
link();

// Tell the service worker this page is ready for commands.
chrome.runtime.sendMessage({ type: 'music:ready' }).catch(() => {});
