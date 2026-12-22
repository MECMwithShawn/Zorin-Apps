// Axentra Horizon favorites bar on websites. Injected only after the user turns it on (and grants
// site access). It draws the bar inside a closed shadow root and never reads page content.
(() => {
  if (window.top !== window || globalThis.__axentraFavbar) return;
  globalThis.__axentraFavbar = true;

  const HEIGHT = 30;
  const PUSHED_ATTR = 'data-axentra-favbar-pushed';

  // Remove a bar left by an older copy of this script (from before an extension update).
  for (const stale of document.querySelectorAll('axentra-favbar')) stale.remove();
  if (document.documentElement.hasAttribute(PUSHED_ATTR)) {
    document.documentElement.style.removeProperty('margin-top');
    document.documentElement.removeAttribute(PUSHED_ATTR);
  }
  const host = location.hostname || 'local files';
  const SPECIAL = /^(chrome|edge|file|about|view-source|chrome-extension):/i;
  const FOLDER = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.6l2 2h8.4A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/></svg>';

  let config = { enabled: true, mode: 'pinned', look: 'glass', sites: {} };
  let newTabLinks = false;
  let tree = { bar: [], folders: [] };
  let shown = false;
  let tempHidden = false; // Alt+Shift+F on this page
  let menu = null;
  let revealTimer;
  let hideTimer;

  // ---------- DOM ----------

  const el = document.createElement('axentra-favbar');
  el.style.setProperty('all', 'initial', 'important');
  el.style.setProperty('position', 'fixed', 'important');
  el.style.setProperty('inset', '0 0 auto 0', 'important');
  el.style.setProperty('z-index', '2147483647', 'important');
  el.style.setProperty('display', 'block', 'important');
  const root = el.attachShadow({ mode: 'closed' });
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    :host { --bg: rgba(249,249,249,.97); --fg: #1b1b1b; --muted: #5f5f5f; --line: rgba(0,0,0,.12); --hover: rgba(0,0,0,.06); --menu: #fff; color-scheme: light; }
    @media (prefers-color-scheme: dark) { :host { --bg: rgba(43,43,43,.97); --fg: #f3f3f3; --muted: #b5b5b5; --line: rgba(255,255,255,.1); --hover: rgba(255,255,255,.09); --menu: #2f2f2f; color-scheme: dark; } }
    @media print { :host { display: none !important; } }
    * { box-sizing: border-box; }
    .bar { height: ${HEIGHT}px; display: flex; align-items: center; gap: 2px; padding: 0 8px; background: var(--bg); color: var(--fg);
      border-bottom: 1px solid var(--line); font: 12px/1 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif;
      backdrop-filter: blur(12px); transition: transform .18s ease; }
    .bar.away { transform: translateY(-100%); }
    /* Glass: see-through tint plus a blur of whatever is behind (the page, or its top edge when pinned). */
    .bar.glass { background: rgba(255,255,255,.32); backdrop-filter: blur(18px) saturate(1.7); border-bottom-color: rgba(255,255,255,.25);
      text-shadow: 0 1px 2px rgba(255,255,255,.4); }
    @media (prefers-color-scheme: dark) { .bar.glass { background: rgba(20,20,24,.28); border-bottom-color: rgba(255,255,255,.12); text-shadow: 0 1px 3px rgba(0,0,0,.6); } }
    .items { display: flex; align-items: center; gap: 2px; flex: 1; min-width: 0; overflow: hidden; }
    .item { display: inline-flex; align-items: center; gap: 6px; max-width: 170px; height: 24px; padding: 0 8px; border: 0; border-radius: 6px;
      background: transparent; color: inherit; font: inherit; text-decoration: none; white-space: nowrap; cursor: pointer; flex: none; }
    .item:hover, .item[aria-expanded="true"] { background: var(--hover); }
    .item span { overflow: hidden; text-overflow: ellipsis; line-height: 1.4; }
    .item img, .item svg { width: 16px; height: 16px; flex: none; }
    .item svg { fill: currentColor; opacity: .75; }
    .hidden { display: none !important; }
    .hot { position: fixed; top: 0; left: 0; right: 0; height: 6px; }
    .menu { position: fixed; min-width: 200px; max-width: 340px; max-height: 70vh; overflow-y: auto; padding: 4px; border-radius: 8px;
      background: var(--menu); color: var(--fg); border: 1px solid var(--line); box-shadow: 0 8px 28px rgba(0,0,0,.28);
      font: 13px/1.2 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif; }
    .row { display: flex; align-items: center; gap: 8px; width: 100%; padding: 7px 10px; border: 0; border-radius: 5px; background: transparent;
      color: inherit; font: inherit; text-align: left; text-decoration: none; cursor: pointer; }
    .row:hover { background: var(--hover); }
    .row img, .row svg { width: 16px; height: 16px; flex: none; }
    .row svg { fill: currentColor; opacity: .75; }
    .row .label { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .row .chev, .muted { color: var(--muted); }
    .sep { height: 1px; margin: 4px 6px; background: var(--line); }
    .head { padding: 6px 10px 4px; font-size: 11px; color: var(--muted); }
    .check { width: 16px; text-align: center; }
    .toast { position: fixed; top: 38px; left: 50%; transform: translateX(-50%); display: flex; gap: 12px; align-items: center;
      padding: 8px 14px; border-radius: 8px; background: var(--menu); color: var(--fg); border: 1px solid var(--line);
      box-shadow: 0 8px 28px rgba(0,0,0,.28); font: 13px/1.2 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif; }
    .toast button { border: 0; background: transparent; color: #2fa98f; font: inherit; font-weight: 600; cursor: pointer; }
  `);
  root.adoptedStyleSheets = [sheet];
  const bar = document.createElement('div');
  bar.className = 'bar';
  bar.setAttribute('role', 'toolbar');
  bar.setAttribute('aria-label', 'Favorites');
  const hot = document.createElement('div');
  hot.className = 'hot hidden';
  root.append(hot, bar);

  let toastEl;
  let toastTimer;
  function toast(text, action) {
    toastEl?.remove();
    clearTimeout(toastTimer);
    toastEl = make('div', { class: 'toast', role: 'status' }, text,
      action ? make('button', { onclick: () => { toastEl.remove(); action.onClick(); } }, action.label) : null);
    root.append(toastEl);
    toastTimer = setTimeout(() => toastEl?.remove(), 7000);
  }

  const send = (msg) => chrome.runtime.sendMessage(msg).catch(() => null);

  // ---------- Managing favorites (right-click) ----------

  async function editNode(n) {
    const title = prompt(n.u ? 'Name' : 'Folder name', n.t ?? '');
    if (title == null) return;
    let url;
    if (n.u) {
      url = prompt('Address', n.u);
      if (url == null) return;
    }
    await send({ type: 'favbar:edit', id: n.id, title: title.trim() || n.t, url: url?.trim() || undefined });
  }

  async function deleteNode(n) {
    const count = (x) => (x.u ? 1 : (x.c ?? []).reduce((sum, c) => sum + count(c), 0));
    if (!n.u && !confirm(`Delete the folder “${n.t}” and the ${count(n)} favorite(s) in it?`)) return;
    const snapshot = await send({ type: 'favbar:remove', id: n.id });
    if (snapshot) toast(`Deleted “${n.t || n.u}”`, { label: 'Undo', onClick: () => send({ type: 'favbar:restore', snapshot }) });
  }

  function contextRows(anchor, n) {
    const row = (label, fn, extra = {}) => make('button', { class: 'row', ...extra, onclick: () => { closeMenu(); fn(); } },
      make('span', { class: 'label' }, label));
    const rows = [];
    if (n.u) rows.push(row('Open in new tab', () => open(n.u, true)));
    rows.push(row(n.u ? 'Edit name or address…' : 'Rename folder…', () => editNode(n)));
    rows.push(row(n.u ? 'Delete' : 'Delete folder…', () => deleteNode(n)));
    rows.push(make('div', { class: 'sep' }));
    rows.push(row('Organize favorites…', () => send({ type: 'favbar:organize' })));
    rows.push(row('Manage all favorites…', () => send({ type: 'favbar:manage' })));
    showMenu(anchor, rows);
  }

  function withContext(node, n) {
    if (!n.id) return node;
    node.addEventListener('contextmenu', (e) => { e.preventDefault(); e.stopPropagation(); contextRows(node, n); });
    return node;
  }

  const make = (tag, props = {}, ...kids) => {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(props)) {
      if (k === 'html') n.innerHTML = v;
      else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
      else n.setAttribute(k, v);
    }
    n.append(...kids.filter((k) => k != null));
    return n;
  };

  const favicon = (url) => {
    try {
      const u = new URL(chrome.runtime.getURL('/_favicon/'));
      u.searchParams.set('pageUrl', url);
      u.searchParams.set('size', '16');
      return make('img', { src: u.toString(), alt: '' });
    } catch {
      return null;
    }
  };

  const open = (url, newTab) => chrome.runtime.sendMessage({ type: 'favbar:open', url, newTab }).catch(() => {});

  // Plain links behave like links (middle-click, Ctrl+click); browser and file URLs go through the extension.
  function linkEl(node, cls, label) {
    const a = make('a', { class: cls, href: node.u, title: `${node.t}\n${node.u}` }, favicon(node.u), label);
    if (newTabLinks && !SPECIAL.test(node.u)) a.target = '_blank';
    if (SPECIAL.test(node.u)) {
      a.addEventListener('click', (e) => { e.preventDefault(); closeMenu(); open(node.u, newTabLinks || e.ctrlKey || e.metaKey); });
      a.addEventListener('auxclick', (e) => { if (e.button === 1) { e.preventDefault(); open(node.u, true); } });
    } else {
      a.addEventListener('click', () => closeMenu());
    }
    return a;
  }

  // ---------- Menus ----------

  function closeMenu() {
    menu?.remove();
    menu = null;
    for (const b of bar.querySelectorAll('[aria-expanded="true"]')) b.setAttribute('aria-expanded', 'false');
    if (config.mode === 'reveal' || effectiveMode() === 'reveal') scheduleHide();
  }

  function showMenu(anchor, rows) {
    menu?.remove();
    menu = make('div', { class: 'menu', role: 'menu' }, ...rows);
    root.append(menu);
    const r = anchor.getBoundingClientRect();
    const m = menu.getBoundingClientRect();
    const viewport = document.documentElement.clientWidth || innerWidth; // excludes the scrollbar
    menu.style.left = `${Math.max(4, Math.min(r.left, viewport - m.width - 4))}px`;
    menu.style.top = `${r.bottom + 4}px`;
    anchor.setAttribute('aria-expanded', 'true');
  }

  function folderRows(anchor, nodes, back) {
    const rows = [];
    if (back) rows.push(make('button', { class: 'row muted', onclick: back }, '‹ Back'));
    if (!nodes.length) rows.push(make('div', { class: 'head' }, '(empty)'));
    for (const n of nodes) {
      if (n.u) rows.push(withContext(linkEl(n, 'row', make('span', { class: 'label' }, n.t || n.u)), n));
      else {
        rows.push(withContext(make('button', {
          class: 'row',
          onclick: () => showMenu(anchor, folderRows(anchor, n.c ?? [], () => showMenu(anchor, folderRows(anchor, nodes, back)))),
        }, make('span', { html: FOLDER }), make('span', { class: 'label' }, n.t || 'Folder'), make('span', { class: 'chev' }, '›')), n));
      }
    }
    return rows;
  }

  function optionsMenu(anchor) {
    const current = config.sites?.[host] ?? 'default';
    const choice = (value, label) => make('button', {
      class: 'row',
      onclick: () => { closeMenu(); chrome.runtime.sendMessage({ type: 'favbar:site', host, mode: value }).catch(() => {}); },
    }, make('span', { class: 'check' }, current === value ? '✓' : ''), make('span', { class: 'label' }, label));
    showMenu(anchor, [
      make('div', { class: 'head' }, `On ${host}`),
      choice('default', `Use default (${config.mode === 'reveal' ? 'slide down' : 'always visible'})`),
      choice('pinned', 'Always visible'),
      choice('reveal', 'Slide down from the top edge'),
      choice('off', 'Hide on this site'),
      make('div', { class: 'sep' }),
      make('button', {
        class: 'row',
        onclick: async () => {
          closeMenu();
          if (await send({ type: 'favbar:add', title: document.title || location.hostname, url: location.href })) toast('Added this page to your favorites bar');
        },
      }, make('span', { class: 'check' }, '＋'), make('span', { class: 'label' }, 'Add this page to favorites')),
      make('button', { class: 'row', onclick: () => { closeMenu(); send({ type: 'favbar:organize' }); } },
        make('span', { class: 'check' }), make('span', { class: 'label' }, 'Organize favorites…')),
      make('button', { class: 'row', onclick: () => { closeMenu(); send({ type: 'favbar:manage' }); } },
        make('span', { class: 'check' }), make('span', { class: 'label' }, 'Manage all favorites…')),
      make('button', { class: 'row', onclick: () => { closeMenu(); chrome.runtime.sendMessage({ type: 'favbar:settings' }).catch(() => {}); } },
        make('span', { class: 'check' }), make('span', { class: 'label' }, 'Favorites bar settings…')),
    ]);
  }

  // ---------- Bar ----------

  function itemEl(n) {
    let node;
    if (n.u) node = linkEl(n, 'item', make('span', {}, n.t || n.u));
    else {
      node = make('button', { class: 'item', title: n.t, 'aria-haspopup': 'menu', 'aria-expanded': 'false' }, make('span', { html: FOLDER }), make('span', {}, n.t || 'Folder'));
      node.addEventListener('click', () => (menu && node.getAttribute('aria-expanded') === 'true' ? closeMenu() : showMenu(node, folderRows(node, n.c ?? []))));
    }
    node._node = n;
    return withContext(node, n);
  }

  function fit() {
    const wrap = bar.querySelector('.items');
    if (!wrap) return;
    const items = [...wrap.querySelectorAll(':scope > .item:not(.more)')];
    const more = wrap.querySelector('.more');
    for (const i of items) i.classList.remove('hidden');
    more.classList.add('hidden');
    if (wrap.scrollWidth <= wrap.clientWidth) return;
    more.classList.remove('hidden');
    const overflow = [];
    for (let i = items.length - 1; i >= 0 && wrap.scrollWidth > wrap.clientWidth; i--) {
      items[i].classList.add('hidden');
      overflow.unshift(items[i]._node);
    }
    more.onclick = () => showMenu(more, folderRows(more, overflow));
  }

  function render() {
    const more = make('button', { class: 'item more hidden', title: 'More favorites', 'aria-haspopup': 'menu' }, '»');
    const right = tree.folders.map(itemEl);
    const opts = make('button', { class: 'item', title: 'Favorites bar options', 'aria-haspopup': 'menu' }, '⋯');
    opts.addEventListener('click', () => optionsMenu(opts));
    bar.replaceChildren(make('div', { class: 'items' }, ...tree.bar.map(itemEl), more), ...right, opts);
    fit();
  }

  // ---------- Layout: pinned pushes the page down; reveal overlays on demand ----------

  const shifted = new Map(); // fixed/sticky elements moved below the bar -> original inline top

  function findTopFixed(start) {
    for (let n = start; n && n !== document.documentElement && n !== document.body; n = n.parentElement) {
      const cs = getComputedStyle(n);
      if ((cs.position === 'fixed' || cs.position === 'sticky') && parseFloat(cs.top) < HEIGHT) return n;
    }
    return null;
  }

  function shiftFixedHeaders() {
    if (!pushed || !document.body) return;
    for (const x of [8, innerWidth * 0.25, innerWidth * 0.5, innerWidth * 0.75, innerWidth - 8]) {
      for (const n of document.elementsFromPoint(x, HEIGHT + 2)) {
        if (n === el) continue;
        const fixed = findTopFixed(n);
        if (!fixed || shifted.has(fixed)) continue;
        shifted.set(fixed, [fixed.style.getPropertyValue('top'), fixed.style.getPropertyPriority('top')]);
        fixed.style.setProperty('top', `${(parseFloat(getComputedStyle(fixed).top) || 0) + HEIGHT}px`, 'important');
      }
    }
  }

  function restoreFixedHeaders() {
    for (const [n, [value, priority]] of shifted) {
      if (value) n.style.setProperty('top', value, priority);
      else n.style.removeProperty('top');
    }
    shifted.clear();
  }

  let pushed = false;
  function setPushed(on) {
    if (on === pushed) return;
    pushed = on;
    const html = document.documentElement;
    if (on) {
      html.style.setProperty('margin-top', `${HEIGHT}px`, 'important');
      html.setAttribute(PUSHED_ATTR, '');
      shiftFixedHeaders();
    } else {
      html.style.removeProperty('margin-top');
      html.removeAttribute(PUSHED_ATTR);
      restoreFixedHeaders();
    }
  }

  let scrollQueued = false;
  const onScroll = () => {
    if (!pushed || scrollQueued) return;
    scrollQueued = true;
    setTimeout(() => { scrollQueued = false; shiftFixedHeaders(); }, 250);
  };

  function effectiveMode() {
    if (!config.enabled) return 'off';
    return config.sites?.[host] ?? config.mode;
  }

  function scheduleHide() {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      if (!menu && !bar.matches(':hover') && effectiveMode() === 'reveal') bar.classList.add('away');
    }, 450);
  }

  function apply() {
    const mode = tempHidden ? 'off' : effectiveMode();
    if (document.fullscreenElement || mode === 'off') {
      setPushed(false);
      closeMenu();
      el.remove();
      shown = false;
      return;
    }
    if (!el.isConnected) document.documentElement.append(el);
    if (!shown) render();
    shown = true;
    bar.classList.toggle('glass', config.look === 'glass');
    hot.classList.toggle('hidden', mode !== 'reveal');
    bar.classList.toggle('away', mode === 'reveal');
    setPushed(mode === 'pinned');
  }

  // After the extension is updated or removed this copy loses chrome.runtime; tidy up the page then.
  const alive = () => { try { return !!chrome.runtime?.id; } catch { return false; } };
  function teardownIfOrphaned() {
    if (alive()) return false;
    setPushed(false);
    menu?.remove();
    el.remove();
    shown = false;
    config = { ...config, enabled: false };
    return true;
  }
  document.addEventListener('visibilitychange', () => { if (!document.hidden) teardownIfOrphaned(); });
  el.addEventListener('pointerenter', teardownIfOrphaned);

  hot.addEventListener('pointerenter', () => {
    clearTimeout(revealTimer);
    revealTimer = setTimeout(() => { clearTimeout(hideTimer); bar.classList.remove('away'); }, 180);
  });
  hot.addEventListener('pointerleave', () => clearTimeout(revealTimer));
  bar.addEventListener('pointerenter', () => clearTimeout(hideTimer));
  bar.addEventListener('pointerleave', () => { if (effectiveMode() === 'reveal') scheduleHide(); });

  window.addEventListener('pointerdown', (e) => { if (menu && !e.composedPath().includes(el)) closeMenu(); }, true);
  window.addEventListener('keydown', (e) => { if (e.key === 'Escape' && menu) closeMenu(); }, true);
  window.addEventListener('resize', () => { if (shown) fit(); });
  window.addEventListener('scroll', onScroll, { passive: true });
  document.addEventListener('fullscreenchange', apply);
  window.addEventListener('beforeprint', () => setPushed(false));
  window.addEventListener('afterprint', apply);
  // Single-page apps sometimes rebuild <html>'s children; put the bar back if it gets dropped.
  new MutationObserver(() => { if (shown && !el.isConnected && alive()) document.documentElement.append(el); })
    .observe(document.documentElement, { childList: true });

  // ---------- Data ----------

  async function loadTree() {
    try {
      tree = (await chrome.runtime.sendMessage({ type: 'favbar:tree' })) ?? tree;
    } catch { /* extension reloading */ }
    if (shown) render();
  }

  async function loadConfig() {
    const { settings = {} } = await chrome.storage.sync.get('settings');
    config = { enabled: true, mode: 'pinned', look: 'glass', sites: {}, ...settings.favbar };
    newTabLinks = !!settings.linksNewTab;
  }

  chrome.storage.onChanged.addListener(async (changes, area) => {
    if (area === 'sync' && changes.settings) {
      await loadConfig();
      shown = false; // re-render with new options
      apply();
    }
    if (area === 'local' && changes.favbarStamp) loadTree();
  });

  chrome.runtime.onMessage.addListener((msg) => {
    if (msg?.type === 'favbar:toggle') {
      if (effectiveMode() === 'reveal' && !tempHidden) {
        bar.classList.toggle('away');
      } else {
        tempHidden = !tempHidden;
        apply();
      }
    }
  });

  (async () => {
    await loadConfig();
    await loadTree();
    apply();
    // Late-loading headers (and sticky headers that only appear after scrolling) get shifted too.
    setTimeout(shiftFixedHeaders, 1200);
    setTimeout(shiftFixedHeaders, 3500);
  })();
})();
