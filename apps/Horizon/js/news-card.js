import { h, settings, setSetting, onSettings } from './state.js';
import { Store } from './store.js';
import { wireLink } from './ui.js';
import { initFloatingLayout } from './floating-layout.js';

// Top world headlines from public RSS feeds, fetched directly (the extension's host access covers them). Each
// outlet's feed is already in editorial order, so the card interleaves their top stories rather than sorting by time.
export const NEWS_SOURCES = {
  bbc: { name: 'BBC', url: 'https://feeds.bbci.co.uk/news/world/rss.xml' },
  npr: { name: 'NPR', url: 'https://feeds.npr.org/1004/rss.xml' },
  nyt: { name: 'NYT', url: 'https://rss.nytimes.com/services/xml/rss/nyt/World.xml' },
  guardian: { name: 'Guardian', url: 'https://www.theguardian.com/world/rss' },
  aljazeera: { name: 'Al Jazeera', url: 'https://www.aljazeera.com/xml/rss/all.xml' },
  abc: { name: 'ABC', url: 'https://abcnews.go.com/abcnews/internationalheadlines' },
  cbs: { name: 'CBS', url: 'https://www.cbsnews.com/latest/rss/world' },
  wsj: { name: 'WSJ', url: 'https://feeds.content.dowjones.io/public/rss/RSSWorldNews' },
  sky: { name: 'Sky News', url: 'https://feeds.skynews.com/feeds/rss/world.xml' },
};
const REFRESH = 20 * 60 * 1000;
const SHOW = 12;

let card, list, status, sourceList, layout, lastRefresh = 0, loading = false;

const button = (label, onclick, props = {}) => h('button', { type: 'button', onclick, ...props }, label);
const enabled = () => (Array.isArray(settings.newsSources) ? settings.newsSources : []).filter((id) => NEWS_SOURCES[id]);

function parseFeed(xml, id) {
  const doc = new DOMParser().parseFromString(xml, 'text/xml');
  return [...doc.querySelectorAll('item')].slice(0, 15).map((item, rank) => {
    const text = (tag) => item.querySelector(tag)?.textContent.trim() ?? '';
    const when = Date.parse(text('pubDate'));
    return { id, rank, title: text('title').replace(/\s+/g, ' '), link: text('link'), at: Number.isFinite(when) ? when : null };
  }).filter((x) => x.title && /^https?:\/\//i.test(x.link));
}

// The same story from two outlets: most of the longer words match.
const words = (t) => new Set(t.toLowerCase().replace(/[^a-z0-9 ]/g, ' ').split(' ').filter((w) => w.length > 3));
function sameStory(a, b) {
  const x = words(a), y = words(b);
  if (x.size < 3 || y.size < 3) return false;
  let shared = 0;
  for (const w of x) if (y.has(w)) shared++;
  return shared / Math.min(x.size, y.size) >= 0.6;
}

// Round-robin through the outlets' top stories, skipping repeats and anything older than a day.
export function topHeadlines(feeds, count = SHOW, now = Date.now()) {
  const fresh = feeds.map((f) => f.filter((x) => x.at == null || now - x.at < 24 * 3600 * 1000));
  const out = [];
  for (let rank = 0; out.length < count && fresh.some((f) => f.length > rank); rank++) {
    for (const f of fresh) {
      const item = f[rank];
      if (item && !out.some((o) => sameStory(o.title, item.title))) out.push(item);
      if (out.length >= count) break;
    }
  }
  return out;
}

function age(at) {
  if (!at) return '';
  const m = Math.max(1, Math.round((Date.now() - at) / 60000));
  return m < 60 ? `${m}m` : m < 1440 ? `${Math.round(m / 60)}h` : `${Math.round(m / 1440)}d`;
}

function paint(items) {
  list.replaceChildren(...items.map((x) => wireLink(h('a', { class: 'news-item', href: x.link, rel: 'noopener noreferrer', title: x.title },
    h('span', { class: 'news-title' }, x.title),
    h('span', { class: 'news-meta' }, h('strong', {}, NEWS_SOURCES[x.id]?.name ?? ''), x.at ? ` · ${age(x.at)}` : '')), x.link)));
  if (!items.length) list.replaceChildren(h('p', { class: 'news-empty' }, enabled().length ? 'No headlines right now.' : 'Choose news sources below.'));
}

function paintSources() {
  sourceList.replaceChildren(...Object.entries(NEWS_SOURCES).map(([id, s]) => h('label', { class: 'news-source' },
    h('input', { type: 'checkbox', checked: enabled().includes(id), onchange: (e) => {
      const next = new Set(enabled());
      e.target.checked ? next.add(id) : next.delete(id);
      setSetting('newsSources', Object.keys(NEWS_SOURCES).filter((k) => next.has(k)));
    } }), s.name)));
}

async function refresh(force = false) {
  if (!card || card.hidden || loading) return;
  const cached = await Store.get('newsCache', null, 'local');
  const key = enabled().join(',');
  if (!force && cached?.key === key && Date.now() - cached.at < REFRESH) {
    paint(cached.items);
    lastRefresh = cached.at;
    status.textContent = `Updated ${new Date(cached.at).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })}`;
    return;
  }
  loading = true;
  status.textContent = 'Getting headlines…';
  if (cached?.items) paint(cached.items);
  try {
    const failed = [];
    const feeds = await Promise.all(enabled().map(async (id) => {
      try {
        const res = await fetch(NEWS_SOURCES[id].url, { cache: 'no-store' });
        if (!res.ok) throw new Error(res.status);
        return parseFeed(await res.text(), id);
      } catch { failed.push(NEWS_SOURCES[id].name); return []; }
    }));
    const items = topHeadlines(feeds);
    if (items.length || !cached?.items) {
      paint(items);
      await Store.set('newsCache', { key, at: Date.now(), items }, 'local');
    }
    lastRefresh = Date.now();
    status.textContent = `Updated ${new Date().toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })}${failed.length ? ` · ${failed.join(', ')} unavailable` : ''}`;
  } finally {
    loading = false;
  }
}

export function initNewsCard() {
  card = h('section', { id: 'newsCard', class: 'news-card', 'aria-label': 'World news' });
  const move = button('World news', () => {}, { class: 'floating-move', title: 'Drag World news; arrow keys move' });
  const resize = button('◢', () => {}, { class: 'floating-resize', 'aria-label': 'Resize World news; arrow keys resize' });
  const reset = button('Reset size & position', () => {});
  const head = h('header', { class: 'floating-head' }, move,
    button('↻', () => refresh(true), { 'aria-label': 'Refresh headlines', title: 'Refresh headlines' }),
    button('×', () => setSetting('newsVisible', false), { 'aria-label': 'Hide world news card' }));
  list = h('div', { class: 'news-list' });
  status = h('p', { class: 'news-status', role: 'status' });
  sourceList = h('div', { class: 'news-sources' });
  const details = h('details', { class: 'news-settings' }, h('summary', {}, 'Sources & appearance'), sourceList,
    h('p', {}, 'Top world stories from each outlet, newest first within each, with repeats removed. Headlines refresh every 20 minutes while this card is visible.'),
    h('label', { class: 'news-opacity' }, 'Background opacity', h('input', { type: 'range', min: 0, max: 100, value: settings.newsGlass, 'aria-label': 'World news background opacity', oninput: (e) => setSetting('newsGlass', Number(e.target.value)) })),
    reset);
  card.append(head, h('div', { class: 'news-scroll' }, list, status, details), resize);
  document.body.append(card);
  const visibility = () => {
    card.hidden = !settings.newsVisible;
    card.style.setProperty('--news-glass', String(Math.max(0, Math.min(100, Number(settings.newsGlass) || 0)) / 100));
  };
  visibility();
  paintSources();
  layout = initFloatingLayout({ id: 'news', layer: card, head, move, resize, reset, key: 'newsBounds', minHeight: 220 });
  onSettings((path) => {
    if (['newsVisible', 'newsGlass'].includes(path)) { visibility(); layout.apply(); if (path === 'newsVisible') refresh(); }
    if (path === 'newsSources') { paintSources(); refresh(true); }
  });
  document.addEventListener('visibilitychange', () => { if (!document.hidden && Date.now() - lastRefresh > REFRESH) refresh(); });
  setInterval(() => { if (!document.hidden && Date.now() - lastRefresh > REFRESH) refresh(); }, 60000);
  refresh();
}
