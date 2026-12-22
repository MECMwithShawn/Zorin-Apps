import { DEFAULT_POMO, advance, expired, finishedMessage } from './js/pomodoro-core.js';
import { describe, emojiFor, fmtDate, formatTime, headline, relativeDays } from './js/events-core.js';
import { currentStreak, isDone, isScheduled } from './js/habits-core.js';
import { stashTabs } from './js/stash-core.js';
import { addFavorite, editFavorite, manageUrl, normalizeFavoriteUrl, removeFavorite, restoreFavorite } from './js/favorites-core.js';
import { COPIES, copyId, describeItem, itemKey } from './js/music-core.js';

const ICON = 'icons/128.png';
const TIMED_LEAD_MS = 10 * 60 * 1000;

function notify(id, title, message) {
  chrome.notifications.create(id, { type: 'basic', iconUrl: ICON, title, message, priority: 1 });
}

function ensureReminderAlarm() {
  chrome.alarms.get('reminders', (a) => {
    if (!a) chrome.alarms.create('reminders', { delayInMinutes: 0.1, periodInMinutes: 30 });
  });
}

function createMenus() {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: 'stash-tab', title: 'Stash this tab', contexts: ['page'] });
    chrome.contextMenus.create({ id: 'stash-window', title: 'Stash all tabs in this window', contexts: ['page', 'action'] });
  });
}

chrome.runtime.onInstalled.addListener(async ({ reason }) => {
  ensureReminderAlarm();
  createMenus();
  syncFavbar({ reinject: true }); // open pages still run the previous version's bar
  syncBoardFrames();
  if (reason === 'install') return chrome.tabs.create({});
  // The new-tab page reloads the extension itself after an update (to pick up new permissions); reopen it.
  const { reopenAfterUpdate } = await chrome.storage.local.get('reopenAfterUpdate');
  if (reopenAfterUpdate) {
    await chrome.storage.local.remove('reopenAfterUpdate');
    chrome.tabs.create({});
  }
});
chrome.runtime.onStartup.addListener(() => { ensureReminderAlarm(); syncFavbar(); syncBoardFrames(); });
ensureReminderAlarm();

chrome.notifications.onClicked.addListener((id) => {
  chrome.notifications.clear(id);
  chrome.tabs.create({});
});

// Returning true keeps the message channel open for an async sendResponse.
chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  switch (msg?.type) {
    case 'reminders:check':
      checkReminders().then(() => sendResponse({ ok: true }), (err) => sendResponse({ ok: false, error: String(err) }));
      return true;
    case 'favbar:tree':
      favbarTree().then(sendResponse, () => sendResponse(null));
      return true;
    case 'favbar:open':
      favbarOpen(msg, sender.tab);
      return false;
    case 'favbar:site':
      favbarSite(msg.host, msg.mode);
      return false;
    case 'favbar:edit':
      editFavorite(msg.id, { title: msg.title, url: msg.url && normalizeFavoriteUrl(msg.url) }).then(() => sendResponse(true), () => sendResponse(false));
      return true;
    case 'favbar:remove':
      removeFavorite(msg.id).then(sendResponse, () => sendResponse(null));
      return true;
    case 'favbar:restore':
      restoreFavorite(msg.snapshot).then(() => sendResponse(true), () => sendResponse(false));
      return true;
    case 'favbar:add':
      addFavorite({ title: msg.title, url: msg.url }).then(() => sendResponse(true), () => sendResponse(false));
      return true;
    case 'favbar:manage':
      chrome.tabs.create({ url: manageUrl(), index: sender.tab ? sender.tab.index + 1 : undefined });
      return false;
    case 'board:frames':
      syncBoardFrames(sender.tab?.id).then(() => sendResponse(true), () => sendResponse(false));
      return true;
    case 'board:open':
      openBoard().then(() => sendResponse(true), () => sendResponse(false));
      return true;
    case 'music:cmd':
      musicCommand(msg).then(sendResponse, (err) => { console.warn('music:', err); sendResponse(false); });
      return true;
    case 'music:state':
      musicState(msg.state);
      return false;
    case 'music:ready':
      playerReadyResolve?.();
      return false;
    case 'favbar:organize':
      chrome.tabs.create({ url: chrome.runtime.getURL('newtab.html#organize'), index: sender.tab ? sender.tab.index + 1 : undefined });
      return false;
    case 'favbar:settings':
      chrome.tabs.create({ url: chrome.runtime.getURL('newtab.html#settings/bookmarks') });
      return false;
    default:
      return false;
  }
});

chrome.alarms.onAlarm.addListener(async (alarm) => {
  if (alarm.name === 'pomo') return onPomodoroAlarm();
  if (alarm.name === 'reminders') return checkReminders();
  if (alarm.name.startsWith('evt|')) return onTimedEvent(alarm.name);
  if (alarm.name.startsWith('habit|')) return onHabitAlarm(alarm.name.slice(6));
});

// ---------- Tab stash ----------

async function stashWindow(windowId, only) {
  const { settings = {} } = await chrome.storage.sync.get('settings');
  const tabs = only ?? (await chrome.tabs.query({ windowId }));
  const stash = await stashTabs(tabs, { close: settings.stashClose ?? true });
  if (stash) notify(`stash-${stash.id}`, `Stashed ${stash.tabs.length} tab${stash.tabs.length === 1 ? '' : 's'}`, 'Open a new tab and click Stash to restore them.');
  else notify(`stash-none-${Date.now()}`, 'Nothing to stash', 'Pinned tabs and new tabs are left alone.');
}

chrome.action.onClicked.addListener((tab) => stashWindow(tab.windowId));

chrome.commands.onCommand.addListener(async (command, tab) => {
  if (command === 'toggle-favbar' && tab?.id) {
    chrome.tabs.sendMessage(tab.id, { type: 'favbar:toggle' }).catch(() => {});
    return;
  }
  if (command !== 'stash-window') return;
  const windowId = tab?.windowId ?? (await chrome.windows.getLastFocused()).id;
  stashWindow(windowId);
});

// ---------- Favorites bar on websites ----------
// On by default (settings.favbar.enabled); turning it off in Settings unregisters favbar.js.

const FAVBAR_ORIGINS = ['http://*/*', 'https://*/*'];

async function syncFavbar({ reinject = false } = {}) {
  const { settings = {} } = await chrome.storage.sync.get('settings');
  const granted = await chrome.permissions.contains({ origins: FAVBAR_ORIGINS });
  const want = (settings.favbar?.enabled ?? true) && granted; // on unless turned off
  const registered = (await chrome.scripting.getRegisteredContentScripts({ ids: ['favbar'] })).length > 0;
  if (want && !registered) {
    await chrome.scripting.registerContentScripts([{
      id: 'favbar', js: ['favbar.js'], matches: [...FAVBAR_ORIGINS, 'file:///*'], runAt: 'document_end', allFrames: false, persistAcrossSessions: true,
    }]);
  }
  if (want && (!registered || reinject)) {
    // Show it in tabs that are already open, too.
    for (const tab of await chrome.tabs.query({ url: FAVBAR_ORIGINS })) {
      chrome.scripting.executeScript({ target: { tabId: tab.id }, files: ['favbar.js'] }).catch(() => {});
    }
  } else if (!want && registered) {
    await chrome.scripting.unregisterContentScripts({ ids: ['favbar'] });
  }
}

async function favbarTree() {
  const [root] = await chrome.bookmarks.getTree();
  const slim = (n, depth = 0) => (n.url
    ? { id: n.id, t: n.title, u: n.url }
    : { id: n.id, t: n.title, c: depth > 8 ? [] : (n.children ?? []).map((c) => slim(c, depth + 1)) });
  const bar = root.children.find((c) => c.folderType === 'bookmarks-bar') ?? root.children.find((c) => c.id === '1');
  const { settings = {} } = await chrome.storage.sync.get('settings');
  const folders = settings.bookmarks?.other === false ? []
    : root.children.filter((c) => c !== bar && c.children?.length && !/workspace/i.test(c.title));
  return { bar: (bar?.children ?? []).map((n) => slim(n)), folders: folders.map((f) => slim(f)) };
}

async function favbarOpen({ url, newTab }, tab) {
  if (/^file:/i.test(url) && !(await chrome.extension.isAllowedFileSchemeAccess())) {
    notify(`files-${Date.now()}`, 'Local files are blocked', 'Turn on "Allow access to file URLs" for Axentra Horizon on the extensions page.');
    return;
  }
  if (newTab || !tab) chrome.tabs.create({ url, index: tab ? tab.index + 1 : undefined, openerTabId: tab?.id });
  else chrome.tabs.update(tab.id, { url });
}

async function favbarSite(host, mode) {
  const { settings = {} } = await chrome.storage.sync.get('settings');
  const favbar = { enabled: true, mode: 'pinned', look: 'glass', sites: {}, ...settings.favbar };
  favbar.sites = { ...favbar.sites };
  if (mode === 'default') delete favbar.sites[host];
  else favbar.sites[host] = mode;
  await chrome.storage.sync.set({ settings: { ...settings, favbar } });
}

// ---------- Board ----------
// Tiles are iframes inside board.html. With "Load almost any site" on, sites' X-Frame-Options / CSP frame-ancestors
// headers are removed, but only for frames inside Board tabs (session rule keyed to those tab IDs).

const BOARD_RULE_ID = 9001;
const boardUrl = () => chrome.runtime.getURL('board.html');

async function boardTabs() {
  return (await chrome.tabs.query({})).filter((t) => t.url?.startsWith(boardUrl()));
}

async function syncBoardFrames(extraTabId) {
  const { settings = {} } = await chrome.storage.sync.get('settings');
  const ids = [...new Set([...(await boardTabs()).map((t) => t.id), extraTabId].filter((id) => id != null))];
  const addRules = settings.boardUnblock !== false && ids.length ? [{
    id: BOARD_RULE_ID,
    priority: 1,
    action: {
      type: 'modifyHeaders',
      responseHeaders: ['x-frame-options', 'content-security-policy', 'content-security-policy-report-only']
        .map((header) => ({ header, operation: 'remove' })),
    },
    condition: { tabIds: ids, resourceTypes: ['sub_frame'] },
  }] : [];
  // YouTube's embedded player refuses to play (error 153) without a web Referer; an extension page has none.
  if (ids.length) {
    addRules.push({
      id: BOARD_RULE_ID + 1,
      priority: 1,
      action: { type: 'modifyHeaders', requestHeaders: [{ header: 'referer', operation: 'set', value: 'https://github.com/MECMwithShawn/Axentra-Software' }] },
      condition: { tabIds: ids, resourceTypes: ['sub_frame'], requestDomains: ['youtube.com', 'youtube-nocookie.com'] },
    });
  }
  // Floating windows on the new tab: frames that Horizon's own pages load (initiator = this extension).
  const self = { initiatorDomains: [chrome.runtime.id], resourceTypes: ['sub_frame'] };
  if (settings.boardUnblock !== false) {
    addRules.push({ id: BOARD_RULE_ID + 2, priority: 1, action: addRules[0]?.action ?? {
      type: 'modifyHeaders',
      responseHeaders: ['x-frame-options', 'content-security-policy', 'content-security-policy-report-only'].map((header) => ({ header, operation: 'remove' })),
    }, condition: self });
  }
  addRules.push({
    id: BOARD_RULE_ID + 3,
    priority: 1,
    action: { type: 'modifyHeaders', requestHeaders: [{ header: 'referer', operation: 'set', value: 'https://github.com/MECMwithShawn/Axentra-Software' }] },
    condition: { ...self, requestDomains: ['youtube.com', 'youtube-nocookie.com'] },
  });
  await chrome.declarativeNetRequest.updateSessionRules({ removeRuleIds: [BOARD_RULE_ID, BOARD_RULE_ID + 1, BOARD_RULE_ID + 2, BOARD_RULE_ID + 3], addRules });
}

// Focus the existing Board tab, or open one pinned at the far left.
async function openBoard() {
  const [existing] = await boardTabs();
  if (existing) {
    await chrome.tabs.update(existing.id, { active: true });
    await chrome.windows.update(existing.windowId, { focused: true });
    return;
  }
  await chrome.tabs.create({ url: boardUrl(), pinned: true, index: 0 });
}

chrome.tabs.onRemoved.addListener(() => syncBoardFrames());
// Session rules are dropped when Edge turns the extension off and on again, and neither onInstalled nor onStartup
// fires then, so rebuild them whenever the service worker starts.
syncBoardFrames();

// Open pages re-fetch the tree when this stamp changes.
const bumpFavbar = () => chrome.storage.local.set({ favbarStamp: Date.now() });
for (const ev of ['onCreated', 'onRemoved', 'onChanged', 'onMoved', 'onChildrenReordered']) chrome.bookmarks[ev].addListener(bumpFavbar);
chrome.permissions.onAdded.addListener(syncFavbar);
chrome.permissions.onRemoved.addListener(syncFavbar);
chrome.storage.onChanged.addListener((changes, area) => {
  if (area === 'sync' && changes.settings) {
    const before = changes.settings.oldValue?.favbar?.enabled ?? true;
    const after = changes.settings.newValue?.favbar?.enabled ?? true;
    if (before !== after) syncFavbar();
  }
});

chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === 'stash-tab' && tab) stashWindow(tab.windowId, [tab]);
  if (info.menuItemId === 'stash-window' && tab) stashWindow(tab.windowId);
});

// ---------- Focus timer ----------

async function onPomodoroAlarm() {
  const { pomo: s } = await chrome.storage.local.get('pomo');
  if (!s?.running) return;
  if (!expired(s, Date.now())) {
    chrome.alarms.create('pomo', { when: s.endsAt }); // fired early; try again at the real end
    return;
  }
  const { settings } = await chrome.storage.sync.get('settings');
  const next = advance(s, { ...DEFAULT_POMO, ...settings?.pomo }, Date.now(), true);
  await chrome.storage.local.set({ pomo: next });
  if (next.running) chrome.alarms.create('pomo', { when: next.endsAt });
  const { title, message } = finishedMessage(next);
  notify(`pomo-${Date.now()}`, title, message);
}

// ---------- Reminders and habits ----------

async function loadSynced(prefix) {
  const all = await chrome.storage.sync.get(null);
  return Object.entries(all).filter(([k]) => k.startsWith(prefix)).map(([, v]) => v);
}

function nextTimeToday(hhmm, from = new Date()) {
  const [hh, mm] = hhmm.split(':').map(Number);
  const at = new Date(from);
  at.setHours(hh, mm, 0, 0);
  if (at <= from) at.setDate(at.getDate() + 1);
  return at.getTime();
}

// One alarm per habit with a reminder time, re-armed for the next day each time it fires.
async function syncHabitAlarms(habits) {
  const existing = (await chrome.alarms.getAll()).filter((a) => a.name.startsWith('habit|'));
  const wanted = new Map(habits.filter((x) => x.remind).map((x) => [`habit|${x.id}`, nextTimeToday(x.remind)]));
  for (const a of existing) {
    const when = wanted.get(a.name);
    if (!when) chrome.alarms.clear(a.name);
    else if (Math.abs(a.scheduledTime - when) < 60000) wanted.delete(a.name); // already right
  }
  for (const [name, when] of wanted) chrome.alarms.create(name, { when });
}

async function onHabitAlarm(id) {
  const { [`habit:${id}`]: habit } = await chrome.storage.sync.get(`habit:${id}`);
  if (!habit?.remind) return;
  chrome.alarms.create(`habit|${id}`, { when: nextTimeToday(habit.remind) });
  const now = new Date();
  if (!isScheduled(habit, now) || isDone(habit, now)) return;
  const streak = currentStreak(habit, now);
  notify(`habit-${id}-${now.toDateString()}`, `${habit.emoji || '✅'} ${habit.name}`,
    streak ? `Keep your ${streak}-day streak going.` : 'Not done yet today.');
}

async function checkReminders() {
  const [{ settings = {} }, { notified = {} }, events, habits] = await Promise.all([
    chrome.storage.sync.get('settings'),
    chrome.storage.local.get('notified'),
    loadSynced('event:'),
    loadSynced('habit:'),
  ]);
  await syncHabitAlarms(habits);
  const remindHour = settings.remindHour ?? 9;
  const now = new Date();
  let changed = false;

  for (const ev of events) {
    const info = describe(ev, now);
    const offsets = ev.remind?.length ? ev.remind : [0];
    const key = `${ev.id}|${fmtDate(info.occ)}|${info.days}`;
    if (offsets.includes(info.days) && now.getHours() >= remindHour && !notified[key]) {
      const when = info.days === 0
        ? `Today${ev.time ? ` at ${formatTime(ev.time, settings.hour24)}` : ''}`
        : `${relativeDays(info.days)} · ${info.occ.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' })}`;
      notify(`evt-${key}`, `${emojiFor(ev)} ${headline(ev, info)}`, ev.note ? `${when}\n${ev.note}` : when);
      notified[key] = Date.now();
      changed = true;
    }
    if (ev.time && info.days === 0) {
      const [hh, mm] = ev.time.split(':').map(Number);
      const start = new Date(info.occ);
      start.setHours(hh, mm, 0, 0);
      const when = start.getTime() - TIMED_LEAD_MS;
      const name = `evt|${ev.id}|${fmtDate(info.occ)}`;
      if (when > Date.now() && !(await chrome.alarms.get(name))) chrome.alarms.create(name, { when });
    }
  }

  const cutoff = Date.now() - 60 * 86400000;
  for (const [k, t] of Object.entries(notified)) {
    if (t < cutoff) { delete notified[k]; changed = true; }
  }
  if (changed) await chrome.storage.local.set({ notified });
}

async function onTimedEvent(name) {
  const [, id] = name.split('|');
  const { [`event:${id}`]: ev } = await chrome.storage.sync.get(`event:${id}`);
  if (!ev) return;
  const { settings = {} } = await chrome.storage.sync.get('settings');
  const info = describe(ev, new Date());
  notify(`evt-${name}`, `${emojiFor(ev)} ${headline(ev, info)}`, `Starts at ${formatTime(ev.time, settings.hour24)}${ev.note ? `\n${ev.note}` : ''}`);
}

// ---------- Music player ----------
// The player is an offscreen document (player.html) hosting the YouTube or Spotify embed or an audio element, so music
// keeps playing after the new tab closes and nothing is drawn on screen. What's playing is kept in
// chrome.storage.session ('music'), which pages watch. The browser closes an offscreen player after about 30 s of
// silence; "play" then reopens it and resumes where it was, and anything you change meanwhile (seek, volume, skip) is
// remembered for then.

let playerReadyResolve = null;
let creating = null; // one player creation at a time: every caller waits for the same one

async function playerExists() {
  return (await chrome.runtime.getContexts({ contextTypes: ['OFFSCREEN_DOCUMENT'] })).length > 0;
}

function ensurePlayer() {
  creating ??= (async () => {
    if (await playerExists()) return;
    const ready = new Promise((resolve) => { playerReadyResolve = resolve; setTimeout(resolve, 4000); });
    try {
      await chrome.offscreen.createDocument({
        url: 'player.html', reasons: ['AUDIO_PLAYBACK'],
        justification: 'Plays the music you choose in the new tab music player, so it keeps playing after the tab closes.',
      });
    } catch (err) {
      if (!/single offscreen|already/i.test(err?.message ?? '')) throw err;
    }
    await ready;
  })().finally(() => { creating = null; });
  return creating;
}

async function closePlayer() {
  if (await playerExists()) await chrome.offscreen.closeDocument().catch(() => {});
}

const toPlayer = (msg) => chrome.runtime.sendMessage({ target: 'player', ...msg }).catch(() => null);
const getMusic = async () => (await chrome.storage.session.get('music')).music ?? null;
const setMusic = (music) => chrome.storage.session.set({ music });

// Commands and the player's reports change 'music' one at a time, so a read-then-write never interleaves with another.
let musicChain = Promise.resolve();
function serial(fn) {
  const run = musicChain.then(fn, fn);
  musicChain = run.catch(() => {});
  return run;
}

// The player keeps a connection open; when the browser closes the player, mark the music paused right away.
chrome.runtime.onConnect.addListener((port) => {
  if (port.name !== 'player') return;
  port.onDisconnect.addListener(() => setTimeout(() => serial(async () => {
    if (await playerExists()) return; // only this worker restarting, or a new player already took over
    const music = await getMusic();
    if (music?.playing) await setMusic({ ...music, playing: false, at: Date.now() });
  }), 300));
});

async function musicCommand(msg) {
  const result = await serial(() => command(msg));
  if (result?.describe) { describeLater(result.describe); return true; }
  return result;
}

// Fill in the title and artwork from oEmbed after the player has started.
async function describeLater(item) {
  const info = await describeItem(item);
  await serial(async () => {
    const cur = await getMusic();
    if (!cur || itemKey(cur.item) !== itemKey(item)) return;
    await setMusic({ ...cur, item: { ...item, ...info, title: item.title || info.title }, title: cur.title || info.title || '', artist: info.artist || cur.artist });
  });
}

// Reopen a closed player where it was. A finished track or playlist starts over. after: 'next' | 'prev' to skip once
// it's playing (YouTube playlists).
async function resume(music, { after = null } = {}) {
  // In a playlist, position and duration are only the current video's: only "ended" means the whole list finished.
  const playlist = music.item.kind === 'youtube' && !!music.item.list;
  const done = music.ended || (!playlist && music.duration > 0 && music.position >= music.duration - 2);
  await ensurePlayer();
  const start = done ? 0 : music.position;
  await setMusic({ ...music, playing: true, ended: false, position: start, ...(done ? { index: -1, videoId: null } : {}), at: Date.now() });
  await toPlayer({ cmd: 'load', item: music.item, start, index: done ? -1 : music.index, videoId: done ? null : music.videoId ?? null, volume: music.volume, after, keep: await copyFor(music.item) });
  return true;
}

// The copy to keep for this item (the pinned song), unless turned off in Settings. A local override of the URL
// ('pinnedCopyUrl') exists for testing.
async function copyFor(item) {
  const c = COPIES[itemKey(item)];
  if (!c) return null;
  const { settings } = await chrome.storage.sync.get('settings');
  if (settings?.keepPinnedCopy === false) return null;
  const { pinnedCopyUrl } = await chrome.storage.local.get('pinnedCopyUrl');
  return { id: copyId(itemKey(item)), url: pinnedCopyUrl || c.url, title: c.title };
}

async function command(msg) {
  const music = await getMusic();
  const alive = await playerExists();
  // The browser closed the player while it still counted as playing (a muted or stalled player is "silent" too).
  const closedWhilePlaying = !!music?.playing && !alive;
  if (closedWhilePlaying) await setMusic({ ...music, playing: false, at: Date.now() });
  switch (msg.cmd) {
    case 'load': {
      const item = msg.item;
      // A paused player may be about to be closed for silence: start a fresh one so the new station gets its full time.
      if (alive && !music?.playing) await closePlayer();
      await ensurePlayer();
      // Your volume outlives Stop and browser restarts ('music' is per session).
      const volume = music?.volume ?? (await chrome.storage.local.get('musicVolume')).musicVolume ?? 100;
      await setMusic({ item, title: item.title || '', artist: item.artist || '', playing: true, position: 0, duration: 0, index: -1, videoId: null, ended: false, volume, at: Date.now() });
      await toPlayer({ cmd: 'load', item, volume, keep: await copyFor(item) });
      return { describe: !item.title || (item.kind === 'spotify' && !item.artwork) ? item : null };
    }
    case 'play':
    case 'toggle':
      if (!music?.item) return false;
      if (!alive) {
        // You pressed what showed as Pause: it's paused now (the browser stopped it), so don't start it again.
        if (closedWhilePlaying && msg.cmd === 'toggle') return true;
        return resume({ ...music, playing: false });
      }
      await toPlayer({ cmd: msg.cmd });
      return true;
    case 'stop':
      await closePlayer();
      if (music) await setMusic({ ...music, playing: false });
      return true;
    case 'clear':
      await closePlayer();
      await chrome.storage.session.remove('music');
      return true;
    case 'volume': {
      const value = Math.max(0, Math.min(100, Number(msg.value) || 0));
      await chrome.storage.local.set({ musicVolume: value });
      if (music) await setMusic({ ...music, playing: closedWhilePlaying ? false : music.playing, volume: value });
      if (alive) await toPlayer({ cmd: 'volume', value });
      return true;
    }
    default:
      if (alive) { await toPlayer(msg); return true; }
      return remember({ ...music, playing: false }, msg);
  }
}

// The player is closed (paused a while): keep what you asked for so the next play picks it up.
async function remember(music, msg) {
  const it = music?.item;
  if (!it) return false;
  const playlist = it.kind === 'youtube' && !!it.list;
  if (msg.cmd === 'seek') { await setMusic({ ...music, position: Math.max(0, Number(msg.seconds) || 0), ended: false }); return true; }
  if (msg.cmd === 'prev' && !playlist) { await setMusic({ ...music, position: 0, ended: false }); return true; }
  if ((msg.cmd === 'next' || msg.cmd === 'prev') && playlist) return resume(music, { after: msg.cmd });
  return false;
}

async function musicState(state) {
  await serial(async () => {
    const music = await getMusic();
    // Ignore reports about an item that's no longer loaded, and late reports from a player that has since closed.
    if (!music?.item || !state || state.key !== itemKey(music.item) || !(await playerExists())) return;
    await setMusic({
      ...music, playing: state.playing, position: state.position, duration: state.duration || music.duration,
      title: state.title || music.title, videoId: state.videoId ?? music.videoId, index: state.index ?? music.index,
      ended: !!state.ended, error: state.error ?? null, source: state.source ?? null, copy: state.copy ?? null, at: Date.now(),
    });
  });
}
