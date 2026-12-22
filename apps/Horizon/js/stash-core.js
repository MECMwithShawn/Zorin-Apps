// Tab stash: save a window's tabs (or some of them) to come back to later. Shared with the service worker,
// which stashes from the toolbar button, the keyboard shortcut and the page context menu.

const NEW_TAB = /^(chrome|edge):\/\/(newtab|new-tab-page)|^about:(blank|newtab)$|^https:\/\/ntp\.msn\.com\/edge\/ntp/i;

export function isStashable(tab) {
  if (!tab.url || tab.pinned) return false;
  if (NEW_TAB.test(tab.url)) return false;
  if (typeof chrome !== 'undefined' && chrome.runtime?.id && tab.url.startsWith(chrome.runtime.getURL(''))) return false;
  return true;
}

export function defaultName(tabs, now = new Date()) {
  const when = now.toLocaleString(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  const hosts = [...new Set(tabs.map((t) => { try { return new URL(t.url).hostname.replace(/^www\./, ''); } catch { return ''; } }).filter(Boolean))];
  const lead = hosts.slice(0, 2).join(', ');
  return lead ? `${lead}${hosts.length > 2 ? ` +${hosts.length - 2}` : ''} · ${when}` : when;
}

export async function loadStashes() {
  const { stashes = [] } = await chrome.storage.local.get('stashes');
  return stashes;
}

// Saves the stashable tabs; closes them if close=true, keeping the window alive with a new tab.
export async function stashTabs(tabs, { name, close = true } = {}) {
  const keep = tabs.filter(isStashable);
  if (!keep.length) return null;
  const stash = {
    id: Date.now().toString(36) + Math.random().toString(36).slice(2, 6),
    name: name || defaultName(keep),
    created: Date.now(),
    tabs: keep.map((t) => ({ url: t.url, title: t.title || t.url, favIconUrl: /^https?:/.test(t.favIconUrl || '') ? t.favIconUrl : '' })),
  };
  await chrome.storage.local.set({ stashes: [stash, ...(await loadStashes())] });
  if (close) {
    const windowId = keep[0].windowId;
    const all = await chrome.tabs.query({ windowId });
    if (all.length <= keep.length) await chrome.tabs.create({ windowId });
    await chrome.tabs.remove(keep.map((t) => t.id));
  }
  return stash;
}
