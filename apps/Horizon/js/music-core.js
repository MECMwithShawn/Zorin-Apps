// Music player: understanding YouTube, YouTube Music and Spotify links, audio-file links, and files added from this
// computer ({ kind: 'local', id }, see music-files.js). Pure functions, shared by the page and the service worker.

// A link → what to play: { kind: 'youtube', id?, list?, music } or { kind: 'spotify', type, id }; null if unsupported.
export function parseMusicUrl(input) {
  const raw = (input || '').trim();
  const uri = raw.match(/^spotify:(track|album|playlist|episode|show|artist):([A-Za-z0-9]+)$/);
  if (uri) return { kind: 'spotify', type: uri[1], id: uri[2] };
  let u;
  try { u = new URL(raw); } catch { return null; }
  // Your own audio files (on your server, a NAS…): a direct link to the file. Must be https (or this computer).
  if (/^https?:$/.test(u.protocol) && /\.(mp3|m4a|aac|ogg|oga|opus|flac|wav|weba|webm)$/i.test(u.pathname)) {
    const seg = u.pathname.split('/').pop();
    let name = seg;
    try { name = decodeURIComponent(seg); } catch { /* a stray % or a Latin-1 escape: keep it as written */ }
    return { kind: 'audio', url: u.href, title: name.replace(/\.[^.]+$/, '').replace(/[_-]+/g, ' ') };
  }
  const host = u.hostname.replace(/^(www|m)\./, '');
  if (host === 'open.spotify.com') {
    const m = u.pathname.match(/^\/(?:intl-[\w-]+\/)?(?:embed\/)?(track|album|playlist|episode|show|artist)\/([A-Za-z0-9]+)/);
    return m ? { kind: 'spotify', type: m[1], id: m[2] } : null;
  }
  if (!['youtube.com', 'music.youtube.com', 'youtu.be', 'youtube-nocookie.com'].includes(host)) return null;
  let id = u.searchParams.get('v');
  if (host === 'youtu.be') id = u.pathname.slice(1).split('/')[0];
  // /embed/videoseries?list=… is a playlist, not a video called 'videoseries'.
  const path = u.pathname.match(/^\/(?:shorts|live|embed)\/([\w-]{11})(?:\/|$)/);
  if (path && path[1] !== 'videoseries') id = path[1];
  if (id && !/^[\w-]{11}$/.test(id)) id = null;
  const list = u.searchParams.get('list');
  if (!id && !list) return null;
  return { kind: 'youtube', ...(id ? { id } : {}), ...(list ? { list } : {}), music: host === 'music.youtube.com' };
}

// A stable key for an item (saved stations, "is this the one playing?").
export const itemKey = (it) => (it.kind === 'local' ? `local:${it.id}` : it.kind === 'audio' ? `audio:${it.url}` : it.kind === 'spotify' ? `spotify:${it.type}:${it.id}` : `yt:${it.id ?? ''}:${it.list ?? ''}`);

// The address to share or open in a tab.
export function itemUrl(it) {
  if (it.kind === 'local') return '';
  if (it.kind === 'audio') return it.url;
  if (it.kind === 'spotify') return `https://open.spotify.com/${it.type}/${it.id}`;
  const base = it.music ? 'https://music.youtube.com' : 'https://www.youtube.com';
  if (!it.id) return `${base}/playlist?list=${it.list}`;
  return `${base}/watch?v=${it.id}${it.list ? `&list=${it.list}` : ''}`;
}

// The embedded player for the hidden player page. start: seconds to resume from; index: position in a playlist;
// videoId: the video that was playing when resuming a playlist (it plays inside the playlist, so Next still works).
export function embedUrl(it, { start = 0, index = -1, videoId = null } = {}) {
  if (it.kind === 'spotify') return `https://open.spotify.com/embed/${it.type}/${it.id}`;
  const p = new URLSearchParams({ enablejsapi: '1', autoplay: '1', playsinline: '1', rel: '0' });
  const vid = videoId ?? it.id;
  if (it.list) p.set('list', it.list);
  if (it.list && !vid && index > 0) p.set('index', String(index));
  if (start > 3) p.set('start', String(Math.floor(start)));
  return vid ? `https://www.youtube.com/embed/${vid}?${p}` : `https://www.youtube.com/embed/videoseries?${p}`;
}

export const sourceName = (it) => (it.kind === 'local' ? 'On this computer' : it.kind === 'audio' ? 'Your music' : it.kind === 'spotify' ? 'Spotify' : it.music ? 'YouTube Music' : 'YouTube');

// Cover art: the playing video's thumbnail for YouTube; Spotify's comes from its oEmbed answer (saved on the item).
export function artworkFor(it, state) {
  if (it.kind === 'local') return null; // its cover is inside the stored file (music.js shows it)
  if (it.kind === 'audio') return it.artwork ?? null;
  if (it.kind === 'spotify') return it.artwork ?? null;
  const vid = state?.videoId ?? it.id;
  return vid ? `https://i.ytimg.com/vi/${vid}/mqdefault.jpg` : null;
}

// Spotify (and YouTube) describe a link through oEmbed: title and artwork, no account needed.
export async function describeItem(it) {
  if (it.kind === 'audio' || it.kind === 'local') return { title: it.title || '', ...(it.artist ? { artist: it.artist } : {}) };
  const endpoint = it.kind === 'spotify'
    ? `https://open.spotify.com/oembed?url=${encodeURIComponent(itemUrl(it))}`
    : `https://www.youtube.com/oembed?format=json&url=${encodeURIComponent(itemUrl(it))}`;
  try {
    const res = await fetch(endpoint);
    if (!res.ok) return {};
    const j = await res.json();
    return { title: j.title || '', artist: j.author_name || '', artwork: j.thumbnail_url || null };
  } catch {
    return {};
  }
}

export function fmtTime(seconds) {
  if (!Number.isFinite(seconds) || seconds < 0) return '';
  const s = Math.floor(seconds);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
}

export const DEFAULT_PINNED = 'https://www.youtube.com/watch?v=A6dzSX62gEY';
// Songs that may be kept on this computer after their first play, by station key: none are set up.
export const COPIES = {};
export const copyId = (key) => `copy:${key}`;
