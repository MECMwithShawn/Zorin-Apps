import { $, h, settings, today, hash, uid, onSettings, setSetting } from './state.js';
import { TIME_OF_DAY_PHOTOS } from './timeofday-photos.js';
import { Store, PhotoDB } from './store.js';
import { registerPanel, registerShortcut, toast, togglePanel } from './ui.js';

// Backgrounds. Online sources: Bing's daily image, Windows Spotlight, Unsplash photographers via Lorem Picsum.
// Also: your favorites, your own uploads (IndexedDB) or a gradient.
// A photo is described by an `info` record: { kind, id, url, thumb, title, place, credit, link }.

export const SOURCES = {
  timeofday: 'Time of day: sunrise, daylight, sunset, night',
  bing: 'Bing daily image',
  spotlight: 'Windows Spotlight',
  daily: 'Unsplash photos',
  favorites: 'My favorite photos',
  mine: 'My uploaded photos',
  gradient: 'Color gradient',
};
const ONLINE = new Set(['timeofday', 'bing', 'spotlight', 'daily']);

const GRADIENTS = [
  'linear-gradient(135deg, #1f4037, #99f2c8)',
  'linear-gradient(135deg, #2c3e50, #4ca1af)',
  'linear-gradient(135deg, #41295a, #2f0743)',
  'linear-gradient(135deg, #0f2027, #2c5364)',
  'linear-gradient(135deg, #614385, #516395)',
  'linear-gradient(135deg, #3a6186, #89253e)',
  'linear-gradient(135deg, #134e5e, #71b280)',
];

let current = null; // info for what's on screen
let shownPeriod = null; // the time of day the current time-of-day photo was chosen for
let objectUrl = null;
let thumbUrls = [];

const picsumUrl = (id, w, ht) => `https://picsum.photos/id/${id}/${w}/${ht}`;

function screenSize() {
  const dpr = devicePixelRatio || 1;
  const scale = Math.min(1, 2560 / (screen.width * dpr));
  return [Math.round(screen.width * dpr * scale), Math.round(screen.height * dpr * scale)];
}

function locale() {
  const lang = navigator.language || 'en-US';
  const [, region = 'US'] = lang.split('-');
  return { mkt: lang.includes('-') ? lang : `${lang}-${region}`, country: region.toUpperCase() };
}

// Some feeds double-encode UTF-8 ("Â©" instead of "©").
function fixText(s = '') {
  if (!/[ÂÃâ]/.test(s) || [...s].some((c) => c.charCodeAt(0) > 255)) return s;
  try { return new TextDecoder().decode(Uint8Array.from(s, (c) => c.charCodeAt(0))); } catch { return s; }
}

// Records saved before sources existed are Unsplash ones without kind/url.
function normalize(info) {
  if (!info) return info;
  const kind = info.kind ?? 'picsum';
  if (kind !== 'picsum') return info;
  const [w, ht] = screenSize();
  return { ...info, kind, url: info.url ?? picsumUrl(info.id, w, ht), thumb: info.thumb ?? picsumUrl(info.id, 320, 180), credit: info.credit ?? info.author };
}

// ---------- Sources ----------

async function picsumInfo(seed) {
  const page = (hash(seed) % 10) + 1;
  const res = await fetch(`https://picsum.photos/v2/list?page=${page}&limit=100`);
  if (!res.ok) throw new Error(`photo list ${res.status}`);
  const items = await res.json();
  const it = items[hash(`${seed}#`) % items.length];
  return normalize({ kind: 'picsum', id: it.id, author: it.author, link: it.url });
}

async function bingInfo(random, exclude) {
  const res = await fetch(`https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=8&mkt=${encodeURIComponent(locale().mkt)}`);
  if (!res.ok) throw new Error(`bing ${res.status}`);
  const images = (await res.json()).images ?? [];
  const pool = random ? images.filter((i) => i.urlbase !== exclude) : images;
  const it = random ? pool[Math.floor(Math.random() * pool.length)] : pool[0];
  const size = screenSize()[0] > 1920 ? 'UHD' : '1920x1080';
  const m = it.copyright.match(/^(.*?)\s*\((©.*)\)\s*$/);
  return {
    kind: 'bing',
    id: it.urlbase,
    url: `https://www.bing.com${it.urlbase}_${size}.jpg`,
    thumb: `https://www.bing.com${it.urlbase}_400x240.jpg`,
    title: it.title || '',
    place: m ? m[1] : it.copyright,
    credit: m ? m[2] : '',
    link: it.copyrightlink || 'https://www.bing.com',
  };
}

async function spotlightInfo(exclude) {
  const { mkt, country } = locale();
  const res = await fetch(`https://fd.api.iris.microsoft.com/v4/api/selection?placement=88000820&bcnt=4&country=${country}&locale=${mkt}&fmt=json`);
  if (!res.ok) throw new Error(`spotlight ${res.status}`);
  const ads = ((await res.json()).batchrsp?.items ?? []).map((i) => JSON.parse(i.item).ad).filter((ad) => ad?.landscapeImage?.asset);
  const pool = ads.filter((ad) => ad.entityId !== exclude);
  const ad = (pool.length ? pool : ads)[Math.floor(Math.random() * (pool.length || ads.length))];
  const [place] = fixText(ad.iconHoverText || '').split(/\r?\n/);
  return {
    kind: 'spotlight',
    id: ad.entityId || ad.landscapeImage.asset,
    url: ad.landscapeImage.asset,
    thumb: ad.landscapeImage.asset,
    title: fixText(ad.title),
    place: place || fixText(ad.title),
    credit: fixText(ad.copyright),
    description: fixText(ad.description),
    link: (ad.ctaUri || '').replace(/^microsoft-edge:/, '') || 'https://www.bing.com',
  };
}

// ---------- Time of day ----------

// Sunrise/sunset (ms) for a date at lat/lon: the NOAA approximation, good to a minute or two. Used when the
// forecast can't help (weather turned off, an old forecast). Returns null in polar day/night.
function sunTimes(date, lat, lon) {
  const rad = Math.PI / 180;
  const day0 = Date.UTC(date.getFullYear(), date.getMonth(), date.getDate());
  const n = Math.floor((day0 - Date.UTC(2000, 0, 1, 12)) / 864e5) + 1;
  const jStar = n - lon / 360;
  const M = (357.5291 + 0.98560028 * jStar) % 360;
  const C = 1.9148 * Math.sin(M * rad) + 0.02 * Math.sin(2 * M * rad) + 0.0003 * Math.sin(3 * M * rad);
  const lambda = (M + C + 180 + 102.9372) % 360;
  const jTransit = 2451545 + jStar + 0.0053 * Math.sin(M * rad) - 0.0069 * Math.sin(2 * lambda * rad);
  const decl = Math.asin(Math.sin(lambda * rad) * Math.sin(23.44 * rad));
  const cosH = (Math.sin(-0.833 * rad) - Math.sin(lat * rad) * Math.sin(decl)) / (Math.cos(lat * rad) * Math.cos(decl));
  if (cosH < -1 || cosH > 1) return null;
  const H = Math.acos(cosH) / rad / 360;
  const toMs = (j) => (j - 2440587.5) * 864e5;
  return { rise: toMs(jTransit - H), set: toMs(jTransit + H) };
}

// Morning runs from an hour before sunrise to 2½ hours after; evening from 1½ hours before sunset to an hour after.
// The light that matters is where this computer is, so the forecast's sun times are used only when its place shares
// this computer's time zone (the weather city could be anywhere). Otherwise they're calculated for the place, or
// 6:30 and 18:45 are used.
export async function dayPeriod(now = new Date()) {
  const at = (hh, mm) => new Date(now.getFullYear(), now.getMonth(), now.getDate(), hh, mm).getTime();
  const wx = await Store.get('weather', null, 'local');
  const deviceOffset = -now.getTimezoneOffset() * 60;
  const sameZone = wx?.utcOffset != null && Math.abs(wx.utcOffset - deviceOffset) <= 3600;
  let rise = null;
  let set = null;
  if (sameZone) {
    const placeDate = new Date(now.getTime() + wx.utcOffset * 1000).toISOString().slice(0, 10);
    const d = wx.daily?.find((x) => x.date === placeDate);
    const instant = (s) => Date.parse(`${s}Z`) - wx.utcOffset * 1000; // the place's wall-clock time → an instant
    if (d?.sunrise && d?.sunset) { rise = instant(d.sunrise); set = instant(d.sunset); }
  }
  if (rise == null) {
    const lat = settings.city?.lat ?? wx?.lat;
    const lon = settings.city?.lon ?? wx?.lon;
    const calc = lat != null && lon != null && (sameZone || wx?.utcOffset == null) ? sunTimes(now, lat, lon) : null;
    rise = calc?.rise ?? at(6, 30);
    set = calc?.set ?? at(18, 45);
  }
  const t = now.getTime();
  const HOUR = 3600e3;
  if (t >= rise - HOUR && t < rise + 2.5 * HOUR) return 'morning';
  if (t >= set - 1.5 * HOUR && t < set + HOUR) return 'evening';
  if (t >= rise + 2.5 * HOUR && t < set - 1.5 * HOUR) return 'day';
  return 'night';
}

// A picture from the curated Bing lists (see timeofday-photos.js).
function archiveInfo([id, title, credit], period) {
  const size = screenSize()[0] > 1920 ? 'UHD' : '1920x1080';
  return {
    kind: 'bing', id: `/th?id=${id}`, period,
    url: `https://www.bing.com/th?id=${id}_${size}.jpg`, thumb: `https://www.bing.com/th?id=${id}_400x240.jpg`,
    title, place: title, credit: credit ? `© ${credit}` : '', link: `https://www.bing.com/search?q=${encodeURIComponent(title)}`,
  };
}

// The photo a fresh install starts on, kept until the user changes it. Bing serves it like the other archive photos.
const DEFAULT_PHOTO = ['OHR.YellowstoneGeyser_EN-US3470127711', 'Grand Prismatic Spring at sunrise, Yellowstone National Park, Wyoming', 'XIN WANG/Getty Images'];
const defaultPhoto = () => strip(archiveInfo(DEFAULT_PHOTO, 'morning'));

// No repeats until you've seen a whole list: each list remembers what it has shown ('photoSeen') and starts over
// once everything in it has been on screen.
async function freshPick(name, pool) {
  const seen = await Store.get('photoSeen', {}, 'local');
  const shown = new Set(seen[name] ?? []);
  const notNow = (x) => `/th?id=${x[0]}` !== current?.id;
  let left = pool.filter((x) => !shown.has(x[0]) && notNow(x));
  if (!left.length) {
    shown.clear();
    left = pool.filter(notNow);
  }
  const it = left[Math.floor(Math.random() * left.length)] ?? pool[0];
  shown.add(it[0]);
  await Store.set('photoSeen', { ...seen, [name]: [...shown] }, 'local');
  return it;
}

// Sunrise, sunset and night photos from the curated lists. Daytime starts each day with Bing's image of the day;
// "New photo" and "Every new tab" then go through 800 more daytime pictures.
async function timeOfDayInfo(random) {
  const period = await dayPeriod();
  if (period === 'day' && !random) return { ...(await bingInfo(false)), period };
  const pool = TIME_OF_DAY_PHOTOS[period];
  const entry = random ? await freshPick(period, pool) : pool[hash(`${today()}:${period}`) % pool.length];
  return archiveInfo(entry, period);
}

function fetchInfo(source, random) {
  if (source === 'timeofday') return timeOfDayInfo(random);
  if (source === 'bing') {
    if (!random) return bingInfo(false);
    const all = Object.values(TIME_OF_DAY_PHOTOS).flat();
    return freshPick('bing', all).then((e) => archiveInfo(e));
  }
  if (source === 'spotlight') return spotlightInfo(current?.id);
  return picsumInfo(random ? `${today()}:${Date.now()}` : today());
}

// ---------- Display ----------

function blobToDataUrl(blob) {
  return new Promise((resolve, reject) => {
    const fr = new FileReader();
    fr.onload = () => resolve(fr.result);
    fr.onerror = reject;
    fr.readAsDataURL(blob);
  });
}

function applyImage(src, info) {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => {
      $('bg').style.backgroundImage = `url("${src}")`;
      $('bg').classList.add('ready');
      current = info;
      renderCredit();
      resolve(true);
    };
    img.onerror = () => resolve(false);
    img.src = src;
  });
}

function setGradient(random = false) {
  const i = random ? Math.floor(Math.random() * GRADIENTS.length) : hash(today()) % GRADIENTS.length;
  $('bg').style.backgroundImage = GRADIENTS[i];
  $('bg').classList.add('ready');
  current = { kind: 'gradient' };
  renderCredit();
}

const favoritable = (info) => ['picsum', 'bing', 'spotlight'].includes(info?.kind) && info.id != null;

async function renderCredit() {
  const c = current;
  const text = $('creditText');
  if (c?.kind === 'picsum' && c.credit) {
    text.replaceChildren('Photo by ', h('a', { href: c.link, target: '_blank', rel: 'noopener' }, c.credit));
    text.title = '';
  } else if (c?.kind === 'bing' || c?.kind === 'spotlight') {
    text.replaceChildren(h('a', { href: c.link, target: '_blank', rel: 'noopener' }, c.place || c.title),
      c.credit ? h('span', { class: 'credit-by' }, ` ${c.credit}`) : '');
    const label = c.kind === 'spotlight' ? 'Windows Spotlight' : c.period && c.period !== 'day' ? `Bing image for the ${c.period === 'night' ? 'night' : c.period}` : 'Bing daily image';
    text.title = [c.title, c.description, label].filter(Boolean).join('\n');
  } else if (c?.kind === 'mine') {
    text.replaceChildren(c.name || 'Your photo');
    text.title = '';
  } else {
    text.replaceChildren();
  }
  const favs = await Store.get('photoFavorites', [], 'local');
  const fav = favoritable(c) && favs.some((f) => f.id === c.id);
  $('photoFav').classList.toggle('hidden', !favoritable(c));
  $('photoFav').classList.toggle('on', fav);
  $('photoFav').textContent = fav ? '♥' : '♡';
  $('photoFav').setAttribute('aria-pressed', String(fav));
}

async function download(info, source) {
  const res = await fetch(info.url);
  if (!res.ok) throw new Error(`photo ${res.status}`);
  return { ...info, source, date: today(), dataUrl: await blobToDataUrl(await res.blob()) };
}

const strip = ({ dataUrl, date, source, ...info }) => info;

async function addHistory(info) {
  if (!favoritable(info)) return;
  const hist = await Store.get('photoHistory', [], 'local');
  await Store.set('photoHistory', [strip(info), ...hist.filter((x) => x.id !== info.id)].slice(0, 40), 'local');
}

const showRecord = (rec) => applyImage(rec.dataUrl, normalize(strip(rec)));

async function showChoice(c) {
  if (c.kind === 'mine') {
    const rec = await PhotoDB.get(c.id);
    if (!rec) return false;
    const url = URL.createObjectURL(rec.blob);
    const ok = await applyImage(url, { kind: 'mine', id: rec.id, name: rec.name });
    if (ok) {
      if (objectUrl) URL.revokeObjectURL(objectUrl);
      objectUrl = url;
    } else URL.revokeObjectURL(url);
    return ok;
  }
  const info = normalize(c);
  return applyImage(info.url, info);
}

// Same pick all day (per source) unless rotating every tab or forced.
async function pick(mode, items, force) {
  const keyed = items.map((it) => (mode === 'mine' ? { kind: 'mine', id: it.id, name: it.name } : normalize(it)));
  const prev = await Store.get('photoPick', null, 'local');
  const random = force || settings.rotate === 'tab';
  if (!random && prev?.date === today() && prev.mode === mode) {
    const same = keyed.find((k) => k.id === prev.id);
    if (same) return same;
  }
  let i = random ? Math.floor(Math.random() * keyed.length) : hash(today()) % keyed.length;
  if (random && keyed.length > 1 && keyed[i].id === prev?.id) i = (i + 1) % keyed.length;
  await Store.set('photoPick', { date: today(), mode, id: keyed[i].id }, 'local');
  return keyed[i];
}

async function prefetchNext(source) {
  try {
    await Store.set('photoNext', await download(await fetchInfo(source, true), source), 'local');
  } catch { /* offline; try again next tab */ }
}

// Online sources: one cached image per day (stored as a data URL so new tabs paint instantly),
// or a fresh one per tab with the next one prefetched.
async function loadOnline(source, force) {
  const cached = await Store.get('photo', null, 'local');
  const period = source === 'timeofday' ? await dayPeriod() : undefined;
  shownPeriod = period ?? null;
  const sameSource = (cached?.source ?? 'daily') === source && cached?.period === period;
  const perTab = settings.rotate === 'tab';
  if (!force && !perTab && sameSource && cached?.date === today()) {
    addHistory(strip(cached));
    return showRecord(cached);
  }
  if (!force && perTab) {
    const next = await Store.get('photoNext', null, 'local');
    if (next?.source === source && next.period === period) {
      await Store.set('photo', { ...next, date: today() }, 'local');
      await Store.set('photoNext', null, 'local');
      showRecord(next);
      addHistory(strip(next));
      prefetchNext(source);
      return;
    }
  }
  if (cached) showRecord(cached); // the last photo beats a blank screen while the new one loads
  else setGradient();
  try {
    const rec = await download(await fetchInfo(source, force || perTab), source);
    await Store.set('photo', rec, 'local');
    await showRecord(rec);
    addHistory(strip(rec));
    if (perTab) prefetchNext(source);
  } catch (err) {
    console.warn('Background photo failed:', err);
    if (force) toast(`Couldn't load a new photo from ${SOURCES[source]}.`);
  }
}

export async function loadBackground({ force = false } = {}) {
  let pin = await Store.get('photoPin', null, 'local');
  // A brand-new profile (no photo ever shown) starts on the default photo.
  if (!pin && !force && settings.background !== 'gradient' && !(await Store.get('photo', null, 'local'))
    && !(await Store.get('photoHistory', [], 'local')).length) {
    pin = defaultPhoto();
    await Store.set('photoPin', pin, 'local');
  }
  if (pin && !force && (await showChoice(pin))) return;
  const mode = SOURCES[settings.background] ? settings.background : 'bing';
  if (mode === 'gradient') return setGradient(force);
  if (force) await Store.set('photoOverride', null, 'local');
  const override = await Store.get('photoOverride', null, 'local');
  if (override?.date === today() && (await showChoice(override.choice))) return;
  if (mode === 'favorites' || mode === 'mine') {
    const items = mode === 'favorites' ? await Store.get('photoFavorites', [], 'local') : await PhotoDB.all();
    if (items.length && (await showChoice(await pick(mode, items, force)))) return;
    return loadOnline('bing', force); // nothing saved yet
  }
  return loadOnline(ONLINE.has(mode) ? mode : 'bing', force);
}

export async function toggleFavorite(info = current) {
  if (!favoritable(info)) return;
  const favs = await Store.get('photoFavorites', [], 'local');
  const i = favs.findIndex((f) => f.id === info.id);
  if (i >= 0) favs.splice(i, 1);
  else favs.unshift(strip(info));
  await Store.set('photoFavorites', favs, 'local');
  renderCredit();
  renderPhotoSettings();
  toast(i >= 0 ? 'Photo removed from favorites' : 'Photo added to favorites');
}

async function useChoice(choice) {
  await Store.set('photoOverride', { date: today(), choice }, 'local');
  if (await showChoice(choice)) toast('Showing this photo for the rest of today');
}

async function downscale(file, max = 2560) {
  const bmp = await createImageBitmap(file);
  const s = Math.min(1, max / Math.max(bmp.width, bmp.height));
  if (s === 1 && file.size < 3e6) {
    bmp.close();
    return file;
  }
  const c = new OffscreenCanvas(Math.round(bmp.width * s), Math.round(bmp.height * s));
  c.getContext('2d').drawImage(bmp, 0, 0, c.width, c.height);
  bmp.close();
  return c.convertToBlob({ type: 'image/jpeg', quality: 0.88 });
}

async function addUploads(files) {
  let n = 0;
  for (const f of files) {
    if (!f.type.startsWith('image/')) continue;
    try {
      await PhotoDB.put({ id: uid(), name: f.name.replace(/\.[^.]+$/, ''), blob: await downscale(f), added: Date.now() });
      n++;
    } catch (err) {
      console.warn('Upload failed:', f.name, err);
    }
  }
  renderPhotoSettings();
  if (!n) return toast('No images were added');
  if (settings.background === 'mine') return toast(`Added ${n} photo${n === 1 ? '' : 's'}`);
  toast(`Added ${n} photo${n === 1 ? '' : 's'}`, {
    label: 'Use my photos',
    onClick: async () => {
      await setSetting('background', 'mine');
      $('setBackground').value = 'mine';
    },
  });
}

const caption = (info) => (info.kind === 'picsum' ? info.credit : info.place || info.title);

function thumb(src, label, choice, actions) {
  return h('figure', { class: 'thumb' },
    h('button', { class: 'thumb-img', title: 'Show this photo today', onclick: () => useChoice(choice) },
      h('img', { src, alt: label, loading: 'lazy' })),
    h('figcaption', {}, h('span', { class: 'grow', title: label }, label),
      ...actions.map((a) => h('button', { class: `icon-btn tiny${a.on ? ' on' : ''}`, title: a.title, 'aria-label': a.title, onclick: a.onClick }, a.label))));
}

export async function renderPhotoSettings() {
  // Skip while the Photos settings section is closed (the empty grids themselves are display:none).
  if ($('settingsModal').classList.contains('hidden') || $('favGrid').closest('section').classList.contains('hidden')) return;
  const [favs, hist, mine] = await Promise.all([
    Store.get('photoFavorites', [], 'local'),
    Store.get('photoHistory', [], 'local'),
    PhotoDB.all().catch(() => []),
  ]);
  for (const u of thumbUrls) URL.revokeObjectURL(u);
  thumbUrls = [];
  const favIds = new Set(favs.map((f) => f.id));
  $('favGrid').replaceChildren(...favs.map(normalize).map((f) => thumb(f.thumb, caption(f), f,
    [{ label: '♥', on: true, title: 'Remove from favorites', onClick: () => toggleFavorite(f) }])));
  $('historyGrid').replaceChildren(...hist.map(normalize).map((f) => thumb(f.thumb, caption(f), f,
    [{ label: favIds.has(f.id) ? '♥' : '♡', on: favIds.has(f.id), title: 'Favorite', onClick: () => toggleFavorite(f) }])));
  $('mineGrid').replaceChildren(...mine.map((r) => {
    const u = URL.createObjectURL(r.blob);
    thumbUrls.push(u);
    return thumb(u, r.name, { kind: 'mine', id: r.id, name: r.name }, [{
      label: '×', title: 'Delete photo',
      onClick: async () => { await PhotoDB.remove(r.id); renderPhotoSettings(); },
    }]);
  }));
  $('favEmpty').classList.toggle('hidden', favs.length > 0);
  $('historyEmpty').classList.toggle('hidden', hist.length > 0);
  $('mineEmpty').classList.toggle('hidden', mine.length > 0);
}

export async function nextPhoto() {
  if (await Store.get('photoPin', null, 'local')) {
    await Store.set('photoPin', null, 'local');
    toast('Unpinned: photos change again');
  }
  await loadBackground({ force: true });
  renderPhotoPanel();
}

// "Keep this photo": stays as the background on every new tab until unpinned.
async function useDefaultPhoto() {
  const pin = defaultPhoto();
  await Store.set('photoPin', pin, 'local');
  if (await showChoice(pin)) toast('Default photo kept');
  else toast('Couldn’t load the default photo. Check your connection.');
  renderPhotoPanel();
}

async function togglePin() {
  const pin = await Store.get('photoPin', null, 'local');
  if (pin) {
    await Store.set('photoPin', null, 'local');
    toast('Unpinned: photos change again');
    await loadBackground();
  } else if (current && current.kind !== 'gradient') {
    await Store.set('photoPin', current.kind === 'mine' ? { kind: 'mine', id: current.id, name: current.name } : strip(current), 'local');
    toast('Keeping this photo until you unpin it');
  }
  renderCredit();
  renderPhotoPanel();
}

// Pushpin for "Keep this": a cut-glass tack that fills with the accent once the photo is kept.
function pinIcon() {
  const el = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  el.setAttribute('viewBox', '0 0 24 24');
  el.setAttribute('class', 'pin-icon');
  el.setAttribute('aria-hidden', 'true');
  el.innerHTML = '<path class="pin-body" d="M8.5 3.25h7M9.9 3.25 9.2 9.6 6.4 12.4v1.6h11.2v-1.6l-2.8-2.8-.7-6.35"/>'
    + '<path class="pin-shine" d="M11.3 5.2 10.9 9.4"/><path class="pin-needle" d="M12 14v7"/>';
  return el;
}

async function renderPhotoPanel() {
  const panel = $('photoPanel');
  if (panel.classList.contains('hidden')) return;
  const pin = await Store.get('photoPin', null, 'local');
  const favs = await Store.get('photoFavorites', [], 'local');
  const fav = favoritable(current) && favs.some((f) => f.id === current.id);
  const title = current?.kind === 'mine' ? current.name : current?.place || current?.title || current?.credit || 'Gradient';
  const detail = current?.kind === 'picsum' ? `Photo by ${current.credit}` : current?.credit || '';
  const action = (icon, label, onclick, { on = false, disabled = false } = {}) =>
    h('button', { class: `small-btn${on ? ' on' : ''}`, onclick, disabled, 'aria-pressed': String(on) }, h('span', {}, icon), h('span', {}, label));
  const source = h('select', { 'aria-label': 'Photo source' }, Object.entries(SOURCES).map(([v, label]) => h('option', { value: v }, label)));
  source.value = settings.background;
  source.addEventListener('change', async () => {
    if (pin) await Store.set('photoPin', null, 'local');
    await setSetting('background', source.value);
    renderPhotoPanel();
  });
  const rotate = h('select', { 'aria-label': 'Change photo' }, h('option', { value: 'day' }, 'Once a day'), h('option', { value: 'tab' }, 'Every new tab'));
  rotate.value = settings.rotate;
  rotate.addEventListener('change', () => setSetting('rotate', rotate.value));
  panel.replaceChildren(
    h('div', { class: 'panel-head' }, h('span', {}, 'Background'), pin ? h('span', { class: 'muted small kept-tag' }, pinIcon(), 'Kept') : null),
    h('div', { class: 'photo-now' }, title, detail ? h('span', { class: 'muted' }, detail) : null),
    h('div', { class: 'photo-actions' },
      action('↻', 'New photo', () => nextPhoto()),
      action(fav ? '♥' : '♡', fav ? 'Favorited' : 'Favorite', async () => { await toggleFavorite(); renderPhotoPanel(); }, { on: fav, disabled: !favoritable(current) }),
      action(pinIcon(), pin ? 'Unpin' : 'Keep this', () => togglePin(), { on: !!pin, disabled: !pin && (!current || current.kind === 'gradient') })),
    h('label', { class: 'field' }, 'Source', source),
    h('label', { class: 'field' }, 'Change photo', rotate),
    h('button', { class: 'link-btn', onclick: () => window.dispatchEvent(new CustomEvent('open-settings', { detail: 'photos' })) }, 'Favorites, uploads and history…'),
    current?.id === defaultPhoto().id ? null : h('button', { class: 'link-btn', onclick: useDefaultPhoto }, 'Use the Horizon default photo'),
  );
}

export function initPhoto() {
  $('photoFav').addEventListener('click', () => toggleFavorite());
  $('photoNextBtn').addEventListener('click', nextPhoto);
  $('newPhotoBtn').addEventListener('click', nextPhoto);
  $('photoUpload').addEventListener('change', (e) => {
    addUploads([...e.target.files]);
    e.target.value = '';
  });
  registerShortcut('ArrowRight', 'Next background photo', nextPhoto, '→');
  registerShortcut('h', 'Favorite this photo', () => toggleFavorite());
  registerPanel('photo', 'photoBtn', 'photoPanel', renderPhotoPanel);
  registerShortcut('p', 'Photo options', () => togglePanel('photo'));
  onSettings((p) => { if (p === 'background' || p === 'rotate') loadBackground(); });
  window.addEventListener('newday', () => loadBackground());
  loadBackground();
  // A tab left open across sunrise or sunset changes its photo with the light; so does one whose first photo was
  // chosen before the forecast (with today's sun times) arrived.
  const checkPeriod = async () => {
    if (settings.background !== 'timeofday' || document.hidden || shownPeriod == null) return;
    if ((await dayPeriod()) !== shownPeriod) loadBackground();
  };
  setInterval(checkPeriod, 60 * 1000);
  document.addEventListener('visibilitychange', () => { if (!document.hidden) checkPeriod(); });
  Store.onChange((key, _v, area) => { if (key === 'weather' && area === 'local') checkPeriod(); });
}
