"use strict";
// Axentra Excel's page. The workbook lives in Rust: every change goes to /api and the reply
// says which cells changed. This file draws the grid on a canvas and handles input.

const $ = (s, root = document) => root.querySelector(s);
const MAXR = 1048576, MAXC = 16384, DEF_W = 64, DEF_H = 20;
const NATIVE = !!(window.ipc && typeof window.ipc.postMessage === "function");

// ------------------------------------------------------------------ icons
const ICON = {
  save: "M5 3h11l3 3v15H5zM8 3v5h7V3M8 21v-7h8v7",
  undo: "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",
  redo: "m15 14 5-5-5-5M20 9H10a6 6 0 0 0 0 12h3",
  paste: "M9 4h6v3H9zM8 5H5v16h14V5h-3",
  cut: "M6 7a2.5 2.5 0 1 0 0-.01M6 17a2.5 2.5 0 1 0 0 .01M8 8l11 9M8 16l11-9",
  copy: "M8 8h12v12H8zM4 16V4h12",
  painter: "M4 4h13v5H4zM17 6.5h3v6h-8v3M12 15.5v5",
  bold: "M7 4h6a4 4 0 0 1 0 8H7zM7 12h7a4 4 0 0 1 0 8H7z",
  italic: "M10 4h8M6 20h8M14 4 10 20",
  underline: "M7 4v7a5 5 0 0 0 10 0V4M5 21h14",
  strike: "M5 12h14M16 6.5C15 5 13.6 4.5 12 4.5c-2.5 0-4 1.3-4 3.2 0 4.3 8.3 2.7 8.3 7.6 0 2-1.8 4.2-4.6 4.2-2 0-3.6-.8-4.4-2.3",
  borders: "M4 4h16v16H4zM4 12h16M12 4v16",
  fill: "M5 13 12 6l6 6-7 7zM12 6 9 3M19 15c0 1.5 1 2.5 1 3.5a1 1 0 0 1-2 0c0-1 1-2 1-3.5",
  fontColor: "m6 17 6-13 6 13M8.3 12h7.4",
  alignLeft: "M4 6h16M4 10h10M4 14h16M4 18h10",
  alignCenter: "M4 6h16M7 10h10M4 14h16M7 18h10",
  alignRight: "M4 6h16M10 10h10M4 14h16M10 18h10",
  vTop: "M4 4h16M12 20V8m-4 4 4-4 4 4",
  vMid: "M4 12h16M12 3v5m-3-2 3 3 3-3M12 21v-5m-3 2 3-3 3 3",
  vBottom: "M4 20h16M12 4v12m-4-4 4 4 4-4",
  wrap: "M4 6h16M4 12h13a3 3 0 0 1 0 6h-4m2-2-2 2 2 2M4 18h6",
  merge: "M3 5h18v14H3zM7 12h10m-3-3 3 3-3 3M10 9l-3 3 3 3",
  currency: "M12 3v18M16.5 7.5C16 6 14.4 5 12 5 9.5 5 8 6.3 8 8c0 4.5 8.5 2.5 8.5 7.5 0 1.8-1.7 3.5-4.5 3.5-2.4 0-4.1-1.1-4.6-2.8",
  percent: "M19 5 5 19M7 5a2 2 0 1 0 .01 0M17 15a2 2 0 1 0 .01 0",
  comma: "M8 15h.01M12 15c0 2-1 3.5-2.5 4.5M16 15h.01",
  decMore: "M3 17h.01M7 12a3 3 0 1 0 6 0v-1a3 3 0 1 0-6 0zM16 9h5m-2.5-2.5v5M15 17h6",
  decLess: "M3 17h.01M7 12a3 3 0 1 0 6 0v-1a3 3 0 1 0-6 0zM16 9h5M15 17h6",
  insert: "M4 4h16v16H4zM12 8v8M8 12h8",
  remove: "M4 4h16v16H4zM8 12h8",
  format: "M4 5h16M4 12h16M4 19h16M8 3v4M16 10v4M11 17v4",
  sum: "M18 5H6l6 7-6 7h12",
  fillDown: "M12 4v12m-5-5 5 5 5-5M5 20h14",
  clear: "m5 19 9-14 5 3-9 14H5zM14 21h7",
  sort: "M7 4v16m-3-3 3 3 3-3M14 6h6M14 11h4.5M14 16h3",
  sortAZ: "M7 4v16m-3-3 3 3 3-3M14 10l2.5-6 2.5 6M14.8 8h3.4M14 14h5l-5 6h5",
  sortZA: "M7 4v16m-3-3 3 3 3-3M14 4h5l-5 6h5M14 20l2.5-6 2.5 6M14.8 18h3.4",
  find: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.5 15.5 20 20",
  rowsAbove: "M4 11h16v9H4zM12 2v6m-3-3h6",
  colsLeft: "M11 4h9v16h-9zM2 12h6m-3-3v6",
  sheet: "M5 3h10l4 4v14H5zM15 3v4h4M8 12h8M8 16h8",
  fx: "M15 4c-2 0-3 1-3.5 3l-2.5 11c-.5 2-1.5 3-3.5 3M7 10h8M14 13l5 5m0-5-5 5",
  date: "M4 6h16v14H4zM4 10h16M8 3v5M16 3v5",
  clock: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2",
  freeze: "M4 4h16v16H4zM4 9h16M9 4v16",
  grid: "M4 4h16v16H4zM4 9.3h16M4 14.6h16M9.3 4v16M14.6 4v16",
  headings: "M4 4h16v16H4zM4 8h16M8 4v16",
  zoomIn: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.5 15.5 20 20M8 10.5h5M10.5 8v5",
  zoomOut: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.5 15.5 20 20M8 10.5h5",
  zoomReset: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.5 15.5 20 20M9 9l1.5-1v5",
  formulas: "M5 6h5M5 12h14M5 18h9M15 4l4 4M19 4l-4 4",
  moon: "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z",
  newDoc: "M6 3h8l4 4v14H6zM14 3v4h4M12 11v6M9 14h6",
  open: "M3 7V5h7l2 2h9v12H3zM3 9h18",
  saveAs: "M5 3h11l3 3v6M5 3v18h7M8 3v5h7V3M15 15l5 5m0-5-5 5",
  csv: "M6 3h8l4 4v14H6zM14 3v4h4M8.5 13.5c0-1 .7-1.5 1.5-1.5M8.5 13.5V15c0 1 .7 1.5 1.5 1.5",
  close: "m6 6 12 12M18 6 6 18",
  caret: "m6 9 6 6 6-6",
  hide: "M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6zM4 4l16 16",
  show: "M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
  size: "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5",
  info: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 11v6M12 7.5v.01",
  sun: "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4",
  monitor: "M3 4h18v12H3zM8 20h8M12 16v4",
  check: "m5 12.5 4.5 4.5L19 7",
};
function svg(name, cls = "") {
  return `<svg viewBox="0 0 24 24" class="${cls}" aria-hidden="true"><path d="${ICON[name] || ""}"/></svg>`;
}
function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "html") e.innerHTML = v;
    else if (k === "on") for (const [ev, fn] of Object.entries(v)) e.addEventListener(ev, fn);
    else if (k === "class") e.className = v;
    else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? "" : v);
  }
  for (const k of kids) if (k !== null && k !== undefined) e.append(k);
  return e;
}

// ------------------------------------------------------------------ server
let queue = Promise.resolve();
function post(path, body) {
  const run = () => fetch(path, { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body) }).then((r) => r.json());
  const p = queue.then(run, run);
  queue = p.catch(() => {});
  return p;
}
async function api(op, args = {}) {
  let res;
  try {
    res = await post("/api", { op, ...args });
  } catch (e) {
    toast("Axentra Excel couldn't reach its engine: " + e, true);
    return { ok: false, error: String(e) };
  }
  apply(res);
  return res;
}

// ------------------------------------------------------------------ state
const S = {
  state: { sheets: ["Sheet1"], active: 0, title: "Book1", dirty: false, lossy: [] },
  styles: [{}],
  functions: [],
  recent: [],
  sheet: null,
  cells: new Map(),
  cols: new Map(), rows: new Map(),
  colKeys: [], colPre: [], rowKeys: [], rowPre: [],
  freeze: [0, 0], merges: [], gridlines: true,
  extR: 0, extC: 0,
};
const prefs = (() => {
  const d = { zoom: 100, headings: true, theme: "system", lightCells: false, tallBar: false };
  try { Object.assign(d, JSON.parse(localStorage.getItem("axx-prefs") || "{}")); } catch {}
  // Older versions kept the window and the grid as two switches (theme + darkSheet).
  if ("darkSheet" in d) {
    if (d.theme === "dark" && d.darkSheet === false) d.lightCells = true;
    delete d.darkSheet;
  }
  if (!["system", "dark", "light"].includes(d.theme)) d.theme = "system";
  return d;
})();
function savePrefs() { try { localStorage.setItem("axx-prefs", JSON.stringify(prefs)); } catch {} }
let showFormulas = false;

const key = (r, c) => r * MAXC + c;
const cellAt = (r, c) => S.cells.get(key(r, c));
const inputOf = (a) => (a ? (a.length > 6 ? a[6] : a[2]) : "");
const styleOf = (a) => S.styles[a ? a[3] : 0] || {};
const hasValue = (a) => a && (a[2] !== "" || (a.length > 6 && a[6] !== ""));

function setCell(a) {
  const k = key(a[0], a[1]);
  if (a[2] === null) S.cells.delete(k);
  else {
    S.cells.set(k, a);
    S.extR = Math.max(S.extR, a[0] + 1);
    S.extC = Math.max(S.extC, a[1] + 1);
  }
}

function sizesFrom(list) {
  const map = new Map(list.map(([k, v]) => [k, v]));
  const keys = [...map.keys()].sort((a, b) => a - b);
  return { map, keys };
}
function rebuildSizes() {
  const pre = (keys, map, def) => { let s = 0; return keys.map((k) => (s += map.get(k) - def)); };
  S.colKeys = [...S.cols.keys()].sort((a, b) => a - b);
  S.rowKeys = [...S.rows.keys()].sort((a, b) => a - b);
  S.colPre = pre(S.colKeys, S.cols, DEF_W);
  S.rowPre = pre(S.rowKeys, S.rows, DEF_H);
}

function loadSheet(sh) {
  S.sheet = sh;
  S.cells = new Map();
  S.extR = 0; S.extC = 0;
  for (const a of sh.cells) setCell(a);
  S.extR = Math.max(S.extR, sh.extent[0]); S.extC = Math.max(S.extC, sh.extent[1]);
  S.cols = sizesFrom(sh.cols).map; S.rows = sizesFrom(sh.rows).map;
  rebuildSizes();
  S.freeze = sh.freeze; S.merges = sh.merges; S.gridlines = sh.gridlines;
  fontCache.clear();
}

function apply(res) {
  if (!res) return;
  if (res.styles) { S.styles = res.styles; fontCache.clear(); }
  const switched = res.sheet && (!S.sheet || res.sheet.index !== S.sheet.index);
  if (res.sheet) loadSheet(res.sheet);
  if (res.changes) for (const a of res.changes) setCell(a);
  if (res.state) setState(res.state);
  if (switched) restoreView();
  if (res.select) selectRect(res.select, true);
  clampSelection();
  layout();
  redraw();
  syncUi();
}

// ------------------------------------------------------------------ geometry (unzoomed px)
const Z = () => prefs.zoom / 100;
function countBefore(keys, v) { let lo = 0, hi = keys.length; while (lo < hi) { const m = (lo + hi) >> 1; if (keys[m] < v) lo = m + 1; else hi = m; } return lo; }
function colW(c) { const v = S.cols.get(c); return v === undefined ? DEF_W : v; }
function rowH(r) { const v = S.rows.get(r); return v === undefined ? DEF_H : v; }
function colX(c) { const i = countBefore(S.colKeys, c); return c * DEF_W + (i ? S.colPre[i - 1] : 0); }
function rowY(r) { const i = countBefore(S.rowKeys, r); return r * DEF_H + (i ? S.rowPre[i - 1] : 0); }
function colAt(x) { let lo = 0, hi = MAXC - 1; while (lo < hi) { const m = (lo + hi + 1) >> 1; if (colX(m) <= x) lo = m; else hi = m - 1; } return lo; }
function rowAt(y) { let lo = 0, hi = MAXR - 1; while (lo < hi) { const m = (lo + hi + 1) >> 1; if (rowY(m) <= y) lo = m; else hi = m - 1; } return lo; }

const canvas = $("#grid"), ctx = canvas.getContext("2d");
const scroller = $("#scroller"), spacer = $("#spacer"), wrap = $("#gridWrap");
const V = { W: 0, H: 0, HW: 40, HH: 22, sx: 0, sy: 0, maxR: 200, maxC: 40, fr: 0, fc: 0, frozenW: 0, frozenH: 0 };

function layout() {
  const z = Z();
  V.W = scroller.clientWidth; V.H = scroller.clientHeight;
  V.HH = prefs.headings ? Math.round(22 * z) : 0;
  V.fr = S.freeze[0]; V.fc = S.freeze[1];
  V.frozenW = colX(V.fc); V.frozenH = rowY(V.fr);
  V.sx = scroller.scrollLeft / z; V.sy = scroller.scrollTop / z;
  const lastR = rowAt(V.sy + V.H / z), lastC = colAt(V.sx + V.W / z);
  V.maxR = Math.min(MAXR, Math.max(S.extR + 60, lastR + 60, 200, sel.r2 + 30 < MAXR ? sel.r2 + 30 : 0));
  V.maxC = Math.min(MAXC, Math.max(S.extC + 26, lastC + 26, 40, sel.c2 + 10 < MAXC ? sel.c2 + 10 : 0));
  const digits = String(Math.min(V.maxR, MAXR)).length;
  V.HW = prefs.headings ? Math.round((digits * 7.5 + 18) * z) : 0;
  spacer.style.width = `${Math.ceil(V.HW + colX(V.maxC) * z)}px`;
  spacer.style.height = `${Math.ceil(V.HH + rowY(V.maxR) * z)}px`;
  const dpr = window.devicePixelRatio || 1;
  const cw = Math.round(wrap.clientWidth * dpr), ch = Math.round(wrap.clientHeight * dpr);
  if (canvas.width !== cw || canvas.height !== ch) { canvas.width = cw; canvas.height = ch; }
}

// Screen position of a column/row's leading edge (frozen panes don't scroll).
function sxOf(c) { const z = Z(); return c < V.fc ? V.HW + colX(c) * z : V.HW + (colX(c) - V.sx) * z; }
function syOf(r) { const z = Z(); return r < V.fr ? V.HH + rowY(r) * z : V.HH + (rowY(r) - V.sy) * z; }
function cellRect(r, c) { return [sxOf(c), syOf(r), colW(c) * Z(), rowH(r) * Z()]; }
function mergeAt(r, c) { for (const m of S.merges) if (r >= m[0] && r <= m[2] && c >= m[1] && c <= m[3]) return m; return null; }
function areaRect(r1, c1, r2, c2) {
  const x = sxOf(c1), y = syOf(r1);
  return [x, y, sxOf(c2) + colW(c2) * Z() - x, syOf(r2) + rowH(r2) * Z() - y];
}

function visibleMain() {
  const z = Z();
  const c0 = colAt(V.frozenW + V.sx), r0 = rowAt(V.frozenH + V.sy);
  const c1 = Math.min(MAXC - 1, colAt(V.sx + (V.W - V.HW) / z) + 1);
  const r1 = Math.min(MAXR - 1, rowAt(V.sy + (V.H - V.HH) / z) + 1);
  return { r0: Math.max(r0, V.fr), c0: Math.max(c0, V.fc), r1, c1 };
}

function hit(x, y) {
  const z = Z();
  let area = "cell";
  if (y < V.HH && x < V.HW) return { area: "corner", r: 0, c: 0 };
  if (y < V.HH) area = "col";
  else if (x < V.HW) area = "row";
  const ux = (x - V.HW) / z, uy = (y - V.HH) / z;
  const c = ux < V.frozenW ? colAt(Math.max(0, ux)) : colAt(Math.max(0, ux + V.sx));
  const r = uy < V.frozenH ? rowAt(Math.max(0, uy)) : rowAt(Math.max(0, uy + V.sy));
  return { area, r: Math.min(r, MAXR - 1), c: Math.min(c, MAXC - 1) };
}

// ------------------------------------------------------------------ colours
const THEME = {
  dark: { bg: 0x11152b, grid: 0x252c52, text: 0xe8ecff, head: 0x161b38, headText: 0x98a1d0, headOn: 0x1f3a3a, headLine: 0x2b3363, hidden: 0x0c0f22 },
  light: { bg: 0xffffff, grid: 0xe1e5ee, text: 0x1f2328, head: 0xf3f5f9, headText: 0x5b6378, headOn: 0xd9f2e6, headLine: 0xd3d9e5, hidden: 0xf7f7f7 },
};
// The native app reports the desktop's setting in window.axxSystemTheme; browsers use the media query.
const systemDark = () => (window.axxSystemTheme ? window.axxSystemTheme === "dark" : matchMedia("(prefers-color-scheme: dark)").matches);
const themeNow = () => (prefs.theme === "system" ? (systemDark() ? "dark" : "light") : prefs.theme);
const sheetDark = () => themeNow() === "dark" && !prefs.lightCells;
const sheetTheme = () => (sheetDark() ? THEME.dark : THEME.light);
const hex = (n) => "#" + (n >>> 0).toString(16).padStart(6, "0").slice(-6);
function lum(n) {
  const ch = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2];
}
function contrast(a, b) { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); }
function textColor(st) {
  const T = sheetTheme();
  const bg = st.fill ?? T.bg;
  const light = lum(bg) > 0.4;
  let c = st.color ?? (st.fill != null ? (light ? 0x1f2328 : 0xf3f5ff) : T.text);
  if (contrast(c, bg) < 2.4) c = light ? 0x1f2328 : 0xf3f5ff;
  return hex(c);
}
let accentCache = null;
const accent = () => accentCache || (accentCache = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim() || "#2ed68c");

// ------------------------------------------------------------------ fonts and text
const fontCache = new Map();
function fontOf(styleId) {
  let f = fontCache.get(styleId);
  if (f) return f;
  const st = S.styles[styleId] || {};
  const px = ((st.size || 11) * 4 / 3) * Z();
  const fam = st.font ? `"${st.font}", ` : "";
  f = `${st.i ? "italic " : ""}${st.b ? "700 " : ""}${px.toFixed(2)}px ${fam}Calibri, Carlito, "Segoe UI", "Noto Sans", sans-serif`;
  fontCache.set(styleId, f);
  return f;
}
function generalFit(v, width) {
  // General numbers shrink their decimals to fit the column, like Excel.
  let s = String(v);
  const fits = (t) => ctx.measureText(t).width <= width;
  if (fits(s)) return s;
  for (let p = 10; p >= 1; p--) {
    const t = Number(v.toPrecision(p)).toString();
    if (!/e/i.test(t) && fits(t)) return t;
  }
  for (let d = 5; d >= 0; d--) {
    const t = v.toExponential(d).replace("e+", "E+").replace("e-", "E-").replace(/E([+-])(\d)$/, "E$10$2");
    if (fits(t)) return t;
  }
  return null;
}
function wrapLines(text, width) {
  const out = [];
  for (const para of String(text).split("\n")) {
    const words = para.split(/(\s+)/);
    let line = "";
    for (const w of words) {
      const t = line + w;
      if (line && ctx.measureText(t).width > width && w.trim()) { out.push(line.trimEnd()); line = w.trimStart(); }
      else line = t;
    }
    out.push(line);
  }
  return out;
}

// ------------------------------------------------------------------ drawing
let raf = 0;
function redraw() { if (!raf) raf = requestAnimationFrame(() => { raf = 0; draw(); }); }

function draw() {
  layout();
  const dpr = window.devicePixelRatio || 1;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  const T = sheetTheme(), z = Z();
  ctx.fillStyle = hex(T.bg);
  ctx.fillRect(0, 0, wrap.clientWidth, wrap.clientHeight);
  const vm = visibleMain();
  const rowsSets = [], colsSets = [];
  if (V.fr > 0) rowsSets.push([0, V.fr - 1, V.HH, V.HH + V.frozenH * z]);
  rowsSets.push([vm.r0, vm.r1, V.HH + V.frozenH * z, V.H]);
  if (V.fc > 0) colsSets.push([0, V.fc - 1, V.HW, V.HW + V.frozenW * z]);
  colsSets.push([vm.c0, vm.c1, V.HW + V.frozenW * z, V.W]);
  for (const rs of rowsSets) for (const cs of colsSets) {
    if (rs[3] <= rs[2] || cs[3] <= cs[2]) continue;
    ctx.save();
    ctx.beginPath(); ctx.rect(cs[2], rs[2], cs[3] - cs[2], rs[3] - rs[2]); ctx.clip();
    drawCells(rs[0], rs[1], cs[0], cs[1], T);
    drawOverlays(rs, cs);
    ctx.restore();
  }
  if (prefs.headings) drawHeaders(rowsSets, colsSets, T);
  // Frozen pane dividers.
  ctx.strokeStyle = hex(T.headLine); ctx.lineWidth = 1.5;
  if (V.fr > 0) { const y = Math.round(V.HH + V.frozenH * z) + 0.5; ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(V.W, y); ctx.stroke(); }
  if (V.fc > 0) { const x = Math.round(V.HW + V.frozenW * z) + 0.5; ctx.beginPath(); ctx.moveTo(x, 0); ctx.lineTo(x, V.H); ctx.stroke(); }
  placeEditor();
}

function drawCells(r0, r1, c0, c1, T) {
  const z = Z();
  // Gridlines.
  if (S.gridlines) {
    ctx.strokeStyle = hex(T.grid); ctx.lineWidth = 1;
    ctx.beginPath();
    for (let c = c0; c <= c1 + 1; c++) { const x = Math.round(sxOf(c)) - 0.5; ctx.moveTo(x, syOf(r0)); ctx.lineTo(x, syOf(r1 + 1)); }
    for (let r = r0; r <= r1 + 1; r++) { const y = Math.round(syOf(r)) - 0.5; ctx.moveTo(sxOf(c0), y); ctx.lineTo(sxOf(c1 + 1), y); }
    ctx.stroke();
  }
  // Fills, then merged areas (which also hide the gridlines inside them).
  for (let r = r0; r <= r1; r++) {
    if (rowH(r) === 0) continue;
    for (let c = c0; c <= c1; c++) {
      const a = cellAt(r, c);
      if (!a) continue;
      const st = styleOf(a);
      if (st.fill != null) { const [x, y, w, h] = cellRect(r, c); ctx.fillStyle = hex(st.fill); ctx.fillRect(x - 1, y - 1, w + 1, h + 1); }
    }
  }
  const merges = S.merges.filter((m) => m[2] >= r0 && m[0] <= r1 && m[3] >= c0 && m[1] <= c1);
  for (const m of merges) {
    const st = styleOf(cellAt(m[0], m[1]));
    const [x, y, w, h] = areaRect(m[0], m[1], m[2], m[3]);
    ctx.fillStyle = hex(st.fill ?? T.bg);
    ctx.fillRect(x, y, w - 1, h - 1);
  }
  // Borders.
  ctx.strokeStyle = sheetDark() ? "#c9d1f0" : "#1f2328"; ctx.lineWidth = 1;
  ctx.beginPath();
  for (let r = r0; r <= r1; r++) for (let c = c0; c <= c1; c++) {
    const a = cellAt(r, c);
    if (!a || !a[3]) continue;
    const b = styleOf(a).border;
    if (!b) continue;
    const [x, y, w, h] = cellRect(r, c);
    const L = Math.round(x) - 0.5, R = Math.round(x + w) - 0.5, Tp = Math.round(y) - 0.5, B = Math.round(y + h) - 0.5;
    if (b & 1) { ctx.moveTo(L, Tp); ctx.lineTo(L, B); }
    if (b & 2) { ctx.moveTo(L, Tp); ctx.lineTo(R, Tp); }
    if (b & 4) { ctx.moveTo(R, Tp); ctx.lineTo(R, B); }
    if (b & 8) { ctx.moveTo(L, B); ctx.lineTo(R, B); }
  }
  ctx.stroke();
  // Text. Text cells left of the view may overflow into it.
  ctx.textBaseline = "alphabetic";
  for (let r = r0; r <= r1; r++) {
    if (rowH(r) === 0) continue;
    for (let c = Math.max(0, c0 - 12); c <= c1; c++) {
      const a = cellAt(r, c);
      if (!a || !hasValue(a)) continue;
      const m = mergeAt(r, c);
      if (m && (m[0] !== r || m[1] !== c)) continue;
      if (c < c0 && (a[4] !== "s" || m)) continue;
      drawText(a, r, c, m, c0, c1, T, z);
    }
  }
  // Merged areas whose top-left cell is above or left of the view.
  for (const m of merges) {
    if (m[0] >= r0 && m[1] >= Math.max(0, c0 - 12)) continue;
    const a = cellAt(m[0], m[1]);
    if (a && hasValue(a)) drawText(a, m[0], m[1], m, c0, c1, T, z);
  }
}

function drawText(a, r, c, m, c0, c1, T, z) {
  const st = styleOf(a);
  let text = showFormulas ? inputOf(a) : a[2];
  const kind = showFormulas && inputOf(a).startsWith("=") ? "s" : a[4];
  let [x, y, w, h] = m ? areaRect(m[0], m[1], m[2], m[3]) : cellRect(r, c);
  if (w <= 0 || h <= 0) return;
  ctx.font = fontOf(a[3]);
  const pad = 3 * z;
  let align = st.align || (kind === "n" ? "right" : kind === "b" || kind === "e" ? "center" : "left");
  if (showFormulas && kind === "s") align = st.align || "left";
  ctx.fillStyle = textColor(st);
  const size = (st.size || 11) * 4 / 3 * z;
  if (st.w) {
    const lines = wrapLines(text, w - pad * 2);
    const lh = size * 1.22;
    const total = lines.length * lh;
    let ty = st.valign === "top" ? y + size + 1 : st.valign === "center" ? y + (h - total) / 2 + size : y + h - total + size - 3 * z;
    ctx.save(); ctx.beginPath(); ctx.rect(x, y, w - 1, h - 1); ctx.clip();
    for (const line of lines) { drawLine(line, align, x, ty, w, pad, st, size); ty += lh; }
    ctx.restore();
    return;
  }
  if (text.includes("\n")) text = text.replace(/\n/g, " ");
  let tw = ctx.measureText(text).width;
  if (kind === "n" && tw > w - 2 * z) {
    const raw = a[5];
    const fitted = !st.fmt && typeof raw === "number" && !showFormulas ? generalFit(raw, w - 2 * z) : null;
    if (fitted) text = fitted;
    else { const hw = ctx.measureText("#").width; text = "#".repeat(Math.max(1, Math.floor((w - pad) / hw))); align = "left"; }
    tw = ctx.measureText(text).width;
  }
  // Overflow into empty neighbours for text that doesn't fit.
  let clipL = x, clipR = x + w;
  if (kind === "s" && tw > w - pad * 2 && !m) {
    const need = tw + pad * 2;
    const free = (cc) => cc >= 0 && cc < MAXC && !hasValue(cellAt(r, cc)) && !mergeAt(r, cc);
    if (align === "left" || align === "center") { let cc = c + 1; while (clipR - x < need && free(cc) && cc <= c1 + 1) { clipR += colW(cc) * z; cc++; } }
    if (align === "right" || align === "center") { let cc = c - 1; while (clipR - clipL < need && free(cc) && cc >= c0 - 1) { clipL -= colW(cc) * z; cc--; } }
  }
  const ty = st.valign === "top" ? y + size + 1 : st.valign === "center" ? y + h / 2 + size * 0.36 : y + h - 4 * z;
  ctx.save(); ctx.beginPath(); ctx.rect(clipL + 0.5, y, clipR - clipL - 1, h - 1); ctx.clip();
  drawLine(text, align, x, ty, w, pad, st, size);
  ctx.restore();
}

function drawLine(text, align, x, y, w, pad, st, size) {
  const tw = ctx.measureText(text).width;
  // Text that only just fits loses its padding rather than showing ####.
  const p = Math.max(1, Math.min(pad, (w - tw) / 2));
  let tx = x + p;
  if (align === "right") tx = x + w - p - tw;
  else if (align === "center") tx = x + (w - tw) / 2;
  ctx.fillText(text, tx, y);
  if (st.u || st.s) {
    ctx.save(); ctx.strokeStyle = ctx.fillStyle; ctx.lineWidth = Math.max(1, size / 14);
    ctx.beginPath();
    if (st.u) { ctx.moveTo(tx, y + 2); ctx.lineTo(tx + tw, y + 2); }
    if (st.s) { ctx.moveTo(tx, y - size * 0.3); ctx.lineTo(tx + tw, y - size * 0.3); }
    ctx.stroke(); ctx.restore();
  }
}

const REF_COLORS = ["#3b82f6", "#ef4444", "#a855f7", "#22c55e", "#f59e0b", "#06b6d4", "#ec4899"];
function drawOverlays() {
  const z = Z();
  const ac = accent();
  // Formula references while editing.
  if (edit && edit.sheet === S.state.active) {
    formulaRefs(editText()).forEach((ref, i) => {
      if (ref.sheet && ref.sheet.toLowerCase() !== S.state.sheets[S.state.active].toLowerCase()) return;
      const [x, y, w, h] = areaRect(ref.r1, ref.c1, ref.r2, ref.c2);
      const col = REF_COLORS[i % REF_COLORS.length];
      ctx.fillStyle = col + "22"; ctx.fillRect(x, y, w, h);
      ctx.strokeStyle = col; ctx.lineWidth = 1.5; ctx.setLineDash([]);
      ctx.strokeRect(x + 0.75, y + 0.75, w - 1.5, h - 1.5);
    });
  }
  // Selection.
  const [r1, c1, r2, c2] = selRect();
  const [x, y, w, h] = areaRect(r1, c1, Math.min(r2, V.maxR + 50), Math.min(c2, V.maxC + 30));
  const act = active();
  if (r1 !== r2 || c1 !== c2) {
    ctx.fillStyle = ac + "24"; ctx.fillRect(x, y, w, h);
    // The active cell keeps its own background, without the tint.
    const m = mergeAt(act.r, act.c);
    const [ax, ay, aw, ah] = m ? areaRect(m[0], m[1], m[2], m[3]) : cellRect(act.r, act.c);
    ctx.save(); ctx.beginPath(); ctx.rect(ax, ay, aw, ah); ctx.clip();
    ctx.fillStyle = hex(styleOf(cellAt(act.r, act.c)).fill ?? sheetTheme().bg); ctx.fillRect(ax, ay, aw, ah);
    const a = cellAt(act.r, act.c);
    if (a && hasValue(a)) drawText(a, act.r, act.c, m, act.c, act.c, sheetTheme(), z);
    ctx.restore();
  }
  ctx.strokeStyle = ac; ctx.lineWidth = 2; ctx.setLineDash([]);
  const m = r1 === r2 && c1 === c2 ? mergeAt(r1, c1) : null;
  const [bx, by, bw, bh] = m ? areaRect(m[0], m[1], m[2], m[3]) : [x, y, w, h];
  ctx.strokeRect(bx + 0.5, by + 0.5, bw - 1, bh - 1);
  if (!edit && !fillDrag) { ctx.fillStyle = ac; ctx.fillRect(bx + bw - 4, by + bh - 4, 7, 7); ctx.strokeStyle = sheetTheme() === THEME.dark ? "#11152b" : "#ffffff"; ctx.lineWidth = 1; ctx.strokeRect(bx + bw - 4.5, by + bh - 4.5, 8, 8); }
  // Fill-handle preview.
  if (fillDrag && fillDrag.dst) {
    const d = fillDrag.dst;
    const [fx, fy, fw, fh] = areaRect(d[0], d[1], d[2], d[3]);
    ctx.setLineDash([4, 3]); ctx.strokeStyle = ac; ctx.lineWidth = 1.5; ctx.strokeRect(fx + 0.5, fy + 0.5, fw - 1, fh - 1); ctx.setLineDash([]);
  }
  // Copy marquee.
  if (clip && clip.sheet === S.state.active) {
    const [qx, qy, qw, qh] = areaRect(clip.rect[0], clip.rect[1], clip.rect[2], clip.rect[3]);
    ctx.setLineDash([5, 4]); ctx.lineDashOffset = -marchOffset; ctx.strokeStyle = ac; ctx.lineWidth = 2;
    ctx.strokeRect(qx + 1, qy + 1, qw - 2, qh - 2); ctx.setLineDash([]); ctx.lineDashOffset = 0;
  }
  // Column/row resize guide.
  if (sizeDrag) {
    ctx.strokeStyle = ac; ctx.lineWidth = 1; ctx.setLineDash([3, 3]);
    ctx.beginPath();
    if (sizeDrag.axis === "cols") { ctx.moveTo(sizeDrag.pos + 0.5, 0); ctx.lineTo(sizeDrag.pos + 0.5, V.H); }
    else { ctx.moveTo(0, sizeDrag.pos + 0.5); ctx.lineTo(V.W, sizeDrag.pos + 0.5); }
    ctx.stroke(); ctx.setLineDash([]);
  }
}

function drawHeaders(rowsSets, colsSets, T) {
  const z = Z();
  const [r1, c1, r2, c2] = selRect();
  const fullRows = c1 === 0 && c2 === MAXC - 1, fullCols = r1 === 0 && r2 === MAXR - 1;
  ctx.font = `${(11.5 * z).toFixed(1)}px "Segoe UI", system-ui, sans-serif`;
  ctx.textBaseline = "middle"; ctx.textAlign = "center";
  // Column header.
  ctx.save(); ctx.beginPath(); ctx.rect(V.HW, 0, V.W - V.HW, V.HH); ctx.clip();
  ctx.fillStyle = hex(T.head); ctx.fillRect(V.HW, 0, V.W, V.HH);
  for (const cs of colsSets) {
    ctx.save(); ctx.beginPath(); ctx.rect(cs[2], 0, cs[3] - cs[2], V.HH); ctx.clip();
    for (let c = cs[0]; c <= cs[1]; c++) {
      const w = colW(c) * z; if (w <= 0) continue;
      const x = sxOf(c);
      const on = c >= c1 && c <= c2;
      if (on) { ctx.fillStyle = fullCols ? accent() + "55" : hex(T.headOn); ctx.fillRect(x, 0, w, V.HH); ctx.fillStyle = accent(); ctx.fillRect(x, V.HH - 2, w, 2); }
      ctx.fillStyle = on ? (sheetDark() ? "#ffffff" : "#0d6b42") : hex(T.headText);
      ctx.fillText(colName(c), x + w / 2, V.HH / 2 + 0.5);
      ctx.fillStyle = hex(T.headLine); ctx.fillRect(Math.round(x + w) - 1, 3, 1, V.HH - 6);
    }
    ctx.restore();
  }
  ctx.restore();
  // Row header.
  ctx.save(); ctx.beginPath(); ctx.rect(0, V.HH, V.HW, V.H - V.HH); ctx.clip();
  ctx.fillStyle = hex(T.head); ctx.fillRect(0, V.HH, V.HW, V.H);
  for (const rs of rowsSets) {
    ctx.save(); ctx.beginPath(); ctx.rect(0, rs[2], V.HW, rs[3] - rs[2]); ctx.clip();
    for (let r = rs[0]; r <= rs[1]; r++) {
      const h = rowH(r) * z; if (h <= 0) continue;
      const y = syOf(r);
      const on = r >= r1 && r <= r2;
      if (on) { ctx.fillStyle = fullRows ? accent() + "55" : hex(T.headOn); ctx.fillRect(0, y, V.HW, h); ctx.fillStyle = accent(); ctx.fillRect(V.HW - 2, y, 2, h); }
      ctx.fillStyle = on ? (sheetDark() ? "#ffffff" : "#0d6b42") : hex(T.headText);
      ctx.fillText(String(r + 1), V.HW / 2, y + h / 2 + 0.5);
      ctx.fillStyle = hex(T.headLine); ctx.fillRect(3, Math.round(y + h) - 1, V.HW - 6, 1);
    }
    ctx.restore();
  }
  ctx.restore();
  ctx.textAlign = "start";
  // Corner (select all).
  ctx.fillStyle = hex(T.head); ctx.fillRect(0, 0, V.HW, V.HH);
  ctx.fillStyle = hex(T.headText);
  ctx.beginPath(); ctx.moveTo(V.HW - 4, V.HH - 4); ctx.lineTo(V.HW - 4, V.HH - 12 * z); ctx.lineTo(V.HW - 12 * z, V.HH - 4); ctx.closePath(); ctx.fill();
  ctx.fillStyle = hex(T.headLine); ctx.fillRect(0, V.HH - 1, V.W, 1); ctx.fillRect(V.HW - 1, 0, 1, V.H);
}

function colName(c) { let s = ""; c += 1; while (c > 0) { const m = (c - 1) % 26; s = String.fromCharCode(65 + m) + s; c = Math.floor((c - 1) / 26); } return s; }
function colIndex(s) { let n = 0; for (const ch of s.toUpperCase()) { n = n * 26 + ch.charCodeAt(0) - 64; } return n - 1; }
const a1 = (r, c) => colName(c) + (r + 1);
function rectA1(r) { return r[0] === r[2] && r[1] === r[3] ? a1(r[0], r[1]) : `${a1(r[0], r[1])}:${a1(r[2], r[3])}`; }
function parseA1(text) {
  const m = /^\s*\$?([A-Za-z]{1,3})\$?(\d{1,7})(?:\s*:\s*\$?([A-Za-z]{1,3})\$?(\d{1,7}))?\s*$/.exec(text);
  if (!m) return null;
  const c1 = colIndex(m[1]), r1 = +m[2] - 1, c2 = m[3] ? colIndex(m[3]) : c1, r2 = m[4] ? +m[4] - 1 : r1;
  if ([r1, r2].some((v) => v < 0 || v >= MAXR) || [c1, c2].some((v) => v < 0 || v >= MAXC)) return null;
  return [Math.min(r1, r2), Math.min(c1, c2), Math.max(r1, r2), Math.max(c1, c2)];
}

// ------------------------------------------------------------------ selection
const sel = { ar: 0, ac: 0, fr: 0, fc: 0, cur: null, r1: 0, c1: 0, r2: 0, c2: 0 };
function selRect() { return [Math.min(sel.ar, sel.fr), Math.min(sel.ac, sel.fc), Math.max(sel.ar, sel.fr), Math.max(sel.ac, sel.fc)]; }
function active() { return sel.cur || { r: sel.ar, c: sel.ac }; }
function updateSelBounds() { const [a, b, c, d] = selRect(); sel.r1 = a; sel.c1 = b; sel.r2 = c; sel.c2 = d; }
function select(r, c, extend = false, scroll = true) {
  r = Math.max(0, Math.min(MAXR - 1, r)); c = Math.max(0, Math.min(MAXC - 1, c));
  if (extend) { sel.fr = r; sel.fc = c; } else { sel.ar = sel.fr = r; sel.ac = sel.fc = c; }
  sel.cur = null;
  updateSelBounds();
  if (scroll) ensureVisible(r, c);
  afterSelect();
}
function selectRect(rect, scroll = false) {
  sel.ar = rect[0]; sel.ac = rect[1]; sel.fr = rect[2]; sel.fc = rect[3]; sel.cur = null;
  updateSelBounds();
  if (scroll) ensureVisible(rect[0], rect[1]);
  afterSelect();
}
function clampSelection() { updateSelBounds(); }
function afterSelect() {
  redraw(); syncFormulaBar(); syncRibbon(); updateStats(); positionIdleEditor();
}
function ensureVisible(r, c) {
  const z = Z();
  layout();
  let sx = V.sx, sy = V.sy;
  if (c >= V.fc) {
    const x = colX(c), w = colW(c), view = (V.W - V.HW) / z;
    if (x - V.sx < V.frozenW) sx = x - V.frozenW;
    else if (x + w - V.sx > view) sx = x + w - view;
  }
  if (r >= V.fr) {
    const y = rowY(r), h = rowH(r), view = (V.H - V.HH) / z;
    if (y - V.sy < V.frozenH) sy = y - V.frozenH;
    else if (y + h - V.sy > view) sy = y + h - view;
  }
  if (sx !== V.sx || sy !== V.sy) {
    V.maxR = Math.max(V.maxR, r + 60); V.maxC = Math.max(V.maxC, c + 26);
    spacer.style.width = `${Math.ceil(V.HW + colX(Math.min(MAXC, V.maxC)) * z)}px`;
    spacer.style.height = `${Math.ceil(V.HH + rowY(Math.min(MAXR, V.maxR)) * z)}px`;
    scroller.scrollLeft = Math.max(0, sx * z);
    scroller.scrollTop = Math.max(0, sy * z);
  }
}
function moveBy(dr, dc, extend) {
  const base = extend ? { r: sel.fr, c: sel.fc } : active();
  let r = base.r + dr, c = base.c + dc;
  // Skip hidden rows and columns.
  while (dr && r > 0 && r < MAXR - 1 && rowH(r) === 0) r += Math.sign(dr);
  while (dc && c > 0 && c < MAXC - 1 && colW(c) === 0) c += Math.sign(dc);
  if (!extend) {
    const m = mergeAt(base.r, base.c);
    if (m && dr > 0) r = m[2] + 1; if (m && dc > 0) c = m[3] + 1;
  }
  select(r, c, extend);
}
function edgeMove(dr, dc, extend) {
  // Ctrl+arrow: to the edge of the current block of data, or to the next block.
  const base = extend ? { r: sel.fr, c: sel.fc } : active();
  let r = base.r, c = base.c;
  const filled = (rr, cc) => rr >= 0 && cc >= 0 && rr < MAXR && cc < MAXC && hasValue(cellAt(rr, cc));
  const limitR = dr > 0 ? Math.max(S.extR, r) : 0, limitC = dc > 0 ? Math.max(S.extC, c) : 0;
  const step = () => { r += dr; c += dc; };
  const inside = () => (dr > 0 ? r < limitR : dr < 0 ? r > 0 : true) && (dc > 0 ? c < limitC : dc < 0 ? c > 0 : true);
  if (filled(r, c) && filled(r + dr, c + dc)) {
    while (filled(r + dr, c + dc)) step();
  } else {
    step();
    while (inside() && !filled(r, c)) step();
    if (!filled(r, c)) { r = dr > 0 ? MAXR - 1 : dr < 0 ? 0 : r; c = dc > 0 ? MAXC - 1 : dc < 0 ? 0 : c; }
  }
  select(r, c, extend);
}

// ------------------------------------------------------------------ formula bar
const nameBox = $("#nameBox"), formula = $("#formula"), editor = $("#editor");
function syncFormulaBar() {
  const [r1, c1, r2, c2] = selRect();
  if (document.activeElement !== nameBox) {
    nameBox.value = drag && (r1 !== r2 || c1 !== c2) ? `${r2 - r1 + 1}R × ${c2 - c1 + 1}C` : a1(active().r, active().c);
  }
  if (!edit) formula.value = inputOf(cellAt(active().r, active().c));
  sizeBar();
}
function sizeBar() {
  if ($(".formulaBar").classList.contains("tall")) return;
  formula.style.height = "26px";
  const lines = formula.value.split("\n").length;
  if (lines > 1) formula.style.height = Math.min(lines * 18 + 8, 120) + "px";
}
nameBox.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    const rect = parseA1(nameBox.value);
    if (rect) { selectRect(rect, true); focusGrid(); }
    else {
      const sheetIdx = S.state.sheets.findIndex((s) => s.toLowerCase() === nameBox.value.trim().toLowerCase());
      if (sheetIdx >= 0) { switchSheet(sheetIdx); focusGrid(); }
      else toast("Type a cell or range, like B7 or A1:C20.", true);
    }
  } else if (e.key === "Escape") { e.preventDefault(); syncFormulaBar(); focusGrid(); }
});
nameBox.addEventListener("focus", () => nameBox.select());
nameBox.addEventListener("blur", () => syncFormulaBar());

// ------------------------------------------------------------------ editing
let edit = null; // { r, c, sheet, mode: "enter" | "edit", via: "cell" | "bar", point: {start,end,anchor} }
const editText = () => (edit ? (edit.via === "bar" ? formula.value : editor.value) : "");
function focusGrid() { if (document.activeElement !== editor) editor.focus({ preventScroll: true }); }

function positionIdleEditor() {
  if (edit) return;
  const a = active();
  const [x, y] = cellRect(a.r, a.c);
  editor.style.left = Math.max(0, Math.min(x, V.W - 30)) + "px";
  editor.style.top = Math.max(0, Math.min(y, V.H - 30)) + "px";
  editor.style.width = "20px"; editor.style.height = "20px";
}

function beginEdit(mode, text, via = "cell") {
  const a = active();
  const m = mergeAt(a.r, a.c);
  const r = m ? m[0] : a.r, c = m ? m[1] : a.c;
  if (m) { sel.ar = sel.fr = r; sel.ac = sel.fc = c; sel.cur = null; updateSelBounds(); }
  edit = { r, c, sheet: S.state.active, mode, via, point: null };
  if (text !== null && text !== undefined) editor.value = text;
  formula.value = editor.value;
  editor.classList.add("live");
  const st = styleOf(cellAt(r, c));
  editor.classList.toggle("wrap", !!st.w);
  editor.style.font = fontOf(cellAt(r, c) ? cellAt(r, c)[3] : 0);
  editor.style.textAlign = st.align || "left";
  const bg = st.fill ?? sheetTheme().bg;
  editor.style.setProperty("--cellbg", hex(bg));
  editor.style.setProperty("--celltext", textColor(st));
  $("#fxCancel").disabled = $("#fxEnter").disabled = false;
  setStatus(mode === "enter" ? "Enter" : "Edit");
  if (via === "cell") { focusGrid(); const n = editor.value.length; editor.setSelectionRange(n, n); }
  placeEditor();
  redraw();
}

function placeEditor() {
  if (!edit) return positionIdleEditor();
  const m = mergeAt(edit.r, edit.c);
  let [x, y, w, h] = m ? areaRect(m[0], m[1], m[2], m[3]) : cellRect(edit.r, edit.c);
  if (edit.sheet !== S.state.active) { editor.style.left = "-9999px"; return; }
  const st = styleOf(cellAt(edit.r, edit.c));
  ctx.font = fontOf(cellAt(edit.r, edit.c) ? cellAt(edit.r, edit.c)[3] : 0);
  const lines = editor.value.split("\n");
  const textW = Math.max(...lines.map((l) => ctx.measureText(l).width)) + 14;
  const width = st.w ? w : Math.min(Math.max(w + 1, textW), V.W - x - 4);
  const lh = (st.size || 11) * 4 / 3 * Z() * 1.25;
  const height = Math.max(h + 1, Math.min(lines.length * lh + 6, V.H - y - 4));
  editor.style.left = x - 1 + "px"; editor.style.top = y - 1 + "px";
  editor.style.width = Math.max(width, 24) + 2 + "px"; editor.style.height = height + 2 + "px";
  editor.style.lineHeight = lh + "px";
  placeSuggest();
}

function endEdit() {
  edit = null;
  editor.value = "";
  editor.classList.remove("live");
  $("#fxCancel").disabled = $("#fxEnter").disabled = true;
  hideSuggest();
  setStatus("Ready");
  positionIdleEditor();
  redraw();
}

async function commit(dr = 0, dc = 0, opts = {}) {
  if (!edit) return true;
  const { r, c, sheet } = edit;
  const text = editText();
  const cells = opts.all ? rectCells(selRect()).map(([rr, cc]) => [rr, cc, text]) : [[r, c, text]];
  const wasSheet = S.state.active;
  endEdit();
  if (sheet !== wasSheet) await switchSheet(sheet);
  if (dr || dc) {
    const [r1, c1, r2, c2] = selRect();
    if (r1 !== r2 || c1 !== c2) cycleInSelection(dr, dc);
    else select(r + dr, c + dc);
  }
  focusGrid();
  const res = await api("edit", { cells });
  if (!res.ok) {
    select(r, c);
    beginEdit("edit", text);
    await alertBox("Axentra Excel", res.error);
    focusGrid();
    return false;
  }
  if (text.includes("\n") && !styleOf(cellAt(r, c)).w) await api("style", { rect: [r, c, r, c], patch: { wrap: true } });
  return true;
}
function cancelEdit() { if (edit) { endEdit(); syncFormulaBar(); focusGrid(); } }
function rectCells(rect) { const out = []; if ((rect[2] - rect[0] + 1) * (rect[3] - rect[1] + 1) > 200000) return [[rect[0], rect[1]]]; for (let r = rect[0]; r <= rect[2]; r++) for (let c = rect[1]; c <= rect[3]; c++) out.push([r, c]); return out; }
function cycleInSelection(dr, dc) {
  const [r1, c1, r2, c2] = selRect();
  let { r, c } = active();
  if (dc) { c += dc; if (c > c2) { c = c1; r = r + 1 > r2 ? r1 : r + 1; } if (c < c1) { c = c2; r = r - 1 < r1 ? r2 : r - 1; } }
  if (dr) { r += dr; if (r > r2) { r = r1; c = c + 1 > c2 ? c1 : c + 1; } if (r < r1) { r = r2; c = c - 1 < c1 ? c2 : c - 1; } }
  sel.cur = { r, c };
  ensureVisible(r, c);
  afterSelect();
}

// Formula point mode: clicking or arrowing to a cell while typing a formula inserts its address.
function pointEligible() {
  if (!edit) return false;
  const t = editText();
  if (!t.startsWith("=")) return false;
  const input = edit.via === "bar" ? formula : editor;
  const caret = input.selectionStart;
  if (edit.point && caret === edit.point.end) return true;
  const before = t.slice(0, caret).replace(/\s+$/, "");
  return /[=(,+\-*/^&<>:;%]$/.test(before);
}
function insertRef(r1, c1, r2, c2, sheetName) {
  const input = edit.via === "bar" ? formula : editor;
  const t = input.value;
  const p = edit.point && input.selectionStart === edit.point.end ? edit.point : { start: input.selectionStart, end: input.selectionEnd };
  const prefix = sheetName ? quoteSheet(sheetName) + "!" : "";
  const ref = prefix + (r1 === r2 && c1 === c2 ? a1(r1, c1) : `${a1(Math.min(r1, r2), Math.min(c1, c2))}:${a1(Math.max(r1, r2), Math.max(c1, c2))}`);
  input.value = t.slice(0, p.start) + ref + t.slice(p.end);
  const end = p.start + ref.length;
  input.setSelectionRange(end, end);
  edit.point = { start: p.start, end, anchor: edit.point && edit.point.start === p.start ? edit.point.anchor : { r: r1, c: c1 }, at: { r: r2, c: c2 } };
  mirror(input);
  setStatus("Point");
}
function quoteSheet(n) { return /^[A-Za-z_][A-Za-z0-9_.]*$/.test(n) && !/^[A-Za-z]{1,3}\d+$/.test(n) ? n : `'${n.replace(/'/g, "''")}'`; }
function mirror(from) {
  if (from === editor) formula.value = editor.value; else editor.value = formula.value;
  placeEditor(); sizeBar(); updateSuggest(); redraw();
}

function formulaRefs(text) {
  if (!text.startsWith("=")) return [];
  const out = [];
  const re = /("(?:[^"]|"")*")|(?:('(?:[^']|'')+'|[A-Za-z_][\w.]*)!)?(\$?[A-Za-z]{1,3}\$?\d{1,7})(?::(\$?[A-Za-z]{1,3}\$?\d{1,7}))?(?![\w(])/g;
  let m;
  while ((m = re.exec(text))) {
    if (m[1]) continue;
    const a = parseA1(m[3].replace(/\$/g, "")), b = m[4] ? parseA1(m[4].replace(/\$/g, "")) : a;
    if (!a || !b) continue;
    const sheet = m[2] ? m[2].replace(/^'|'$/g, "").replace(/''/g, "'") : null;
    out.push({ r1: Math.min(a[0], b[0]), c1: Math.min(a[1], b[1]), r2: Math.max(a[0], b[0]), c2: Math.max(a[1], b[1]), sheet });
  }
  return out;
}

function toggleAbsolute(input) {
  const t = input.value, caret = input.selectionStart;
  const re = /(\$?)([A-Za-z]{1,3})(\$?)(\d{1,7})/g;
  let m;
  while ((m = re.exec(t))) {
    if (caret >= m.index && caret <= m.index + m[0].length) {
      const states = [["", ""], ["$", "$"], ["", "$"], ["$", ""]];
      const i = states.findIndex((s) => s[0] === m[1] && s[1] === m[3]);
      const [pc, pr] = states[(i + 1) % 4];
      const rep = pc + m[2] + pr + m[4];
      input.value = t.slice(0, m.index) + rep + t.slice(m.index + m[0].length);
      const end = m.index + rep.length;
      input.setSelectionRange(end, end);
      mirror(input);
      return;
    }
  }
}

// ------------------------------------------------------------------ function suggestions
const suggest = $("#suggest"), hint = $("#hint");
let sugg = { items: [], index: 0, token: null };
function updateSuggest() {
  if (!edit) return hideSuggest();
  const input = edit.via === "bar" ? formula : editor;
  const t = input.value, caret = input.selectionStart;
  if (!t.startsWith("=")) return hideSuggest();
  const before = t.slice(0, caret);
  const quotes = (before.match(/"/g) || []).length;
  const m = quotes % 2 === 0 ? /(?:^=|[=(,+\-*/^&<>:;%\s])([A-Za-z_][A-Za-z0-9_.]*)$/.exec(before) : null;
  const token = m ? m[1] : "";
  sugg.items = token ? S.functions.filter((f) => f[0].startsWith(token.toUpperCase())).slice(0, 12) : [];
  sugg.token = token ? { start: caret - token.length, end: caret } : null;
  sugg.index = 0;
  if (sugg.items.length && !(sugg.items.length === 1 && sugg.items[0][0] === token.toUpperCase() && t[caret] === "(")) {
    suggest.innerHTML = "";
    sugg.items.forEach((f, i) => {
      const d = el("div", { class: i === 0 ? "on" : "", role: "option" }, el("b", {}, f[0]), el("span", {}, f[2]));
      d.addEventListener("mousedown", (e) => { e.preventDefault(); sugg.index = i; acceptSuggest(); });
      suggest.append(d);
    });
    suggest.hidden = false;
  } else suggest.hidden = true;
  // Argument hint for the innermost open function.
  let depth = 0, args = 0, name = null, inStr = false;
  for (let i = before.length - 1; i >= 0; i--) {
    const ch = before[i];
    if (ch === '"') inStr = !inStr;
    if (inStr) continue;
    if (ch === ")") depth++;
    else if (ch === "(") {
      if (depth === 0) { const n = /([A-Za-z_][A-Za-z0-9_.]*)$/.exec(before.slice(0, i)); name = n ? n[1].toUpperCase() : null; break; }
      depth--;
    } else if (ch === "," && depth === 0) args++;
  }
  const fn = name && S.functions.find((f) => f[0] === name);
  if (fn && suggest.hidden) {
    const parts = fn[1] ? fn[1].split(", ") : [];
    hint.innerHTML = `${fn[0]}(` + parts.map((p, i) => (i === Math.min(args, parts.length - 1) ? `<b>${esc(p)}</b>` : esc(p))).join(", ") + ")";
    hint.hidden = false;
  } else hint.hidden = true;
  placeSuggest();
}
function placeSuggest() {
  if (!edit) return;
  const anchor = edit.via === "bar" ? formula.getBoundingClientRect() : editor.getBoundingClientRect();
  const base = wrap.getBoundingClientRect();
  const x = Math.min(anchor.left - base.left, base.width - 300), y = anchor.bottom - base.top + 2;
  for (const box of [suggest, hint]) { box.style.left = Math.max(4, x) + "px"; box.style.top = Math.max(2, y) + "px"; }
}
function hideSuggest() { suggest.hidden = true; hint.hidden = true; sugg.items = []; }
function acceptSuggest() {
  const f = sugg.items[sugg.index];
  if (!f || !sugg.token || !edit) return;
  const input = edit.via === "bar" ? formula : editor;
  const t = input.value;
  const after = t.slice(sugg.token.end);
  const add = after.startsWith("(") ? f[0] : f[0] + "(";
  input.value = t.slice(0, sugg.token.start) + add + after;
  const pos = sugg.token.start + add.length + (after.startsWith("(") ? 1 : 0);
  input.setSelectionRange(pos, pos);
  mirror(input);
}
function moveSuggest(d) {
  if (suggest.hidden) return false;
  sugg.index = (sugg.index + d + sugg.items.length) % sugg.items.length;
  [...suggest.children].forEach((c, i) => c.classList.toggle("on", i === sugg.index));
  suggest.children[sugg.index].scrollIntoView({ block: "nearest" });
  return true;
}
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));

// ------------------------------------------------------------------ keyboard
editor.addEventListener("input", () => {
  if (!edit) beginEdit("enter", null);
  edit.point = null;
  mirror(editor);
  setStatus(pointEligible() ? "Point" : edit.mode === "enter" ? "Enter" : "Edit");
});
formula.addEventListener("focus", () => {
  if (!edit) beginEdit("edit", inputOf(cellAt(active().r, active().c)), "bar");
  else if (edit.via !== "bar") { edit.via = "bar"; formula.value = editor.value; }
});
formula.addEventListener("input", () => { if (!edit) beginEdit("edit", formula.value, "bar"); edit.point = null; mirror(formula); });
formula.addEventListener("keydown", (e) => editKeys(e, formula));
formula.addEventListener("click", () => updateSuggest());
editor.addEventListener("click", () => updateSuggest());

function editKeys(e, input) {
  if (!edit) return;
  if (e.key === "ArrowDown" && moveSuggest(1)) return e.preventDefault();
  if (e.key === "ArrowUp" && moveSuggest(-1)) return e.preventDefault();
  if ((e.key === "Tab" || e.key === "Enter") && !suggest.hidden && sugg.items.length) { e.preventDefault(); return acceptSuggest(); }
  if (e.key === "Escape") { e.preventDefault(); if (!suggest.hidden) return hideSuggest(); return cancelEdit(); }
  if (e.key === "Enter" && e.altKey) { e.preventDefault(); input.setRangeText("\n", input.selectionStart, input.selectionEnd, "end"); return mirror(input); }
  if (e.key === "Enter") { e.preventDefault(); return commit(e.shiftKey ? -1 : e.ctrlKey ? 0 : 1, 0, { all: e.ctrlKey }); }
  if (e.key === "Tab") { e.preventDefault(); return commit(0, e.shiftKey ? -1 : 1); }
  if (e.key === "F4") { e.preventDefault(); return toggleAbsolute(input); }
  if (e.key === "F2") { e.preventDefault(); edit.mode = edit.mode === "enter" ? "edit" : "enter"; return setStatus(edit.mode === "enter" ? "Enter" : "Edit"); }
  const arrows = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };
  if (arrows[e.key] && edit.mode === "enter" && input === editor) {
    const [dr, dc] = arrows[e.key];
    e.preventDefault();
    if (pointEligible()) {
      const at = edit.point ? edit.point.at : { r: edit.r, c: edit.c };
      const r = Math.max(0, Math.min(MAXR - 1, at.r + dr)), c = Math.max(0, Math.min(MAXC - 1, at.c + dc));
      const anchor = e.shiftKey && edit.point ? edit.point.anchor : { r, c };
      insertRef(anchor.r, anchor.c, r, c, edit.sheet !== S.state.active ? S.state.sheets[S.state.active] : null);
      if (!e.shiftKey) edit.point.anchor = { r, c };
      ensureVisible(r, c);
      return;
    }
    return commit(dr, dc);
  }
}

editor.addEventListener("keydown", (e) => {
  if (edit) return editKeys(e, editor);
  if (e.isComposing) return;
  if (gridKeys(e)) e.preventDefault();
});

function gridKeys(e) {
  const k = e.key, ctrl = e.ctrlKey || e.metaKey, shift = e.shiftKey;
  const arrows = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };
  if (arrows[k]) { const [dr, dc] = arrows[k]; if (ctrl) edgeMove(dr, dc, shift); else moveBy(dr, dc, shift); return true; }
  if (ctrl) {
    const lower = k.toLowerCase();
    const map = {
      z: shift ? "redo" : "undo", y: "redo", c: "copy", x: "cut", v: shift ? "pasteValues" : "paste", b: "bold", i: "italic", u: "underline", 5: "strike",
      s: shift ? "saveAs" : "save", o: "open", n: "new", f: "find", h: "replace", a: "selectAll", d: "fillDown", r: "fillRight", g: "goto",
      ";": shift ? "insertTime" : "insertDate", ":": "insertTime", "`": "showFormulas", "=": "zoomIn", "+": shift ? "insertCells" : "zoomIn", "-": shift ? "zoomOut" : "deleteCells", "0": "zoomReset", 1: "formatCells",
    };
    if (k === "Home") { select(V.fr, V.fc, shift); return true; }
    if (k === "End") { select(Math.max(0, S.extR - 1), Math.max(0, S.extC - 1), shift); return true; }
    if (k === "PageDown") { switchSheet(Math.min(S.state.sheets.length - 1, S.state.active + 1)); return true; }
    if (k === "PageUp") { switchSheet(Math.max(0, S.state.active - 1)); return true; }
    if (k === " ") { selectRect([0, sel.c1, MAXR - 1, sel.c2]); return true; }
    if (k === "Enter") return false;
    const cmd = map[lower] || map[k];
    if (cmd) { run(cmd); return true; }
    return false;
  }
  if (e.altKey) {
    if (k === "=") { run("autosum"); return true; }
    if (k.toLowerCase() === "q") { $("#cmdSearch").focus(); return true; }
    return false;
  }
  if (shift && k === " ") { selectRect([sel.r1, 0, sel.r2, MAXC - 1]); return true; }
  switch (k) {
    case "Enter": { const [r1, c1, r2, c2] = selRect(); if (r1 !== r2 || c1 !== c2) cycleInSelection(shift ? -1 : 1, 0); else moveBy(shift ? -1 : 1, 0, false); return true; }
    case "Tab": { const [r1, c1, r2, c2] = selRect(); if (r1 !== r2 || c1 !== c2) cycleInSelection(0, shift ? -1 : 1); else moveBy(0, shift ? -1 : 1, false); return true; }
    case "Home": select(active().r, 0, shift); return true;
    case "PageDown": case "PageUp": { const rows = Math.max(1, Math.floor((V.H - V.HH) / Z() / DEF_H) - 1); moveBy(k === "PageDown" ? rows : -rows, 0, shift); return true; }
    case "F2": beginEdit("edit", inputOf(cellAt(active().r, active().c))); return true;
    case "Delete": run("clearContents"); return true;
    case "Backspace": beginEdit("enter", ""); return true;
    case "Escape": if (clip) { clip = null; redraw(); } if (painter) { painter = null; setStatus("Ready"); } return true;
    case "F11": if (shift) { run("addSheet"); return true; } return false;
    case "F3": if (shift) { run("insertFunction"); return true; } return false;
    case "F5": run("goto"); return true;
    case "F9": run("recalc"); return true;
    case "ContextMenu": { const [x, y] = cellRect(active().r, active().c); const b = wrap.getBoundingClientRect(); cellMenu(b.left + x + 10, b.top + y + 10); return true; }
  }
  return false;
}
document.addEventListener("keydown", (e) => {
  if (e.target === editor || e.target === formula) return;
  if (!$("#modal").hidden) return;
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.key === "Escape" && !$("#menu").hidden) { closeMenu(); e.preventDefault(); return; }
  if (e.target.closest && e.target.closest("input,textarea,select")) {
    if (ctrl && ["s", "o", "n"].includes(e.key.toLowerCase())) { e.preventDefault(); run({ s: "save", o: "open", n: "new" }[e.key.toLowerCase()]); }
    return;
  }
  if (gridKeys(e)) e.preventDefault();
});

// ------------------------------------------------------------------ mouse on the grid
let drag = null, fillDrag = null, sizeDrag = null, pointer = null, painter = null;
function localXY(e) { const b = wrap.getBoundingClientRect(); return [e.clientX - b.left, e.clientY - b.top]; }
function resizeTarget(x, y) {
  const z = Z();
  if (y < V.HH && x > V.HW) {
    const c = colAt(Math.max(0, (x - V.HW) / z + ((x - V.HW) / z < V.frozenW ? 0 : V.sx)));
    for (const cc of [c - 1, c]) { if (cc < 0) continue; const edge = sxOf(cc) + colW(cc) * z; if (Math.abs(x - edge) <= 4) return { axis: "cols", index: cc, start: sxOf(cc) }; }
  }
  if (x < V.HW && y > V.HH) {
    const r = rowAt(Math.max(0, (y - V.HH) / z + ((y - V.HH) / z < V.frozenH ? 0 : V.sy)));
    for (const rr of [r - 1, r]) { if (rr < 0) continue; const edge = syOf(rr) + rowH(rr) * z; if (Math.abs(y - edge) <= 3) return { axis: "rows", index: rr, start: syOf(rr) }; }
  }
  return null;
}
function nearFillHandle(x, y) {
  const [r1, c1, r2, c2] = selRect();
  const [bx, by, bw, bh] = areaRect(r1, c1, Math.min(r2, V.maxR), Math.min(c2, V.maxC));
  return Math.abs(x - (bx + bw)) <= 5 && Math.abs(y - (by + bh)) <= 5;
}
scroller.addEventListener("mousemove", (e) => {
  if (drag || fillDrag || sizeDrag) return;
  const [x, y] = localXY(e);
  const rt = resizeTarget(x, y);
  scroller.style.cursor = rt ? (rt.axis === "cols" ? "col-resize" : "row-resize") : nearFillHandle(x, y) && !edit ? "crosshair" : y < V.HH || x < V.HW ? "default" : "cell";
});
scroller.addEventListener("mousedown", async (e) => {
  closeMenu();
  const [x, y] = localXY(e);
  if (x > V.W || y > V.H) return; // scrollbars
  e.preventDefault();
  if (e.button === 2) {
    const h = hit(x, y);
    const [r1, c1, r2, c2] = selRect();
    const inside = h.r >= r1 && h.r <= r2 && h.c >= c1 && h.c <= c2;
    if (h.area === "col" && !(inside && r1 === 0 && r2 === MAXR - 1)) selectRect([0, h.c, MAXR - 1, h.c]);
    else if (h.area === "row" && !(inside && c1 === 0 && c2 === MAXC - 1)) selectRect([h.r, 0, h.r, MAXC - 1]);
    else if (h.area === "cell" && !inside) { if (edit) await commit(); select(h.r, h.c, false, false); }
    return h.area === "col" ? colMenu(e.clientX, e.clientY) : h.area === "row" ? rowMenu(e.clientX, e.clientY) : cellMenu(e.clientX, e.clientY);
  }
  if (e.button !== 0) return;
  const rt = resizeTarget(x, y);
  if (rt) { sizeDrag = { ...rt, pos: rt.axis === "cols" ? x : y }; return; }
  const h = hit(x, y);
  if (edit && pointEligible() && h.area === "cell") {
    pointer = { r: h.r, c: h.c };
    insertRef(h.r, h.c, h.r, h.c, edit.sheet !== S.state.active ? S.state.sheets[S.state.active] : null);
    (edit.via === "bar" ? formula : editor).focus();
    return;
  }
  if (edit) { const ok = await commit(); if (!ok) return; }
  focusGrid();
  if (!edit && nearFillHandle(x, y) && h.area === "cell") { fillDrag = { src: selRect(), dst: null }; return; }
  if (h.area === "corner") { selectRect([0, 0, MAXR - 1, MAXC - 1]); return; }
  if (h.area === "col") { if (e.shiftKey) { sel.fr = MAXR - 1; sel.fc = h.c; sel.ar = 0; updateSelBounds(); afterSelect(); } else selectRect([0, h.c, MAXR - 1, h.c]); drag = { mode: "col" }; return; }
  if (h.area === "row") { if (e.shiftKey) { sel.fr = h.r; sel.fc = MAXC - 1; sel.ac = 0; updateSelBounds(); afterSelect(); } else selectRect([h.r, 0, h.r, MAXC - 1]); drag = { mode: "row" }; return; }
  select(h.r, h.c, e.shiftKey, false);
  drag = { mode: "cell" };
});
scroller.addEventListener("dblclick", (e) => {
  const [x, y] = localXY(e);
  const rt = resizeTarget(x, y);
  if (rt) { sizeDrag = null; return autofit(rt.axis, rt.index); }
  const h = hit(x, y);
  if (h.area !== "cell") return;
  if (nearFillHandle(x, y)) return fillDownToNeighbour();
  if (!edit) beginEdit("edit", inputOf(cellAt(active().r, active().c)));
});
window.addEventListener("mousemove", (e) => {
  if (!drag && !fillDrag && !sizeDrag && !pointer) return;
  const [x, y] = localXY(e);
  autoScrollAt(x, y);
  const h = hit(Math.max(V.HW + 1, Math.min(x, V.W - 1)), Math.max(V.HH + 1, Math.min(y, V.H - 1)));
  if (sizeDrag) { sizeDrag.pos = Math.max(sizeDrag.start + 2, sizeDrag.axis === "cols" ? x : y); redraw(); return; }
  if (pointer && edit) {
    insertRef(pointer.r, pointer.c, h.r, h.c, edit.sheet !== S.state.active ? S.state.sheets[S.state.active] : null);
    return;
  }
  if (fillDrag) {
    const [r1, c1, r2, c2] = fillDrag.src;
    let dst = null;
    const down = h.r - r2, up = r1 - h.r, right = h.c - c2, left = c1 - h.c;
    const best = Math.max(down, up, right, left);
    if (best > 0) {
      if (best === down) dst = [r1, c1, h.r, c2];
      else if (best === up) dst = [h.r, c1, r2, c2];
      else if (best === right) dst = [r1, c1, r2, h.c];
      else dst = [r1, h.c, r2, c2];
    }
    fillDrag.dst = dst;
    redraw();
    return;
  }
  if (drag.mode === "col") { sel.fc = h.c; sel.fr = MAXR - 1; sel.ar = 0; }
  else if (drag.mode === "row") { sel.fr = h.r; sel.fc = MAXC - 1; sel.ac = 0; }
  else { sel.fr = h.r; sel.fc = h.c; }
  sel.cur = null;
  updateSelBounds();
  afterSelect();
});
window.addEventListener("mouseup", async () => {
  stopAutoScroll();
  if (sizeDrag) {
    const d = sizeDrag; sizeDrag = null;
    const size = Math.max(0, Math.round((d.pos - d.start) / Z()));
    const [r1, c1, r2, c2] = selRect();
    let idx = [d.index];
    if (d.axis === "cols" && r1 === 0 && r2 === MAXR - 1 && d.index >= c1 && d.index <= c2) idx = range(c1, c2);
    if (d.axis === "rows" && c1 === 0 && c2 === MAXC - 1 && d.index >= r1 && d.index <= r2) idx = range(r1, r2);
    await api("resize", { axis: d.axis, indices: idx, size });
    return;
  }
  if (pointer) { pointer = null; return; }
  if (fillDrag) {
    const f = fillDrag; fillDrag = null;
    if (f.dst) { const res = await api("fill", { src: f.src, dst: f.dst }); if (res.ok) selectRect(f.dst); }
    redraw();
    return;
  }
  if (drag) {
    drag = null;
    syncFormulaBar();
    if (painter) applyPainter();
  }
});
const range = (a, b) => Array.from({ length: Math.min(b - a + 1, 20000) }, (_, i) => a + i);
let scrollTimer = null;
function autoScrollAt(x, y) {
  const dx = x > V.W ? x - V.W : x < V.HW && (drag || fillDrag) && drag?.mode !== "row" ? x - V.HW : 0;
  const dy = y > V.H ? y - V.H : y < V.HH && (drag || fillDrag) && drag?.mode !== "col" ? y - V.HH : 0;
  if (!dx && !dy) return stopAutoScroll();
  if (scrollTimer) return;
  scrollTimer = setInterval(() => { scroller.scrollLeft += dx * 0.6; scroller.scrollTop += dy * 0.6; }, 30);
}
function stopAutoScroll() { if (scrollTimer) { clearInterval(scrollTimer); scrollTimer = null; } }
scroller.addEventListener("scroll", () => { redraw(); if (edit) placeEditor(); });
scroller.addEventListener("wheel", (e) => {
  if (e.ctrlKey) { e.preventDefault(); setZoom(prefs.zoom + (e.deltaY < 0 ? 10 : -10)); }
}, { passive: false });
new ResizeObserver(() => { layout(); redraw(); }).observe(wrap);

async function autofit(axis, index) {
  const [r1, c1, r2, c2] = selRect();
  const targets = axis === "cols" && r1 === 0 && r2 === MAXR - 1 && index >= c1 && index <= c2 ? range(c1, c2) : axis === "rows" && c1 === 0 && c2 === MAXC - 1 && index >= r1 && index <= r2 ? range(r1, r2) : [index];
  if (axis === "cols") {
    // Measure every cell in these columns at 100% zoom.
    const want = new Map(targets.map((c) => [c, 0]));
    const save = prefs.zoom; prefs.zoom = 100; fontCache.clear();
    for (const a of S.cells.values()) {
      if (!want.has(a[1]) || !hasValue(a) || mergeAt(a[0], a[1])) continue;
      ctx.font = fontOf(a[3]);
      const t = showFormulas ? inputOf(a) : a[2];
      const w = Math.max(...String(t).split("\n").map((l) => ctx.measureText(l).width)) + 10;
      want.set(a[1], Math.max(want.get(a[1]), w));
    }
    prefs.zoom = save; fontCache.clear();
    for (const [c, w] of want) await api("resize", { axis: "cols", indices: [c], size: w ? Math.ceil(Math.min(w, 900)) : null });
  } else {
    for (const r of targets) {
      let best = 0;
      for (let c = 0; c < S.extC; c++) {
        const a = cellAt(r, c); if (!a || !hasValue(a)) continue;
        const st = styleOf(a);
        const size = (st.size || 11) * 4 / 3;
        let lines = 1;
        if (st.w) { ctx.font = fontOf(a[3]).replace(/[\d.]+px/, size.toFixed(2) + "px"); lines = wrapLines(a[2], colW(c) - 6).length; }
        best = Math.max(best, lines * size * 1.22 + 6);
      }
      await api("resize", { axis: "rows", indices: [r], size: best > DEF_H + 1 ? Math.ceil(best) : null });
    }
  }
}

async function fillDownToNeighbour() {
  const [r1, c1, r2, c2] = selRect();
  let end = r2;
  for (const c of [c1 - 1, c2 + 1]) {
    if (c < 0) continue;
    let r = r2 + 1;
    while (hasValue(cellAt(r, c))) r++;
    end = Math.max(end, r - 1);
  }
  if (end > r2) { const res = await api("fill", { src: [r1, c1, r2, c2], dst: [r1, c1, end, c2] }); if (res.ok) selectRect([r1, c1, end, c2]); }
}

// ------------------------------------------------------------------ clipboard
let clip = null, marchOffset = 0;
setInterval(() => { if (clip) { marchOffset = (marchOffset + 1) % 9; redraw(); } }, 90);
function tsv(rect) {
  const [r1, c1, r2, c2] = rect;
  const er = Math.min(r2, S.extR - 1), ec = Math.min(c2, S.extC - 1);
  const rows = [];
  for (let r = r1; r <= Math.max(er, r1); r++) {
    const row = [];
    for (let c = c1; c <= Math.max(ec, c1); c++) {
      const a = cellAt(r, c);
      let t = a ? a[2] : "";
      if (/[\t\n"]/.test(t)) t = `"${t.replace(/"/g, '""')}"`;
      row.push(t);
    }
    rows.push(row.join("\t"));
  }
  return rows.join("\n") + "\n";
}
async function copy(cut) {
  const rect = selRect();
  const text = tsv(rect);
  clip = { sheet: S.state.active, rect, cut, text };
  redraw();
  await post("/clip/set", text);
  setStatus(cut ? "Select the destination and press Ctrl+V" : "Copied", !cut);
}
async function paste(mode = "all") {
  const dst = selRect();
  let text = null;
  try { text = (await post("/clip/get", {})).text; } catch {}
  if (clip && (text === null || text === undefined || text === clip.text || mode !== "all")) {
    const res = await api("paste", { src: { sheet: clip.sheet, rect: clip.rect }, dst, cut: clip.cut, mode });
    if (res.ok && clip.cut) { const h = clip.rect[2] - clip.rect[0], w = clip.rect[3] - clip.rect[1]; clip = null; selectRect([dst[0], dst[1], dst[0] + h, dst[1] + w]); }
    return;
  }
  if (text) { clip = null; await api("pasteText", { dst, text }); }
}

// ------------------------------------------------------------------ commands
const NUMBER_FORMATS = [
  ["General", ""], ["Number", "0.00"], ["Currency", '"$"#,##0.00'], ["Accounting", '_("$"* #,##0.00_);_("$"* \\(#,##0.00\\);_("$"* "-"??_);_(@_)'],
  ["Short Date", "m/d/yyyy"], ["Long Date", "dddd, mmmm d, yyyy"], ["Time", "h:mm:ss AM/PM"], ["Percentage", "0.00%"], ["Scientific", "0.00E+00"], ["Text", "@"],
];
const FONTS = ["Calibri", "Aptos", "Arial", "Cambria", "Carlito", "Consolas", "Courier New", "DejaVu Sans", "Georgia", "Liberation Sans", "Noto Sans", "Segoe UI", "Times New Roman", "Ubuntu", "Verdana"];
const SIZES = [8, 9, 10, 11, 12, 14, 16, 18, 20, 22, 24, 26, 28, 36, 48, 72];
const curStyle = () => styleOf(cellAt(active().r, active().c));
async function style(patch) { if (edit) { const ok = await commit(); if (!ok) return; } await api("style", { rect: selRect(), patch }); }
async function today(withTime) {
  const d = new Date();
  const p = (n) => String(n).padStart(2, "0");
  const text = withTime ? `${d.getHours() % 12 || 12}:${p(d.getMinutes())} ${d.getHours() < 12 ? "AM" : "PM"}` : `${d.getMonth() + 1}/${d.getDate()}/${d.getFullYear()}`;
  if (edit) { const input = edit.via === "bar" ? formula : editor; input.setRangeText(text, input.selectionStart, input.selectionEnd, "end"); return mirror(input); }
  const { r, c } = active();
  await api("edit", { cells: [[r, c, text]] });
}

const CMDS = {
  save: { label: "Save", icon: "save", key: "Ctrl+S", run: () => save() },
  saveAs: { label: "Save As…", icon: "saveAs", key: "Ctrl+Shift+S", run: () => saveAs() },
  exportCsv: { label: "Export as CSV…", icon: "csv", run: () => exportCsv() },
  open: { label: "Open…", icon: "open", key: "Ctrl+O", run: () => openFile() },
  new: { label: "New workbook", icon: "newDoc", key: "Ctrl+N", run: () => post("/spawn", {}) },
  close: { label: "Close", icon: "close", run: () => requestClose() },
  undo: { label: "Undo", icon: "undo", key: "Ctrl+Z", run: () => api("undo") },
  redo: { label: "Redo", icon: "redo", key: "Ctrl+Y", run: () => api("redo") },
  cut: { label: "Cut", icon: "cut", key: "Ctrl+X", run: () => copy(true) },
  copy: { label: "Copy", icon: "copy", key: "Ctrl+C", run: () => copy(false) },
  paste: { label: "Paste", icon: "paste", key: "Ctrl+V", run: () => paste("all") },
  pasteValues: { label: "Paste values", icon: "paste", key: "Ctrl+Shift+V", run: () => paste("values") },
  pasteFormats: { label: "Paste formatting", icon: "painter", run: () => paste("formats") },
  painter: { label: "Format Painter", icon: "painter", run: () => { painter = { ...curStyle() }; setStatus("Select cells to paint the format onto (Esc cancels)"); } },
  bold: { label: "Bold", icon: "bold", key: "Ctrl+B", run: () => style({ bold: !curStyle().b }) },
  italic: { label: "Italic", icon: "italic", key: "Ctrl+I", run: () => style({ italic: !curStyle().i }) },
  underline: { label: "Underline", icon: "underline", key: "Ctrl+U", run: () => style({ underline: !curStyle().u }) },
  strike: { label: "Strikethrough", icon: "strike", key: "Ctrl+5", run: () => style({ strike: !curStyle().s }) },
  alignLeft: { label: "Align left", icon: "alignLeft", run: () => style({ align: curStyle().align === "left" ? "" : "left" }) },
  alignCenter: { label: "Center", icon: "alignCenter", run: () => style({ align: curStyle().align === "center" ? "" : "center" }) },
  alignRight: { label: "Align right", icon: "alignRight", run: () => style({ align: curStyle().align === "right" ? "" : "right" }) },
  vTop: { label: "Top align", icon: "vTop", run: () => style({ valign: "top" }) },
  vMid: { label: "Middle align", icon: "vMid", run: () => style({ valign: "center" }) },
  vBottom: { label: "Bottom align", icon: "vBottom", run: () => style({ valign: "" }) },
  wrap: { label: "Wrap text", icon: "wrap", run: () => style({ wrap: !curStyle().w }) },
  merge: { label: "Merge & Center", icon: "merge", run: () => (isMerged() ? api("unmerge", { rect: selRect() }) : api("merge", { rect: selRect(), center: true })) },
  mergeAcross: { label: "Merge cells", icon: "merge", run: () => api("merge", { rect: selRect(), center: false }) },
  unmerge: { label: "Unmerge cells", icon: "merge", run: () => api("unmerge", { rect: selRect() }) },
  currency: { label: "Currency", icon: "currency", run: () => style({ fmt: '"$"#,##0.00' }) },
  percent: { label: "Percent style", icon: "percent", key: "Ctrl+Shift+%", run: () => style({ fmt: "0%" }) },
  comma: { label: "Comma style", icon: "comma", run: () => style({ fmt: "#,##0.00" }) },
  decMore: { label: "Increase decimal", icon: "decMore", run: () => style({ decimals: 1 }) },
  decLess: { label: "Decrease decimal", icon: "decLess", run: () => style({ decimals: -1 }) },
  customFormat: { label: "Custom number format…", icon: "format", run: () => customFormat() },
  insertRows: { label: "Insert sheet rows", icon: "rowsAbove", run: () => insertRows() },
  insertCols: { label: "Insert sheet columns", icon: "colsLeft", run: () => insertCols() },
  deleteRows: { label: "Delete sheet rows", icon: "remove", run: () => api("delete", { axis: "rows", at: sel.r1, count: sel.r2 - sel.r1 + 1 }) },
  deleteCols: { label: "Delete sheet columns", icon: "remove", run: () => api("delete", { axis: "cols", at: sel.c1, count: sel.c2 - sel.c1 + 1 }) },
  insertCells: { label: "Insert", icon: "insert", key: "Ctrl+Shift++", run: () => (fullCols() ? insertCols() : insertRows()) },
  deleteCells: { label: "Delete", icon: "remove", key: "Ctrl+-", run: () => (fullCols() ? CMDS.deleteCols.run() : CMDS.deleteRows.run()) },
  rowHeight: { label: "Row height…", icon: "size", run: () => sizeDialog("rows") },
  colWidth: { label: "Column width…", icon: "size", run: () => sizeDialog("cols") },
  autofitRows: { label: "AutoFit row height", icon: "size", run: () => autofit("rows", sel.r1) },
  autofitCols: { label: "AutoFit column width", icon: "size", run: () => autofit("cols", sel.c1) },
  hideRows: { label: "Hide rows", icon: "hide", run: () => api("resize", { axis: "rows", indices: range(sel.r1, sel.r2), size: 0 }) },
  hideCols: { label: "Hide columns", icon: "hide", run: () => api("resize", { axis: "cols", indices: range(sel.c1, sel.c2), size: 0 }) },
  unhideRows: { label: "Unhide rows", icon: "show", run: () => api("resize", { axis: "rows", indices: range(Math.max(0, sel.r1 - 1), Math.min(sel.r2 + 1, S.extR + 100)).filter((r) => rowH(r) === 0), size: null }) },
  unhideCols: { label: "Unhide columns", icon: "show", run: () => api("resize", { axis: "cols", indices: range(Math.max(0, sel.c1 - 1), Math.min(sel.c2 + 1, S.extC + 50)).filter((c) => colW(c) === 0), size: null }) },
  autosum: { label: "AutoSum", icon: "sum", key: "Alt+=", run: () => autosum("SUM") },
  fillDown: { label: "Fill down", icon: "fillDown", key: "Ctrl+D", run: () => fillDir("down") },
  fillRight: { label: "Fill right", icon: "fillDown", key: "Ctrl+R", run: () => fillDir("right") },
  clearContents: { label: "Clear contents", icon: "clear", key: "Delete", run: () => api("clear", { rect: selRect(), what: "contents" }) },
  clearFormats: { label: "Clear formats", icon: "clear", run: () => api("clear", { rect: selRect(), what: "formats" }) },
  clearAll: { label: "Clear all", icon: "clear", run: () => api("clear", { rect: selRect(), what: "all" }) },
  sortAsc: { label: "Sort A to Z", icon: "sortAZ", run: () => quickSort(false) },
  sortDesc: { label: "Sort Z to A", icon: "sortZA", run: () => quickSort(true) },
  customSort: { label: "Custom sort…", icon: "sort", run: () => sortDialog() },
  find: { label: "Find", icon: "find", key: "Ctrl+F", run: () => openFind("find") },
  replace: { label: "Replace", icon: "find", key: "Ctrl+H", run: () => openFind("replace") },
  goto: { label: "Go to…", icon: "find", key: "Ctrl+G", run: () => { nameBox.focus(); } },
  selectAll: { label: "Select all", icon: "grid", key: "Ctrl+A", run: () => selectAll() },
  addSheet: { label: "New sheet", icon: "sheet", key: "Shift+F11", run: () => api("addSheet") },
  insertFunction: { label: "Insert function…", icon: "fx", key: "Shift+F3", run: () => functionDialog() },
  insertDate: { label: "Today's date", icon: "date", key: "Ctrl+;", run: () => today(false) },
  insertTime: { label: "Current time", icon: "clock", key: "Ctrl+Shift+;", run: () => today(true) },
  showFormulas: { label: "Show formulas", icon: "formulas", key: "Ctrl+`", run: () => { showFormulas = !showFormulas; redraw(); syncRibbon(); } },
  recalc: { label: "Calculate now", icon: "fx", key: "F9", run: () => api("edit", { cells: [] }) },
  freeze: { label: "Freeze panes", icon: "freeze", run: () => { const a = active(); api("freeze", { rows: a.r, cols: a.c }); } },
  freezeRow: { label: "Freeze top row", icon: "freeze", run: () => api("freeze", { rows: 1, cols: 0 }) },
  freezeCol: { label: "Freeze first column", icon: "freeze", run: () => api("freeze", { rows: 0, cols: 1 }) },
  unfreeze: { label: "Unfreeze panes", icon: "freeze", run: () => api("freeze", { rows: 0, cols: 0 }) },
  gridlines: { label: "Gridlines", icon: "grid", run: () => api("gridlines", { on: !S.gridlines }) },
  headings: { label: "Headings", icon: "headings", run: () => { prefs.headings = !prefs.headings; savePrefs(); layout(); redraw(); syncRibbon(); } },
  themeDark: { label: "Dark", get icon() { return prefs.theme === "dark" ? "check" : "moon"; }, run: () => setTheme("dark") },
  themeLight: { label: "Light", get icon() { return prefs.theme === "light" ? "check" : "sun"; }, run: () => setTheme("light") },
  themeSystem: { label: "Use system setting", get icon() { return prefs.theme === "system" ? "check" : "monitor"; }, run: () => setTheme("system") },
  lightCells: { label: "Light cells", icon: "sun", run: () => { if (themeNow() !== "dark") return; prefs.lightCells = !prefs.lightCells; savePrefs(); applyTheme(); } },
  zoomIn: { label: "Zoom in", icon: "zoomIn", run: () => setZoom(prefs.zoom + 10) },
  zoomOut: { label: "Zoom out", icon: "zoomOut", run: () => setZoom(prefs.zoom - 10) },
  zoomReset: { label: "Zoom 100%", icon: "zoomReset", run: () => setZoom(100) },
  formatCells: { label: "Number format…", icon: "format", run: () => customFormat() },
  about: { label: "About Axentra Excel", icon: "info", run: () => alertBox("Axentra Excel", `Version ${S.version || ""}. Spreadsheets for the Axentra suite, built in Rust. Opens .xlsx, .xlsm, .csv and tab-delimited .tsv/.txt files, and saves .xlsx, .csv and tab-delimited .tsv/.txt files. Macros in .xlsm workbooks aren't kept.`) },
};
async function run(id) {
  const c = CMDS[id];
  if (!c) return;
  closeMenu();
  await c.run();
  if (!edit && document.activeElement !== nameBox && !document.activeElement?.closest?.(".findPanel, .dialog, .search")) focusGrid();
}
const isMerged = () => S.merges.some((m) => m[0] <= sel.r2 && m[2] >= sel.r1 && m[1] <= sel.c2 && m[3] >= sel.c1);
const fullCols = () => sel.r1 === 0 && sel.r2 === MAXR - 1;
async function insertRows() { await api("insert", { axis: "rows", at: sel.r1, count: Math.min(sel.r2 - sel.r1 + 1, 10000) }); }
async function insertCols() { await api("insert", { axis: "cols", at: sel.c1, count: Math.min(sel.c2 - sel.c1 + 1, 1000) }); }
function selectAll() {
  const [r1, c1, r2, c2] = selRect();
  const used = [0, 0, Math.max(0, S.extR - 1), Math.max(0, S.extC - 1)];
  if (r1 === used[0] && c1 === used[1] && r2 === used[2] && c2 === used[3]) selectRect([0, 0, MAXR - 1, MAXC - 1]);
  else selectRect(used);
}
async function fillDir(dir) {
  const [r1, c1, r2, c2] = selRect();
  if (dir === "down") { if (r1 === r2) { if (r1 === 0) return; await api("fill", { src: [r1 - 1, c1, r1 - 1, c2], dst: [r1 - 1, c1, r2, c2] }); } else await api("paste", { src: { sheet: S.state.active, rect: [r1, c1, r1, c2] }, dst: [r1 + 1, c1, r2, c2], cut: false, mode: "all" }); }
  else { if (c1 === c2) { if (c1 === 0) return; await api("fill", { src: [r1, c1 - 1, r2, c1 - 1], dst: [r1, c1 - 1, r2, c2] }); } else await api("paste", { src: { sheet: S.state.active, rect: [r1, c1, r2, c1] }, dst: [r1, c1 + 1, r2, c2], cut: false, mode: "all" }); }
  selectRect([r1, c1, r2, c2]);
}
async function autosum(func) {
  if (edit) { const ok = await commit(); if (!ok) return; }
  const res = await api("autosum", { rect: selRect(), func });
  if (res.ok && res.edit) { beginEdit("edit", res.edit); const n = res.edit.indexOf("(") + 1; if (res.edit.endsWith("()")) editor.setSelectionRange(n, n); }
}
function guessHeader(rect) {
  const [r1, c1, , c2] = rect;
  let text = 0, nums = 0;
  for (let c = c1; c <= c2; c++) { const a = cellAt(r1, c), b = cellAt(r1 + 1, c); if (a && a[4] === "s") text++; if (b && b[4] === "n") nums++; }
  return text > 0 && text >= (c2 - c1 + 1) / 2 && (nums > 0 || text === c2 - c1 + 1);
}
function currentRegion() {
  // The block of data around the active cell, like Excel's Ctrl+Shift+*.
  let { r, c } = active();
  let r1 = r, r2 = r, c1 = c, c2 = c, grew = true;
  const rowHas = (rr, a, b) => { for (let cc = a; cc <= b; cc++) if (hasValue(cellAt(rr, cc))) return true; return false; };
  const colHas = (cc, a, b) => { for (let rr = a; rr <= b; rr++) if (hasValue(cellAt(rr, cc))) return true; return false; };
  while (grew) {
    grew = false;
    if (r1 > 0 && rowHas(r1 - 1, Math.max(0, c1 - 1), c2 + 1)) { r1--; grew = true; }
    if (r2 < MAXR - 1 && rowHas(r2 + 1, Math.max(0, c1 - 1), c2 + 1)) { r2++; grew = true; }
    if (c1 > 0 && colHas(c1 - 1, Math.max(0, r1 - 1), r2 + 1)) { c1--; grew = true; }
    if (c2 < MAXC - 1 && colHas(c2 + 1, Math.max(0, r1 - 1), r2 + 1)) { c2++; grew = true; }
    if (r2 - r1 > 200000) break;
  }
  return [r1, c1, r2, c2];
}
async function quickSort(desc) {
  const [r1, c1, r2, c2] = selRect();
  const rect = r1 === r2 && c1 === c2 ? currentRegion() : [r1, c1, r2, c2];
  const res = await api("sort", { rect, col: active().c, desc, header: guessHeader(rect) });
  if (res.ok) selectRect(rect);
}

// ------------------------------------------------------------------ ribbon
const RIBBON = {
  home: [
    ["undo", "redo"], ["paste*", "cut", "copy", "painter"],
    ["@font", "@size", "bold", "italic", "underline", "strike", "@borders", "@fillColor", "@fontColor"],
    ["alignLeft", "alignCenter", "alignRight", "@valign", "wrap", "merge*"],
    ["@numfmt", "currency", "percent", "comma", "decMore", "decLess"],
    ["insert*", "delete*", "format*"], ["autosum*", "fill*", "clear*", "sort*", "find*"],
  ],
  insert: [["insertRows", "insertCols", "addSheet"], ["insertFunction", "autosum"], ["insertDate", "insertTime"]],
  formulas: [["insertFunction", "autosum*"], ["showFormulas", "recalc"]],
  data: [["sortAsc", "sortDesc", "customSort"], ["find", "replace"], ["exportCsv"]],
  view: [["freeze*"], ["gridlines", "headings", "showFormulas"], ["theme*", "lightCells"], ["zoomIn", "zoomOut", "zoomReset"]],
};
const DROPS = {
  paste: ["paste", "pasteValues", "pasteFormats"],
  merge: ["merge", "mergeAcross", "unmerge"],
  insert: ["insertRows", "insertCols", "addSheet"],
  delete: ["deleteRows", "deleteCols"],
  format: ["rowHeight", "autofitRows", "colWidth", "autofitCols", "-", "hideRows", "hideCols", "unhideRows", "unhideCols", "-", "customFormat"],
  autosum: [["Sum", "SUM"], ["Average", "AVERAGE"], ["Count numbers", "COUNT"], ["Max", "MAX"], ["Min", "MIN"]],
  fill: ["fillDown", "fillRight"],
  clear: ["clearAll", "clearFormats", "clearContents"],
  sort: ["sortAsc", "sortDesc", "customSort"],
  find: ["find", "replace", "goto"],
  freeze: ["freeze", "freezeRow", "freezeCol", "unfreeze"],
  theme: ["themeDark", "themeLight", "themeSystem"],
};
const SHOW_LABEL = new Set(["paste", "autosum", "insert", "delete", "format", "find", "sort", "freeze", "customSort", "insertFunction", "exportCsv", "insertRows", "insertCols", "addSheet", "showFormulas", "gridlines", "headings", "theme", "lightCells", "recalc", "sortAsc", "sortDesc", "replace", "insertDate", "insertTime", "fill", "clear", "merge"]);
let tab = "home";
function rbButton(id) {
  const split = id.endsWith("*");
  const name = id.replace("*", "");
  const c = CMDS[name] || { label: name[0].toUpperCase() + name.slice(1), icon: { insert: "insert", delete: "remove", format: "format", fill: "fillDown", clear: "clear", sort: "sort", find: "find", freeze: "freeze", autosum: "sum", paste: "paste", merge: "merge", theme: "moon" }[name] };
  const label = { delete: "Delete", insert: "Insert", format: "Format", fill: "Fill", clear: "Clear", sort: "Sort & Filter", find: "Find & Select", freeze: "Freeze Panes", autosum: "AutoSum", theme: "Theme" }[name] || c.label;
  const b = el("button", { class: "rb" + (split ? " split" : ""), "data-id": name, title: c.key ? `${c.label} (${c.key})` : c.label, html: svg(c.icon) + (SHOW_LABEL.has(name) ? `<span>${esc(label)}</span>` : "") + (split ? svg("caret", "caret") : "") });
  b.addEventListener("mousedown", (e) => e.preventDefault());
  b.addEventListener("click", (e) => {
    if (split && DROPS[name]) {
      const r = b.getBoundingClientRect();
      if (CMDS[name] && e.offsetX < r.width - 16) return run(name);
      const items = DROPS[name].map((x) => (x === "-" ? "-" : Array.isArray(x) ? { label: x[0], icon: "sum", run: () => autosum(x[1]) } : { label: CMDS[x].label, icon: CMDS[x].icon, key: CMDS[x].key, run: () => run(x) }));
      return showMenu(items, r.left, r.bottom + 4);
    }
    run(name);
  });
  return b;
}
function fitRibbon() {
  const rb = $("#ribbon");
  rb.classList.remove("compact");
  if (rb.scrollWidth > rb.clientWidth + 1) rb.classList.add("compact");
}
new ResizeObserver(() => fitRibbon()).observe($("#ribbon"));
function buildRibbon() {
  const rb = $("#ribbon");
  rb.innerHTML = "";
  for (const t of document.querySelectorAll(".tab")) t.classList.toggle("on", t.dataset.tab === tab);
  (RIBBON[tab] || []).forEach((group, gi) => {
    if (gi) rb.append(el("div", { class: "sep" }));
    for (const id of group) rb.append(id.startsWith("@") ? special(id.slice(1)) : rbButton(id));
  });
  syncRibbon();
  fitRibbon();
}
function special(kind) {
  if (kind === "font") {
    const s = el("select", { class: "rsel font", title: "Font", "data-id": "font" }, ...FONTS.map((f) => el("option", { value: f }, f)));
    s.addEventListener("change", () => style({ font: s.value === "Calibri" ? "" : s.value }).then(focusGrid));
    return s;
  }
  if (kind === "size") {
    const s = el("select", { class: "rsel size", title: "Font size", "data-id": "size" }, ...SIZES.map((n) => el("option", { value: n }, String(n))));
    s.addEventListener("change", () => style({ size: +s.value }).then(focusGrid));
    return s;
  }
  if (kind === "numfmt") {
    const s = el("select", { class: "rsel fmt", title: "Number format", "data-id": "numfmt" }, ...NUMBER_FORMATS.map(([n, f]) => el("option", { value: f }, n)), el("option", { value: "__custom" }, "Custom…"), el("option", { value: "__other", hidden: true }, "Custom"));
    s.addEventListener("change", () => (s.value === "__custom" ? customFormat() : style({ fmt: s.value })).then(focusGrid));
    return s;
  }
  if (kind === "borders") {
    const b = el("button", { class: "rb split", title: "Borders", html: svg("borders") + svg("caret", "caret") });
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => {
      const r = b.getBoundingClientRect();
      showMenu([["Bottom border", "bottom"], ["Top border", "top"], ["Left border", "left"], ["Right border", "right"], "-", ["All borders", "all"], ["Outside borders", "outline"], ["No border", "none"]].map((x) => (x === "-" ? "-" : { label: x[0], icon: "borders", run: () => style({ border: x[1] }) })), r.left, r.bottom + 4);
    });
    return b;
  }
  if (kind === "fillColor" || kind === "fontColor") {
    const isFill = kind === "fillColor";
    const b = el("button", { class: "rb split color", title: isFill ? "Fill color" : "Font color", html: svg(isFill ? "fill" : "fontColor") + `<span class="bar" style="background:${isFill ? "#ffd54a" : "#ef4444"}"></span>` });
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => { const r = b.getBoundingClientRect(); colorMenu(r.left, r.bottom + 4, isFill); });
    return b;
  }
  if (kind === "valign") {
    const b = el("button", { class: "rb split", title: "Vertical alignment", html: svg("vMid") + svg("caret", "caret") });
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => { const r = b.getBoundingClientRect(); showMenu(["vTop", "vMid", "vBottom"].map((x) => ({ label: CMDS[x].label, icon: CMDS[x].icon, run: () => run(x) })), r.left, r.bottom + 4); });
    return b;
  }
  return el("span");
}
function syncRibbon() {
  const st = curStyle();
  const on = { bold: st.b, italic: st.i, underline: st.u, strike: st.s, wrap: st.w, alignLeft: st.align === "left", alignCenter: st.align === "center", alignRight: st.align === "right", merge: isMerged(), showFormulas, gridlines: S.gridlines, headings: prefs.headings, lightCells: prefs.lightCells && themeNow() === "dark" };
  for (const b of document.querySelectorAll(".rb[data-id]")) b.classList.toggle("on", !!on[b.dataset.id]);
  const font = $('.rsel[data-id="font"]'); if (font && document.activeElement !== font) font.value = st.font && FONTS.includes(st.font) ? st.font : "Calibri";
  const size = $('.rsel[data-id="size"]'); if (size && document.activeElement !== size) size.value = String(st.size || 11);
  const fmt = $('.rsel[data-id="numfmt"]');
  if (fmt && document.activeElement !== fmt) { const known = NUMBER_FORMATS.find((f) => f[1] === (st.fmt || "")); fmt.value = known ? known[1] : "__other"; }
  const cells = $('.rb[data-id="lightCells"]');
  if (cells) { cells.disabled = themeNow() !== "dark"; cells.title = cells.disabled ? "Light cells (only in the dark theme)" : "Light cells: white cells in the dark theme"; }
  const theme = $('.rb[data-id="theme"]');
  if (theme) { theme.querySelector("svg").outerHTML = svg(prefs.theme === "system" ? "monitor" : themeNow() === "dark" ? "moon" : "sun"); theme.title = `Theme: ${{ system: "Use system setting", dark: "Dark", light: "Light" }[prefs.theme]}`; }
  for (const b of document.querySelectorAll('[data-cmd="undo"], .rb[data-id="undo"]')) { b.disabled = !S.state.undo; b.title = S.state.undo ? `Undo ${S.state.undo} (Ctrl+Z)` : "Undo (Ctrl+Z)"; }
  for (const b of document.querySelectorAll('[data-cmd="redo"], .rb[data-id="redo"]')) { b.disabled = !S.state.redo; b.title = S.state.redo ? `Redo ${S.state.redo} (Ctrl+Y)` : "Redo (Ctrl+Y)"; }
}
for (const t of document.querySelectorAll(".tab")) {
  t.addEventListener("mousedown", (e) => e.preventDefault());
  t.addEventListener("click", () => {
    if (t.dataset.tab === "file") { const r = t.getBoundingClientRect(); return fileMenu(r.left, r.bottom + 2); }
    tab = t.dataset.tab; buildRibbon();
  });
}
for (const b of document.querySelectorAll("[data-cmd]")) {
  b.innerHTML = svg(CMDS[b.dataset.cmd].icon);
  b.addEventListener("mousedown", (e) => e.preventDefault());
  b.addEventListener("click", () => run(b.dataset.cmd));
}

// ------------------------------------------------------------------ menus
const menu = $("#menu");
function showMenu(items, x, y) {
  menu.innerHTML = "";
  for (const it of items) {
    if (it === "-") { menu.append(el("hr")); continue; }
    if (it.header) { menu.append(el("div", { class: "mh" }, it.header)); continue; }
    if (it.node) { menu.append(it.node); continue; }
    const b = el("button", { class: "mi", role: "menuitem", disabled: it.disabled, html: (it.icon ? svg(it.icon) : '<svg viewBox="0 0 24 24"></svg>') + `<span>${esc(it.label)}</span>` + (it.key ? `<span class="k">${esc(it.key)}</span>` : "") });
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => { closeMenu(); it.run(); });
    menu.append(b);
  }
  menu.hidden = false;
  const r = menu.getBoundingClientRect();
  menu.style.left = Math.max(4, Math.min(x, innerWidth - r.width - 6)) + "px";
  menu.style.top = Math.max(4, Math.min(y, innerHeight - r.height - 6)) + "px";
}
function closeMenu() { menu.hidden = true; }
document.addEventListener("mousedown", (e) => { if (!menu.hidden && !menu.contains(e.target)) closeMenu(); }, true);
const item = (id) => ({ label: CMDS[id].label, icon: CMDS[id].icon, key: CMDS[id].key, run: () => run(id) });
function cellMenu(x, y) {
  showMenu([item("cut"), item("copy"), item("paste"), item("pasteValues"), item("pasteFormats"), "-", item("insertRows"), item("insertCols"), item("deleteRows"), item("deleteCols"), item("clearContents"), "-", item("sortAsc"), item("sortDesc"), "-", item("customFormat"), item(isMerged() ? "unmerge" : "merge")], x, y);
}
function colMenu(x, y) { showMenu([item("cut"), item("copy"), item("paste"), "-", item("insertCols"), item("deleteCols"), item("clearContents"), "-", item("colWidth"), item("autofitCols"), item("hideCols"), item("unhideCols")], x, y); }
function rowMenu(x, y) { showMenu([item("cut"), item("copy"), item("paste"), "-", item("insertRows"), item("deleteRows"), item("clearContents"), "-", item("rowHeight"), item("autofitRows"), item("hideRows"), item("unhideRows")], x, y); }
async function fileMenu(x, y) {
  const res = await post("/api", { op: "recent" }).catch(() => ({}));
  const recent = (res.recent || []).slice(0, 8).map((p) => ({ label: p.split("/").pop(), icon: "sheet", run: () => openPath(p) }));
  showMenu([item("new"), item("open"), ...(recent.length ? [{ header: "Recent" }, ...recent] : []), "-", item("save"), item("saveAs"), item("exportCsv"), "-", item("about"), item("close")], x, y);
}
const PALETTE_BASE = [0xffffff, 0x000000, 0xe7e6e6, 0x44546a, 0x4472c4, 0xed7d31, 0xa5a5a5, 0xffc000, 0x5b9bd5, 0x70ad47];
const STANDARD = [0xc00000, 0xff0000, 0xffc000, 0xffff00, 0x92d050, 0x00b050, 0x00b0f0, 0x0070c0, 0x002060, 0x7030a0];
function tint(c, t) {
  const ch = [(c >> 16) & 255, (c >> 8) & 255, c & 255].map((v) => Math.round(t >= 0 ? v + (255 - v) * t : v * (1 + t)));
  return (ch[0] << 16) | (ch[1] << 8) | ch[2];
}
function colorMenu(x, y, isFill) {
  const pal = el("div", { class: "palette" });
  const rows = [PALETTE_BASE, ...[0.8, 0.6, 0.4, -0.25, -0.5].map((t) => PALETTE_BASE.map((c) => tint(c, c === 0 && t < 0 ? 0.35 - t : t))), STANDARD];
  for (const row of rows) for (const c of row) {
    const b = el("button", { title: hex(c), style: `background:${hex(c)}` });
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.addEventListener("click", () => { closeMenu(); style(isFill ? { fill: c } : { color: c }); });
    pal.append(b);
  }
  const custom = el("input", { type: "color", value: "#2ed68c", style: "width:100%;height:26px;border:0;background:none" });
  custom.addEventListener("change", () => { closeMenu(); style(isFill ? { fill: parseInt(custom.value.slice(1), 16) } : { color: parseInt(custom.value.slice(1), 16) }); });
  showMenu([{ label: isFill ? "No fill" : "Automatic", icon: isFill ? "fill" : "fontColor", run: () => style(isFill ? { fill: null } : { color: null }) }, { node: pal }, { header: "More colors" }, { node: el("div", { style: "padding:2px 8px 6px" }, custom) }], x, y);
}

// ------------------------------------------------------------------ dialogs
const modal = $("#modal"), dialogBox = $("#dialog");
function ask({ title, body, buttons, wide }) {
  return new Promise((resolve) => {
    dialogBox.className = "dialog" + (wide ? " wide" : "");
    dialogBox.innerHTML = "";
    dialogBox.append(el("h2", {}, title));
    if (typeof body === "string") dialogBox.append(el("p", {}, body)); else if (body) dialogBox.append(body);
    const actions = el("div", { class: "actions" });
    const done = (v) => { modal.hidden = true; document.removeEventListener("keydown", keys, true); resolve(v); focusGrid(); };
    for (const b of buttons) {
      const btn = el("button", { class: "btn" + (b.primary ? " primary" : "") + (b.danger ? " danger" : "") }, b.label);
      btn.addEventListener("click", () => done(typeof b.value === "function" ? b.value() : b.value));
      actions.append(btn);
    }
    dialogBox.append(actions);
    const keys = (e) => {
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); done(buttons.find((b) => b.cancel)?.value ?? null); }
      if (e.key === "Enter" && !(e.target.tagName === "TEXTAREA") && !e.target.closest(".fnList")) { const p = buttons.find((b) => b.primary); if (p) { e.preventDefault(); e.stopPropagation(); done(typeof p.value === "function" ? p.value() : p.value); } }
    };
    document.addEventListener("keydown", keys, true);
    modal.hidden = false;
    setTimeout(() => { (dialogBox.querySelector("input,select,textarea") || dialogBox.querySelector(".btn.primary"))?.focus(); }, 0);
  });
}
const alertBox = (title, text) => ask({ title, body: text, buttons: [{ label: "OK", value: true, primary: true, cancel: true }] });
function field(label, input) { return el("div", { class: "row" }, el("label", {}, label), input); }
async function sizeDialog(axis) {
  const rows = axis === "rows";
  const cur = rows ? rowH(sel.r1) * 0.75 : Math.max(0, (colW(sel.c1) - 5) / 7);
  const input = el("input", { class: "field", type: "number", min: "0", step: rows ? "0.75" : "0.01", value: cur.toFixed(2) });
  const v = await ask({ title: rows ? "Row height" : "Column width", body: field(rows ? "Height (points)" : "Width (characters)", input), buttons: [{ label: "Cancel", value: null, cancel: true }, { label: "OK", value: () => input.value, primary: true }] });
  if (v === null || v === "" || isNaN(+v)) return;
  const size = rows ? Math.round(+v / 0.75) : Math.round(+v * 7 + 5);
  const idx = rows ? range(sel.r1, sel.r1 === 0 && sel.r2 === MAXR - 1 ? Math.max(sel.r1, S.extR) : sel.r2) : range(sel.c1, sel.c1 === 0 && sel.c2 === MAXC - 1 ? Math.max(sel.c1, S.extC) : sel.c2);
  await api("resize", { axis, indices: idx, size: Math.min(size, 2000) });
}
async function customFormat() {
  const input = el("input", { class: "field", value: curStyle().fmt || "General", spellcheck: "false" });
  const preview = el("p", { class: "muted" });
  const a = cellAt(active().r, active().c);
  const sample = a && a[4] === "n" ? a[5] : 1234.5;
  preview.textContent = "Examples: 0.00   #,##0   \"$\"#,##0.00   0%   yyyy-mm-dd   h:mm AM/PM   [Red]-0.0";
  const v = await ask({ title: "Number format", body: el("div", {}, field("Format code", input), preview, el("p", { class: "muted small" }, `Applied to the selected cells. The active cell's value is ${sample}.`)), buttons: [{ label: "Cancel", value: null, cancel: true }, { label: "Apply", value: () => input.value, primary: true }] });
  if (v !== null) await style({ fmt: v.trim().toLowerCase() === "general" ? "" : v });
}
async function sortDialog() {
  const [r1, c1, r2, c2] = selRect();
  const rect = r1 === r2 && c1 === c2 ? currentRegion() : [r1, c1, r2, Math.min(c2, Math.max(S.extC - 1, c1))];
  const header = el("input", { type: "checkbox" }); header.checked = guessHeader(rect);
  const colSel = el("select", { class: "field" });
  const fill = () => {
    colSel.innerHTML = "";
    for (let c = rect[1]; c <= Math.min(rect[3], rect[1] + 300); c++) {
      const h = header.checked && cellAt(rect[0], c) ? cellAt(rect[0], c)[2] : "";
      colSel.append(el("option", { value: c }, h ? `${h} (column ${colName(c)})` : `Column ${colName(c)}`));
    }
    colSel.value = String(Math.max(rect[1], Math.min(active().c, rect[3])));
  };
  header.addEventListener("change", fill); fill();
  const order = el("select", { class: "field" }, el("option", { value: "asc" }, "A to Z, smallest to largest"), el("option", { value: "desc" }, "Z to A, largest to smallest"));
  const body = el("div", {}, el("p", {}, `Sorting ${rectA1(rect)}.`), field("Sort by", colSel), field("Order", order), el("label", { class: "row" }, header, " My data has headers"));
  const ok = await ask({ title: "Sort", body, buttons: [{ label: "Cancel", value: false, cancel: true }, { label: "Sort", value: true, primary: true }] });
  if (!ok) return;
  const res = await api("sort", { rect, col: +colSel.value, desc: order.value === "desc", header: header.checked });
  if (res.ok) selectRect(rect);
}
async function functionDialog() {
  const q = el("input", { class: "field", placeholder: "Search for a function", spellcheck: "false" });
  const list = el("div", { class: "fnList", tabindex: "0" });
  let pick = null;
  const render = () => {
    const t = q.value.trim().toUpperCase();
    list.innerHTML = "";
    const items = S.functions.filter((f) => !t || f[0].includes(t) || f[2].toUpperCase().includes(t));
    items.forEach((f, i) => {
      const d = el("div", { class: i === 0 ? "on" : "" }, el("b", {}, `${f[0]}(${f[1]})`), el("span", {}, f[2]));
      d.addEventListener("click", () => { [...list.children].forEach((x) => x.classList.remove("on")); d.classList.add("on"); pick = f[0]; });
      d.addEventListener("dblclick", () => { pick = f[0]; dialogBox.querySelector(".btn.primary").click(); });
      list.append(d);
    });
    pick = items[0] ? items[0][0] : null;
  };
  q.addEventListener("input", render); render();
  const ok = await ask({ title: "Insert function", wide: true, body: el("div", {}, q, list), buttons: [{ label: "Cancel", value: false, cancel: true }, { label: "Insert", value: true, primary: true }] });
  if (!ok || !pick) return;
  if (edit) { const input = edit.via === "bar" ? formula : editor; input.setRangeText(pick + "(", input.selectionStart, input.selectionEnd, "end"); mirror(input); input.focus(); }
  else { beginEdit("enter", `=${pick}(`); }
}

// ------------------------------------------------------------------ find and replace
const findPanel = $("#findPanel");
let findState = { matches: [], index: -1, key: "" };
function openFind(mode) {
  findPanel.hidden = false;
  for (const b of findPanel.querySelectorAll(".findTabs [data-mode]")) b.classList.toggle("on", b.dataset.mode === mode);
  const rep = mode === "replace";
  $("#findWith").hidden = $("#findReplace").hidden = $("#findReplaceAll").hidden = !rep;
  $("#findQuery").focus(); $("#findQuery").select();
}
for (const b of findPanel.querySelectorAll(".findTabs [data-mode]")) b.addEventListener("click", () => openFind(b.dataset.mode));
$("#findClose").addEventListener("click", () => { findPanel.hidden = true; focusGrid(); });
const findArgs = () => ({ query: $("#findQuery").value, case: $("#findCase").checked, whole: $("#findWhole").checked, workbook: $("#findBook").checked, formulas: $("#findFormulas").checked });
async function findStep(dir) {
  const args = findArgs();
  if (!args.query) return;
  const k = JSON.stringify(args);
  if (k !== findState.key) {
    const res = await post("/api", { op: "find", ...args });
    findState = { matches: res.matches || [], index: -1, key: k };
  }
  const n = findState.matches.length;
  $("#findCount").textContent = n ? `${n >= 10000 ? "10,000+" : n} found` : "Nothing found";
  if (!n) return;
  // Next match after the active cell, in reading order.
  if (findState.index < 0) {
    const a = active();
    const i = findState.matches.findIndex((m) => m[0] === S.state.active && (m[1] > a.r || (m[1] === a.r && m[2] > a.c)));
    findState.index = dir > 0 ? (i < 0 ? 0 : i) : ((i < 0 ? n : i) - 1 + n) % n;
  } else findState.index = (findState.index + dir + n) % n;
  const [s, r, c] = findState.matches[findState.index];
  if (s !== S.state.active) await switchSheet(s);
  select(r, c);
  $("#findCount").textContent = `${findState.index + 1} of ${n}`;
}
$("#findNext").addEventListener("click", () => findStep(1));
$("#findPrev").addEventListener("click", () => findStep(-1));
$("#findQuery").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); findStep(e.shiftKey ? -1 : 1); } if (e.key === "Escape") { findPanel.hidden = true; focusGrid(); } });
$("#findWith").addEventListener("keydown", (e) => { if (e.key === "Escape") { findPanel.hidden = true; focusGrid(); } });
for (const id of ["findCase", "findWhole", "findBook", "findFormulas"]) $("#" + id).addEventListener("change", () => (findState.key = ""));
$("#findQuery").addEventListener("input", () => { findState.key = ""; $("#findCount").textContent = ""; });
$("#findReplace").addEventListener("click", async () => {
  const a = active();
  const args = findArgs();
  const res = await api("replace", { ...args, with: $("#findWith").value, cells: [[a.r, a.c]] });
  findState.key = "";
  if (res.ok && !res.replaced) toast("The active cell doesn't match. Use Find next first.");
  await findStep(1);
});
$("#findReplaceAll").addEventListener("click", async () => {
  const res = await api("replace", { ...findArgs(), with: $("#findWith").value });
  findState.key = "";
  if (res.ok) toast(res.replaced ? `Replaced ${res.replaced} cell${res.replaced === 1 ? "" : "s"}.` : "Nothing to replace.");
});

// ------------------------------------------------------------------ command search (Alt+Q)
const cmdSearch = $("#cmdSearch");
cmdSearch.addEventListener("input", () => {
  const t = cmdSearch.value.trim().toLowerCase();
  if (!t) return closeMenu();
  const hits = Object.entries(CMDS).filter(([, c]) => c.label.toLowerCase().includes(t)).slice(0, 10);
  const r = cmdSearch.getBoundingClientRect();
  if (hits.length) showMenu(hits.map(([id]) => ({ ...item(id), run: () => { cmdSearch.value = ""; run(id); } })), r.left, r.bottom + 4);
  else closeMenu();
});
cmdSearch.addEventListener("keydown", (e) => {
  if (e.key === "Enter") { const first = menu.querySelector(".mi"); if (first) first.click(); }
  if (e.key === "Escape") { cmdSearch.value = ""; closeMenu(); focusGrid(); }
});

// ------------------------------------------------------------------ sheets
async function switchSheet(i) {
  if (i === S.state.active || i < 0 || i >= S.state.sheets.length) return;
  rememberView();
  if (edit && !pointEligible()) { const ok = await commit(); if (!ok) return; }
  await api("sheet", { index: i });
}
const views = new Map();
function rememberView() { if (S.sheet) views.set(S.sheet.name, { sel: { ...sel }, x: scroller.scrollLeft, y: scroller.scrollTop }); }
function restoreView() {
  const v = S.sheet && views.get(S.sheet.name);
  layout();
  if (v) { Object.assign(sel, v.sel); updateSelBounds(); layout(); scroller.scrollLeft = v.x; scroller.scrollTop = v.y; }
  else { sel.ar = sel.fr = sel.ac = sel.fc = 0; sel.cur = null; updateSelBounds(); scroller.scrollLeft = scroller.scrollTop = 0; }
  afterSelect();
}
let sheetsShown = "";
function renderSheets(force = false) {
  const box = $("#sheetTabs");
  const sig = JSON.stringify([S.state.sheets, S.state.active]);
  if (!force && sig === sheetsShown) return;
  sheetsShown = sig;
  box.innerHTML = "";
  S.state.sheets.forEach((name, i) => {
    const t = el("button", { class: "sheetTab" + (i === S.state.active ? " on" : ""), role: "tab", draggable: "true", title: name }, name);
    t.addEventListener("mousedown", (e) => { if (e.button === 0) e.preventDefault(); });
    t.addEventListener("click", () => switchSheet(i).then(focusGrid));
    t.addEventListener("dblclick", () => renameSheet(i, t));
    t.addEventListener("contextmenu", (e) => { e.preventDefault(); sheetMenu(i, t, e.clientX, e.clientY); });
    t.addEventListener("dragstart", (e) => { e.dataTransfer.setData("text/x-sheet", String(i)); t.classList.add("dragging"); });
    t.addEventListener("dragend", () => t.classList.remove("dragging"));
    t.addEventListener("dragover", (e) => { if (e.dataTransfer.types.includes("text/x-sheet")) e.preventDefault(); });
    t.addEventListener("drop", (e) => { e.preventDefault(); const from = +e.dataTransfer.getData("text/x-sheet"); if (from !== i) api("moveSheet", { from, to: i }); });
    box.append(t);
  });
  box.querySelector(".on")?.scrollIntoView({ block: "nearest", inline: "nearest" });
}
function renameSheet(i, tabEl) {
  const input = el("input", { value: S.state.sheets[i], spellcheck: "false", maxlength: "31" });
  tabEl.textContent = ""; tabEl.append(input); input.focus(); input.select();
  let done = false;
  const finish = async (ok) => {
    if (done) return; done = true;
    if (ok && input.value.trim() && input.value.trim() !== S.state.sheets[i]) {
      const res = await api("renameSheet", { index: i, name: input.value.trim() });
      if (!res.ok) await alertBox("Rename sheet", res.error);
    }
    renderSheets(true); focusGrid();
  };
  input.addEventListener("keydown", (e) => { e.stopPropagation(); if (e.key === "Enter") finish(true); if (e.key === "Escape") finish(false); });
  input.addEventListener("blur", () => finish(true));
  input.addEventListener("mousedown", (e) => e.stopPropagation());
}
function sheetMenu(i, tabEl, x, y) {
  const n = S.state.sheets.length;
  showMenu([
    { label: "Insert sheet", icon: "sheet", run: () => api("addSheet") },
    { label: "Duplicate", icon: "copy", run: () => api("duplicateSheet", { index: i }) },
    { label: "Rename", icon: "format", run: () => renameSheet(i, tabEl) },
    { label: "Move left", icon: "sortZA", disabled: i === 0, run: () => api("moveSheet", { from: i, to: i - 1 }) },
    { label: "Move right", icon: "sortAZ", disabled: i === n - 1, run: () => api("moveSheet", { from: i, to: i + 1 }) },
    "-",
    { label: "Delete", icon: "remove", disabled: n <= 1, run: async () => { const ok = await ask({ title: "Delete sheet", body: `Delete “${S.state.sheets[i]}”? Formulas that refer to it will show #REF!. You can undo this.`, buttons: [{ label: "Cancel", value: false, cancel: true }, { label: "Delete", value: true, primary: true, danger: true }] }); if (ok) api("deleteSheet", { index: i }); } },
  ], x, y);
}
$("#sheetAdd").addEventListener("click", () => api("addSheet"));
$("#sheetPrev").addEventListener("click", () => switchSheet(S.state.active - 1));
$("#sheetNext").addEventListener("click", () => switchSheet(S.state.active + 1));
$("#sheetList").addEventListener("click", () => { const r = $("#sheetList").getBoundingClientRect(); showMenu(S.state.sheets.map((n, i) => ({ label: n, icon: i === S.state.active ? "show" : "sheet", run: () => switchSheet(i) })), r.left, r.top - 8 - Math.min(S.state.sheets.length, 14) * 32); });
for (const b of document.querySelectorAll(".sb, .zoomPct, #fxCancel, #fxEnter, #fxInsert, #fxExpand")) b.addEventListener("mousedown", (e) => e.preventDefault());

// ------------------------------------------------------------------ status bar and zoom
let statusTimer = null;
function setStatus(t, brief = false) {
  $("#statusMsg").textContent = t;
  clearTimeout(statusTimer);
  if (brief) statusTimer = setTimeout(() => { if (!edit && !painter) $("#statusMsg").textContent = "Ready"; }, 2500);
}
function fmtNum(n) { return Math.abs(n) >= 1e15 || (Math.abs(n) < 1e-6 && n !== 0) ? n.toExponential(4) : Number(n.toPrecision(10)).toLocaleString(undefined, { maximumFractionDigits: 10 }); }
function updateStats() {
  const [r1, c1, r2, c2] = selRect();
  const box = $("#stats");
  if (r1 === r2 && c1 === c2) { box.innerHTML = ""; return; }
  let sum = 0, nums = 0, count = 0;
  const visit = (a) => { if (!a || !hasValue(a)) return; count++; if (a[4] === "n") { nums++; sum += a[5]; } };
  if ((r2 - r1 + 1) * (c2 - c1 + 1) <= 100000) { for (let r = r1; r <= Math.min(r2, S.extR); r++) for (let c = c1; c <= Math.min(c2, S.extC); c++) visit(cellAt(r, c)); }
  else for (const a of S.cells.values()) if (a[0] >= r1 && a[0] <= r2 && a[1] >= c1 && a[1] <= c2) visit(a);
  box.innerHTML = nums ? `<span>Average: <b>${fmtNum(sum / nums)}</b></span><span>Count: <b>${count}</b></span><span>Sum: <b>${fmtNum(sum)}</b></span>` : count ? `<span>Count: <b>${count}</b></span>` : "";
}
function setZoom(z) {
  const before = Z();
  prefs.zoom = Math.max(50, Math.min(200, Math.round(z / 10) * 10));
  savePrefs();
  const k = Z() / before;
  fontCache.clear();
  $("#zoomRange").value = prefs.zoom; $("#zoomPct").textContent = prefs.zoom + "%";
  layout();
  scroller.scrollLeft *= k; scroller.scrollTop *= k;
  redraw();
}
$("#zoomRange").addEventListener("input", () => setZoom(+$("#zoomRange").value));
$("#zoomIn").addEventListener("click", () => setZoom(prefs.zoom + 10));
$("#zoomOut").addEventListener("click", () => setZoom(prefs.zoom - 10));
$("#zoomPct").addEventListener("click", () => setZoom(100));
$("#fxCancel").addEventListener("click", () => cancelEdit());
$("#fxEnter").addEventListener("click", () => commit(0, 0));
$("#fxInsert").addEventListener("click", () => run("insertFunction"));
$("#fxExpand").addEventListener("click", () => {
  prefs.tallBar = !$(".formulaBar").classList.contains("tall"); savePrefs();
  applyBar();
});
function applyBar() {
  $(".formulaBar").classList.toggle("tall", !!prefs.tallBar);
  $("#fxExpandIcon").setAttribute("d", prefs.tallBar ? "m4 10 4-4 4 4" : "m4 6 4 4 4-4");
  formula.style.height = ""; sizeBar(); layout(); redraw();
}
function applyTheme() {
  document.documentElement.dataset.theme = themeNow();
  accentCache = null; fontCache.clear();
  if (edit) {
    // Recolour an open cell editor for the new sheet colours.
    const st = styleOf(cellAt(edit.r, edit.c));
    editor.style.setProperty("--cellbg", hex(st.fill ?? sheetTheme().bg));
    editor.style.setProperty("--celltext", textColor(st));
  }
  redraw(); syncRibbon();
}
function setTheme(theme) { prefs.theme = theme; savePrefs(); applyTheme(); }
// "Use system setting" follows the desktop while Axentra Excel is open.
window.axxSystemThemeChanged = (theme) => { window.axxSystemTheme = theme; if (prefs.theme === "system") applyTheme(); };
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { if (prefs.theme === "system" && !window.axxSystemTheme) applyTheme(); });

// ------------------------------------------------------------------ painter
async function applyPainter() {
  const p = painter; painter = null; setStatus("Ready");
  const patch = { bold: !!p.b, italic: !!p.i, underline: !!p.u, strike: !!p.s, wrap: !!p.w, size: p.size || 11, color: p.color ?? null, fill: p.fill ?? null, align: p.align || "", valign: p.valign || "", fmt: p.fmt || "", font: p.font || "", borderBits: p.border || 0 };
  await api("style", { rect: selRect(), patch });
}

// ------------------------------------------------------------------ files
function syncUi() {
  const st = S.state;
  $("#docName").textContent = st.title;
  $("#docDirty").hidden = !st.dirty;
  $("#docSaved").textContent = st.path ? (st.dirty ? "" : "Saved") : "";
  $("#doc").title = st.path || "Not saved yet";
  document.title = `${st.title} - Axentra Excel`;
  renderSheets();
  syncRibbon();
}
function setState(st) { S.state = st; }
async function openPath(path) {
  if (S.state.pristine) {
    const res = await api("open", { path });
    if (!res.ok) return alertBox("Couldn't open", res.error);
    views.clear(); restoreView();
    if (S.state.lossy && S.state.lossy.length) toast(`Opened. This file has ${listText(S.state.lossy)}, which Axentra Excel shows without them and can't save yet.`);
  } else await post("/spawn", { path });
}
async function openFile() {
  const res = await post("/dialog/open", {});
  if (res.path) await openPath(res.path);
}
const listText = (l) => (l.length <= 1 ? l.join("") : l.slice(0, -1).join(", ") + " and " + l[l.length - 1]);
async function save() {
  if (edit) { const ok = await commit(); if (!ok) return false; }
  if (!S.state.path || /\.xlsm$/i.test(S.state.path)) return saveAs();
  let res = await api("save", {});
  if (res.ok && res.confirm) {
    const choice = await ask({
      title: "Keep the original?",
      body: el("div", {}, el("p", {}, `This workbook has ${listText(res.confirm)}. Axentra Excel can't keep ${res.confirm.length > 1 ? "these" : "this"} yet, so saving over the original would remove ${res.confirm.length > 1 ? "them" : "it"}.`), el("p", {}, "Save a copy to keep the original file as it is.")),
      buttons: [{ label: "Cancel", value: null, cancel: true }, { label: "Replace anyway", value: "force", danger: true }, { label: "Save a copy…", value: "copy", primary: true }],
    });
    if (choice === "copy") return saveAs();
    if (choice !== "force") return false;
    res = await api("save", { force: true });
  }
  if (!res.ok) { await alertBox("Couldn't save", res.error); return false; }
  if (res.notice) toast(res.notice);
  return true;
}
async function saveAs(kind = "xlsx") {
  if (edit) { const ok = await commit(); if (!ok) return false; }
  const pick = await post("/dialog/save", { kind });
  if (!pick.path) return false;
  const res = await api("save", { path: pick.path });
  if (res.ok && res.confirm) { const again = await api("save", { path: pick.path, force: true }); if (!again.ok) { await alertBox("Couldn't save", again.error); return false; } return true; }
  if (!res.ok) { await alertBox("Couldn't save", res.error); return false; }
  if (res.notice) toast(res.notice);
  return true;
}
async function exportCsv() {
  if (S.state.sheets.length > 1) {
    const ok = await ask({ title: "Export as CSV", body: `CSV files hold one sheet. Only “${S.state.sheets[S.state.active]}” will be saved, without formatting or formulas.`, buttons: [{ label: "Cancel", value: false, cancel: true }, { label: "Continue", value: true, primary: true }] });
    if (!ok) return;
  }
  await saveAs("csv");
}
async function requestClose() {
  if (S.state.dirty) {
    const choice = await ask({ title: "Axentra Excel", body: `Do you want to save changes to “${S.state.title}”?`, buttons: [{ label: "Cancel", value: "cancel", cancel: true }, { label: "Don't save", value: "discard" }, { label: "Save", value: "save", primary: true }] });
    if (choice === "cancel" || choice === null) return;
    if (choice === "save" && !(await save())) return;
  }
  if (NATIVE) window.ipc.postMessage(JSON.stringify({ action: "quit" }));
}
window.axxRequestClose = () => requestClose();
window.axxDropped = async (paths) => {
  const files = paths.filter((p) => /\.(xlsx|xlsm|csv|tsv|txt)$/i.test(p));
  if (!files.length) return toast("Drop .xlsx, .xlsm, .csv, .tsv or .txt files to open them.", true);
  await openPath(files[0]);
  for (const p of files.slice(1)) await post("/spawn", { path: p });
};

let toastTimer = null;
function toast(text, bad = false) {
  const t = $("#toast");
  t.textContent = text; t.classList.toggle("bad", bad); t.hidden = false;
  clearTimeout(toastTimer); toastTimer = setTimeout(() => (t.hidden = true), bad ? 6000 : 4200);
}

// ------------------------------------------------------------------ window chrome
if (NATIVE) {
  const sendWindow = (action, fields = {}) => window.ipc.postMessage(JSON.stringify({ action, ...fields }));
  document.documentElement.classList.add("nativeWindow");
  $("#windowControls").hidden = false;
  $("#windowMinimize").addEventListener("click", () => sendWindow("minimize"));
  $("#windowMaximize").addEventListener("click", () => sendWindow("toggleMaximize"));
  $("#windowClose").addEventListener("click", () => requestClose());
  window.axxWindowState = ({ maximized }) => {
    document.documentElement.classList.toggle("maximized", maximized);
    $("#windowMaximize").title = maximized ? "Restore" : "Maximize";
    $("#windowMaximizeIcon").setAttribute("d", maximized ? "M5 3V1h10v10h-2M1 5h10v10H1z" : "M3 3h10v10H3z");
  };
  const interactive = (e) => e.target.closest("button,input,select,textarea,a,label");
  let press = null;
  $("#titlebar").addEventListener("mousedown", (e) => { if (e.button !== 0 || interactive(e)) return; e.preventDefault(); press = { x: e.screenX, y: e.screenY }; });
  document.addEventListener("mousemove", (e) => {
    if (!press) return;
    if (!(e.buttons & 1)) { press = null; return; }
    if (Math.hypot(e.screenX - press.x, e.screenY - press.y) < 4) return;
    press = null; sendWindow("drag");
  });
  document.addEventListener("mouseup", () => { press = null; });
  $("#titlebar").addEventListener("dblclick", (e) => { if (!interactive(e)) sendWindow("toggleMaximize"); });
  for (const edge of ["n", "ne", "e", "se", "s", "sw", "w", "nw"]) {
    const h = el("div", { class: `resizeEdge resize-${edge}`, "aria-hidden": "true" });
    h.addEventListener("mousedown", (e) => { if (e.button === 0) { e.preventDefault(); sendWindow("resize", { edge }); } });
    document.body.append(h);
  }
  sendWindow("state");
}
window.addEventListener("beforeunload", (e) => { if (!NATIVE && S.state.dirty) { e.preventDefault(); e.returnValue = ""; } });
document.addEventListener("contextmenu", (e) => { if (!e.target.closest("input,textarea")) e.preventDefault(); });

// ------------------------------------------------------------------ start
(async () => {
  savePrefs();
  applyTheme();
  $("#zoomRange").value = prefs.zoom; $("#zoomPct").textContent = prefs.zoom + "%";
  applyBar();
  buildRibbon();
  const res = await post("/api", { op: "init" });
  S.functions = res.functions || []; S.recent = res.recent || []; S.version = res.version;
  apply(res);
  restoreView();
  focusGrid();
  if (window.axxStartupError) { const b = $("#banner"); b.textContent = window.axxStartupError; b.hidden = false; setTimeout(() => (b.hidden = true), 9000); }
  else if (S.state.lossy && S.state.lossy.length) toast(`This file has ${listText(S.state.lossy)}. Axentra Excel shows everything else and will ask before saving over the original.`);
})();
