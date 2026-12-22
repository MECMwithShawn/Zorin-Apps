import { initFloatingLayout } from './floating-layout.js';
import { applyLayout } from './layouts.js';
import { $, h, settings, onSettings } from './state.js';
import { Store, hasChrome } from './store.js';
import { faviconUrl, openUrl, showMenu, toast, wireLink } from './ui.js';

// Common sites: a row of one-click site icons on the new tab, in every layout. Your Links come first, then the
// sites you visit most (the browser's own "most visited" list, read on this computer and never sent anywhere).
// Right-click an icon to open it in a new tab, hide it, or pin it to your Links.

const HIDDEN_KEY = 'sitesHidden';
let hidden = [];

const hostOf = (url) => { try { return new URL(url).hostname.replace(/^www\./, ''); } catch { return url; } };
const keyOf = (url) => {
  try { const u = new URL(url); return `${u.hostname.replace(/^www\./, '')}${u.pathname.replace(/\/+$/, '')}`.toLowerCase(); } catch { return url; }
};
const titleOf = (s) => {
  const t = (s.title || '').split(/\s[|·–—-]\s/)[0].trim();
  return t && t.length <= 24 ? t : hostOf(s.url).split('.').slice(-2, -1)[0]?.replace(/^./, (c) => c.toUpperCase()) || hostOf(s.url);
};

async function gather() {
  const links = (await Store.get('links', null, 'sync')) ?? [];
  let top = [];
  if (hasChrome && chrome.topSites && settings.sitesSource !== 'links') {
    try { top = await chrome.topSites.get(); } catch { /* not available */ }
  }
  const seenSite = new Set();
  const seenKey = new Set();
  const out = [];
  const add = (s, pinned) => {
    if (!s?.url || !/^(https?|file):/i.test(s.url)) return;
    const k = keyOf(s.url);
    const site = hostOf(s.url);
    if (hidden.includes(k) || seenKey.has(k)) return;
    // Most-visited entries: one per site (several Gmail pages are one Gmail).
    if (!pinned && seenSite.has(site)) return;
    seenKey.add(k);
    seenSite.add(site);
    out.push({ url: s.url, title: s.title, pinned });
  };
  for (const l of links) add(l, true);
  for (const t of top) add(t, false);
  return out.slice(0, Number(settings.sitesCount) || 8);
}

async function hide(site) {
  hidden = [...new Set([...hidden, keyOf(site.url)])].slice(-200);
  await Store.set(HIDDEN_KEY, hidden, 'sync');
  toast(`Hidden ${titleOf(site)}`, { label: 'Undo', onClick: async () => { hidden = hidden.filter((k) => k !== keyOf(site.url)); await Store.set(HIDDEN_KEY, hidden, 'sync'); render(); } });
  render();
}

async function pinToLinks(site) {
  const links = (await Store.get('links', null, 'sync')) ?? [];
  if (links.some((l) => keyOf(l.url) === keyOf(site.url))) return toast('Already in your Links');
  await Store.set('links', [...links, { title: titleOf(site), url: site.url }], 'sync');
  toast(`Added ${titleOf(site)} to your Links`);
  render();
}

function tile(site) {
  const icon = faviconUrl(site.url, 32);
  const a = wireLink(h('a', { class: 'site-tile', href: site.url, title: `${site.title || hostOf(site.url)}\n${site.url}` },
    h('span', { class: 'site-icon' }, icon ? h('img', { src: icon, alt: '' }) : hostOf(site.url).slice(0, 1).toUpperCase()),
    h('span', { class: 'site-name' }, titleOf(site))), site.url);
  a.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    showMenu(a, [
      { label: 'Open in new tab', onClick: () => openUrl(site.url, true) },
      site.pinned ? null : { label: 'Pin to my Links', onClick: () => pinToLinks(site) },
      { label: site.pinned ? 'Hide here (stays in Links)' : 'Hide this site', onClick: () => hide(site) },
    ].filter(Boolean));
  });
  return a;
}

export async function render() {
  const row = $('sitesRow');
  if (!row) return;
  const sites = await gather();
  row.replaceChildren(...sites.map(tile));
  row.classList.toggle('empty', !sites.length);
}

export async function initSites() {
  if (!$('sitesRow')) return;
  hidden = await Store.get(HIDDEN_KEY, [], 'sync');
  await render();
  const layer=$('sitesPanel'),row=$('sitesRow');
  function scale(custom){
    if(!custom){layer.style.removeProperty('--site-scale');return;}
    const count=row.children.length;if(!count)return;
    let best=0,columns=1;const width=Math.max(1,layer.clientWidth-32),height=Math.max(1,layer.clientHeight-66);
    for(let cols=1;cols<=count;cols++){const n=Math.min(width/(cols*78+(cols-1)*14),height/(Math.ceil(count/cols)*88));if(n>best){best=n;columns=cols;}}
    layer.style.setProperty('--site-scale',String(Math.max(.55,Math.min(2.2,best))));layer.style.setProperty('--site-columns',String(columns));
  }
  initFloatingLayout({id:'sites',layer,head:layer.querySelector('.floating-head'),move:$('sitesMove'),resize:$('sitesResize'),reset:$('sitesReset'),key:'sitesBounds',minHeight:100,onReset:applyLayout,onPaint:scale});
  new MutationObserver(()=>scale(layer.dataset.floating==='true')).observe(row,{childList:true});
  onSettings((path) => { if (['sitesCount', 'sitesSource', 'linksNewTab'].includes(path)) render(); });
  Store.onChange((key, value, area) => {
    if (area !== 'sync') return;
    if (key === HIDDEN_KEY) { hidden = value ?? []; render(); }
    if (key === 'links') render();
  });
}
