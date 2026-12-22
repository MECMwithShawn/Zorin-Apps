import { initCalendarCard } from './calendar-card.js';
import { initNewsCard } from './news-card.js';
import { initDashboardEditor } from './dashboard-editor.js';
import { $, settings, loadSettings, onSettings } from './state.js';
import { hasChrome, Store } from './store.js';
import { VERSION, APP_NAME } from './version.js';
import { openBoard, openExtensionSettings, registerShortcut, toast } from './ui.js';
import { initClock } from './clock.js';
import { initCenter } from './center.js';
import { initTimer } from './timer.js';
import { initBreathe } from './breathe.js';
import { initFocus } from './focus.js';
import { initTodos } from './todo.js';
import { initNotes } from './notes.js';
import { initLinks } from './links.js';
import { initBookmarks } from './bookmarks.js';
import { initQuote } from './quote.js';
import { initPhoto } from './photo.js';
import { initWeather } from './weather.js';
import { initEvents } from './events.js';
import { initSounds } from './sounds.js';
import { initSettings } from './settings.js';
import { initHabits } from './habits.js';
import { initStash } from './stash.js';
import { initBackup } from './backup.js';
import { initWindows } from './windows.js';
import { initLayouts } from './layouts.js';
import { initOrganize } from './organize.js';
import { initMusic } from './music.js';
import { initSites } from './sites.js';

// Show the version Edge is actually running (the manifest it loaded), not just the files on disk.
function showVersion() {
  const running = hasChrome ? chrome.runtime.getManifest().version : VERSION;
  const tag = document.getElementById('versionTag');
  if (!tag) return;
  const pending = running !== VERSION;
  tag.textContent = pending ? `Horizon ${running} · ${VERSION} waiting to load` : `Horizon ${running}`;
  tag.title = pending
    ? `${APP_NAME} ${running} is running; ${VERSION} is on disk. Reload the extension to finish updating.`
    : `${APP_NAME} ${running} is loaded`;
  tag.classList.toggle('pending', pending);
}

function applyVisibility() {
  for (const el of document.querySelectorAll('[data-w]')) el.classList.toggle('w-hidden', settings.show[el.dataset.w] === false);
}

function applyAppearance() {
  document.body.dataset.font = settings.font;
  document.body.dataset.clock = settings.clockSize;
  document.documentElement.style.setProperty('--dim', String(settings.dim / 100));
  const glass = Number(settings.cardGlass ?? 22);
  document.documentElement.style.setProperty('--card-glass', String(glass / 100));
  document.documentElement.classList.toggle('no-card-glass', glass <= 0);
}

// Browsers only re-read manifest.json (and grant new permissions) when an unpacked extension is reloaded.
// If the files on disk are newer than the running manifest, reload once; the service worker reopens a new tab.
function needsReload() {
  if (!hasChrome || chrome.runtime.getManifest().version === VERSION) return false;
  let last = 0;
  try { last = Number(localStorage.getItem('updateReloadAt')) || 0; } catch { /* storage blocked */ }
  if (Date.now() - last < 10 * 60 * 1000) {
    toast(`${APP_NAME} was updated. Reload it on the extensions page to finish.`, { label: 'Open extensions', onClick: openExtensionSettings });
    return false;
  }
  try { localStorage.setItem('updateReloadAt', String(Date.now())); } catch { /* storage blocked */ }
  Store.set('reopenAfterUpdate', true, 'local').then(() => chrome.runtime.reload());
  return true;
}

async function boot() {
  if (needsReload()) return;
  await loadSettings();
  applyAppearance();
  applyVisibility();
  showVersion();
  onSettings((path) => {
    if (path.startsWith('show.')) applyVisibility();
    if (['dim', 'cardGlass', 'font', 'clockSize'].includes(path)) applyAppearance();
  });

  // Each feature is independent; one failing (e.g. offline) shouldn't blank the page.
  const inits = [
    initClock, initBreathe, initCenter, initSounds, initTimer, initFocus, initTodos, initNotes,
    initLinks, initBookmarks, initQuote, initPhoto, initWeather, initEvents, initHabits, initStash, initSettings, initBackup, initWindows, initLayouts, initOrganize, initMusic, initSites, initCalendarCard, initNewsCard, initDashboardEditor,
  ];
  for (const init of inits) {
    try {
      await init();
    } catch (err) {
      console.error(`${init.name} failed:`, err);
    }
  }
  $('boardBtn').addEventListener('click', openBoard);
  registerShortcut('g', 'Board (sites side by side)', openBoard);
  document.body.classList.add('loaded');
  if (!settings.name) $('nameInput').focus();
}

boot();
