import { $, h, settings, onSettings, setSetting } from './state.js';
import { Store } from './store.js';
import { registerPanel, registerShortcut, togglePanel, toast } from './ui.js';

// Weather from Open-Meteo (no API key).
// Location, in order: a city you picked → your device's location (Windows Location services)
// → an approximate location from your network, so weather works even with location services off.

const DESC = {
  0: 'Clear', 1: 'Mostly clear', 2: 'Partly cloudy', 3: 'Overcast', 45: 'Fog', 48: 'Rime fog',
  51: 'Light drizzle', 53: 'Drizzle', 55: 'Heavy drizzle', 56: 'Freezing drizzle', 57: 'Freezing drizzle',
  61: 'Light rain', 63: 'Rain', 65: 'Heavy rain', 66: 'Freezing rain', 67: 'Freezing rain',
  71: 'Light snow', 73: 'Snow', 75: 'Heavy snow', 77: 'Snow grains',
  80: 'Light showers', 81: 'Showers', 82: 'Heavy showers', 85: 'Snow showers', 86: 'Heavy snow showers',
  95: 'Thunderstorm', 96: 'Thunderstorm with hail', 99: 'Thunderstorm with hail',
};

const CACHE_MS = 30 * 60 * 1000;
const RETRY_DEVICE_MS = 6 * 60 * 60 * 1000; // after a device-location failure, use network location for a while
const WINDOWS_LOCATION_SETTINGS = 'ms-settings:privacy-location';

let data = null;
let lastGeoError = null;
let lastFetchFailed = false;
let retryTimer;
let skipCityReload = false;

export const wxDesc = (code) => DESC[code] ?? '';

export function wxIcon(code, isDay = true) {
  if (code === 0) return isDay ? '☀️' : '🌙';
  if (code <= 2) return isDay ? '🌤️' : '☁️';
  if (code === 3) return '☁️';
  if (code === 45 || code === 48) return '🌫️';
  if (code >= 51 && code <= 57) return '🌦️';
  if (code >= 61 && code <= 67) return '🌧️';
  if (code >= 71 && code <= 77) return '❄️';
  if (code >= 80 && code <= 82) return '🌦️';
  if (code === 85 || code === 86) return '🌨️';
  if (code >= 95) return '⛈️';
  return '🌡️';
}

// Open-Meteo occasionally answers 503 under load; retry a couple of times before giving up.
async function fetchWithRetry(url, delays = [800, 2500]) {
  for (let attempt = 0; ; attempt++) {
    try {
      const res = await fetch(url);
      if (res.ok || res.status < 500 || attempt >= delays.length) return res;
    } catch (err) {
      if (attempt >= delays.length) throw err;
    }
    await new Promise((r) => setTimeout(r, delays[attempt]));
  }
}

// ---------- Locating ----------

function deviceLocation(timeout) {
  return new Promise((resolve, reject) => {
    if (!navigator.geolocation) return reject(Object.assign(new Error('Geolocation unavailable'), { code: 2 }));
    navigator.geolocation.getCurrentPosition(
      (pos) => resolve({ name: '', lat: pos.coords.latitude, lon: pos.coords.longitude, source: 'device' }),
      reject,
      { timeout, maximumAge: 30 * 60 * 1000 },
    );
  });
}

async function networkLocation() {
  const res = await fetch('https://get.geojs.io/v1/ip/geo.json');
  if (!res.ok) throw new Error(`network location ${res.status}`);
  const j = await res.json();
  return {
    name: j.city || j.region || '',
    region: [j.region, j.country_code].filter(Boolean).join(', '),
    lat: Number(j.latitude),
    lon: Number(j.longitude),
    source: 'network',
  };
}

// precise=true always asks the device and reports its error instead of silently falling back.
async function locate({ precise = false } = {}) {
  if (settings.city) return { ...settings.city, source: 'manual' };
  const lastFail = await Store.get('geoFail', 0, 'local');
  if (precise || Date.now() - lastFail > RETRY_DEVICE_MS) {
    try {
      const loc = await deviceLocation(precise ? 15000 : 8000);
      lastGeoError = null;
      await Store.set('geoFail', 0, 'local');
      return loc;
    } catch (err) {
      lastGeoError = err;
      await Store.set('geoFail', Date.now(), 'local');
    }
  }
  return networkLocation();
}

async function placeName(lat, lon) {
  try {
    const res = await fetch(`https://api.bigdatacloud.net/data/reverse-geocode-client?latitude=${lat}&longitude=${lon}&localityLanguage=en`);
    const j = await res.json();
    return { name: j.city || j.locality || j.principalSubdivision || '', region: [j.principalSubdivision, j.countryCode].filter(Boolean).join(', ') };
  } catch {
    return { name: '', region: '' };
  }
}

export async function searchCities(query) {
  const res = await fetchWithRetry(`https://geocoding-api.open-meteo.com/v1/search?count=6&language=en&name=${encodeURIComponent(query)}`, [600]);
  const results = (await res.json()).results ?? [];
  return results.map((r) => ({
    name: r.name,
    region: [r.admin1, r.country].filter(Boolean).join(', '),
    lat: r.latitude,
    lon: r.longitude,
  }));
}

// null = automatic (device, then network).
export async function setCity(city) {
  await setSetting('city', city);
  return city;
}

// Type-ahead city search shared by the weather panel and Settings.
export function attachCitySearch(input, list, onPick) {
  let timer;
  let items = [];
  let active = -1;
  let seq = 0;
  const close = () => {
    items = [];
    active = -1;
    list.replaceChildren();
    list.classList.add('hidden');
  };
  const pick = async (city) => {
    close();
    input.value = '';
    input.blur();
    await onPick(city);
  };
  const show = () => {
    list.replaceChildren(...items.map((c, i) => h('li', {}, h('button', {
      type: 'button',
      class: i === active ? 'active' : '',
      onpointerdown: (e) => e.preventDefault(), // keep focus in the input
      onclick: () => pick(c),
    }, h('span', {}, c.name), h('span', { class: 'muted small' }, c.region)))));
    list.classList.toggle('hidden', !items.length);
  };
  input.addEventListener('input', () => {
    clearTimeout(timer);
    const q = input.value.trim();
    if (q.length < 2) return close();
    timer = setTimeout(async () => {
      const mine = ++seq;
      try {
        const found = await searchCities(q);
        if (mine !== seq) return; // a newer keystroke won
        items = found;
        active = found.length ? 0 : -1;
        show();
      } catch {
        close();
      }
    }, 220);
  });
  input.addEventListener('keydown', async (e) => {
    if (e.key === 'ArrowDown' && items.length) { e.preventDefault(); active = (active + 1) % items.length; show(); }
    if (e.key === 'ArrowUp' && items.length) { e.preventDefault(); active = (active - 1 + items.length) % items.length; show(); }
    if (e.key === 'Escape' && items.length) { e.stopPropagation(); close(); }
    if (e.key === 'Enter') {
      e.preventDefault();
      if (items[active]) return pick(items[active]);
      const q = input.value.trim();
      if (!q) return;
      const [first] = await searchCities(q).catch(() => []);
      if (first) pick(first);
      else toast(`Couldn't find "${q}"`);
    }
  });
  input.addEventListener('blur', () => setTimeout(close, 150));
}

// ---------- Rendering ----------

const cacheKey = () => (settings.city ? `${settings.city.lat},${settings.city.lon}` : 'auto');

function locationHelp() {
  const denied = lastGeoError?.code === 1;
  return h('div', { class: 'loc-help' },
    h('p', {}, denied
      ? 'Location access is blocked for this extension in the browser.'
      : 'Your device location isn’t available. Windows Location services look turned off.'),
    denied ? null : h('p', { class: 'muted small' }, 'Windows Settings → Privacy & security → Location: turn on Location services and “Let desktop apps access your location”, then click Try again.'),
    h('div', { class: 'row-wrap' },
      denied ? null : h('a', { class: 'small-btn', href: WINDOWS_LOCATION_SETTINGS }, 'Open location settings'),
      h('button', { class: 'small-btn', onclick: () => useMyLocation() }, 'Try again')));
}

export function locationStatus() {
  if (settings.city) {
    return h('span', {}, `📍 ${settings.city.name}${settings.city.region ? `, ${settings.city.region}` : ''} (chosen) · `,
      h('button', { class: 'link-btn', onclick: () => useMyLocation() }, 'Use my location instead'));
  }
  if (data?.source === 'device') return h('span', {}, '📍 Using your device location');
  if (data?.source === 'network') {
    return h('span', {}, '📍 Approximate location from your network · ',
      h('button', { class: 'link-btn', onclick: () => useMyLocation() }, 'Use precise location'));
  }
  return h('span', {}, '📍 Finding your location…');
}

function renderBody() {
  const body = $('wxBody');
  if (!data?.current) {
    body.replaceChildren(h('p', { class: 'muted' }, lastFetchFailed
      ? 'The weather service is busy or you’re offline. Trying again shortly…'
      : 'Weather isn’t available yet. Search for your city below.'));
    return;
  }
  const c = data.current;
  const wind = data.unit === 'F' ? 'mph' : 'km/h';
  const ago = Math.round((Date.now() - data.t) / 60000);
  const day = (iso, i) => (i === 0 ? 'Today' : new Date(`${iso}T12:00`).toLocaleDateString(undefined, { weekday: 'short' }));
  body.replaceChildren(
    h('div', { class: 'wx-head' },
      h('div', {}, h('div', { class: 'wx-place-big' }, data.place || 'Your location'), h('div', { class: 'muted' }, DESC[c.code] ?? '')),
      h('div', { class: 'wx-now' }, `${wxIcon(c.code, c.isDay)} ${Math.round(c.temp)}°`)),
    h('div', { class: 'wx-stats' },
      h('span', {}, `Feels like ${Math.round(c.feels)}°`),
      h('span', {}, `Humidity ${Math.round(c.humidity)}%`),
      h('span', {}, `Wind ${Math.round(c.wind)} ${wind}`)),
    h('div', { class: 'wx-days' }, data.daily.flatMap((d, i) => [
      h('span', {}, day(d.date, i)),
      h('span', { title: DESC[d.code] ?? '' }, wxIcon(d.code)),
      h('span', { class: 'pop' }, d.pop ? `💧${d.pop}%` : ''),
      h('span', { class: 'temps' }, `${Math.round(d.max)}°`, h('span', { class: 'lo' }, ` ${Math.round(d.min)}°`)),
    ])),
    h('div', { class: 'muted small' }, `Updated ${ago < 1 ? 'just now' : `${ago} min ago`} · Open-Meteo`),
  );
}

function renderStatus() {
  const status = $('wxLocStatus');
  status.replaceChildren(locationStatus());
  const showHelp = !settings.city && lastGeoError && data?.source !== 'device';
  $('wxLocHelp').replaceChildren(showHelp ? locationHelp() : '');
  window.dispatchEvent(new Event('weather-location'));
}

function renderButton() {
  if (data?.current) {
    const c = data.current;
    $('wxIcon').textContent = wxIcon(c.code, c.isDay);
    $('wxTemp').textContent = `${Math.round(c.temp)}°`;
    $('wxPlace').textContent = data.place || '';
    $('weatherBtn').title = `${DESC[c.code] ?? ''}${data.place ? ` in ${data.place}` : ''}`;
  } else {
    $('wxIcon').textContent = '🌡️';
    $('wxTemp').textContent = '';
    $('wxPlace').textContent = 'Set location';
    $('weatherBtn').title = 'Choose a city for weather';
  }
  $('weatherBtn').classList.remove('hidden');
}

function render() {
  renderButton();
  renderBody();
  renderStatus();
}

async function fetchWeather(loc) {
  const f = settings.unit === 'F';
  const url = new URL('https://api.open-meteo.com/v1/forecast');
  url.search = new URLSearchParams({
    latitude: loc.lat.toFixed(3),
    longitude: loc.lon.toFixed(3),
    current: 'temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day',
    daily: 'weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset',
    timezone: 'auto',
    forecast_days: '6',
    temperature_unit: f ? 'fahrenheit' : 'celsius',
    wind_speed_unit: f ? 'mph' : 'kmh',
  });
  const res = await fetchWithRetry(url);
  if (!res.ok) throw new Error(`weather ${res.status}`);
  const j = await res.json();
  const named = loc.name ? loc : { ...loc, ...(await placeName(loc.lat, loc.lon)) };
  const c = j.current;
  const d = j.daily;
  return {
    t: Date.now(),
    unit: settings.unit,
    key: cacheKey(),
    source: loc.source,
    lat: loc.lat,
    lon: loc.lon,
    utcOffset: j.utc_offset_seconds, // daily dates and sunrise/sunset are the place's local time
    place: named.name,
    region: named.region,
    current: {
      temp: c.temperature_2m, feels: c.apparent_temperature, humidity: c.relative_humidity_2m,
      wind: c.wind_speed_10m, code: c.weather_code, isDay: !!c.is_day,
    },
    daily: d.time.map((date, i) => ({
      date, code: d.weather_code[i], max: d.temperature_2m_max[i], min: d.temperature_2m_min[i], pop: d.precipitation_probability_max?.[i],
      sunrise: d.sunrise?.[i], sunset: d.sunset?.[i],
    })),
  };
}

export async function loadWeather({ force = false, precise = false } = {}) {
  if (!settings.show.weather) return;
  const cache = await Store.get('weather', null, 'local');
  const usable = cache?.current && cache.unit === settings.unit && cache.key === cacheKey();
  if (usable) { data = cache; render(); }
  // Forecasts saved before 0.5 lack sunrise/sunset (used for time-of-day photos): show them, but fetch a fresh one.
  if (usable && !force && Date.now() - cache.t < CACHE_MS && cache.daily?.[0]?.sunrise && cache.utcOffset != null) return;
  clearTimeout(retryTimer);
  try {
    const loc = await locate({ precise });
    data = await fetchWeather(loc);
    lastFetchFailed = false;
    await Store.set('weather', data, 'local');
  } catch (err) {
    console.warn('Weather failed:', err);
    lastFetchFailed = true;
    if (!usable) data = null;
    retryTimer = setTimeout(() => loadWeather({ force: true }), 60 * 1000);
  }
  render();
}

export async function useMyLocation() {
  $('wxLocStatus').replaceChildren('📍 Asking your device for its location…');
  if (settings.city) {
    skipCityReload = true; // we reload precisely below instead
    await setSetting('city', null);
  }
  await loadWeather({ force: true, precise: true });
  if (data?.source === 'device') toast('Using your device location');
}

export function initWeather() {
  attachCitySearch($('wxCityInput'), $('wxCityResults'), async (city) => {
    await setCity(city);
    toast(`Weather for ${city.name}`);
  });
  registerPanel('weather', 'weatherBtn', 'weatherPanel', () => renderStatus());
  registerShortcut('w', 'Weather forecast', () => togglePanel('weather'));
  onSettings((p) => {
    if (p === 'city' && skipCityReload) { skipCityReload = false; return; }
    if (p === 'unit' || p === 'city') loadWeather({ force: true });
    if (p === 'show.weather' && settings.show.weather) loadWeather();
  });
  setInterval(() => loadWeather(), 10 * 60 * 1000);
  loadWeather();
}
