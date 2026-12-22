// Axentra Terminal page: tabs, panes, profiles, the command palette and the window chrome.
// Rust owns the ptys (/pty/read long polls, /pty/write), settings.json and the clipboard.
"use strict";

const NATIVE = !!(window.ipc && typeof window.ipc.postMessage === "function");
const D = window.AXT_DATA;
const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];

function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === "class") e.className = v;
    else if (k === "html") e.innerHTML = v;
    else if (k === "style" && typeof v === "object") Object.assign(e.style, v);
    else if (k.startsWith("on") && typeof v === "function") e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? "" : v);
  }
  for (const k of kids.flat()) if (k != null && k !== false) e.append(k instanceof Node ? k : document.createTextNode(String(k)));
  return e;
}

async function api(cmd, args = {}) {
  try {
    const r = await fetch("/api", { method: "POST", body: JSON.stringify({ cmd, ...args }) });
    return await r.json();
  } catch (e) {
    return { ok: false, error: String(e) };
  }
}

const sendWindow = (action, fields = {}) => NATIVE && window.ipc.postMessage(JSON.stringify({ action, ...fields }));
const clone = (v) => JSON.parse(JSON.stringify(v ?? null));
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

// ------------------------------------------------------------------ state and settings
const state = {
  settings: null,
  settingsError: null,
  settingsPath: "",
  mtime: "0",
  detected: [],
  fonts: [],
  startup: {},
  home: "",
  version: "",
  systemDark: true,
  defaultTerminal: null,
  blur: null,
  tabs: [],
  active: null,
  focusMode: false,
  onTop: false,
  focused: true,
  maximized: false,
  fullscreen: false,
};

const G = (key) => state.settings?.[key] ?? D.GLOBAL_DEFAULTS[key];

function getPath(obj, path) {
  return path.split(".").reduce((o, k) => (o == null ? undefined : o[k]), obj);
}
function setPath(obj, path, value) {
  const keys = path.split(".");
  let o = obj;
  for (const k of keys.slice(0, -1)) o = o[k] && typeof o[k] === "object" ? o[k] : (o[k] = {});
  if (value === undefined) delete o[keys.at(-1)];
  else o[keys.at(-1)] = value;
}

function deepMerge(...objs) {
  const out = {};
  for (const o of objs) {
    if (!o) continue;
    for (const [k, v] of Object.entries(o)) {
      if (v && typeof v === "object" && !Array.isArray(v) && out[k] && typeof out[k] === "object") out[k] = deepMerge(out[k], v);
      else if (v !== undefined && v !== null) out[k] = clone(v);
    }
  }
  return out;
}

/// Brings settings up to date with what's installed: generated profiles are added once (and kept
/// when the user edits or hides them), and a default profile is chosen. Returns true if changed.
function normalizeSettings(s, detected) {
  let changed = false;
  if (!s.profiles || typeof s.profiles !== "object") (s.profiles = {}), (changed = true);
  if (Array.isArray(s.profiles)) (s.profiles = { defaults: {}, list: s.profiles }), (changed = true);
  if (!s.profiles.defaults) (s.profiles.defaults = {}), (changed = true);
  if (!Array.isArray(s.profiles.list)) (s.profiles.list = []), (changed = true);
  if (!Array.isArray(s.schemes)) (s.schemes = []), (changed = true);
  if (!Array.isArray(s.actions)) (s.actions = []), (changed = true);
  const known = new Set(s.profiles.list.map((p) => p.id));
  for (const d of detected) {
    if (known.has(d.id)) continue;
    const { login, ...p } = d;
    s.profiles.list.push(p);
    changed = true;
  }
  for (const p of s.profiles.list) {
    if (!p.id) (p.id = "user." + Math.random().toString(36).slice(2, 10)), (changed = true);
  }
  if (!s.defaultProfile || !s.profiles.list.some((p) => p.id === s.defaultProfile)) {
    const login = detected.find((d) => d.login);
    s.defaultProfile = (login || s.profiles.list.find((p) => !p.hidden) || s.profiles.list[0] || {}).id || "";
    changed = true;
  }
  return changed;
}

function profileList(all = false) {
  const list = state.settings?.profiles?.list || [];
  return all ? list : list.filter((p) => !p.hidden);
}
function findProfile(key) {
  if (!key) return null;
  const list = profileList(true);
  const k = String(key).toLowerCase();
  return list.find((p) => p.id === key) || list.find((p) => (p.name || "").toLowerCase() === k) || list.find((p) => (p.id || "").toLowerCase().endsWith("." + k)) || null;
}
function defaultProfile() {
  return findProfile(G("defaultProfile")) || profileList()[0] || { id: "fallback", name: "Shell", commandline: "" };
}
function resolved(profile) {
  const r = deepMerge(D.PROFILE_DEFAULTS, state.settings?.profiles?.defaults, profile);
  if (!r.font.face) r.font.face = state.fonts.includes("Cascadia Mono") ? "Cascadia Mono" : state.fonts.includes("Ubuntu Sans Mono") ? "Ubuntu Sans Mono" : "DejaVu Sans Mono";
  return r;
}
function allSchemes() {
  const user = (state.settings?.schemes || []).filter((s) => s && s.name);
  const names = new Set(user.map((s) => s.name));
  return [...D.SCHEMES.filter((s) => !names.has(s.name)), ...user];
}
function schemeByName(name) {
  return allSchemes().find((s) => s.name === name) || D.SCHEMES.find((s) => s.name === "Campbell");
}

function hexToRgb(hex) {
  const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(String(hex || "").trim());
  if (!m) return [12, 12, 12];
  let h = m[1];
  if (h.length === 3) h = [...h].map((c) => c + c).join("");
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16));
}
const rgba = (hex, a) => `rgba(${hexToRgb(hex).join(",")},${a})`;
const luminance = (hex) => {
  const [r, g, b] = hexToRgb(hex).map((v) => v / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};

// ------------------------------------------------------------------ icons
const ICONS = {
  bash: `<svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="#1d2a1a" stroke="#8fd46b"/><path d="M4.5 6l2 2-2 2M8 10.5h3.5" stroke="#b4f07e"/></svg>`,
  zsh: `<svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="#1a2230" stroke="#5c9dff"/><path d="M5 5.5h4.5L5 10.5h4.5" stroke="#8ab8ff"/><path d="M11 10.5h1.5" stroke="#8ab8ff"/></svg>`,
  fish: `<svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="#2b2216" stroke="#e8c26a"/><path d="M4 8c1.5-2 4-2.4 6 0-2 2.4-4.5 2-6 0zM10 8l2.5-1.8v3.6z" stroke="#ffd98a"/></svg>`,
  nu: `<svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="#16292a" stroke="#3fd1e0"/><path d="M4.5 10.5V6l3 4.5V6M9.5 6v3a1.5 1.5 0 003 0V6" stroke="#7de6f0"/></svg>`,
  pwsh: `<svg viewBox="0 0 16 16"><path d="M3.6 2.5h10.6c.5 0 .8.4.7.9L12.9 12.6c-.1.5-.6.9-1.1.9H1.2c-.5 0-.8-.4-.7-.9L2.5 3.4c.1-.5.6-.9 1.1-.9z" fill="#2671be" stroke="#5aa0e8" stroke-width=".8"/><path d="M4.6 5.2l3.6 2.6-4.6 3M8.2 11h3" stroke="#fff" stroke-width="1.2"/></svg>`,
  python: `<svg viewBox="0 0 16 16"><path d="M8 1.5c-3 0-3 1.3-3 1.3V5h3.1v.6H3.6S1.5 5.4 1.5 8.6s1.8 3.1 1.8 3.1h1.1v-1.6s0-1.8 1.8-1.8h3.1s1.7 0 1.7-1.7V3.3S11.3 1.5 8 1.5z" fill="#3b78c2"/><path d="M8 14.5c3 0 3-1.3 3-1.3V11H7.9v-.6h4.5s2.1.2 2.1-3-1.8-3.1-1.8-3.1h-1.1v1.6s0 1.8-1.8 1.8H6.7S5 7.7 5 9.4v3.3s-.3 1.8 3 1.8z" fill="#f2c94c"/></svg>`,
  ssh: `<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" stroke="#7de6f0"/><path d="M2 8h12M8 2c2 2 2 10 0 12M8 2c-2 2-2 10 0 12" stroke="#7de6f0"/></svg>`,
  generic: `<svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke="#a3a9b8"/><path d="M4.5 6l2 2-2 2M8 10.5h3.5" stroke="#d7deee"/></svg>`,
  settings: `<svg viewBox="0 0 16 16"><path d="M8 5.5a2.5 2.5 0 100 5 2.5 2.5 0 000-5z"/><path d="M6.9 1.5h2.2l.4 1.8 1.3.7 1.7-.7 1.1 1.9-1.4 1.2v1.5l1.4 1.2-1.1 1.9-1.7-.7-1.3.7-.4 1.8H6.9l-.4-1.8-1.3-.7-1.7.7-1.1-1.9 1.4-1.2V7.1L2.4 5.9l1.1-1.9 1.7.7 1.3-.7z"/></svg>`,
  palette: `<svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M4 6.5h8M4 9.5h5"/></svg>`,
  info: `<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6.5"/><path d="M8 7.2V11.5M8 4.6v.2"/></svg>`,
  bell: `<svg viewBox="0 0 16 16"><path d="M4 11V7a4 4 0 018 0v4l1.5 1.5h-11zM6.5 14h3"/></svg>`,
  broadcast: `<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="1.5"/><path d="M5 5a4.2 4.2 0 000 6M11 5a4.2 4.2 0 010 6M3 3a7 7 0 000 10M13 3a7 7 0 010 10"/></svg>`,
  lock: `<svg viewBox="0 0 16 16"><rect x="3.5" y="7" width="9" height="7" rx="1.5"/><path d="M5.5 7V5a2.5 2.5 0 015 0v2"/></svg>`,
  zoom: `<svg viewBox="0 0 16 16"><path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10"/></svg>`,
  chevron: `<svg viewBox="0 0 16 16"><path d="M6 3.5L10.5 8 6 12.5"/></svg>`,
  plus: `<svg viewBox="0 0 16 16"><path d="M8 3v10M3 8h10"/></svg>`,
};

function profileIcon(p) {
  const icon = (p && p.icon) || "generic";
  if (ICONS[icon]) return ICONS[icon];
  if (icon.startsWith("/")) return `<img src="/image?path=${encodeURIComponent(icon)}" alt="">`;
  if (/^\p{Extended_Pictographic}/u.test(icon) || icon.length <= 2) return `<span style="font-size:14px;line-height:1">${esc(icon)}</span>`;
  return ICONS.generic;
}

// ------------------------------------------------------------------ key bindings
const SHIFTED = { "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9", ")": "0", "_": "minus", "+": "plus", "<": "comma", ">": "period", "?": "/", "{": "[", "}": "]", "|": "\\", "~": "`", ":": ";", '"': "'" };
const KEYNAMES = { " ": "space", arrowup: "up", arrowdown: "down", arrowleft: "left", arrowright: "right", pageup: "pgup", pagedown: "pgdn", escape: "esc", ",": "comma", ".": "period", "-": "minus", "=": "plus", delete: "delete", insert: "insert", enter: "enter", tab: "tab", backspace: "backspace", home: "home", end: "end" };
const CODEKEYS = { Minus: "minus", Equal: "plus", Comma: "comma", Period: "period", Slash: "/", Backslash: "\\", BracketLeft: "[", BracketRight: "]", Semicolon: ";", Quote: "'", Backquote: "`", NumpadAdd: "plus", NumpadSubtract: "minus", Space: "space" };

function normalizeKeys(keys) {
  const parts = String(keys || "").toLowerCase().split("+").map((s) => s.trim());
  // "ctrl++" splits into empty parts
  const fixed = [];
  for (let i = 0; i < parts.length; i++) {
    if (parts[i] === "" && parts[i + 1] === "") { fixed.push("plus"); i++; } else if (parts[i] !== "") fixed.push(parts[i]);
  }
  const mods = ["ctrl", "alt", "shift", "win"].filter((m) => fixed.includes(m) || (m === "win" && (fixed.includes("meta") || fixed.includes("super"))));
  let key = fixed.find((p) => !["ctrl", "alt", "shift", "win", "meta", "super"].includes(p)) || "";
  key = KEYNAMES[key] || key;
  if (key === "=") key = "plus";
  return [...mods, key].join("+");
}

function eventKeys(e) {
  let key = "";
  if (e.code && /^Key[A-Z]$/.test(e.code)) key = e.code.slice(3).toLowerCase();
  else if (e.code && /^Digit\d$/.test(e.code)) key = e.code.slice(5);
  else if (e.code && /^Numpad\d$/.test(e.code)) key = e.code.slice(6);
  else if (e.code && CODEKEYS[e.code]) key = CODEKEYS[e.code];
  else {
    const k = (e.key || "").toLowerCase();
    key = SHIFTED[e.key] || KEYNAMES[k] || k;
  }
  if (!key || ["control", "shift", "alt", "meta", "os", "altgraph"].includes(key)) return "";
  const mods = [];
  if (e.ctrlKey) mods.push("ctrl");
  if (e.altKey) mods.push("alt");
  if (e.shiftKey) mods.push("shift");
  if (e.metaKey) mods.push("win");
  return [...mods, key].join("+");
}

/// keys → command, built from the defaults and settings.actions ({command, keys}; a command of
/// "unbound" or null removes a default binding).
function keymap() {
  const map = new Map();
  for (const a of D.ACTIONS) map.set(normalizeKeys(a.keys), a.command);
  for (const a of state.settings?.actions || []) {
    if (!a || !a.keys) continue;
    const k = normalizeKeys(a.keys);
    const cmd = typeof a.command === "object" && a.command ? a.command.action : a.command;
    if (!cmd || cmd === "unbound") map.delete(k);
    else map.set(k, cmd);
  }
  return map;
}
let KEYMAP = new Map();
function keysFor(command) {
  for (const [k, c] of KEYMAP) if (c === command) return k;
  return "";
}

// ------------------------------------------------------------------ clipboard
async function clipSet(text) {
  if (!text) return;
  try {
    await fetch("/clip/set", { method: "POST", body: text });
  } catch {}
  if (!NATIVE) navigator.clipboard?.writeText(text).catch(() => {});
}
async function clipGet() {
  if (!NATIVE && navigator.clipboard?.readText) {
    try { return await navigator.clipboard.readText(); } catch {}
  }
  try {
    const r = await fetch("/clip/get", { method: "POST" });
    return (await r.json()).text || "";
  } catch {
    return "";
  }
}

// ------------------------------------------------------------------ bell
let audio = null;
function beep() {
  try {
    audio = audio || new AudioContext();
    const o = audio.createOscillator(), g = audio.createGain();
    o.type = "sine";
    o.frequency.value = 880;
    g.gain.setValueAtTime(0.0001, audio.currentTime);
    g.gain.exponentialRampToValueAtTime(0.12, audio.currentTime + 0.01);
    g.gain.exponentialRampToValueAtTime(0.0001, audio.currentTime + 0.18);
    o.connect(g).connect(audio.destination);
    o.start();
    o.stop(audio.currentTime + 0.2);
  } catch {}
}

// ------------------------------------------------------------------ panes
let nextId = 1;
const enc = new TextEncoder();

class Pane {
  constructor(tab, profile, opts = {}) {
    this.id = nextId++;
    this.tab = tab;
    this.profile = profile;
    this.opts = opts;
    this.session = 0;
    this.exited = false;
    this.readOnly = false;
    this.oscTitle = "";
    this.cwd = opts.cwd || "";
    this.fontDelta = 0;
    this.opacityOverride = null;
    this.schemeOverride = null;
    this.el = el("div", { class: "pane" });
    this.bg = el("div", { class: "pane-bg" });
    this.img = el("div", { class: "pane-img" });
    this.noise = el("div", { class: "pane-noise" });
    this.host = el("div", { class: "pane-host" });
    this.mount = el("div", { class: "term-mount", style: { width: "100%", height: "100%" } });
    this.host.append(this.mount);
    this.el.append(this.bg, this.img, this.noise, this.host);

    const r = this.r = resolved(profile);
    this.term = new Terminal({
      allowProposedApi: true,
      allowTransparency: true,
      scrollback: r.historySize,
      ...this.termOptions(r),
    });
    this.fit = new FitAddon.FitAddon();
    this.search = new SearchAddon.SearchAddon({ highlightLimit: 2000 });
    this.term.loadAddon(this.fit);
    this.term.loadAddon(this.search);
    this.term.loadAddon(new Unicode11Addon.Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.loadAddon(new WebLinksAddon.WebLinksAddon((e, uri) => {
      if (e.ctrlKey || e.metaKey) api("open", { target: uri });
      else toast("Ctrl+click to open the link");
    }));
    this.term.options.linkHandler = {
      activate: (e, text) => (e.ctrlKey || e.metaKey ? api("open", { target: text }) : toast("Ctrl+click to open the link")),
      allowNonHttpProtocols: false,
    };
    this.term.open(this.mount);
    this.setRenderer();
    this.bind();
    this.applyLook();
  }

  termOptions(r) {
    const s = this.schemeOverride ? schemeByName(this.schemeOverride) : schemeByName(r.colorScheme);
    const intense = r.intenseTextStyle;
    const pt = Math.max(4, Math.min(72, (Number(r.font.size) || 11) + this.fontDelta));
    const weight = String(r.font.weight || "normal");
    const contrast = { always: 4.5, indexed: 1.6, never: 1 }[r.adjustIndistinguishableColors] ?? 1;
    const hideBar = r.scrollbarState === "hidden";
    return {
      fontFamily: `"${r.font.face}", "Cascadia Mono", "Ubuntu Sans Mono", "DejaVu Sans Mono", monospace, "Symbols Nerd Font", "Noto Color Emoji"`,
      fontSize: Math.round(pt * 4 / 3 * 10) / 10,
      fontWeight: weight === "normal" ? "normal" : weight,
      fontWeightBold: intense === "bold" || intense === "all" ? "bold" : weight === "normal" ? "normal" : weight,
      drawBoldTextInBrightColors: intense === "bright" || intense === "all",
      lineHeight: Math.max(0.8, Math.min(3, Number(r.lineHeight) || 1.2)),
      letterSpacing: Number(r.letterSpacing) || 0,
      cursorStyle: { bar: "bar", vintage: "underline", underscore: "underline", filledBox: "block", emptyBox: "block", doubleUnderscore: "underline" }[r.cursorShape] || "bar",
      cursorInactiveStyle: r.cursorShape === "emptyBox" ? "outline" : "outline",
      cursorWidth: r.cursorShape === "bar" ? 2 : 1,
      cursorBlink: !!r.cursorBlink,
      minimumContrastRatio: contrast,
      wordSeparator: G("wordDelimiters"),
      rightClickSelectsWord: false,
      altClickMovesCursor: true,
      smoothScrollDuration: G("disableAnimations") ? 0 : 60,
      scrollback: Math.max(0, Math.min(1e6, Number(r.historySize) || 0)),
      theme: {
        background: rgba(s.background, 0),
        foreground: s.foreground,
        cursor: s.cursorColor || s.foreground,
        cursorAccent: s.background,
        selectionBackground: rgba(s.selectionBackground || "#FFFFFF", luminance(s.selectionBackground || "#fff") > 0.6 ? 0.28 : 0.55),
        selectionInactiveBackground: rgba(s.selectionBackground || "#FFFFFF", 0.16),
        scrollbarSliderBackground: hideBar ? "rgba(0,0,0,0)" : rgba(s.foreground, 0.18),
        scrollbarSliderHoverBackground: hideBar ? "rgba(0,0,0,0)" : rgba(s.foreground, 0.32),
        scrollbarSliderActiveBackground: hideBar ? "rgba(0,0,0,0)" : rgba(s.foreground, 0.42),
        black: s.black, red: s.red, green: s.green, yellow: s.yellow, blue: s.blue, magenta: s.purple, cyan: s.cyan, white: s.white,
        brightBlack: s.brightBlack, brightRed: s.brightRed, brightGreen: s.brightGreen, brightYellow: s.brightYellow,
        brightBlue: s.brightBlue, brightMagenta: s.brightPurple, brightCyan: s.brightCyan, brightWhite: s.brightWhite,
      },
    };
  }

  setRenderer() {
    const want = G("renderer") === "webgl";
    if (want && !this.webgl) {
      try {
        this.webgl = new WebglAddon.WebglAddon();
        this.webgl.onContextLoss(() => { this.webgl?.dispose(); this.webgl = null; });
        this.term.loadAddon(this.webgl);
      } catch {
        this.webgl = null;
      }
    } else if (!want && this.webgl) {
      this.webgl.dispose();
      this.webgl = null;
    }
  }

  scheme() {
    return schemeByName(this.schemeOverride || this.r.colorScheme);
  }

  opacity() {
    const o = this.opacityOverride ?? Number(this.r.opacity);
    return Math.max(0, Math.min(100, Number.isFinite(o) ? o : 100));
  }

  /// Background, opacity, acrylic, image, padding and the retro effect.
  applyLook() {
    const r = this.r, s = this.scheme();
    const a = this.opacity() / 100;
    const acrylic = !!r.useAcrylic && a < 1;
    this.el.style.setProperty("--pane-bg", rgba(s.background, a));
    this.el.style.setProperty("--pane-tint", rgba(s.background, Math.min(0.5, a * 0.35)));
    this.el.classList.toggle("acrylic", acrylic);
    this.el.classList.toggle("retro", !!r.retroTerminalEffect);
    this.el.classList.toggle("scroll-hidden", r.scrollbarState === "hidden");
    const pad = String(r.padding ?? "8").split(/[ ,]+/).filter(Boolean).map((v) => `${Number(v) || 0}px`);
    this.host.style.padding = pad.length === 2 ? `${pad[1]} ${pad[0]}` : pad.length === 4 ? `${pad[1]} ${pad[2]} ${pad[3]} ${pad[0]}` : pad[0] || "8px";
    if (r.backgroundImage) {
      const src = r.backgroundImage === "desktopWallpaper" ? "/wallpaper" : `/image?path=${encodeURIComponent(r.backgroundImage)}`;
      const fit = { none: "auto", fill: "100% 100%", uniform: "contain", uniformToFill: "cover" }[r.backgroundImageStretchMode] || "cover";
      const pos = { center: "center", left: "left center", right: "right center", top: "center top", bottom: "center bottom", topLeft: "left top", topRight: "right top", bottomLeft: "left bottom", bottomRight: "right bottom" }[r.backgroundImageAlignment] || "center";
      Object.assign(this.img.style, { backgroundImage: `url("${src}")`, backgroundSize: fit, backgroundPosition: pos, opacity: String(r.backgroundImageOpacity ?? 1) });
    } else this.img.style.backgroundImage = "";
    if (this.tab.activePane === this) this.tab.refreshTabBg();
  }

  apply() {
    this.r = resolved(findProfile(this.profile.id) || this.profile);
    this.term.options = this.termOptions(this.r);
    this.setRenderer();
    this.applyLook();
    this.refit();
  }

  refit() {
    if (!this.el.isConnected || this.el.offsetWidth === 0) return;
    try { this.fit.fit(); } catch {}
  }

  bind() {
    const t = this.term;
    t.onData((d) => this.input(enc.encode(d)));
    t.onBinary((d) => this.input(Uint8Array.from(d, (c) => c.charCodeAt(0) & 255)));
    t.onTitleChange((title) => { this.oscTitle = title; this.tab.updateTitle(); });
    t.onBell(() => this.bell());
    let resizeTimer = 0;
    t.onResize(({ cols, rows }) => {
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => this.session && api("resize", { id: this.session, cols, rows }), 30);
    });
    t.onSelectionChange(() => {
      if (G("copyOnSelect") && t.hasSelection()) {
        clearTimeout(this.copyTimer);
        this.copyTimer = setTimeout(() => clipSet(t.getSelection()), 150);
      }
    });
    // OSC 7: the shell reports its working directory (file://host/path).
    t.parser.registerOscHandler(7, (data) => {
      try { this.cwd = decodeURIComponent(new URL(data).pathname); } catch {}
      return true;
    });
    t.textarea?.addEventListener("focus", () => this.tab.setActivePane(this));
    t.attachCustomKeyEventHandler((e) => onTerminalKey(e, this));
    new ResizeObserver(() => this.refit()).observe(this.host);
    this.host.addEventListener("wheel", (e) => {
      if (e.ctrlKey && e.shiftKey) {
        e.preventDefault();
        e.stopPropagation();
        this.opacityOverride = Math.max(10, Math.min(100, this.opacity() + (e.deltaY < 0 ? 5 : -5)));
        this.applyLook();
        updateBlur();
        toast(`Opacity ${this.opacity()}%`);
      } else if (e.ctrlKey) {
        e.preventDefault();
        e.stopPropagation();
        this.zoomFont(e.deltaY < 0 ? 1 : -1);
      }
    }, { capture: true, passive: false });
    this.host.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      if (G("rightClickContextMenu")) paneMenu(this, e.clientX, e.clientY);
      else if (t.hasSelection()) { clipSet(t.getSelection()); t.clearSelection(); }
      else this.paste();
    });
    this.host.addEventListener("mousedown", (e) => {
      if (e.button === 1) { e.preventDefault(); this.paste(); }
    });
    this.host.addEventListener("mouseenter", () => {
      if (G("focusFollowMouse") && this.tab === state.active && this.tab.activePane !== this) this.focus();
    });
  }

  zoomFont(step) {
    this.fontDelta = step === 0 ? 0 : this.fontDelta + step;
    this.term.options = this.termOptions(this.r);
    this.refit();
  }

  input(bytes) {
    if (this.exited) return this.exitedInput(bytes);
    if (this.readOnly) return toast("This pane is read-only");
    const targets = this.tab.broadcast ? this.tab.panes().filter((p) => !p.exited && !p.readOnly) : [this];
    for (const p of targets) if (p.session) fetch(`/pty/write?id=${p.session}`, { method: "POST", body: bytes }).catch(() => {});
  }

  async start() {
    const r = this.r;
    const cmdline = this.opts.command || null;
    const cwd = this.opts.cwd || r.startingDirectory || state.home;
    this.term.reset();
    this.exited = false;
    this.exitBar?.remove();
    this.refit();
    const res = await api("spawn", {
      argv: cmdline,
      commandline: cmdline ? undefined : r.commandline,
      cwd,
      env: r.environment || {},
      cols: this.term.cols,
      rows: this.term.rows,
    });
    if (!res.ok) {
      this.term.write(`\x1b[31m${res.error || "Couldn't start the shell"}\x1b[0m\r\n`);
      this.exited = true;
      return;
    }
    this.session = res.id;
    this.pump(res.id);
  }

  async pump(id) {
    while (this.session === id) {
      let r;
      try {
        r = await fetch(`/pty/read?id=${id}`, { method: "POST" });
      } catch {
        await new Promise((res) => setTimeout(res, 300));
        continue;
      }
      const exit = r.headers.get("X-Exit");
      const buf = new Uint8Array(await r.arrayBuffer());
      if (buf.length) await new Promise((res) => this.term.write(buf, res));
      if (exit !== null) {
        if (this.session === id) this.onExit(Number(exit));
        return;
      }
    }
  }

  onExit(code) {
    const mode = this.r.closeOnExit;
    const id = this.session;
    this.session = 0;
    this.exited = true;
    api("close", { id });
    const clean = code === 0;
    if (mode === "always" || ((mode === "graceful" || mode === "automatic") && clean)) {
      closePane(this, true);
      return;
    }
    const hex = (code >>> 0).toString(16).toUpperCase();
    this.term.write(`\r\n\x1b[0m[process exited with code ${code} (0x${hex.padStart(8, "0")})]\r\n`);
    this.term.write("You can now close this terminal with Ctrl+D, or press Enter to restart.\r\n");
    this.exitBar = el("div", { class: "pane-exit" },
      el("span", {}, `Process exited with code ${code}`),
      el("button", { onclick: () => this.restart() }, "Restart"),
      el("button", { onclick: () => closePane(this, true) }, "Close"));
    this.el.append(this.exitBar);
    this.tab.updateTitle();
  }

  exitedInput(bytes) {
    if (bytes.length === 1 && bytes[0] === 4) closePane(this, true);
    else if (bytes.length === 1 && bytes[0] === 13) this.restart();
  }

  restart() {
    this.opts = { ...this.opts, cwd: this.cwd || this.opts.cwd };
    this.start();
    this.focus();
  }

  bell() {
    const style = String(this.r.bellStyle || "audible");
    const all = style === "all";
    if (all || style.includes("audible")) beep();
    if (all || style.includes("window")) {
      this.el.classList.remove("flash");
      void this.el.offsetWidth;
      this.el.classList.add("flash");
    }
    if (all || style.includes("taskbar")) api("attention");
    if (style !== "none" && this.tab !== state.active) {
      this.tab.bell = true;
      renderTabs();
    }
  }

  async paste() {
    let text = await clipGet();
    if (!text) return;
    if (G("trimPaste") && !text.trim().includes("\n")) text = text.replace(/\s+$/, "");
    if (this.readOnly) return toast("This pane is read-only");
    this.term.paste(text);
  }

  copy() {
    if (!this.term.hasSelection()) return false;
    clipSet(this.term.getSelection());
    this.term.clearSelection();
    return true;
  }

  focus() {
    this.term.focus();
    this.tab.setActivePane(this);
  }

  async liveCwd() {
    if (!this.session) return this.cwd || this.opts.cwd || "";
    const info = await api("info", { id: this.session });
    return info.cwd || this.cwd || this.opts.cwd || "";
  }

  dispose() {
    const id = this.session;
    this.session = 0;
    if (id) api("close", { id });
    this.closeSearch();
    try { this.term.dispose(); } catch {}
    this.el.remove();
  }

  // ---------------- search box
  openSearch() {
    if (this.searchEl) {
      this.searchEl.querySelector("input").select();
      return;
    }
    const opts = { caseSensitive: false, regex: false, wholeWord: false };
    const input = el("input", { type: "text", placeholder: "Find", spellcheck: "false" });
    const count = el("span", { class: "count" });
    const deco = { matchBackground: "#5A4A10", matchOverviewRuler: "#A08020", activeMatchBackground: "#D18616", activeMatchColorOverviewRuler: "#F0B54A" };
    const run = (back = false) => {
      const so = { ...opts, decorations: deco, incremental: !back && false };
      if (!input.value) { this.search.clearDecorations(); count.textContent = ""; return; }
      const found = back ? this.search.findPrevious(input.value, so) : this.search.findNext(input.value, so);
      if (!found) count.textContent = "No results";
    };
    const toggle = (key, label, title) => {
      const b = el("button", { class: "sb-btn", title, onclick: () => { opts[key] = !opts[key]; b.classList.toggle("on", opts[key]); run(); input.focus(); } }, label);
      return b;
    };
    this.searchDisposable = this.search.onDidChangeResults(({ resultIndex, resultCount }) => {
      count.textContent = resultCount ? `${resultIndex + 1} of ${resultCount}` : input.value ? "No results" : "";
    });
    input.addEventListener("input", () => run());
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); run(e.shiftKey); }
      if (e.key === "Escape") { e.preventDefault(); this.closeSearch(); this.focus(); }
    });
    this.searchEl = el("div", { class: "searchbox" },
      input, count,
      toggle("caseSensitive", "Aa", "Match case"),
      toggle("wholeWord", "ab", "Whole word"),
      toggle("regex", ".*", "Regular expression"),
      el("button", { class: "sb-btn", title: "Previous (Shift+Enter)", html: `<svg viewBox="0 0 16 16"><path d="M4 10l4-4 4 4"/></svg>`, onclick: () => run(true) }),
      el("button", { class: "sb-btn", title: "Next (Enter)", html: `<svg viewBox="0 0 16 16"><path d="M4 6l4 4 4-4"/></svg>`, onclick: () => run(false) }),
      el("button", { class: "sb-btn", title: "Close (Esc)", html: `<svg viewBox="0 0 16 16"><path d="M4 4l8 8M12 4l-8 8"/></svg>`, onclick: () => { this.closeSearch(); this.focus(); } }));
    const sel = this.term.getSelection();
    if (sel && !sel.includes("\n")) input.value = sel;
    this.el.append(this.searchEl);
    input.focus();
    input.select();
    if (input.value) run();
  }

  closeSearch() {
    if (!this.searchEl) return;
    this.searchDisposable?.dispose();
    this.search.clearDecorations();
    this.searchEl.remove();
    this.searchEl = null;
  }
}

// ------------------------------------------------------------------ tabs and pane trees
class Tab {
  constructor(profile, opts = {}) {
    this.id = nextId++;
    this.kind = "terminal";
    this.customTitle = opts.title || "";
    this.color = "";
    this.broadcast = false;
    this.bell = false;
    this.view = el("div", { class: "view" });
    $("#views").append(this.view);
    const pane = new Pane(this, profile, opts);
    this.root = pane;
    this.activePane = pane;
    this.mount();
    pane.start();
  }

  panes(node = this.root) {
    if (!node) return [];
    return node instanceof Pane ? [node] : [...this.panes(node.a), ...this.panes(node.b)];
  }

  mount() {
    const build = (node) => {
      if (node instanceof Pane) return node.el;
      const s = el("div", { class: `split ${node.dir}` });
      const a = build(node.a), b = build(node.b);
      a.style.flex = `${node.ratio} 1 0`;
      b.style.flex = `${1 - node.ratio} 1 0`;
      const gutter = el("div", { class: "gutter" });
      gutter.addEventListener("pointerdown", (e) => dragGutter(e, node, s));
      s.append(a, gutter, b);
      node.el = s;
      return s;
    };
    const root = build(this.root);
    if (this.root instanceof Pane) this.root.el.style.flex = "1 1 0";
    this.view.replaceChildren(root);
    this.view.classList.toggle("multi", this.panes().length > 1);
    this.view.classList.toggle("zoomed", !!this.zoom);
    this.view.classList.toggle("broadcast", this.broadcast);
    for (const p of this.panes()) p.el.classList.toggle("zoom", p === this.zoom);
    requestAnimationFrame(() => this.panes().forEach((p) => p.refit()));
  }

  setActivePane(p) {
    if (this.activePane === p && p.el.classList.contains("focused")) return;
    this.activePane = p;
    for (const q of this.panes()) q.el.classList.toggle("focused", q === p);
    this.refreshTabBg();
    this.updateTitle();
    updateBlur();
  }

  refreshTabBg() {
    const p = this.activePane;
    if (!p) return;
    const a = p.opacity() / 100;
    this.tabBg = rgba(p.scheme().background, a);
    if (this.tabEl) this.tabEl.style.setProperty("--tab-bg", this.tabBg);
  }

  title() {
    if (this.customTitle) return this.customTitle;
    const p = this.activePane;
    if (!p) return "Terminal";
    if (p.r.tabTitle) return p.r.tabTitle;
    if (!p.r.suppressApplicationTitle && p.oscTitle) return p.oscTitle;
    return p.profile.name || "Terminal";
  }

  updateTitle() {
    if (this.titleEl && !this.renaming) this.titleEl.textContent = this.title();
    if (this.tabEl) this.tabEl.title = this.title();
    if (this === state.active) syncWindow();
  }

  show(on) {
    this.view.classList.toggle("active", on);
    if (on) {
      this.bell = false;
      requestAnimationFrame(() => {
        this.panes().forEach((p) => p.refit());
        this.activePane?.focus();
      });
    }
  }

  dispose() {
    this.panes().forEach((p) => p.dispose());
    this.view.remove();
  }
}

class SettingsTab {
  constructor() {
    this.id = nextId++;
    this.kind = "settings";
    this.view = el("div", { class: "view settings" });
    $("#views").append(this.view);
    this.ui = window.AXT_SETTINGS.mount(this.view, settingsHost());
  }
  title() { return "Settings"; }
  panes() { return []; }
  updateTitle() { if (this === state.active) syncWindow(); }
  refreshTabBg() {}
  show(on) {
    this.view.classList.toggle("active", on);
    if (on) this.ui.focus?.();
  }
  dispose() { this.view.remove(); }
}

function dragGutter(e, node, splitEl) {
  e.preventDefault();
  const rect = splitEl.getBoundingClientRect();
  const move = (ev) => {
    const r = node.dir === "v" ? (ev.clientX - rect.left) / rect.width : (ev.clientY - rect.top) / rect.height;
    node.ratio = Math.max(0.08, Math.min(0.92, r));
    splitEl.children[0].style.flex = `${node.ratio} 1 0`;
    splitEl.children[2].style.flex = `${1 - node.ratio} 1 0`;
  };
  const up = () => {
    document.removeEventListener("pointermove", move);
    document.removeEventListener("pointerup", up);
    state.active?.panes().forEach((p) => p.refit());
  };
  document.addEventListener("pointermove", move);
  document.addEventListener("pointerup", up);
}

function parentOf(root, target) {
  if (root instanceof Pane) return null;
  if (root.a === target || root.b === target) return root;
  return parentOf(root.a, target) || parentOf(root.b, target);
}

async function splitPane(dir = "auto", profile = null, duplicate = true) {
  const tab = state.active;
  if (!tab || tab.kind !== "terminal") return;
  const cur = tab.activePane;
  const prof = profile || cur.profile;
  const cwd = duplicate || !profile ? await cur.liveCwd() : "";
  if (dir === "auto") dir = cur.el.offsetWidth >= cur.el.offsetHeight * 1.6 ? "right" : "down";
  const pane = new Pane(tab, prof, { cwd: cwd || undefined });
  const node = { dir: dir === "right" ? "v" : "h", a: cur, b: pane, ratio: 0.5 };
  const parent = parentOf(tab.root, cur);
  if (!parent) tab.root = node;
  else if (parent.a === cur) parent.a = node;
  else parent.b = node;
  tab.zoom = null;
  tab.mount();
  await new Promise((r) => requestAnimationFrame(r));
  pane.start();
  pane.focus();
}

function closePane(pane, fromExit = false) {
  const tab = pane.tab;
  if (!state.tabs.includes(tab)) return;
  const parent = parentOf(tab.root, pane);
  if (!parent) return closeTab(tab);
  const sibling = parent.a === pane ? parent.b : parent.a;
  const grand = parentOf(tab.root, parent);
  if (!grand) tab.root = sibling;
  else if (grand.a === parent) grand.a = sibling;
  else grand.b = sibling;
  if (tab.zoom === pane) tab.zoom = null;
  pane.dispose();
  tab.mount();
  const next = sibling instanceof Pane ? sibling : tab.panes(sibling)[0];
  if (tab === state.active) next.focus();
  else tab.activePane = next;
}

function moveFocus(dir) {
  const tab = state.active;
  if (!tab || tab.kind !== "terminal" || tab.zoom) return;
  const cur = tab.activePane.el.getBoundingClientRect();
  const cx = cur.left + cur.width / 2, cy = cur.top + cur.height / 2;
  let best = null, bestD = Infinity;
  for (const p of tab.panes()) {
    if (p === tab.activePane) continue;
    const r = p.el.getBoundingClientRect();
    const ok = { left: r.right <= cur.left + 2, right: r.left >= cur.right - 2, up: r.bottom <= cur.top + 2, down: r.top >= cur.bottom - 2 }[dir];
    if (!ok) continue;
    const overlap = dir === "left" || dir === "right" ? Math.min(r.bottom, cur.bottom) - Math.max(r.top, cur.top) : Math.min(r.right, cur.right) - Math.max(r.left, cur.left);
    if (overlap <= 0) continue;
    const d = Math.hypot(r.left + r.width / 2 - cx, r.top + r.height / 2 - cy);
    if (d < bestD) (bestD = d), (best = p);
  }
  best?.focus();
}

function resizePane(dir) {
  const tab = state.active;
  if (!tab || tab.kind !== "terminal") return;
  const want = dir === "left" || dir === "right" ? "v" : "h";
  let node = tab.activePane;
  let parent = parentOf(tab.root, node);
  while (parent && parent.dir !== want) {
    node = parent;
    parent = parentOf(tab.root, parent);
  }
  if (!parent) return;
  const grow = dir === "right" || dir === "down" ? 0.05 : -0.05;
  parent.ratio = Math.max(0.08, Math.min(0.92, parent.ratio + grow));
  tab.mount();
}

function toggleZoom() {
  const tab = state.active;
  if (!tab || tab.kind !== "terminal" || tab.panes().length < 2) return;
  tab.zoom = tab.zoom ? null : tab.activePane;
  tab.mount();
  tab.activePane.focus();
}

function toggleSplitOrientation() {
  const tab = state.active;
  if (!tab || tab.kind !== "terminal") return;
  const parent = parentOf(tab.root, tab.activePane);
  if (!parent) return;
  parent.dir = parent.dir === "v" ? "h" : "v";
  tab.mount();
}

function openTab(profile = null, opts = {}) {
  const tab = new Tab(profile || defaultProfile(), opts);
  const idx = G("newTabPosition") === "afterCurrentTab" && state.active ? state.tabs.indexOf(state.active) + 1 : state.tabs.length;
  state.tabs.splice(idx, 0, tab);
  activate(tab);
  return tab;
}

function openSettings() {
  const existing = state.tabs.find((t) => t.kind === "settings");
  if (existing) return activate(existing);
  const tab = new SettingsTab();
  state.tabs.push(tab);
  activate(tab);
}

function activate(tab) {
  if (!tab) return;
  for (const t of state.tabs) t.show(t === tab);
  state.active = tab;
  renderTabs();
  syncWindow();
  updateBlur();
}

async function closeTab(tab, quietly = false) {
  if (tab.kind === "settings" && !quietly && tab.ui.dirty?.()) {
    const ok = await confirmDialog("Discard unsaved changes?", "Your settings changes haven't been saved.", "Discard");
    if (!ok) return;
  }
  const i = state.tabs.indexOf(tab);
  if (i < 0) return;
  state.tabs.splice(i, 1);
  tab.dispose();
  if (!state.tabs.length) return quit();
  if (state.active === tab) activate(state.tabs[Math.min(i, state.tabs.length - 1)]);
  else renderTabs();
}

async function duplicateTab() {
  const t = state.active;
  if (!t || t.kind !== "terminal") return openTab();
  const cwd = await t.activePane.liveCwd();
  openTab(t.activePane.profile, { cwd });
}

async function moveTabToNewWindow(tab) {
  if (tab.kind !== "terminal") return;
  const p = tab.activePane;
  const cwd = await p.liveCwd();
  await api("newWindow", { args: ["-p", p.profile.id, ...(cwd ? ["-d", cwd] : [])] });
  closeTab(tab, true);
}

function quit() {
  if (NATIVE) sendWindow("quit");
  else document.body.innerHTML = "<p style='padding:30px;color:#aaa'>All tabs closed.</p>";
}

// ------------------------------------------------------------------ tab strip
function renderTabs() {
  const strip = $("#tabstrip");
  strip.className = `tabs-${G("tabWidthMode")} close-${G("showCloseButton")}`;
  strip.replaceChildren();
  for (const tab of state.tabs) {
    const active = tab === state.active;
    const prof = tab.kind === "terminal" ? tab.activePane?.profile : null;
    const icon = el("span", { class: "tab-icon", html: tab.kind === "settings" ? ICONS.settings : profileIcon(prof) });
    const title = el("span", { class: "tab-title" }, tab.title());
    const badges = el("span", { class: "tab-badges" });
    if (tab.kind === "terminal") {
      if (tab.broadcast) badges.insertAdjacentHTML("beforeend", ICONS.broadcast);
      if (tab.zoom) badges.insertAdjacentHTML("beforeend", ICONS.zoom);
      if (tab.panes().some((p) => p.readOnly)) badges.insertAdjacentHTML("beforeend", ICONS.lock);
      if (tab.bell) badges.insertAdjacentHTML("beforeend", ICONS.bell);
    }
    const close = el("button", { class: "tab-close", title: "Close tab", "aria-label": "Close tab", html: `<svg viewBox="0 0 16 16"><path d="M4 4l8 8M12 4l-8 8"/></svg>` });
    const color = tab.color || (prof ? resolved(prof).tabColor : "");
    const t = el("div", { class: `tab${active ? " active" : ""}${color ? " colored" : ""}${tab.bell ? " bell" : ""}`, role: "tab", "aria-selected": String(active), title: tab.title() },
      el("span", { class: "tab-colorbar" }), icon, title, badges, close);
    if (color) t.style.setProperty("--tab-color", color);
    tab.tabEl = t;
    tab.titleEl = title;
    tab.refreshTabBg();
    if (tab.tabBg) t.style.setProperty("--tab-bg", tab.tabBg);
    close.addEventListener("click", (e) => { e.stopPropagation(); closeTab(tab); });
    t.addEventListener("mousedown", (e) => {
      if (e.button === 1) { e.preventDefault(); closeTab(tab); return; }
      if (e.button !== 0 || e.target.closest(".tab-close,input")) return;
      if (state.active !== tab) activate(tab);
      startTabDrag(e, tab);
    });
    t.addEventListener("dblclick", (e) => { if (!e.target.closest(".tab-close")) renameTab(tab); });
    t.addEventListener("contextmenu", (e) => { e.preventDefault(); tabMenu(tab, e.clientX, e.clientY); });
    strip.append(t);
  }
}

function startTabDrag(e, tab) {
  const startX = e.clientX;
  let dragging = false;
  const move = (ev) => {
    if (!dragging && Math.abs(ev.clientX - startX) < 6) return;
    dragging = true;
    tab.tabEl.classList.add("dragging");
    for (const t of state.tabs) t.tabEl?.classList.remove("tab-drop-before", "tab-drop-after");
    const over = state.tabs.find((t) => {
      const r = t.tabEl.getBoundingClientRect();
      return ev.clientX >= r.left && ev.clientX < r.right;
    });
    if (over && over !== tab) {
      const r = over.tabEl.getBoundingClientRect();
      over.tabEl.classList.add(ev.clientX < r.left + r.width / 2 ? "tab-drop-before" : "tab-drop-after");
    }
  };
  const up = (ev) => {
    document.removeEventListener("mousemove", move);
    document.removeEventListener("mouseup", up);
    if (!dragging) return;
    const target = state.tabs.find((t) => t.tabEl.classList.contains("tab-drop-before") || t.tabEl.classList.contains("tab-drop-after"));
    if (target) {
      const after = target.tabEl.classList.contains("tab-drop-after");
      state.tabs.splice(state.tabs.indexOf(tab), 1);
      state.tabs.splice(state.tabs.indexOf(target) + (after ? 1 : 0), 0, tab);
    }
    renderTabs();
    void ev;
  };
  document.addEventListener("mousemove", move);
  document.addEventListener("mouseup", up);
}

function renameTab(tab) {
  if (!tab.titleEl) return;
  tab.renaming = true;
  const input = el("input", { type: "text", value: tab.title(), spellcheck: "false" });
  tab.titleEl.replaceChildren(input);
  input.focus();
  input.select();
  const done = (save) => {
    if (!tab.renaming) return;
    tab.renaming = false;
    if (save) tab.customTitle = input.value.trim();
    renderTabs();
    syncWindow();
    if (tab.kind === "terminal") tab.activePane.focus();
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") done(true);
    if (e.key === "Escape") done(false);
  });
  input.addEventListener("blur", () => done(true));
  input.addEventListener("mousedown", (e) => e.stopPropagation());
}

const TAB_COLORS = ["#C50F1F", "#E74856", "#F7630C", "#FFB900", "#C19C00", "#13A10E", "#16C60C", "#00B294",
  "#0063B1", "#0078D4", "#3A96DD", "#6B69D6", "#8764B8", "#B4009E", "#E3008C", "#7A7574"];

// ------------------------------------------------------------------ menus
let openMenuEl = null;
function closeMenu() {
  openMenuEl?.remove();
  openMenuEl = null;
  $$(".tb-btn.open").forEach((b) => b.classList.remove("open"));
}

/// items: {label, icon, key, run, disabled} | "-" | {colors: fn}
function showMenu(items, x, y, anchor = null) {
  closeMenu();
  const m = el("div", { class: "menu", role: "menu" });
  for (const it of items) {
    if (it === "-") { m.append(el("div", { class: "menu-sep" })); continue; }
    if (it.colors) {
      const grid = el("div", { class: "menu-colors" });
      for (const c of TAB_COLORS) grid.append(el("button", { style: { background: c }, title: c, onclick: () => { closeMenu(); it.colors(c); } }));
      m.append(grid);
      continue;
    }
    const row = el("div", { class: `menu-item${it.disabled ? " disabled" : ""}`, role: "menuitem" },
      el("span", { class: "mi-icon", html: it.icon || "" }),
      el("span", { class: "mi-label" }, it.label),
      it.key ? el("span", { class: "mi-key" }, it.key) : null);
    row.addEventListener("mouseup", (e) => {
      if (e.button === 2 && !it.rightOk) return;
      closeMenu();
      it.run?.(e);
    });
    m.append(row);
  }
  document.body.append(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(4, Math.min(x, innerWidth - r.width - 4))}px`;
  m.style.top = `${Math.max(4, Math.min(y, innerHeight - r.height - 4))}px`;
  openMenuEl = m;
  anchor?.classList.add("open");
}
document.addEventListener("mousedown", (e) => { if (openMenuEl && !openMenuEl.contains(e.target)) closeMenu(); }, true);
window.addEventListener("blur", closeMenu);

const KEY_LABELS = { plus: "+", minus: "-", comma: ",", period: ".", pgup: "PgUp", pgdn: "PgDn", esc: "Esc" };
/// "ctrl+shift+plus" → "Ctrl+Shift++". Split first: the names hold no "+" until they're mapped.
const prettyKeys = (k) => (k ? k.split("+").filter(Boolean).map((p) => KEY_LABELS[p] || (p.length === 1 ? p.toUpperCase() : p[0].toUpperCase() + p.slice(1))).join("+") : "");

function profileMenu() {
  const btn = $("#newTab");
  const r = btn.getBoundingClientRect();
  const def = defaultProfile();
  const items = profileList().map((p, i) => ({
    label: p.id === def.id ? `${p.name || "Profile"} (default)` : p.name || "Profile",
    icon: profileIcon(p),
    key: i < 9 ? prettyKeys(keysFor(`newTabProfile${i}`)) : "",
    run: (e) => {
      if (e.shiftKey) api("newWindow", { args: ["-p", p.id] });
      else if (e.altKey) splitPane("auto", p, false);
      else openTab(p);
    },
  }));
  items.push("-",
    { label: "Settings", icon: ICONS.settings, key: prettyKeys(keysFor("openSettings")), run: openSettings },
    { label: "Command palette", icon: ICONS.palette, key: prettyKeys(keysFor("commandPalette")), run: () => openPalette() },
    { label: "About", icon: ICONS.info, run: about });
  showMenu(items, r.left, r.bottom + 4, btn);
}

function paneMenu(pane, x, y) {
  const has = pane.term.hasSelection();
  showMenu([
    { label: "Copy", key: prettyKeys(keysFor("copy")), disabled: !has, run: () => pane.copy() },
    { label: "Paste", key: prettyKeys(keysFor("paste")), run: () => pane.paste() },
    { label: "Select all", key: prettyKeys(keysFor("selectAll")), run: () => pane.term.selectAll() },
    { label: "Find…", key: prettyKeys(keysFor("find")), run: () => pane.openSearch() },
    "-",
    { label: "Split right", key: prettyKeys(keysFor("splitRight")), run: () => splitPane("right") },
    { label: "Split down", key: prettyKeys(keysFor("splitDown")), run: () => splitPane("down") },
    { label: pane.readOnly ? "Make writable" : "Make read-only", run: () => togglePaneReadOnly(pane) },
    { label: "Clear buffer", run: () => pane.term.clear() },
    "-",
    { label: "Close pane", key: prettyKeys(keysFor("closePane")), run: () => closePane(pane) },
  ], x, y);
}

function tabMenu(tab, x, y) {
  const term = tab.kind === "terminal";
  const i = state.tabs.indexOf(tab);
  showMenu([
    { label: "Rename tab", disabled: !term, run: () => renameTab(tab) },
    { label: "Duplicate tab", disabled: !term, run: () => { activate(tab); duplicateTab(); } },
    { label: "Split tab", disabled: !term, run: () => { activate(tab); splitPane("auto"); } },
    { label: "Move tab to new window", disabled: !term, run: () => moveTabToNewWindow(tab) },
    "-",
    ...(term ? [{ colors: (c) => { tab.color = c; renderTabs(); } }, { label: "Reset tab color", run: () => { tab.color = ""; renderTabs(); } }, "-"] : []),
    { label: "Close tabs to the right", disabled: i === state.tabs.length - 1, run: () => state.tabs.slice(i + 1).forEach((t) => closeTab(t)) },
    { label: "Close other tabs", disabled: state.tabs.length < 2, run: () => state.tabs.filter((t) => t !== tab).forEach((t) => closeTab(t)) },
    { label: "Close tab", run: () => closeTab(tab) },
  ], x, y);
}

function togglePaneReadOnly(pane = state.active?.activePane) {
  if (!pane) return;
  pane.readOnly = !pane.readOnly;
  pane.el.classList.toggle("readonly", pane.readOnly);
  renderTabs();
}

// ------------------------------------------------------------------ dialogs, toast
function confirmDialog(title, text, okLabel = "OK", cancelLabel = "Cancel") {
  return new Promise((resolve) => {
    const wrap = el("div", { class: "dialog-wrap" });
    const done = (v) => { wrap.remove(); resolve(v); };
    const ok = el("button", { class: "btn primary", onclick: () => done(true) }, okLabel);
    wrap.append(el("div", { class: "dialog", role: "dialog" }, el("h2", {}, title), el("p", {}, text),
      el("div", { class: "dialog-btns" }, ok, el("button", { class: "btn", onclick: () => done(false) }, cancelLabel))));
    wrap.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Escape") done(false);
      if (e.key === "Enter") done(true);
    });
    document.body.append(wrap);
    ok.focus();
  });
}

function about() {
  const wrap = el("div", { class: "dialog-wrap" });
  const close = () => { wrap.remove(); state.active?.activePane?.focus(); };
  wrap.append(el("div", { class: "dialog" },
    el("div", { class: "st-hero", style: { padding: "24px 24px 6px", margin: 0 } }, el("img", { src: "/logo.png", alt: "" }),
      el("div", {}, el("h1", {}, "Axentra Terminal"), el("p", {}, `Version ${state.version}`))),
    el("p", {}, "Tabs, panes and profiles for Linux shells and PowerShell. Terminal emulation by xterm.js (MIT)."),
    el("div", { class: "dialog-btns" }, el("button", { class: "btn primary", onclick: close }, "Close"))));
  wrap.addEventListener("keydown", (e) => { if (e.key === "Escape" || e.key === "Enter") close(); });
  document.body.append(wrap);
  wrap.querySelector("button").focus();
}

let toastTimer = 0;
function toast(text, bad = false) {
  const t = $("#toast");
  t.textContent = text;
  t.classList.toggle("bad", bad);
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), bad ? 7000 : 2200);
}

// ------------------------------------------------------------------ commands
const activePane = () => (state.active?.kind === "terminal" ? state.active.activePane : null);
const COMMANDS = {
  commandPalette: { name: "Toggle command palette", run: () => openPalette() },
  openSettings: { name: "Open settings", run: openSettings },
  openSettingsJson: { name: "Open settings file (JSON)", run: () => api("openSettingsFile", { settings: state.settings }) },
  newTab: { name: "New tab", run: () => openTab() },
  newWindow: { name: "New window", run: () => api("newWindow", { args: [] }) },
  duplicateTab: { name: "Duplicate tab", run: duplicateTab },
  closePane: { name: "Close pane", run: () => (activePane() ? closePane(activePane()) : state.active && closeTab(state.active)) },
  closeTab: { name: "Close tab", run: () => state.active && closeTab(state.active) },
  closeOtherTabs: { name: "Close all other tabs", run: () => state.tabs.filter((t) => t !== state.active).forEach((t) => closeTab(t)) },
  closeWindow: { name: "Close window", run: () => requestClose() },
  nextTab: { name: "Next tab", run: () => activate(state.tabs[(state.tabs.indexOf(state.active) + 1) % state.tabs.length]) },
  prevTab: { name: "Previous tab", run: () => activate(state.tabs[(state.tabs.indexOf(state.active) - 1 + state.tabs.length) % state.tabs.length]) },
  renameTab: { name: "Rename tab", run: () => state.active && renameTab(state.active) },
  moveTabLeft: { name: "Move tab left", run: () => moveTab(-1) },
  moveTabRight: { name: "Move tab right", run: () => moveTab(1) },
  moveTabToNewWindow: { name: "Move tab to new window", run: () => state.active && moveTabToNewWindow(state.active) },
  splitAuto: { name: "Split pane (duplicate)", run: () => splitPane("auto") },
  splitRight: { name: "Split pane right", run: () => splitPane("right") },
  splitDown: { name: "Split pane down", run: () => splitPane("down") },
  moveFocusLeft: { name: "Move focus left", run: () => moveFocus("left") },
  moveFocusRight: { name: "Move focus right", run: () => moveFocus("right") },
  moveFocusUp: { name: "Move focus up", run: () => moveFocus("up") },
  moveFocusDown: { name: "Move focus down", run: () => moveFocus("down") },
  resizePaneLeft: { name: "Resize pane left", run: () => resizePane("left") },
  resizePaneRight: { name: "Resize pane right", run: () => resizePane("right") },
  resizePaneUp: { name: "Resize pane up", run: () => resizePane("up") },
  resizePaneDown: { name: "Resize pane down", run: () => resizePane("down") },
  togglePaneZoom: { name: "Toggle pane zoom", run: toggleZoom },
  togglePaneSplitOrientation: { name: "Toggle pane split orientation", run: toggleSplitOrientation },
  togglePaneReadOnly: { name: "Toggle pane read-only mode", run: () => togglePaneReadOnly() },
  toggleBroadcastInput: { name: "Toggle broadcast input to all panes", run: () => {
    const t = state.active;
    if (t?.kind !== "terminal") return;
    t.broadcast = !t.broadcast;
    t.mount();
    renderTabs();
    toast(t.broadcast ? "Typing goes to every pane in this tab" : "Broadcast input off");
  } },
  copy: { name: "Copy", run: () => activePane()?.copy() },
  paste: { name: "Paste", run: () => activePane()?.paste() },
  selectAll: { name: "Select all", run: () => activePane()?.term.selectAll() },
  find: { name: "Find", run: () => activePane()?.openSearch() },
  clearBuffer: { name: "Clear buffer", run: () => activePane()?.term.clear() },
  resetTerminal: { name: "Reset terminal", run: () => activePane()?.term.reset() },
  restartConnection: { name: "Restart connection", run: () => { const p = activePane(); if (p) { const id = p.session; p.session = 0; if (id) api("close", { id }); p.restart(); } } },
  toggleFullscreen: { name: "Toggle fullscreen", run: () => (NATIVE ? sendWindow("fullscreen") : document.documentElement.requestFullscreen?.()) },
  toggleFocusMode: { name: "Toggle focus mode", run: () => setFocusMode(!state.focusMode) },
  toggleAlwaysOnTop: { name: "Toggle always on top mode", run: () => sendWindow("alwaysOnTop") },
  toggleRetroEffect: { name: "Toggle terminal visual effects", run: () => { const p = activePane(); if (p) { p.r.retroTerminalEffect = !p.r.retroTerminalEffect; p.applyLook(); } } },
  toggleAcrylic: { name: "Toggle acrylic", run: () => { const p = activePane(); if (p) { p.r.useAcrylic = !p.r.useAcrylic; if (p.opacity() >= 100 && p.r.useAcrylic) p.opacityOverride = 70; p.applyLook(); updateBlur(); } } },
  opacityUp: { name: "Increase opacity", run: () => adjustOpacity(10) },
  opacityDown: { name: "Decrease opacity", run: () => adjustOpacity(-10) },
  fontSizeUp: { name: "Increase font size", run: () => activePane()?.zoomFont(1) },
  fontSizeDown: { name: "Decrease font size", run: () => activePane()?.zoomFont(-1) },
  fontSizeReset: { name: "Reset font size", run: () => activePane()?.zoomFont(0) },
  scrollUp: { name: "Scroll up", run: () => activePane()?.term.scrollLines(-1) },
  scrollDown: { name: "Scroll down", run: () => activePane()?.term.scrollLines(1) },
  scrollUpPage: { name: "Scroll up a page", run: () => activePane()?.term.scrollPages(-1) },
  scrollDownPage: { name: "Scroll down a page", run: () => activePane()?.term.scrollPages(1) },
  scrollToTop: { name: "Scroll to top", run: () => activePane()?.term.scrollToTop() },
  scrollToBottom: { name: "Scroll to bottom", run: () => activePane()?.term.scrollToBottom() },
  about: { name: "About", run: about },
  quit: { name: "Quit", run: () => requestClose() },
};
for (let i = 0; i < 9; i++) {
  COMMANDS[`newTabProfile${i}`] = { name: `New tab, profile index ${i}`, hidden: true, run: () => { const p = profileList()[i]; if (p) openTab(p); } };
  COMMANDS[`switchToTab${i}`] = { name: `Switch to tab ${i + 1}`, hidden: true, run: () => state.tabs[i] && activate(state.tabs[i]) };
}

function moveTab(d) {
  const i = state.tabs.indexOf(state.active);
  const j = i + d;
  if (j < 0 || j >= state.tabs.length) return;
  state.tabs.splice(i, 1);
  state.tabs.splice(j, 0, state.active);
  renderTabs();
}

function adjustOpacity(d) {
  const p = activePane();
  if (!p) return;
  p.opacityOverride = Math.max(10, Math.min(100, p.opacity() + d));
  p.applyLook();
  updateBlur();
  toast(`Opacity ${p.opacity()}%`);
}

function runCommand(cmd) {
  const c = COMMANDS[cmd];
  if (!c) return false;
  closeMenu();
  c.run();
  return true;
}

/// Shortcuts typed in a terminal: our bindings win, except that Ctrl+C copies only with a
/// selection (otherwise it's the shell's interrupt).
function onTerminalKey(e, pane) {
  if (e.type !== "keydown") return true;
  const k = eventKeys(e);
  if (k === "ctrl+c" && pane.term.hasSelection()) {
    e.preventDefault();
    pane.copy();
    return false;
  }
  if (k === "esc" && pane.term.hasSelection()) {
    pane.term.clearSelection();
    return false;
  }
  const cmd = KEYMAP.get(k);
  if (cmd && COMMANDS[cmd]) {
    e.preventDefault();
    runCommand(cmd);
    return false;
  }
  return true;
}

document.addEventListener("keydown", (e) => {
  if (e.defaultPrevented) return;
  if (e.target.closest?.(".xterm")) return;
  const k = eventKeys(e);
  if (k === "esc" && openMenuEl) { closeMenu(); return; }
  const cmd = KEYMAP.get(k);
  if (!cmd || !COMMANDS[cmd]) return;
  // Inside settings fields, leave text-editing keys alone.
  if (e.target.closest?.("input,textarea,select") && !/^(ctrl\+shift\+|ctrl\+alt\+|alt\+shift\+|f11|alt\+enter|ctrl\+comma|ctrl\+tab)/.test(k)) return;
  e.preventDefault();
  runCommand(cmd);
});

// ------------------------------------------------------------------ command palette
function fuzzy(query, text) {
  if (!query) return { score: 0, marks: [] };
  const q = query.toLowerCase(), t = text.toLowerCase();
  const at = t.indexOf(q);
  if (at >= 0) return { score: 1000 - at * 2 + (at === 0 || t[at - 1] === " " ? 200 : 0), marks: [...Array(q.length).keys()].map((i) => at + i) };
  const marks = [];
  let j = 0, score = 0, prev = -2;
  for (let i = 0; i < t.length && j < q.length; i++) {
    if (t[i] === q[j]) {
      marks.push(i);
      score += i === prev + 1 ? 8 : 1;
      if (i === 0 || t[i - 1] === " ") score += 10;
      prev = i;
      j++;
    }
  }
  return j === q.length ? { score, marks } : null;
}

function highlight(text, marks) {
  const set = new Set(marks);
  let out = "", open = false;
  [...text].forEach((ch, i) => {
    if (set.has(i) && !open) (out += "<b>"), (open = true);
    if (!set.has(i) && open) (out += "</b>"), (open = false);
    out += esc(ch);
  });
  return out + (open ? "</b>" : "");
}

function paletteItems() {
  const items = [];
  for (const [id, c] of Object.entries(COMMANDS)) {
    if (c.hidden) continue;
    items.push({ label: c.name, key: keysFor(id), run: () => runCommand(id) });
  }
  items.push(
    { label: "New tab…", more: true, children: () => profileList().map((p) => ({ label: p.name, icon: profileIcon(p), run: () => openTab(p) })) },
    { label: "Split pane…", more: true, children: () => profileList().flatMap((p) => [
      { label: `${p.name}, split right`, icon: profileIcon(p), run: () => splitPane("right", p, false) },
      { label: `${p.name}, split down`, icon: profileIcon(p), run: () => splitPane("down", p, false) }]) },
    { label: "New window…", more: true, children: () => profileList().map((p) => ({ label: p.name, icon: profileIcon(p), run: () => api("newWindow", { args: ["-p", p.id] }) })) },
    { label: "Select color scheme…", more: true, preview: true, children: () => allSchemes().map((s) => ({
      label: s.name, scheme: s.name,
      run: () => { const p = activePane(); if (p) { p.schemeOverride = s.name; p.apply(); } },
    })) },
    { label: "Set the tab color…", more: true, children: () => [...TAB_COLORS.map((c) => ({ label: c, icon: `<span style="display:block;width:14px;height:14px;border-radius:3px;background:${c}"></span>`, run: () => { if (state.active) { state.active.color = c; renderTabs(); } } })),
      { label: "Reset tab color", run: () => { if (state.active) { state.active.color = ""; renderTabs(); } } }] },
    { label: "Set opacity…", more: true, children: () => [100, 90, 80, 70, 60, 50, 40, 30].map((v) => ({ label: `${v}%`, run: () => { const p = activePane(); if (p) { p.opacityOverride = v; p.applyLook(); updateBlur(); } } })) },
  );
  return items.sort((a, b) => a.label.localeCompare(b.label));
}

function openPalette(initial = ">") {
  if ($(".palette")) return closePalette();
  closeMenu();
  const overlay = $("#overlay");
  overlay.hidden = false;
  const input = el("input", { type: "text", spellcheck: "false", "aria-label": "Type a command name" });
  const crumb = el("div", { class: "palette-crumb" });
  crumb.hidden = true;
  const list = el("div", { class: "palette-list", role: "listbox" });
  const pal = el("div", { class: "palette" },
    el("div", { class: "palette-head" }, crumb,
      el("div", { class: "palette-field" }, input,
        el("button", { class: "palette-clear", title: "Close", html: `<svg viewBox="0 0 16 16"><path d="M4 4l8 8M12 4l-8 8"/></svg>`, onclick: () => closePalette() }))),
    list);
  document.body.append(pal);
  let stack = [];
  let shown = [];
  let hot = 0;
  const pane = activePane();
  const before = pane ? pane.schemeOverride : null;
  let previewing = false;

  const source = () => (stack.length ? stack.at(-1).children() : null);
  const render = () => {
    const raw = input.value;
    let entries;
    if (stack.length) {
      entries = source();
      crumb.hidden = false;
      crumb.textContent = stack.map((s) => s.label.replace(/…$/, "")).join(" › ");
    } else if (raw.startsWith(">")) {
      entries = paletteItems();
      crumb.hidden = true;
    } else {
      // Without ">": switch between tabs.
      entries = state.tabs.map((t, i) => ({ label: t.title(), icon: t.kind === "settings" ? ICONS.settings : profileIcon(t.activePane?.profile), key: i < 9 ? keysFor(`switchToTab${i}`) : "", run: () => activate(t) }));
      crumb.hidden = false;
      crumb.textContent = "Tabs — type > for commands";
    }
    const q = stack.length ? raw.trim() : raw.replace(/^>/, "").trim();
    shown = entries.map((it) => ({ it, m: fuzzy(q, it.label) })).filter((x) => x.m);
    if (q) shown.sort((a, b) => b.m.score - a.m.score || a.it.label.localeCompare(b.it.label));
    hot = Math.min(hot, Math.max(0, shown.length - 1));
    list.replaceChildren();
    if (!shown.length) list.append(el("div", { class: "p-empty" }, "No matching commands"));
    shown.forEach(({ it, m }, i) => {
      const row = el("div", { class: `p-item${i === hot ? " hot" : ""}`, role: "option" },
        it.icon ? el("span", { class: "p-icon", html: it.icon }) : null,
        el("span", { class: "p-label", html: highlight(it.label, m.marks) }),
        it.more ? el("span", { class: "p-more", html: ICONS.chevron }) : null,
        it.key ? el("span", { class: "p-key" }, it.key) : null);
      row.addEventListener("mousemove", () => { if (hot !== i) { hot = i; mark(); } });
      row.addEventListener("click", () => { hot = i; choose(); });
      list.append(row);
    });
    preview();
  };
  const mark = () => {
    [...list.children].forEach((r, i) => r.classList.toggle("hot", i === hot));
    list.children[hot]?.scrollIntoView({ block: "nearest" });
    preview();
  };
  const preview = () => {
    const it = shown[hot]?.it;
    if (pane && it?.scheme) {
      previewing = true;
      pane.schemeOverride = it.scheme;
      pane.apply();
    }
  };
  const choose = () => {
    const it = shown[hot]?.it;
    if (!it) return;
    if (it.children) {
      stack.push(it);
      input.value = "";
      hot = 0;
      render();
      return;
    }
    previewing = false;
    closePalette(true);
    it.run();
  };
  pal.cleanup = (chosen) => {
    if (previewing && !chosen && pane) {
      pane.schemeOverride = before;
      pane.apply();
    }
  };
  input.addEventListener("input", () => { hot = 0; render(); });
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    const k = eventKeys(e);
    if (k === "down") { e.preventDefault(); hot = Math.min(shown.length - 1, hot + 1); mark(); }
    else if (k === "up") { e.preventDefault(); hot = Math.max(0, hot - 1); mark(); }
    else if (k === "pgdn") { e.preventDefault(); hot = Math.min(shown.length - 1, hot + 8); mark(); }
    else if (k === "pgup") { e.preventDefault(); hot = Math.max(0, hot - 8); mark(); }
    else if (k === "enter") { e.preventDefault(); choose(); }
    else if (k === "esc") { e.preventDefault(); closePalette(); }
    else if (k === "backspace" && !input.value && stack.length) { e.preventDefault(); stack.pop(); input.value = stack.length ? "" : ">"; render(); }
    else if (KEYMAP.get(k) === "commandPalette") { e.preventDefault(); closePalette(); }
  });
  overlay.onmousedown = () => closePalette();
  input.value = initial;
  render();
  input.focus();
}

function closePalette(chosen = false) {
  const pal = $(".palette");
  if (!pal) return;
  pal.cleanup?.(chosen);
  pal.remove();
  $("#overlay").hidden = true;
  if (!chosen) activePane()?.focus();
}

// ------------------------------------------------------------------ window, appearance
function setFocusMode(on) {
  state.focusMode = on;
  document.documentElement.classList.toggle("focus-mode", on);
  requestAnimationFrame(() => state.active?.panes().forEach((p) => p.refit()));
  if (on) toast(`Focus mode — ${prettyKeys(keysFor("toggleFocusMode")) || "command palette"} to leave`);
}

function applyChrome() {
  const root = document.documentElement;
  const theme = G("theme");
  const dark = theme === "system" ? (window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? state.systemDark) || state.systemDark : theme !== "light";
  root.classList.toggle("light", !dark);
  root.classList.toggle("mica", !!G("useMica"));
  root.classList.toggle("palette-acrylic", G("paletteAcrylic") !== false);
  root.classList.toggle("hide-tabs", !G("alwaysShowTabs") && state.tabs.length <= 1);
  for (const b of ["none", "subtle", "accent"]) root.classList.toggle(`border-${b}`, G("windowBorder") === b);
  root.style.setProperty("--chrome-a", G("useAcrylicInTabRow") ? "0.55" : "1");
  if (G("useMica")) $("#micaImage").style.backgroundImage = `url("/wallpaper?t=${Date.now() >> 16}")`;
}

let lastBlur = "";
/// The GNOME Shell helper blurs the desktop behind the window when the active pane wants
/// acrylic (or the tab row does) and something is actually see-through.
function updateBlur() {
  const p = activePane();
  const paneWants = p && p.r.useAcrylic && p.opacity() < 100;
  const on = !!(paneWants || (G("useAcrylicInTabRow") && !state.focusMode));
  const key = `${on}:${G("acrylicBlur")}`;
  if (key === lastBlur) return;
  lastBlur = key;
  api("blur", { on, radius: Number(G("acrylicBlur")) || 32 });
}

let lastSync = "";
function syncWindow() {
  const title = state.active ? state.active.title() : "Axentra Terminal";
  const guard = NATIVE;
  const key = `${title}\u0000${guard}`;
  if (key === lastSync) return;
  lastSync = key;
  api("state", { title, guard });
  applyChrome();
}

async function requestClose() {
  const terms = state.tabs.filter((t) => t.kind === "terminal");
  const settingsTab = state.tabs.find((t) => t.kind === "settings");
  if (settingsTab?.ui.dirty?.()) {
    activate(settingsTab);
    if (!(await confirmDialog("Discard unsaved changes?", "Your settings changes haven't been saved.", "Discard"))) return;
  }
  if (terms.length > 1 && G("confirmCloseAllTabs")) {
    if (!(await confirmDialog("Close all tabs?", `This window has ${terms.length} tabs open.`, "Close all"))) return;
  } else if (G("warnBusyClose")) {
    const ids = terms.flatMap((t) => t.panes()).map((p) => p.session).filter(Boolean);
    const infos = ids.length ? await api("infos", { ids }) : [];
    const busy = (Array.isArray(infos) ? infos : []).filter((i) => i.busy).map((i) => i.foreground).filter(Boolean);
    if (busy.length && !(await confirmDialog("Close the window?", `${busy.join(", ")} is still running.`, "Close"))) return;
  }
  quit();
}

function bindWindow() {
  window.axtRequestClose = () => requestClose();
  window.axtFocused = (f) => {
    state.focused = f;
    document.documentElement.classList.toggle("unfocused", !f);
  };
  window.axtOnTop = (on) => {
    state.onTop = on;
    $("#onTopBadge").hidden = !on;
    toast(on ? "Always on top" : "Always on top off");
  };
  window.axtDrop = (paths) => {
    const p = activePane();
    if (!p || !paths?.length) return;
    p.term.paste(paths.map((s) => (/^[\w@%+=:,./-]+$/.test(s) ? s : `'${s.replace(/'/g, `'\\''`)}'`)).join(" ") + " ");
    p.focus();
  };
  window.axtWindowState = ({ maximized, fullscreen }) => {
    state.maximized = maximized;
    state.fullscreen = fullscreen;
    document.documentElement.classList.toggle("maximized", !!maximized);
    document.documentElement.classList.toggle("fullscreen", !!fullscreen);
    $("#windowMaximize").title = maximized ? "Restore" : "Maximize";
    $("#windowMaximizeIcon").setAttribute("d", maximized ? "M5.5 3.5h7v7M3.5 5.5h7v7h-7z" : "M3.5 3.5h9v9h-9z");
  };
  // + opens the profile picker (Shift+click a profile for a new window, Alt+click to split);
  // Ctrl+Shift+T still opens the default profile straight away.
  $("#newTab").addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    if (openMenuEl) closeMenu();
    else profileMenu();
  });
  $("#settingsBtn").addEventListener("click", () => openSettings());
  if (!NATIVE) return;
  $("#windowControls").hidden = false;
  $("#windowMinimize").addEventListener("click", () => sendWindow("minimize"));
  $("#windowMaximize").addEventListener("click", () => sendWindow("toggleMaximize"));
  $("#windowClose").addEventListener("click", () => requestClose());
  const draggable = (e) => e.target.closest("#dragSpace,#titlebar,#tabstrip,#focusGrip") && !e.target.closest("button,input,.tab");
  let press = null;
  for (const id of ["#titlebar", "#focusGrip"]) {
    $(id).addEventListener("mousedown", (e) => {
      if (e.button !== 0 || !draggable(e)) return;
      e.preventDefault();
      press = { x: e.screenX, y: e.screenY };
    });
    $(id).addEventListener("dblclick", (e) => { if (draggable(e)) sendWindow("toggleMaximize"); });
  }
  document.addEventListener("mousemove", (e) => {
    if (!press) return;
    if (!(e.buttons & 1)) { press = null; return; }
    if (Math.hypot(e.screenX - press.x, e.screenY - press.y) < 4) return;
    press = null;
    sendWindow("drag");
  });
  document.addEventListener("mouseup", () => { press = null; });
  for (const edge of ["n", "ne", "e", "se", "s", "sw", "w", "nw"]) {
    const h = el("div", { class: `resizeEdge resize-${edge}`, "aria-hidden": "true" });
    h.addEventListener("mousedown", (e) => {
      if (e.button === 0) { e.preventDefault(); sendWindow("resize", { edge }); }
    });
    document.body.append(h);
  }
  sendWindow("state");
}

// ------------------------------------------------------------------ settings
async function saveSettings(next) {
  const res = await api("save", { settings: next });
  if (!res.ok) {
    toast(`Couldn't save settings: ${res.error}`, true);
    return false;
  }
  state.mtime = res.mtime;
  state.settings = next;
  state.settingsError = null;
  applySettings();
  return true;
}

function applySettings() {
  KEYMAP = keymap();
  applyChrome();
  for (const t of state.tabs) for (const p of t.panes()) p.apply();
  lastBlur = "";
  updateBlur();
  renderTabs();
}

function settingsHost() {
  return {
    get settings() { return state.settings; },
    get detected() { return state.detected; },
    get fonts() { return state.fonts; },
    get version() { return state.version; },
    get settingsPath() { return state.settingsPath; },
    get settingsError() { return state.settingsError; },
    defaults: D,
    schemes: allSchemes,
    resolved,
    icons: ICONS,
    profileIcon,
    commands: () => Object.entries(COMMANDS).filter(([, c]) => !c.hidden).map(([id, c]) => ({ id, name: c.name, keys: [...KEYMAP].filter(([, v]) => v === id).map(([k]) => k) })),
    normalizeKeys,
    eventKeys,
    api,
    save: saveSettings,
    toast,
    confirm: confirmDialog,
    close: () => { const t = state.tabs.find((x) => x.kind === "settings"); if (t) closeTab(t, true); },
    openJson: () => api("openSettingsFile", { settings: state.settings }),
    newProfile: (base) => base,
  };
}

/// settings.json changed on disk (edited by hand): reload it, as Windows Terminal does.
async function watchSettings() {
  const r = await api("mtime");
  if (r.mtime && r.mtime !== state.mtime) {
    state.mtime = r.mtime;
    const s = await api("reload");
    if (s.settingsError) {
      state.settingsError = s.settingsError;
      toast(`settings.json has an error, so the last good settings stay in use: ${s.settingsError}`, true);
      return;
    }
    if (s.settings && typeof s.settings === "object") {
      normalizeSettings(s.settings, state.detected);
      state.settings = s.settings;
      state.settingsError = null;
      applySettings();
      state.tabs.find((t) => t.kind === "settings")?.ui.reload?.();
      toast("Settings reloaded");
    }
  }
}

// ------------------------------------------------------------------ start
async function boot() {
  const init = await api("init");
  Object.assign(state, {
    settingsError: init.settingsError,
    settingsPath: init.settingsPath,
    mtime: init.mtime,
    detected: init.detected || [],
    fonts: init.fonts || [],
    startup: init.startup || {},
    home: init.home || "",
    version: init.version || "",
    systemDark: init.systemDark !== false,
    defaultTerminal: init.defaultTerminal,
    blur: init.blur,
  });
  let s = init.settings && typeof init.settings === "object" ? init.settings : null;
  const fresh = !s && !init.settingsError;
  if (!s) s = { defaultProfile: "", theme: "dark", profiles: { defaults: {}, list: [] }, schemes: [], actions: [] };
  const changed = normalizeSettings(s, state.detected);
  state.settings = s;
  if ((fresh || changed) && !init.settingsError) {
    const r = await api("save", { settings: s });
    if (r.mtime) state.mtime = r.mtime;
  }
  KEYMAP = keymap();
  bindWindow();
  applyChrome();
  const st = state.startup;
  const mode = st.mode || G("launchMode");
  if (mode === "focus" || mode === "maximizedFocus") setFocusMode(true);
  const prof = (st.profile && findProfile(st.profile)) || defaultProfile();
  if (st.profile && !findProfile(st.profile)) toast(`No profile named "${st.profile}"; opened ${prof.name}`, true);
  const cwd = st.cwd || (resolved(prof).startingDirectory ? "" : st.inheritCwd) || undefined;
  openTab(prof, { cwd, command: st.command || undefined, title: st.title || undefined });
  if (init.settingsError) toast(`settings.json has an error, so defaults are in use: ${init.settingsError}`, true);
  setInterval(watchSettings, 2000);
  window.matchMedia?.("(prefers-color-scheme: dark)").addEventListener?.("change", applyChrome);
}

boot();
