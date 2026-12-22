import { $, h, settings, getPath, setSetting, onSettings } from './state.js';
import { Store, PhotoDB, KV, hasChrome } from './store.js';
import { MANTRAS } from './data.js';
import { closeModal, modalOpen, openExtensionSettings, openModal, registerShortcut, renderShortcutList, toast } from './ui.js';
import { renderPhotoSettings } from './photo.js';
import { renderQuoteSettings } from './quote.js';
import { renderEventSettings } from './events.js';
import { renderBackupSettings } from './backup.js';
import { attachCitySearch, locationStatus, setCity } from './weather.js';
import { formatZoneTime } from './clock.js';
import { APP_NAME, VERSION } from './version.js';
import { TRANSLATIONS, cleanEsvKey, testEsvKey } from './verses.js';
import { openBoard } from './ui.js';
import { clearFiles } from './music-files.js';

let section = 'general';

const RENDERERS = {
  data: renderBackupSettings,
  bookmarks: renderFavbarSettings,
  photos: renderPhotoSettings,
  quotes: renderQuoteSettings,
  mantras: renderMantras,
  reminders: renderEventSettings,
  clocks: renderWorldClocks,
  access: renderAccess,
  shortcuts: () => renderShortcutList($('shortcutList2')),
};

export function openSettings(name = section) {
  openModal('settingsModal');
  showSection(name);
}

function showSection(name) {
  section = name;
  for (const b of document.querySelectorAll('#settingsNav [data-target]')) b.classList.toggle('active', b.dataset.target === name);
  for (const s of document.querySelectorAll('#settingsModal section[data-section]')) s.classList.toggle('hidden', s.dataset.section !== name);
  $('settingsBody').scrollTop = 0;
  RENDERERS[name]?.();
}

// ---------- Generic inputs: <input data-setting="path.to.value"> ----------

function readInput(el) {
  if (el.type === 'checkbox') return el.checked;
  if (el.type === 'number' || el.type === 'range' || 'num' in el.dataset) return Number(el.value);
  if ('bool' in el.dataset) return el.value === 'true';
  return el.value;
}

function writeInput(el) {
  const v = getPath(el.dataset.setting);
  if (el.type === 'checkbox') el.checked = !!v;
  else el.value = 'bool' in el.dataset ? String(v !== false) : v ?? '';
}

function bindInputs() {
  for (const el of document.querySelectorAll('#settingsModal [data-setting]')) {
    writeInput(el);
    const commit = () => {
      let v = readInput(el);
      if (el.type === 'number') {
        v = Math.min(Number(el.max) || Infinity, Math.max(Number(el.min) || 0, v || Number(el.min) || 1));
        el.value = v;
      }
      if (el.dataset.setting === 'name') v = String(v).trim();
      if (el.dataset.setting === 'esvKey') el.value = v = cleanEsvKey(v);
      setSetting(el.dataset.setting, v);
    };
    el.addEventListener('change', commit);
    if (el.type === 'range') el.addEventListener('input', commit);
  }
  onSettings((path) => {
    for (const el of document.querySelectorAll(`#settingsModal [data-setting="${path}"]`)) {
      if (el !== document.activeElement) writeInput(el);
    }
  });
}

// ---------- Mantras ----------

function renderMantras() {
  $('mantraList').replaceChildren(...settings.mantras.map((m, i) => h('li', {},
    h('span', { class: 'grow' }, m),
    h('button', {
      class: 'icon-btn del', 'aria-label': 'Remove',
      onclick: () => setSetting('mantras', settings.mantras.filter((_, j) => j !== i)).then(renderMantras),
    }, '×'))));
  $('mantraEmpty').classList.toggle('hidden', settings.mantras.length > 0);
  $('builtinMantras').textContent = `${MANTRAS.length} built-in mantras, e.g. “${MANTRAS[0]}” and “${MANTRAS[2]}”`;
}

// ---------- World clocks ----------

function renderWorldClocks() {
  const now = new Date();
  $('clockList').replaceChildren(...settings.worldClocks.map((c, i) => h('li', {},
    h('span', { class: 'grow' }, c.label, h('span', { class: 'muted' }, ` · ${c.tz}`)),
    h('span', { class: 'muted' }, formatZoneTime(now, c.tz)),
    h('button', {
      class: 'icon-btn del', 'aria-label': `Remove ${c.label}`,
      onclick: () => setSetting('worldClocks', settings.worldClocks.filter((_, j) => j !== i)).then(renderWorldClocks),
    }, '×'))));
  $('clockEmpty').classList.toggle('hidden', settings.worldClocks.length > 0);
}

function initWorldClockForm() {
  const zones = Intl.supportedValuesOf?.('timeZone') ?? [];
  $('tzList').replaceChildren(...zones.map((z) => h('option', { value: z })));
  $('clockForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    const tz = $('clockTz').value.trim();
    try {
      new Intl.DateTimeFormat('en-US', { timeZone: tz });
    } catch {
      return toast(`Unknown time zone "${tz}"`);
    }
    const label = $('clockLabel').value.trim() || tz.split('/').pop().replace(/_/g, ' ');
    await setSetting('worldClocks', [...settings.worldClocks, { label, tz }]);
    e.target.reset();
    renderWorldClocks();
  });
}

// ---------- Access: local files and LAN servers ----------

const REQUIRED_ORIGINS = new Set(hasChrome ? chrome.runtime.getManifest().host_permissions ?? [] : []);

async function renderAccess() {
  if (!hasChrome || !chrome.permissions) {
    $('fileAccessStatus').textContent = 'Install the extension to manage access.';
    return;
  }
  const fileOk = await chrome.extension.isAllowedFileSchemeAccess();
  $('fileAccessStatus').textContent = fileOk ? '✅ On: links to local HTML files open normally.' : '⚠️ Off: links to file:/// pages are blocked until you turn it on.';
  $('fileAccessStatus').classList.toggle('warn', !fileOk);
  const { origins = [] } = await chrome.permissions.getAll();
  const granted = origins.filter((o) => !REQUIRED_ORIGINS.has(o));
  $('originList').replaceChildren(...granted.map((o) => h('li', {},
    h('span', { class: 'grow' }, o.replace('/*', '')),
    h('button', {
      class: 'small-btn', onclick: async () => {
        await chrome.permissions.remove({ origins: [o] });
        renderAccess();
      },
    }, 'Revoke'))));
  $('originEmpty').classList.toggle('hidden', granted.length > 0);
}

function initAccessForm() {
  $('fileAccessBtn').addEventListener('click', () => {
    if (hasChrome && chrome.tabs) openExtensionSettings();
    else toast('Available once installed as an extension');
  });
  $('originForm').addEventListener('submit', (e) => {
    e.preventDefault();
    const raw = $('originInput').value.trim();
    if (!raw || !hasChrome || !chrome.permissions) return;
    let host;
    try { host = new URL(/^[a-z]+:\/\//i.test(raw) ? raw : `http://${raw}`).hostname; } catch { return toast('That doesn\'t look like a host name or IP'); }
    // Request synchronously so the click still counts as a user gesture.
    chrome.permissions.request({ origins: [`http://${host}/*`, `https://${host}/*`] }).then((ok) => {
      toast(ok ? `${APP_NAME} can now reach ${host}` : 'Permission not granted');
      $('originInput').value = '';
      renderAccess();
    }).catch((err) => toast(err.message));
  });
}

// ---------- Favorites bar on websites ----------

const FAVBAR_ORIGINS = ['http://*/*', 'https://*/*'];
const SITE_MODES = { pinned: 'Always visible', reveal: 'Slides down', off: 'Hidden' };

async function renderFavbarSettings() {
  const granted = hasChrome && chrome.permissions ? await chrome.permissions.contains({ origins: FAVBAR_ORIGINS }) : true;
  $('favbarEnabled').checked = settings.favbar.enabled && granted;
  const sites = Object.entries(settings.favbar.sites ?? {});
  $('favbarSites').replaceChildren(...sites.map(([host, mode]) => h('li', {},
    h('span', { class: 'grow' }, host, h('span', { class: 'muted' }, ` · ${SITE_MODES[mode] ?? mode}`)),
    h('button', {
      class: 'icon-btn del', 'aria-label': `Use the default on ${host}`, title: 'Use the default',
      onclick: () => {
        const next = { ...settings.favbar.sites };
        delete next[host];
        setSetting('favbar.sites', next).then(renderFavbarSettings);
      },
    }, '×'))));
  $('favbarSitesEmpty').classList.toggle('hidden', sites.length > 0);
}

function initFavbarSettings() {
  const box = $('favbarEnabled');
  box.addEventListener('change', () => {
    if (!box.checked) return setSetting('favbar.enabled', false);
    if (!hasChrome || !chrome.permissions) return setSetting('favbar.enabled', true);
    // Must be requested inside the click for the browser to show its permission prompt.
    chrome.permissions.request({ origins: FAVBAR_ORIGINS }).then(async (ok) => {
      if (!ok) {
        box.checked = false;
        return toast('The favorites bar needs site access to appear on websites.');
      }
      await setSetting('favbar.enabled', true);
      toast('Favorites bar is on for websites. Press Ctrl+Shift+B to hide the browser’s own bar.');
    }, (err) => { box.checked = false; toast(err.message); });
  });
  onSettings((p) => { if (p.startsWith('favbar.')) renderFavbarSettings(); });
}

// ---------- Backup ----------

async function resetAll() {
  if (!confirm(`Erase all ${APP_NAME} settings, todos, notes, habits, reminders, stashes, photos and music files? This cannot be undone.`)) return;
  // Stop the music first, so the player lets go of a stored file before it's deleted.
  if (hasChrome) await chrome.runtime.sendMessage({ type: 'music:cmd', cmd: 'clear' }).catch(() => {});
  await Store.clear('sync');
  await Store.clear('local');
  await PhotoDB.clear().catch(() => {});
  await clearFiles();
  await KV.remove('backupFolder').catch(() => {});
  location.reload();
}

// The ESV key also saves when the field loses focus; Save confirms it and checks the key with ESV.
function initEsvKey() {
  const input = document.querySelector('#settingsModal [data-setting="esvKey"]');
  const status = $('esvStatus');
  $('esvSave').addEventListener('click', async () => {
    const key = cleanEsvKey(input.value);
    input.value = key;
    await setSetting('esvKey', key);
    if (!key) { status.textContent = 'ESV key removed.'; return; }
    status.textContent = 'Saved. Checking the key with ESV…';
    try {
      status.textContent = (await testEsvKey(key))
        ? `Saved. ESV accepted the key.${settings.bibleVersion === 'ESV' ? '' : ' Choose ESV as the Bible translation to use it.'}`
        : 'Saved, but ESV rejected this key. Copy the code after “Token” from your ESV application page.';
    } catch (err) {
      status.textContent = `Saved. Couldn’t reach ESV to check it (${err.message}).`;
    }
  });
}

export function initSettings() {
  $('bibleVersion').replaceChildren(...Object.entries(TRANSLATIONS).map(([id, t]) => h('option', { value: id }, `${id} · ${t.name}`)));
  bindInputs();
  initEsvKey();
  $('openBoardBtn').addEventListener('click', openBoard);
  initFavbarSettings();
  initWorldClockForm();
  initAccessForm();

  for (const b of document.querySelectorAll('#settingsNav [data-target]')) b.addEventListener('click', () => showSection(b.dataset.target));
  $('settingsBtn').addEventListener('click', () => openSettings());
  window.addEventListener('open-settings', (e) => openSettings(e.detail));

  attachCitySearch($('setCity'), $('setCityResults'), (city) => setCity(city));
  const showLocation = () => $('cityStatus').replaceChildren(locationStatus());
  window.addEventListener('weather-location', showLocation);
  onSettings((p) => { if (p === 'city') showLocation(); });
  showLocation();

  $('mantraForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    const v = $('mantraInput').value.trim();
    if (!v) return;
    await setSetting('mantras', [...settings.mantras, v]);
    $('mantraInput').value = '';
    renderMantras();
  });

  $('resetBtn').addEventListener('click', resetAll);
  $('versionInfo').textContent = `${APP_NAME} ${VERSION}${hasChrome ? '' : ' (preview)'}`;

  // Deep link from the favorites bar's ⋯ menu: newtab.html#settings/bookmarks
  const deepLink = location.hash.match(/^#settings\/(\w+)/);
  if (deepLink) {
    history.replaceState(null, '', location.pathname);
    openSettings(deepLink[1]);
  }

  registerShortcut(',', 'Settings', () => (modalOpen() ? closeModal() : openSettings()));
  registerShortcut('?', 'Keyboard shortcuts', () => {
    if (!$('helpModal').classList.contains('hidden')) return closeModal();
    renderShortcutList($('shortcutList'));
    openModal('helpModal');
  }, '?');
}
