import { $, h, settings, today, hash, onSettings } from './state.js';
import { Store } from './store.js';
import { QUOTES } from './data.js';
import { VERSES, verseIn, verseLink } from './verses.js';
import { registerShortcut, toast } from './ui.js';

let current = null;

const BUILTIN = QUOTES.map(([text, author]) => ({ text, author }));
const BIBLE = VERSES.map(([text, ref]) => ({ text, ref, author: `${ref} (KJV)`, link: verseLink(ref) }));

async function pool() {
  const custom = await Store.get('customQuotes', [], 'local');
  const favs = await Store.get('quoteFavorites', [], 'local');
  switch (settings.quoteSource) {
    case 'builtin': return BUILTIN;
    case 'custom': return custom.length ? custom : BUILTIN;
    case 'favorites': return favs.length ? favs : BUILTIN;
    case 'bible': return BIBLE;
    case 'mix': return [...BUILTIN, ...custom, ...BIBLE];
    default: return [...BUILTIN, ...custom];
  }
}

export async function renderQuote(skip = false) {
  const p = await pool();
  const saved = await Store.get('quoteToday', null, 'local');
  if (!skip && saved?.date === today() && saved.source === settings.quoteSource) {
    current = saved.quote;
  } else {
    let i = skip ? Math.floor(Math.random() * p.length) : hash(today()) % p.length;
    if (skip && p.length > 1 && p[i].text === current?.text) i = (i + 1) % p.length;
    current = p[i];
    await Store.set('quoteToday', { date: today(), source: settings.quoteSource, quote: current }, 'local');
  }
  let shown = { text: current.text, label: current.author || 'Unknown', link: current.link };
  if (current.ref) {
    const cache = await Store.get('verseCache', {}, 'local');
    shown = await verseIn(current.ref, current.text, settings.bibleVersion, { esvKey: settings.esvKey, cache });
    if (shown.fresh) await Store.set('verseCache', Object.fromEntries(Object.entries(cache).slice(-200)), 'local');
  }
  // The marks are separate, so layouts with a large decorative quote mark (Ring) can hide them.
  $('quoteText').replaceChildren(h('span', { class: 'q-mark' }, '“'), shown.text, h('span', { class: 'q-mark' }, '”'));
  $('quoteAuthor').replaceChildren(shown.link
    ? h('a', { href: shown.link, target: '_blank', rel: 'noopener', title: shown.link.includes('godlovesyousmile.org') ? 'Read the chapter on God Loves You Smile' : 'Read the full passage' }, shown.linkLabel ? `${shown.label} · ${shown.linkLabel}` : shown.label)
    : shown.label);
  renderFav();
}

async function renderFav() {
  const favs = await Store.get('quoteFavorites', [], 'local');
  const on = favs.some((q) => q.text === current?.text);
  $('quoteFav').textContent = on ? '♥' : '♡';
  $('quoteFav').classList.toggle('on', on);
  $('quoteFav').setAttribute('aria-pressed', String(on));
}

async function toggleFav() {
  if (!current) return;
  const favs = await Store.get('quoteFavorites', [], 'local');
  const i = favs.findIndex((q) => q.text === current.text);
  if (i >= 0) favs.splice(i, 1);
  else favs.unshift(current);
  await Store.set('quoteFavorites', favs, 'local');
  renderFav();
  toast(i >= 0 ? 'Quote removed from favorites' : 'Quote saved to favorites');
  renderQuoteSettings();
}

function quoteRow(q, onRemove) {
  return h('li', {}, h('span', { class: 'grow' }, `“${q.text}”`, h('span', { class: 'muted' }, ` — ${q.author || 'Unknown'}`)),
    h('button', { class: 'icon-btn del', 'aria-label': 'Remove', onclick: onRemove }, '×'));
}

export async function renderQuoteSettings() {
  if (!$('customQuotes').offsetParent) return; // settings section not visible
  const custom = await Store.get('customQuotes', [], 'local');
  const favs = await Store.get('quoteFavorites', [], 'local');
  $('customQuotes').replaceChildren(...custom.map((q, i) => quoteRow(q, async () => {
    custom.splice(i, 1);
    await Store.set('customQuotes', custom, 'local');
    renderQuoteSettings();
  })));
  $('favQuotes').replaceChildren(...favs.map((q, i) => quoteRow(q, async () => {
    favs.splice(i, 1);
    await Store.set('quoteFavorites', favs, 'local');
    renderQuoteSettings();
    renderFav();
  })));
  $('customQuotesEmpty').classList.toggle('hidden', custom.length > 0);
  $('favQuotesEmpty').classList.toggle('hidden', favs.length > 0);
}

export function initQuote() {
  $('quoteFav').addEventListener('click', toggleFav);
  $('quoteSkip').addEventListener('click', () => renderQuote(true));
  $('quoteText').addEventListener('click', () => {
    navigator.clipboard?.writeText(`“${current.text}” — ${current.author}`).then(() => toast('Quote copied'));
  });
  $('quoteForm').addEventListener('submit', async (e) => {
    e.preventDefault();
    const fd = new FormData(e.target);
    const text = String(fd.get('text')).trim().replace(/^["“]|["”]$/g, '');
    if (!text) return;
    const custom = await Store.get('customQuotes', [], 'local');
    custom.push({ text, author: String(fd.get('author')).trim() });
    await Store.set('customQuotes', custom, 'local');
    e.target.reset();
    renderQuoteSettings();
  });
  registerShortcut('q', 'Next quote', () => renderQuote(true));
  onSettings((p) => { if (['quoteSource', 'bibleVersion', 'esvKey'].includes(p)) renderQuote(); });
  window.addEventListener('newday', () => renderQuote());
  renderQuote();
}
