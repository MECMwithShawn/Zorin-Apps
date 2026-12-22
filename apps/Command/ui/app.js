"use strict";
// Axentra Command page. Talks to /api/* (served by AxentraCommand.exe).

const $ = (s, r = document) => r.querySelector(s);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

let S = null;           // last /api/state
let selected = null;    // app id open in the drawer
let editing = null;     // app being edited (null = new)
let loading = false;
let showMinor = false;
try { showMinor = localStorage.getItem("axc.minor") === "1"; } catch {}

const ICONS = {
  play: '<svg viewBox="0 0 24 24"><path d="M8 5.5v13l10-6.5z"/></svg>',
  folder: '<svg viewBox="0 0 24 24"><path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/></svg>',
  code: '<svg viewBox="0 0 24 24"><path d="m9 8-4 4 4 4M15 8l4 4-4 4"/></svg>',
  docs: '<svg viewBox="0 0 24 24"><path d="M7 3.5h7l4 4v13H7z"/><path d="M14 3.5v4h4M10 12h5M10 15.5h5"/></svg>',
  more: '<svg viewBox="0 0 24 24"><circle cx="6" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="18" cy="12" r="1.2"/></svg>',
  download: '<svg viewBox="0 0 24 24"><path d="M12 4v11M7 10.5l5 5 5-5M5 19.5h14"/></svg>',
  build: '<svg viewBox="0 0 24 24"><path d="M14.5 6.5a4 4 0 0 0 4.9 4.9l-8 8a2 2 0 0 1-2.8-2.8l8-8a4 4 0 0 0-2.1-2.1"/></svg>',
  term: '<svg viewBox="0 0 24 24"><rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="m7.5 10 3 2.5-3 2.5M12.5 15.5h4"/></svg>',
};

// ---------------------------------------------------------------- api

async function api(path, body) {
  const opt = body === undefined ? {} : { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
  const r = await fetch(path, opt);
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || r.statusText);
  return j;
}

async function load(force) {
  if (loading) return;
  loading = true;
  try {
    S = await api(force ? "/api/refresh" : "/api/state", force ? {} : undefined);
    render();
  } catch (e) {
    toast("Couldn't read the app list: " + e.message, true);
  } finally {
    loading = false;
  }
}

async function act(id, action) {
  try {
    const r = await api("/api/action", { id, action });
    if (r.message) toast(r.message);
    setTimeout(() => load(false), 1500);
  } catch (e) {
    toast(e.message, true);
  }
}

let toastTimer;
function toast(msg, bad) {
  const t = $("#toast");
  t.textContent = msg;
  t.className = "toast" + (bad ? " bad" : "");
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), bad ? 6000 : 3200);
}

// ---------------------------------------------------------------- helpers

const app = (id) => S.apps.find((a) => a.id === id);
const st = (id) => S.status.find((s) => s && s.id === id) || {};
const hidden = (id) => S.settings.hidden.includes(id);

// A fresh URL on each page load bypasses icons cached by older Command builds, and the
// icon file's stamp changes the URL when an app's artwork changes while Command is open.
const ICON_SESSION = Date.now().toString(36);
const iconUrl = (id) => {
  const stamp = st(id).icon_stamp;
  return `/api/icon/${encodeURIComponent(id)}?v=${encodeURIComponent(S?.version || "")}&session=${ICON_SESSION}&pack=${encodeURIComponent(S?.icon_pack || "")}${stamp ? `&t=${encodeURIComponent(stamp)}` : ""}`;
};

function iconHtml(a, cls = "icon") {
  const mono = `<div class="mono" style="--ac:${esc(a.accent || "#22d3ee")}">${esc((a.name.replace(/^Axentra\s*/i, "") || a.name)[0] || "?")}</div>`;
  // Command serves built-in suite icons by id even when the manifest names no icon file.
  return `<img class="${cls}" src="${iconUrl(a.id)}" alt="" onerror="this.outerHTML=this.dataset.fallback" data-fallback="${esc(mono)}">`;
}

function stateOf(a, s) {
  if (!s.installed) return { dot: "none", text: s.update?.ahead ? "Ready to install" : "Not installed" };
  if (a.kind === "extension") {
    const ex = s.extension || [];
    const off = ex.filter((p) => !p.enabled).length;
    if (off && off === ex.length) return { dot: "warn", text: "Turned off in your browser" };
    return { dot: "on", text: `In your browser${ex.length > 1 ? ` (${ex.length} profiles)` : ""}${off ? `, off in ${off}` : ""}` };
  }
  const svc = s.service;
  if (svc && svc.state !== "running") return { dot: "warn", text: `Service ${svc.state}` + (s.running ? " · app open" : "") };
  if (s.running) return { dot: "on", text: s.running > 1 ? `Running (${s.running})` : "Running" + (svc ? " · service on" : "") };
  return { dot: "", text: svc ? "Service on · app closed" : "Not running" };
}

function scopeLabel(s) {
  return { machine: "all users", user: "just you", unpacked: "unpacked", browser: "browser extension", copied: "copied in" }[s.scope] || "";
}

function versionCell(s) {
  const v = s.version ? esc(s.version) : '<span class="muted">—</span>';
  return v + (s.scope ? ` <span class="pill">${esc(scopeLabel(s))}</span>` : "");
}

function newer(a, b) {
  const p = (v) => String(v || "0").replace(/^v/i, "").split(/[-+ ]/)[0].split(".").map((x) => parseInt(x, 10) || 0);
  const x = p(a), y = p(b);
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) > (y[i] || 0);
  }
  return false;
}

function gitLine(g) {
  if (!g) return '<span class="muted">not under git</span>';
  const bits = [`${esc(g.branch)}`];
  if (g.dirty) bits.push(`<span class="pill warn">${g.dirty} changed</span>`);
  if (g.ahead) bits.push(`<span class="pill warn">${g.ahead} unpushed</span>`);
  if (!g.has_remote) bits.push('<span class="pill">local only</span>');
  if (!g.dirty && !g.ahead && g.has_remote) bits.push('<span class="pill good">clean</span>');
  return bits.join(" ");
}

function matches(a, q) {
  if (!q) return true;
  return (a.name + " " + a.tagline + " " + a.id + " " + a.kind).toLowerCase().includes(q);
}

// ---------------------------------------------------------------- render

function render() {
  $("#ver").textContent = "Version " + S.version;
  const q = $("#q").value.trim().toLowerCase();
  const visible = S.apps.filter((a) => !hidden(a.id));
  const shown = visible.filter((a) => matches(a, q));

  // Summary chips.
  const ss = visible.map((a) => st(a.id));
  const nInstalled = ss.filter((s) => s.installed).length;
  const nRunning = visible.filter((a, i) => ss[i].running || (a.kind === "extension" && ss[i].installed)).length;
  const nUpdates = ss.filter((s) => s.update?.ahead && s.update?.installer).length;
  const nDirty = ss.filter((s) => s.source?.git?.dirty || s.source?.git?.ahead).length;
  const nMore = visible.length - nInstalled;
  $("#summary").innerHTML = [
    [nInstalled, "installed"],
    ...(nMore ? [[nMore, nMore === 1 ? "more to get" : "more to get"]] : []),
    [nRunning, "running"],
    // Developer counters, only where some app has a source folder on this PC.
    ...(ss.some((s) => s.source?.exists)
      ? [[nUpdates, nUpdates === 1 ? "build ready to install" : "builds ready to install", nUpdates > 0], [nDirty, "with unsaved git work", nDirty > 0]]
      : []),
  ].map(([n, label, hot]) => `<div class="chip${hot ? " hot" : ""}"><b>${n}</b><span>${label}</span></div>`).join("");

  // Needs attention (action + warn first).
  const order = { action: 0, warn: 1, info: 2 };
  const notes = [];
  for (const a of visible) for (const n of st(a.id).notes || []) notes.push({ a, n });
  notes.sort((x, y) => order[x.n.level] - order[y.n.level]);
  const urgent = notes.filter((x) => x.n.level !== "info");
  const minor = notes.filter((x) => x.n.level === "info");
  const top = showMinor ? urgent.concat(minor) : urgent;
  $("#attention").hidden = notes.length === 0;
  $("#attention h2").textContent = urgent.length ? "Needs attention" : "All good";
  $("#minorToggle").hidden = minor.length === 0;
  $("#minorToggle").textContent = showMinor ? "Hide minor notes" : `Show ${minor.length} minor note${minor.length === 1 ? "" : "s"}`;
  $("#attentionList").innerHTML = top.map(({ a, n }, i) => `
    <li><span class="lvl ${n.level}"></span>
      <span class="who" data-open="${esc(a.id)}">${esc(a.name)}</span>
      <span class="what">${esc(n.text)}</span>
      ${n.action ? `<button class="btn small" data-act="${esc(a.id)}" data-action="${esc(n.action)}">${esc(actionLabel(n.action, a))}</button>` : ""}
    </li>`).join("");

  // Cards: what you have, then what you can get.
  const mine = shown.filter((a) => st(a.id).installed);
  const more = shown.filter((a) => !st(a.id).installed);
  $("#grid").innerHTML = mine.map((a) => card(a, st(a.id))).join("");
  $("#grid").hidden = mine.length === 0;
  $("#moreHead").hidden = more.length === 0;
  $("#moreGrid").innerHTML = more.map((a) => getCard(a, st(a.id))).join("");
  renderGetBar(more);
  $("#yoursHead").hidden = mine.length === 0 || more.length === 0;
  $("#empty").hidden = shown.length > 0 || visible.length === 0;
  // Poll faster while something downloads.
  fastPoll(visible.some((a) => downloading(st(a.id))));
  const hid = S.apps.filter((a) => hidden(a.id));
  $("#hiddenApps").hidden = hid.length === 0;
  $("#hiddenApps").innerHTML = hid.length ? "Hidden: " + hid.map((a) => `<button class="btn small" data-unhide="${esc(a.id)}">${esc(a.name)} · show</button>`).join("") : "";

  if (selected) drawer(selected);
}

function actionLabel(action, a) {
  if (action === "launch") return "Open";
  if (action === "get") return "Update from GitHub";
  if (action === "update") return st(a.id).installed ? "Install update" : "Install";
  if (action === "source") return "Open source";
  if (action === "docs") return "Open docs";
  if (action.startsWith("link:")) return a.links?.[+action.slice(5)]?.label || "Open";
  return action;
}

// ---------------------------------------------------------------- get more apps

function mb(n) {
  return n >= 1 << 20 ? `${(n / (1 << 20)).toFixed(n >= 100 << 20 ? 0 : 1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`;
}

// A GitHub download in progress. A finished or failed one stays in s.download, but is no
// reason by itself to offer the release again.
function downloading(s) {
  return ["downloading", "verifying", "installing"].includes(s.download?.state);
}

// Apps ticked for installing together.
const picks = new Set();
const canPick = (a) => { const s = st(a.id); return !s.installed && !!s.release?.sha256 && !downloading(s); };

function renderGetBar(more) {
  const bar = $("#getBar");
  for (const id of [...picks]) if (!more.some((a) => a.id === id && canPick(a))) picks.delete(id);
  const open = more.filter(canPick);
  bar.hidden = false;
  if (open.length) {
    const all = open.every((a) => picks.has(a.id));
    bar.innerHTML = `<button class="btn primary" data-install ${picks.size ? "" : "disabled"}>${ICONS.download} Install ${picks.size ? `${picks.size} selected` : "selected"}</button><button class="btn" data-pickall>${all ? "Clear" : "Select all"}</button>`;
  } else bar.hidden = true;
}

async function installPicked() {
  try {
    const r = await api("/api/install", { ids: [...picks] });
    picks.clear();
    toast(r.message);
    setTimeout(() => load(false), 400);
  } catch (e) {
    toast(e.message, true);
  }
}

// The Get button, or download progress. Shared by placeholder cards and the drawer.
function getButton(a, s, small) {
  const r = s.release;
  const d = s.download;
  const cls = small ? "btn small primary" : "btn primary";
  if (downloading(s)) {
    const pct = d.total ? Math.min(100, Math.round((d.received / d.total) * 100)) : 0;
    return `<div class="progress"><div class="bar" style="width:${d.state === "downloading" ? pct : 100}%"></div><span>${d.state === "installing" ? "Installing… enter your password if asked" : d.state === "verifying" ? "Checking SHA-256…" : `Downloading ${pct}% · ${mb(d.received)} of ${mb(d.total)}`}</span></div>`;
  }
  if (s.update?.ahead && s.update?.installer) {
    return `<button class="${cls}" data-act="${esc(a.id)}" data-action="update" title="${esc(s.update.file)}">${ICONS.download} ${s.installed ? "Install update" : "Install"} ${esc(s.update.version)}</button>`;
  }
  if (s.extension_ready && !s.installed) {
    return `<button class="${cls}" data-act="${esc(a.id)}" data-action="extension_setup">Install in browser</button>`;
  }
  if (r) {
    const label = (s.installed ? `Update to ${esc(r.version)}` : `Install ${esc(r.version)}`) + (r.prerelease ? " (testing)" : "");
    const note = r.sha256 ? "" : ' title="GitHub published no checksum for this file, so Command won\'t install it"';
    return `<button class="${cls}" data-act="${esc(a.id)}" data-action="get" ${r.sha256 ? "" : "disabled"}${note}>${ICONS.download} ${label}</button>`;
  }
  const label = {checking:"Checking releases…",unreachable:"Release check failed",platform_unavailable:s.platform === "linux" ? "Linux package pending" : "Package unavailable",testing_only:"Testing release only",unpublished:"No public release",unconfigured:"No release feed"}[s.availability] || "Checking releases…";
  return `<button class="${cls}" disabled>${esc(label)}</button>`;
}

function getCard(a, s) {
  const r = s.release;
  const d = s.download;
  const hasLocal = s.update?.ahead && s.update?.installer;
  const meta = hasLocal
    ? `<p class="muted small">Local ${s.platform === "linux" ? "Linux package" : "installer"} ready · ${esc(s.update.version)}</p>`
    : r
    ? `<dl class="facts"><dt>Latest</dt><dd>${esc(r.version)} <span class="pill">${esc(r.published)}</span></dd><dt>Download</dt><dd>${mb(r.size)} from GitHub${r.sha256 ? ' <span class="pill good">SHA-256 checked</span>' : ' <span class="pill warn">no checksum</span>'}</dd>${r.installer ? "" : `<dt>Install</dt><dd>${a.kind === "extension" ? "Load it from your browser's extensions page" : "Unzip and run"}</dd>`}</dl>`
    : `<p class="muted small">${esc(s.extension_ready ? "Local extension ready. Load it in your browser." : ({checking:"Checking GitHub releases…",unreachable:"Could not reach GitHub. Try Refresh.",platform_unavailable:s.platform === "linux" ? "Published for another platform; a Linux package is not published yet." : "No compatible package in the published release.",testing_only:"Enable testing releases in Settings to view this build.",unpublished:"No public GitHub release for this app.",unconfigured:"No release feed is configured."}[s.availability] || "Checking GitHub releases…"))}</p>`;
  const msg = d && (d.state === "error" || d.state === "done") ? `<p class="small ${d.state === "error" ? "error" : "muted"}">${esc(d.message)}</p>` : "";
  return `
  <article class="card get${picks.has(a.id) ? " picked" : ""}" style="--ac:${esc(a.accent || "#22d3ee")}" data-open="${esc(a.id)}">
    <div class="cardHead">
      ${iconHtml(a)}
      <div class="grow">
        <div class="title">${esc(a.name)}</div>
        <div class="tag">${esc(a.tagline)}</div>
        <div class="state"><span class="dot none"></span>Not installed</div>
      </div>
      ${canPick(a) ? `<label class="pick" title="Select ${esc(a.name)}"><input type="checkbox" data-pick="${esc(a.id)}" aria-label="Select ${esc(a.name)}" ${picks.has(a.id) ? "checked" : ""}></label>` : ""}
    </div>
    ${meta}
    ${msg}
    <div class="cardFoot">
      ${getButton(a, s)}
      <span class="grow"></span>
      ${r ? `<button class="btn ghost" title="Release page on GitHub" data-act="${esc(a.id)}" data-action="release_page">${ICONS.docs}</button>` : ""}
      <button class="btn ghost" title="Details" data-open="${esc(a.id)}">${ICONS.more}</button>
    </div>
  </article>`;
}

let fastTimer = null;
function fastPoll(on) {
  if (on && !fastTimer) fastTimer = setInterval(() => load(false), 1000);
  if (!on && fastTimer) { clearInterval(fastTimer); fastTimer = null; }
}

// ---------------------------------------------------------------- start with Command

const autostarts = (id) => (S.settings.start_with_command || []).includes(id);
const canAutostart = (a) => a.id !== "command" && a.kind !== "extension" && !!a.launch?.exe;

function autostartRow(a, s) {
  const how = a.background_args ? "quietly, in the tray" : "with its window open (it has no background mode)";
  const own = s.own_startup
    ? `<p class="muted small">${esc(a.name)} also starts at sign-in by itself (“${esc(s.own_startup)}”). Turn that off in ${esc(a.name)} if Command should be the one switch. Starting it twice is harmless.</p>`
    : "";
  return `<label class="switch"><input type="checkbox" data-autostart="${esc(a.id)}" ${autostarts(a.id) ? "checked" : ""}> Start with Axentra Command <span class="muted small">(${how})</span></label>${own}`;
}

async function setAutostart(id, on) {
  try {
    await api("/api/app/autostart", { id, on });
    toast(on ? `${app(id).name} will start when Axentra Command starts.` : `${app(id).name} won't start with Axentra Command.`);
    await load(false);
  } catch (e) {
    toast(e.message, true);
  }
}

// From the app's tray-status.json (docs/TRAY-HOST.md).
function badgePill(b) {
  if (!b) return "";
  const parts = [];
  if (b.danger) parts.push(`<span class="pill bad">${b.danger} ⚠</span>`);
  if (b.review) parts.push(`<span class="pill warn">${b.review} to review</span>`);
  if (!parts.length && b.tooltip) parts.push(`<span class="pill good">${esc(b.tooltip)}</span>`);
  return parts.length ? " " + parts.join(" ") : "";
}

function card(a, s) {
  const state = stateOf(a, s);
  const src = s.source || {};
  const up = s.update || {};
  const facts = [];
  facts.push(["Installed", versionCell(s)]);
  if (src.version) facts.push(["Source", `<span class="${s.version && newer(src.version, s.version) ? "newer" : ""}">${esc(src.version)}</span>`]);
  if (src.git) facts.push(["Git", gitLine(src.git)]);
  if (s.docs?.version) facts.push(["Docs", esc(s.docs.version)]);
  const banner = up.ahead && up.installer
    ? `<div class="banner">${ICONS.download}<span>${s.installed ? `<b>${esc(up.version)}</b> is built and ready` : `Installer <b>${esc(up.version)}</b> is ready`}</span><button class="btn small primary" data-act="${esc(a.id)}" data-action="update">${s.installed ? "Install update" : "Install"}</button></div>`
    : "";
  const can = (p) => !!p;
  return `
  <article class="card${s.installed ? "" : " off"}${selected === a.id ? " sel" : ""}" style="--ac:${esc(a.accent || "#22d3ee")}" data-open="${esc(a.id)}">
    <div class="cardHead">
      ${iconHtml(a)}
      <div class="grow">
        <div class="title">${esc(a.name)}</div>
        <div class="tag">${esc(a.tagline)}</div>
        <div class="state"><span class="dot ${state.dot}"></span>${esc(state.text)}${badgePill(s.badge)}${autostarts(a.id) ? ' <span class="pill" title="Starts when Axentra Command starts">auto-start</span>' : ""}</div>
      </div>
    </div>
    <dl class="facts">${facts.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join("")}</dl>
    ${banner}
    <div class="cardFoot">
      <button class="btn primary" data-act="${esc(a.id)}" data-action="launch" ${a.launch && (s.installed || !String(a.launch.exe || "").includes("/")) ? "" : "disabled"}>${ICONS.play} Open</button>
      <span class="grow"></span>
      <button class="btn ghost" title="Install folder" data-act="${esc(a.id)}" data-action="folder" ${can(s.install_dir) ? "" : "disabled"}>${ICONS.folder}</button>
      <button class="btn ghost" title="Source folder" data-act="${esc(a.id)}" data-action="source" ${src.exists ? "" : "disabled"}>${ICONS.code}</button>
      <button class="btn ghost" title="Public docs" data-act="${esc(a.id)}" data-action="docs" ${can(s.docs?.path) ? "" : "disabled"}>${ICONS.docs}</button>
      <button class="btn ghost" title="Details" data-open="${esc(a.id)}">${ICONS.more}</button>
    </div>
  </article>`;
}

function drawer(id) {
  const a = app(id);
  if (!a) return closeDrawer();
  const s = st(id);
  const src = s.source || {};
  const g = src.git;
  selected = id;
  $("#drawer").hidden = false;
  const ic = $("#dIcon");
  ic.hidden = false;
  ic.onerror = () => (ic.hidden = true);
  ic.src = iconUrl(a.id);
  $("#dName").textContent = a.name;
  $("#dTag").textContent = a.tagline;
  const state = stateOf(a, s);
  const row = (k, v) => (v ? `<dt>${k}</dt><dd>${v}</dd>` : "");
  const path = (p) => (p ? `<span class="path">${esc(p)}</span>` : "");
  const btn = (action, label, icon, enabled = true) => `<button class="btn small" data-act="${esc(id)}" data-action="${action}" ${enabled ? "" : "disabled"}>${icon || ""}${esc(label)}</button>`;
  const ext = (s.extension || []).map((p) => `${esc(p.name)} <span class="pill ${p.enabled ? "good" : "warn"}">${p.enabled ? "on" : "off"}</span>`).join("<br>");
  const notes = (s.notes || []).map((n) => `<div class="note"><span class="lvl ${n.level}"></span><div class="grow">${esc(n.text)}</div>${n.action ? btn(n.action, actionLabel(n.action, a)) : ""}</div>`).join("") || '<p class="muted">Nothing needs attention.</p>';
  $("#dBody").innerHTML = `
    <h3>Status</h3>
    <dl class="facts">
      ${row("State", `<span class="dot ${state.dot}" style="display:inline-block;margin-right:6px"></span>${esc(state.text)}`)}
      ${row("Installed", versionCell(s))}
      ${row("Location", path(s.install_dir))}
      ${s.service ? row("Service", `${esc(s.service.name)} <span class="pill ${s.service.state === "running" ? "good" : "warn"}">${esc(s.service.state)}</span>`) : ""}
      ${ext ? row("Edge", ext) : ""}
      ${s.update?.version ? row("Newest build", `${esc(s.update.version)} ${s.update.ahead ? '<span class="pill warn">newer</span>' : '<span class="pill">installed</span>'}<br>${path(s.update.file)}`) : ""}
    </dl>
    <div class="btnRow" style="margin-top:12px">
      ${s.installed ? btn("launch", "Open", ICONS.play, !!a.launch) : ""}
      ${!s.installed || (s.update?.ahead && s.update?.installer) || s.release_ahead || downloading(s) ? getButton(a, s, true) : ""}
      ${s.release ? btn("release_page", "Release page") : ""}
      ${s.update?.ahead && !s.update?.installer ? btn("update", "Show build", ICONS.download) : ""}
      ${btn("folder", "Install folder", ICONS.folder, !!s.install_dir)}
      ${(a.links || []).map((l, i) => btn("link:" + i, l.label)).join("")}
    </div>

    ${canAutostart(a) ? `<h3>Startup</h3>${autostartRow(a, s)}` : ""}

    <h3>Needs attention</h3>
    ${notes}

    <h3>Source</h3>
    <dl class="facts">
      ${row("Folder", src.path ? path(src.path) + (src.exists ? "" : ' <span class="pill warn">missing</span>') : '<span class="muted">not set</span>')}
      ${row("Version", src.version ? esc(src.version) : "")}
      ${g ? row("Branch", gitLine(g)) : src.exists ? row("Git", '<span class="muted">not under git</span>') : ""}
      ${g ? row("Last commit", `<code>${esc(g.commit)}</code> ${esc(g.date)}<br><span class="muted">${esc(g.subject)}</span>`) : ""}
      ${g && g.upstream ? row("Upstream", `${esc(g.upstream)}${g.behind ? ` <span class="pill warn">${g.behind} behind</span>` : ""}`) : ""}
    </dl>
    <div class="btnRow" style="margin-top:12px">
      ${btn("source", "Source folder", ICONS.code, src.exists)}
      ${btn("terminal", "Terminal", ICONS.term, src.exists)}
      ${btn("build", "Build (build.ps1)", ICONS.build, src.has_build)}
    </div>

    <h3>Public docs</h3>
    <dl class="facts">
      ${row("Folder", s.docs?.path ? path(s.docs.path) : '<span class="muted">none</span>')}
      ${row("Latest notes", s.docs?.version ? esc(s.docs.version) : "")}
    </dl>
    <div class="btnRow" style="margin-top:12px">${btn("docs", "Open docs", ICONS.docs, !!s.docs?.path)}</div>

    <h3>This entry</h3>
    <p class="muted small">${{ builtin: "Built into Axentra Command.", discovered: "Found in the app's repo: ", user: "Your saved copy: " }[a.origin] || ""}${a.file ? `<span class="path">${esc(a.file)}</span>` : ""}</p>
    <div class="btnRow">
      <button class="btn small" data-edit="${esc(id)}">Edit</button>
      <button class="btn small" data-hide="${esc(id)}">Hide from the board</button>
    </div>`;
  document.querySelectorAll(".card").forEach((c) => c.classList.toggle("sel", c.dataset.open === id));
}

function closeDrawer() {
  selected = null;
  $("#drawer").hidden = true;
  document.querySelectorAll(".card.sel").forEach((c) => c.classList.remove("sel"));
}

// ---------------------------------------------------------------- editor

const FIELDS = ["name", "id", "tagline", "kind", "accent", "launch_exe", "launch_args", "launch_url", "install_exe", "install_display_name", "process", "service", "source_path", "version_file", "icon", "dist_path", "dist_prefix", "dist_suffix", "docs", "order", "extension_path"];

function toForm(a) {
  const f = $("#editForm");
  const v = {
    name: a.name, id: a.id, tagline: a.tagline, kind: a.kind || "desktop", accent: a.accent || "#7c8cff",
    launch_exe: a.launch?.exe, launch_args: (a.launch?.args || []).join(" "), launch_url: a.launch?.url,
    install_exe: a.install?.exe, install_display_name: a.install?.display_name || "", process: (a.process || []).join(", "),
    service: a.service, source_path: a.source?.path, version_file: a.source?.version_file, icon: a.icon,
    dist_path: a.dist?.path, dist_prefix: a.dist?.prefix, dist_suffix: a.dist?.suffix, docs: a.docs, order: a.order ?? 100,
    extension_path: a.install?.extension_path,
  };
  for (const k of FIELDS) f.elements[k].value = v[k] ?? "";
  if (!/^#[0-9a-f]{6}$/i.test(f.elements.accent.value)) f.elements.accent.value = "#7c8cff";
  $("#jsonView").value = JSON.stringify(fromForm(a), null, 2);
}

function fromForm(base) {
  const f = $("#editForm").elements;
  const t = (k) => f[k].value.trim();
  const o = (x) => (x === "" ? null : x);
  const a = JSON.parse(JSON.stringify(base || {}));
  delete a.origin; delete a.file;
  a.id = t("id"); a.name = t("name"); a.tagline = t("tagline"); a.kind = t("kind"); a.accent = t("accent");
  a.order = parseInt(t("order"), 10) || 100;
  a.icon = o(t("icon"));
  a.install = { ...(a.install || {}), exe: o(t("install_exe")), display_name: o(t("install_display_name")), extension_path: o(t("extension_path")) };
  const args = t("launch_args") ? t("launch_args").match(/"[^"]*"|\S+/g).map((x) => x.replace(/^"|"$/g, "")) : [];
  a.launch = t("launch_exe") || t("launch_url") ? { exe: o(t("launch_exe")), args, url: o(t("launch_url")) } : null;
  a.process = t("process").split(/[,;\s]+/).filter(Boolean);
  a.service = o(t("service"));
  a.source = t("source_path") ? { path: t("source_path"), version_file: o(t("version_file")) } : null;
  a.dist = t("dist_path") ? { path: t("dist_path"), prefix: t("dist_prefix"), suffix: t("dist_suffix") } : null;
  a.docs = o(t("docs"));
  a.links = a.links || [];
  return a;
}

function openEditor(a) {
  editing = a ? a.id : null;
  $("#editTitle").textContent = a ? `Edit ${a.name}` : "Add an app";
  $("#editErr").hidden = true;
  $("#editDelete").hidden = !(a && a.origin === "user");
  $("#editDelete").textContent = a && (a.origin === "user") ? "Remove my copy" : "";
  $("#sFolder").value = "";
  toForm(a || { kind: "desktop", order: 100, accent: "#7c8cff" });
  $("#editForm").elements.id.readOnly = !!a;
  $("#editForm").dataset.base = JSON.stringify(a || {});
  $("#editor").hidden = false;
  setTimeout(() => (a ? $("#editForm").elements.tagline : $("#sFolder")).focus(), 30);
}

$("#editForm").addEventListener("input", (e) => {
  if (e.target.id === "jsonView" || e.target.id === "sFolder") return;
  $("#jsonView").value = JSON.stringify(fromForm(JSON.parse($("#editForm").dataset.base || "{}")), null, 2);
});
$("#jsonView").addEventListener("change", () => {
  try {
    const a = JSON.parse($("#jsonView").value);
    $("#editForm").dataset.base = JSON.stringify(a);
    toForm(a);
    $("#editErr").hidden = true;
  } catch (e) {
    $("#editErr").textContent = "The JSON has a mistake: " + e.message;
    $("#editErr").hidden = false;
  }
});

$("#sGo").addEventListener("click", async () => {
  const folder = $("#sFolder").value.trim();
  if (!folder) return;
  try {
    const { app: a } = await api("/api/app/suggest", { folder });
    $("#editForm").dataset.base = JSON.stringify(a);
    toForm(a);
    toast("Filled in what I could find. Check the fields before saving.");
  } catch (e) {
    toast(e.message, true);
  }
});
$("#sFolder").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); $("#sGo").click(); } });

$("#editForm").addEventListener("submit", async (e) => {
  e.preventDefault();
  let a;
  try {
    a = JSON.parse($("#jsonView").value);
    const fromFields = fromForm(a);
    a = fromFields;
  } catch {
    a = fromForm(JSON.parse($("#editForm").dataset.base || "{}"));
  }
  if (!editing && S.apps.some((x) => x.id === a.id)) {
    $("#editErr").textContent = `There's already an app with the id “${a.id}”.`;
    $("#editErr").hidden = false;
    return;
  }
  try {
    await api("/api/app/save", { app: a });
    $("#editor").hidden = true;
    toast(`Saved ${a.name}.`);
    selected = a.id;
    await load(false);
  } catch (err) {
    $("#editErr").textContent = err.message;
    $("#editErr").hidden = false;
  }
});
$("#editCancel").addEventListener("click", () => ($("#editor").hidden = true));
$("#editDelete").addEventListener("click", async () => {
  if (!editing) return;
  const a = app(editing);
  if (!confirm(`Remove your saved copy of ${a.name}? A built-in or repo version of it will show again.`)) return;
  try {
    await api("/api/app/delete", { id: editing });
    $("#editor").hidden = true;
    closeDrawer();
    load(false);
  } catch (e) {
    toast(e.message, true);
  }
});

// ---------------------------------------------------------------- settings

$("#applyIconPack").addEventListener("click", async () => {
  const button = $("#applyIconPack");
  const picker = $("#iconPack");
  const status = $("#iconPackStatus");
  button.disabled = picker.disabled = true;
  status.textContent = "Applying icon pack…";
  try {
    const result = await api("/api/icon-pack", { pack: picker.value });
    S.icon_pack = picker.value = result.pack;
    render();
    status.textContent = "Icon pack applied.";
  } catch (error) {
    status.textContent = error.message;
  } finally {
    button.disabled = picker.disabled = false;
  }
});

function openSettings() {
  const showIconPacks = !!S.icon_pack && location.protocol === "axc:";
  $("#iconPackSettings").hidden = !showIconPacks;
  if (showIconPacks && !$("#iconPack").disabled) {
    $("#iconPack").value = S.icon_pack;
    $("#iconPackStatus").textContent = "Changes apply to Command and the desktop launcher.";
  }
  const f = $("#settingsForm").elements;
  f.start_with_windows.checked = S.settings.start_with_windows;
  f.close_to_tray.checked = S.settings.close_to_tray;
  f.group_tray.checked = S.settings.group_tray;
  f.prereleases.checked = !!S.settings.prereleases;
  $("#autostartList").innerHTML = S.apps.filter((a) => !hidden(a.id) && canAutostart(a)).map((a) =>
    `<label class="check"><input type="checkbox" name="as_${esc(a.id)}" ${autostarts(a.id) ? "checked" : ""}> ${esc(a.name)} <span class="muted small">${a.background_args ? "in the tray" : "opens its window"}</span></label>`).join("");
  f.scan_roots.value = S.settings.scan_roots.join("\n");
  $("#userDir").textContent = S.user_apps_dir;
  $("#settings").hidden = false;
}
$("#settingsForm").addEventListener("submit", async (e) => {
  e.preventDefault();
  const f = e.target.elements;
  try {
    await api("/api/settings", {
      start_with_windows: f.start_with_windows.checked,
      close_to_tray: f.close_to_tray.checked,
      group_tray: f.group_tray.checked,
      prereleases: f.prereleases.checked,
      start_with_command: S.apps.filter((a) => f["as_" + a.id]?.checked).map((a) => a.id)
        .concat((S.settings.start_with_command || []).filter((id) => !f["as_" + id])),
      scan_roots: f.scan_roots.value.split(/\r?\n/),
    });
    $("#settings").hidden = true;
    toast("Settings saved.");
    load(true);
  } catch (err) {
    toast(err.message, true);
  }
});
$("#settingsCancel").addEventListener("click", () => ($("#settings").hidden = true));
$("#whatsNew").addEventListener("click", async () => {
  const t = await fetch("/api/changelog").then((r) => r.text());
  alert(t.replace(/^# .*\n+/, "").replace(/^## /gm, "").replace(/^### /gm, "  ").replace(/^- /gm, "    • "));
});

// ---------------------------------------------------------------- events

document.addEventListener("click", async (e) => {
  if (e.target.closest(".pick")) return; // ticking a card doesn't open it
  if (e.target.closest("[data-install]")) return installPicked();
  if (e.target.closest("[data-pickall]")) {
    const open = S.apps.filter((a) => !hidden(a.id) && matches(a, $("#q").value.trim().toLowerCase()) && canPick(a));
    const all = open.every((a) => picks.has(a.id));
    open.forEach((a) => (all ? picks.delete(a.id) : picks.add(a.id)));
    return render();
  }
  const actBtn = e.target.closest("[data-act]");
  if (actBtn) {
    e.stopPropagation();
    if (!actBtn.disabled) act(actBtn.dataset.act, actBtn.dataset.action);
    return;
  }
  const edit = e.target.closest("[data-edit]");
  if (edit) {
    const a = app(edit.dataset.edit);
    // Editing a built-in or repo app makes your own copy (it wins over theirs).
    openEditor(a);
    return;
  }
  const hide = e.target.closest("[data-hide]");
  if (hide) {
    await api("/api/app/hide", { id: hide.dataset.hide, hidden: true }).catch((err) => toast(err.message, true));
    closeDrawer();
    load(false);
    return;
  }
  const unhide = e.target.closest("[data-unhide]");
  if (unhide) {
    await api("/api/app/hide", { id: unhide.dataset.unhide, hidden: false }).catch((err) => toast(err.message, true));
    load(false);
    return;
  }
  const open = e.target.closest("[data-open]");
  if (open) {
    selected === open.dataset.open && !e.target.closest(".attention") ? closeDrawer() : drawer(open.dataset.open);
    return;
  }
  if (!e.target.closest("#drawer") && !e.target.closest(".modal") && !$("#drawer").hidden) closeDrawer();
});

document.addEventListener("change", (e) => {
  const pick = e.target.closest("[data-pick]");
  if (pick) {
    pick.checked ? picks.add(pick.dataset.pick) : picks.delete(pick.dataset.pick);
    return render();
  }
  const t = e.target.closest("[data-autostart]");
  if (t) setAutostart(t.dataset.autostart, t.checked);
});
$("#minorToggle").addEventListener("click", () => {
  showMinor = !showMinor;
  try { localStorage.setItem("axc.minor", showMinor ? "1" : "0"); } catch {}
  render();
});
$("#dClose").addEventListener("click", closeDrawer);
$("#addBtn").addEventListener("click", () => openEditor(null));
$("#settingsBtn").addEventListener("click", openSettings);
$("#refresh").addEventListener("click", () => { load(true); toast("Checking every app…"); });
$("#q").addEventListener("input", render);
$("#q").addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    const q = $("#q").value.trim().toLowerCase();
    const first = S.apps.find((a) => !hidden(a.id) && matches(a, q) && a.launch);
    if (first) act(first.id, "launch");
  } else if (e.key === "Escape") {
    $("#q").value = "";
    render();
  }
});
document.addEventListener("keydown", (e) => {
  if ((e.ctrlKey && e.key.toLowerCase() === "k") || (e.key === "/" && document.activeElement.tagName !== "INPUT" && document.activeElement.tagName !== "TEXTAREA")) {
    e.preventDefault();
    $("#q").focus();
    $("#q").select();
  } else if (e.key === "F5") {
    e.preventDefault();
    load(true);
  } else if (e.key === "Escape") {
    if (!$("#editor").hidden) $("#editor").hidden = true;
    else if (!$("#settings").hidden) $("#settings").hidden = true;
    else closeDrawer();
  }
});

// Native window controls stay inside the existing header. Browser preview mode
// has its own browser chrome and therefore does not show these controls.
if (window.ipc && typeof window.ipc.postMessage === "function") {
  const sendWindow = (action, fields = {}) => window.ipc.postMessage(JSON.stringify({ action, ...fields }));
  document.documentElement.classList.add("nativeWindow");
  $("#windowControls").hidden = false;
  $("#windowMinimize").addEventListener("click", () => sendWindow("minimize"));
  $("#windowMaximize").addEventListener("click", () => sendWindow("toggleMaximize"));
  $("#windowClose").addEventListener("click", () => sendWindow("close"));
  window.axcWindowState = ({ maximized }) => {
    document.documentElement.classList.toggle("maximized", maximized);
    const label = maximized ? "Restore" : "Maximize";
    $("#windowMaximize").title = label;
    $("#windowMaximize").setAttribute("aria-label", label);
    $("#windowMaximizeIcon").setAttribute("d", maximized
      ? "M5 3V1h10v10h-2M1 5h10v10H1z" : "M3 3h10v10H3z");
  };
  const interactiveHeaderTarget = (event) => event.target.closest("button,input,select,textarea,a,[role=button]");
  let headerPress = null;
  $(".top").addEventListener("mousedown", (event) => {
    if (event.button !== 0 || interactiveHeaderTarget(event)) return;
    event.preventDefault();
    headerPress = { x: event.screenX, y: event.screenY };
  });
  document.addEventListener("mousemove", (event) => {
    if (!headerPress) return;
    if (!(event.buttons & 1)) { headerPress = null; return; }
    if (Math.hypot(event.screenX - headerPress.x, event.screenY - headerPress.y) < 4) return;
    headerPress = null;
    sendWindow("drag");
  });
  document.addEventListener("mouseup", () => { headerPress = null; });
  $(".top").addEventListener("dblclick", (event) => {
    if (event.button !== 0 || interactiveHeaderTarget(event)) return;
    event.preventDefault();
    sendWindow("toggleMaximize");
  });
  for (const edge of ["n", "ne", "e", "se", "s", "sw", "w", "nw"]) {
    const handle = document.createElement("div");
    handle.className = `resizeEdge resize-${edge}`;
    handle.setAttribute("aria-hidden", "true");
    handle.addEventListener("mousedown", (event) => {
      if (event.button !== 0) return;
      event.preventDefault();
      sendWindow("resize", { edge });
    });
    document.body.append(handle);
  }
  new ResizeObserver(() => document.documentElement.style.setProperty(
    "--header-height", `${$(".top").getBoundingClientRect().height}px`
  )).observe($(".top"));
  sendWindow("state");
}

// Live: every 5 s while the window is visible, and right away when it comes back.
setInterval(() => { if (document.visibilityState === "visible") load(false); }, 5000);
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") load(false); });
// The tray's "Details in Axentra Command" opens an app's drawer.
window.axcOpen = (id) => {
  const go = () => (app(id) ? drawer(id) : null);
  S ? go() : load(false).then(go);
};
load(false);
