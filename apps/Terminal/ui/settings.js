// The Settings tab: Windows Terminal's settings pages over a draft copy of settings.json.
// Nothing changes until Save; app.js applies the saved file to every open pane.
"use strict";
(() => {
  const h = (tag, attrs = {}, ...kids) => {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v == null || v === false) continue;
      if (k === "class") e.className = v;
      else if (k === "html") e.innerHTML = v;
      else if (k === "style" && typeof v === "object") Object.assign(e.style, v);
      else if (k.startsWith("on") && typeof v === "function") e.addEventListener(k.slice(2), v);
      else e.setAttribute(k, v === true ? "" : v);
    }
    for (const c of kids.flat()) if (c != null && c !== false) e.append(c instanceof Node ? c : document.createTextNode(String(c)));
    return e;
  };
  const clone = (v) => JSON.parse(JSON.stringify(v ?? null));
  const get = (o, p) => p.split(".").reduce((x, k) => (x == null ? undefined : x[k]), o);
  const set = (o, p, v) => {
    const ks = p.split(".");
    let x = o;
    for (const k of ks.slice(0, -1)) x = x[k] && typeof x[k] === "object" ? x[k] : (x[k] = {});
    if (v === undefined) {
      delete x[ks.at(-1)];
      // Drop an emptied {} (font) so the profile inherits again.
      if (ks.length > 1 && !Object.keys(x).length) set(o, ks.slice(0, -1).join("."), undefined);
    } else x[ks.at(-1)] = v;
  };
  const SVG = {
    startup: `<svg viewBox="0 0 16 16"><path d="M8 1.5v6M4.5 3.8a5.5 5.5 0 107 0"/></svg>`,
    interaction: `<svg viewBox="0 0 16 16"><path d="M5 2.5v7l2-1.6 1.4 3.4 1.6-.7-1.4-3.3H11z"/></svg>`,
    appearance: `<svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/><path d="M8 2a6 6 0 010 12z" fill="currentColor"/></svg>`,
    schemes: `<svg viewBox="0 0 16 16"><path d="M8 1.8a6.2 6.2 0 100 12.4c1 0 1.3-.7 1-1.4-.4-.8.2-1.6 1-1.6h1.6a2.6 2.6 0 002.6-2.6C14.2 4.9 11.4 1.8 8 1.8z"/><circle cx="5" cy="7" r=".8"/><circle cx="7.5" cy="4.6" r=".8"/><circle cx="10.6" cy="5.4" r=".8"/></svg>`,
    rendering: `<svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="9" rx="1.5"/><path d="M5.5 14.5h5"/></svg>`,
    actions: `<svg viewBox="0 0 16 16"><rect x="1.5" y="4" width="13" height="8" rx="1.5"/><path d="M4 6.5h1M7 6.5h1M10 6.5h2M4 9.5h8"/></svg>`,
    defaults: `<svg viewBox="0 0 16 16"><path d="M3 3h10v10H3zM3 6.5h10"/></svg>`,
    add: `<svg viewBox="0 0 16 16"><path d="M8 3v10M3 8h10"/></svg>`,
    json: `<svg viewBox="0 0 16 16"><path d="M5.5 2.5c-1.5 0-1.5 1-1.5 2.2S3 7.5 2.5 8c.5.5 1.5 1.1 1.5 3.3s0 2.2 1.5 2.2M10.5 2.5c1.5 0 1.5 1 1.5 2.2s1 2.8 1.5 3.3c-.5.5-1.5 1.1-1.5 3.3s0 2.2-1.5 2.2"/></svg>`,
    reset: `<svg viewBox="0 0 16 16"><path d="M3 8a5 5 0 109-3M12 2v3H9"/></svg>`,
    chevron: `<svg viewBox="0 0 16 16"><path d="M6 3.5L10.5 8 6 12.5"/></svg>`,
    trash: `<svg viewBox="0 0 16 16"><path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 9h5.8l.6-9"/></svg>`,
    copy: `<svg viewBox="0 0 16 16"><rect x="5" y="5" width="8.5" height="8.5" rx="1.5"/><path d="M3 10.5V3.5A1 1 0 014 2.5h7"/></svg>`,
  };

  const LAUNCH = [["default", "Default"], ["maximized", "Maximized"], ["fullscreen", "Full screen"], ["focus", "Focus"], ["maximizedFocus", "Maximized focus"]];
  const CURSOR = [["bar", "Bar ( ┃ )"], ["underscore", "Underscore ( ▁ )"], ["vintage", "Vintage ( ▃ )"], ["filledBox", "Filled box ( █ )"], ["emptyBox", "Empty box ( ▯ )"]];
  const WEIGHTS = [["thin", "Thin"], ["extra-light", "Extra light"], ["light", "Light"], ["normal", "Normal"], ["500", "Medium"], ["600", "Semi bold"], ["bold", "Bold"], ["800", "Extra bold"], ["900", "Black"]];
  const ICON_CHOICES = [["", "Default"], ["bash", "Bash"], ["zsh", "Zsh"], ["fish", "Fish"], ["nu", "Nushell"], ["pwsh", "PowerShell"], ["python", "Python"], ["ssh", "SSH"], ["generic", "Terminal"]];

  function mount(view, host) {
    let draft = clone(host.settings);
    let page = { id: "startup" };
    let filter = "";
    const nav = h("nav", { class: "st-nav" });
    const scroll = h("div", { class: "st-scroll" });
    const dirtyNote = h("span", { class: "st-dirty" });
    const saveBtn = h("button", { class: "btn primary", onclick: () => save() }, "Save");
    const discardBtn = h("button", { class: "btn", onclick: () => discard() }, "Discard changes");
    view.append(nav, h("div", { class: "st-main" }, scroll, h("div", { class: "st-foot" }, dirtyNote, discardBtn, saveBtn)));

    const dirty = () => JSON.stringify(draft) !== JSON.stringify(host.settings);
    const touch = () => {
      const d = dirty();
      dirtyNote.textContent = d ? "You have unsaved changes." : "";
      saveBtn.disabled = !d;
      discardBtn.disabled = !d;
    };
    async function save() {
      if (await host.save(clone(draft))) {
        draft = clone(host.settings);
        host.toast("Settings saved");
        render();
      }
    }
    function discard() {
      draft = clone(host.settings);
      render();
    }

    // ---------------------------------------------------------- controls
    const G = (key) => draft[key] ?? host.defaults.GLOBAL_DEFAULTS[key];
    const profileById = (id) => draft.profiles.list.find((p) => p.id === id);
    // Where a profile setting comes from: the profile, then "defaults", then built-in.
    const inherited = (prof, key) => {
      const d = get(draft.profiles.defaults, key);
      return d !== undefined ? d : get(host.defaults.PROFILE_DEFAULTS, key);
    };

    function card(label, help, ctl, opts = {}) {
      const kids = [];
      if (opts.icon) kids.push(h("span", { class: "st-cico", html: opts.icon }));
      kids.push(h("div", { class: "st-txt" }, h("div", { class: "st-label" }, label), help ? h("div", { class: "st-help" }, help) : null));
      if (opts.reset) kids.push(h("button", { class: "st-reset", title: "Reset to inherited value", html: SVG.reset, onclick: opts.reset }));
      kids.push(h("div", { class: "st-ctl" }, ctl));
      const c = h("div", { class: `st-card${opts.onclick ? " clickable" : ""}`, onclick: opts.onclick }, ...kids);
      c.dataset.search = `${label} ${help || ""}`.toLowerCase();
      return c;
    }

    function control(type, value, onchange, extra = {}) {
      if (type === "toggle") {
        const i = h("input", { type: "checkbox" });
        i.checked = !!value;
        i.addEventListener("change", () => onchange(i.checked));
        return h("label", { class: "st-toggle" }, h("span", {}, value ? "On" : "Off"), i);
      }
      if (type === "select") {
        const s = h("select", { class: "st-select" });
        for (const [v, l] of extra.options) {
          const o = h("option", { value: v }, l);
          if (String(v) === String(value ?? "")) o.selected = true;
          s.append(o);
        }
        s.addEventListener("change", () => onchange(s.value));
        return s;
      }
      if (type === "number") {
        const i = h("input", { class: "st-input num", type: "number", value: value ?? "", min: extra.min, max: extra.max, step: extra.step || 1 });
        i.addEventListener("change", () => onchange(i.value === "" ? undefined : Number(i.value)));
        return i;
      }
      if (type === "range") {
        const out = h("output", {}, `${value}${extra.unit || ""}`);
        const i = h("input", { type: "range", min: extra.min, max: extra.max, step: extra.step || 1, value: value ?? extra.min });
        i.addEventListener("input", () => (out.textContent = `${i.value}${extra.unit || ""}`));
        i.addEventListener("change", () => onchange(Number(i.value)));
        return h("div", { class: "st-range" }, i, out);
      }
      if (type === "path") {
        const i = h("input", { class: "st-input wide", type: "text", value: value ?? "", placeholder: extra.placeholder || "", spellcheck: "false" });
        i.addEventListener("change", () => onchange(i.value.trim() || undefined));
        const browse = h("button", { class: "btn", onclick: async () => {
          const r = await fetch("/dialog/pick", { method: "POST", body: JSON.stringify({ kind: extra.kind, title: extra.title }) }).then((x) => x.json()).catch(() => ({}));
          if (r.path) { i.value = r.path; onchange(r.path); }
        } }, "Browse…");
        return h("div", { style: { display: "flex", gap: "8px" } }, i, browse);
      }
      if (type === "color") {
        const i = h("input", { type: "color", value: /^#[0-9a-f]{6}$/i.test(value || "") ? value : "#000000" });
        i.addEventListener("change", () => onchange(i.value.toUpperCase()));
        const none = h("button", { class: "btn", onclick: () => onchange(undefined) }, "None");
        return h("div", { style: { display: "flex", gap: "8px", alignItems: "center" } }, value ? i : h("span", { class: "st-help" }, "None"), value ? none : h("button", { class: "btn", onclick: () => onchange("#0078D4") }, "Choose"));
      }
      const i = h("input", { class: `st-input${extra.wide ? " wide" : ""}`, type: "text", value: value ?? "", placeholder: extra.placeholder || "", spellcheck: "false" });
      i.addEventListener("change", () => onchange(extra.allowEmpty ? i.value : i.value || undefined));
      return i;
    }

    // A global setting.
    function g(type, key, label, help, extra = {}) {
      return card(label, help, control(type, G(key), (v) => {
        if (v === undefined) delete draft[key];
        else draft[key] = type === "select" && extra.numeric ? Number(v) : v === "true" ? true : v === "false" ? false : v;
        extra.after?.();
        touch();
        if (type === "toggle" || extra.rerender) render();
      }, extra));
    }

    // A profile setting (or a "defaults" one when prof is the defaults object).
    function p(prof, type, key, label, help, extra = {}) {
      const own = get(prof, key);
      const isDefaults = prof === draft.profiles.defaults;
      const value = own !== undefined ? own : isDefaults ? get(host.defaults.PROFILE_DEFAULTS, key) : inherited(prof, key);
      const reset = own !== undefined ? () => { set(prof, key, undefined); touch(); render(); } : null;
      return card(label, help, control(type, value, (v) => {
        if (type === "number" && v !== undefined && extra.min != null) v = Math.max(extra.min, Math.min(extra.max ?? Infinity, v));
        set(prof, key, v === "true" ? true : v === "false" ? false : v);
        touch();
        if (type === "toggle" || extra.rerender) render();
      }, extra), { reset });
    }

    // ---------------------------------------------------------- navigation
    function renderNav() {
      nav.replaceChildren();
      const search = h("input", { class: "st-search", type: "search", placeholder: "Search settings", value: filter });
      search.addEventListener("input", () => { filter = search.value.toLowerCase(); applyFilter(); });
      nav.append(search);
      const link = (id, label, icon, extra = {}) => {
        const a = h("div", { class: `st-link${page.id === id && page.profile === extra.profile ? " active" : ""}`, role: "link", tabindex: "0",
          onclick: () => { page = { id, ...extra }; render(); } },
          h("span", { class: "st-ico", html: icon }), h("span", {}, label));
        nav.append(a);
      };
      link("startup", "Startup", SVG.startup);
      link("interaction", "Interaction", SVG.interaction);
      link("appearance", "Appearance", SVG.appearance);
      link("schemes", "Color schemes", SVG.schemes);
      link("rendering", "Rendering", SVG.rendering);
      link("actions", "Actions", SVG.actions);
      nav.append(h("div", { class: "st-group" }, "Profiles"));
      link("profile", "Defaults", SVG.defaults, { profile: "defaults" });
      for (const pr of draft.profiles.list) link("profile", pr.name || "Profile", host.profileIcon(pr), { profile: pr.id });
      const add = h("div", { class: "st-link", onclick: addProfile }, h("span", { class: "st-ico", html: SVG.add }), h("span", {}, "Add a new profile"));
      nav.append(add, h("div", { class: "grow" }));
      nav.append(h("div", { class: "st-link", onclick: () => host.openJson() }, h("span", { class: "st-ico", html: SVG.json }), h("span", {}, "Open JSON file")));
    }

    function applyFilter() {
      for (const c of scroll.querySelectorAll(".st-card[data-search]")) c.style.display = !filter || c.dataset.search.includes(filter) ? "" : "none";
    }

    function addProfile() {
      const id = "user." + Math.random().toString(36).slice(2, 10);
      draft.profiles.list.push({ id, name: "New profile", commandline: "bash", icon: "generic" });
      page = { id: "profile", profile: id };
      touch();
      render();
    }

    // ---------------------------------------------------------- pages
    const crumb = (...parts) => {
      const c = h("h1", { class: "st-crumb" });
      parts.forEach((part, i) => {
        if (i) c.append(h("span", { class: "sep", html: SVG.chevron }));
        c.append(typeof part === "string" ? h("span", {}, part) : h("span", { class: "link", onclick: part.go }, part.label));
      });
      return c;
    };
    const heading = (t) => h("div", { class: "st-h" }, t);

    function startupPage() {
      const profs = draft.profiles.list.filter((x) => !x.hidden).map((x) => [x.id, x.name]);
      const dt = h("div", { class: "st-ctl" }, h("span", { class: "st-help" }, "Checking…"));
      const dtCard = card("Default terminal application", "The terminal that opens for Ctrl+Alt+T, “Open in Terminal” and apps that need a terminal.", dt);
      host.api("defaultTerminal").then((st) => {
        const ours = st.isDefault;
        dt.replaceChildren(
          h("span", { class: "st-help", style: { marginRight: "8px" } }, ours ? "Axentra Terminal" : st.xdgFirst ? st.xdgFirst.replace(/\.desktop$/, "") : "System default"),
          h("button", { class: `btn${ours ? "" : " primary"}`, onclick: async () => {
            const r = await host.api("defaultTerminal", { set: !ours });
            host.toast(r.isDefault ? "Axentra Terminal is now your default terminal" : "GNOME Terminal is your default terminal again");
            render();
          } }, ours ? "Use GNOME Terminal" : "Make default"));
        if (!st.alternativeIsOurs && st.alternative) {
          dtCard.querySelector(".st-help").textContent += ` The system-wide x-terminal-emulator is ${st.alternative}; installing the Axentra Terminal package sets it.`;
        }
      });
      return [crumb("Startup"),
        g("select", "defaultProfile", "Default profile", "The profile that opens when you click + or press Ctrl+Shift+T.", { options: profs }),
        dtCard,
        g("select", "launchMode", "Launch mode", "How the window first appears. Focus hides the tab row; Ctrl+Shift+F11 toggles it.", { options: LAUNCH }),
        g("select", "newTabPosition", "New tab position", "", { options: [["afterLastTab", "After the last tab"], ["afterCurrentTab", "After the current tab"]] }),
        heading("Launch size"),
        g("number", "initialCols", "Columns", "The width of a new window, in characters.", { min: 20, max: 400 }),
        g("number", "initialRows", "Rows", "The height of a new window, in lines.", { min: 5, max: 200 }),
      ];
    }

    function interactionPage() {
      return [crumb("Interaction"),
        g("toggle", "copyOnSelect", "Automatically copy selection to clipboard", "Selecting text copies it, as in most Linux terminals."),
        g("toggle", "trimPaste", "Remove trailing white space when pasting", "Only for single-line text."),
        g("text", "wordDelimiters", "Word delimiters", "Characters that end a word when you double-click to select.", { wide: true, allowEmpty: true }),
        g("toggle", "rightClickContextMenu", "Right-click opens a menu", "When off, right-click copies the selection, or pastes when nothing is selected."),
        g("toggle", "focusFollowMouse", "Focus follows the mouse", "Pointing at a pane focuses it."),
        heading("Closing"),
        g("toggle", "confirmCloseAllTabs", "Warn when closing more than one tab", ""),
        g("toggle", "warnBusyClose", "Warn when a command is still running", "When you close the window while a program (not just the shell) is running."),
      ];
    }

    function appearancePage() {
      const blurCard = card("System acrylic blur", "Real blur of the desktop behind see-through panes. A small GNOME Shell helper does it; new helpers load after you sign out and back in.", h("span", { class: "st-help" }, "Checking…"), { icon: SVG.appearance });
      host.api("blurStatus").then((st) => {
        const ctl = blurCard.querySelector(".st-ctl");
        const label = st.state === "ACTIVE" || st.state === "1" ? "Active" : st.enabled ? "Enabled: sign out and back in to start it" : st.installed ? "Installed, not enabled" : "Not installed (comes with the package)";
        ctl.replaceChildren(h("span", { class: "st-help", style: { marginRight: "8px" } }, label));
        if (st.installed && !st.enabled) ctl.append(h("button", { class: "btn primary", onclick: async () => { await host.api("enableBlur"); render(); } }, "Enable"));
      });
      return [crumb("Appearance"),
        g("select", "theme", "Application theme", "Tab row, menus and settings.", { options: [["dark", "Dark"], ["light", "Light"], ["system", "Use system setting"]] }),
        g("toggle", "alwaysShowTabs", "Always show tabs", "When off, the tab row hides while only one tab is open."),
        g("select", "tabWidthMode", "Tab width mode", "", { options: [["equal", "Equal"], ["titleLength", "Size to content"], ["compact", "Compact"]] }),
        g("select", "showCloseButton", "Tab close buttons", "", { options: [["always", "Always"], ["hover", "On hover"], ["never", "Never"]] }),
        heading("Window"),
        g("toggle", "useMica", "Use Mica", "The tab row and see-through panes show your blurred, tinted desktop wallpaper."),
        g("toggle", "useAcrylicInTabRow", "Use acrylic in the tab row", "The tab row is see-through and blurred."),
        g("toggle", "paletteAcrylic", "Acrylic command palette", "The command palette and menus are frosted glass."),
        g("select", "windowBorder", "Window border", "Focus mode and maximized windows never have one.", { options: [["subtle", "Subtle"], ["accent", "Accent color"], ["none", "None"]] }),
        blurCard,
        g("range", "acrylicBlur", "Blur strength", "How strongly the helper blurs what's behind acrylic panes.", { min: 4, max: 100, unit: "px" }),
        g("toggle", "disableAnimations", "Reduce animations", "Turns off smooth scrolling."),
      ];
    }

    function renderingPage() {
      return [crumb("Rendering"),
        g("select", "renderer", "Graphics renderer", "WebGL is faster for heavy output; the standard renderer handles transparency and fonts best.", { options: [["dom", "Standard (recommended)"], ["webgl", "WebGL (GPU)"]] }),
      ];
    }

    function actionsPage() {
      const rows = [];
      for (const c of host.commands().sort((a, b) => a.name.localeCompare(b.name))) {
        const keys = h("div", { class: "st-keys" }, ...c.keys.map((k) => {
          const chip = h("span", { class: "st-key", title: "Click to remove" }, k);
          chip.addEventListener("click", () => {
            draft.actions = (draft.actions || []).filter((a) => !(host.normalizeKeys(a.keys) === k));
            draft.actions.push({ command: "unbound", keys: k });
            touch();
            render();
          });
          return chip;
        }));
        const add = h("button", { class: "btn", title: "Add a key binding" }, "+");
        add.addEventListener("click", () => {
          const rec = h("span", { class: "st-key rec" }, "Press keys…");
          keys.append(rec);
          const onKey = (e) => {
            e.preventDefault();
            e.stopPropagation();
            const k = host.eventKeys(e);
            if (!k || k === "esc") { if (k === "esc") cleanup(); return; }
            draft.actions = (draft.actions || []).filter((a) => host.normalizeKeys(a.keys) !== k);
            draft.actions.push({ command: c.id, keys: k });
            cleanup();
            touch();
            render();
          };
          const cleanup = () => { window.removeEventListener("keydown", onKey, true); rec.remove(); };
          window.addEventListener("keydown", onKey, true);
        });
        rows.push(card(c.name, "", h("div", { style: { display: "flex", gap: "8px", alignItems: "center" } }, keys, add)));
      }
      return [crumb("Actions"), h("div", { class: "st-note" }, "Click a key to remove it; + records a new one. Bindings work in every pane and in Settings."), ...rows];
    }

    function schemesPage() {
      if (page.scheme) return schemeEditor();
      const all = host.schemes();
      const user = new Set((draft.schemes || []).map((s) => s.name));
      const rows = all.map((s) => {
        const chips = h("div", { class: "st-scheme-chips" }, ...["background", "red", "green", "yellow", "blue", "purple", "cyan", "foreground"].map((k) => h("i", { style: { background: s[k] } })));
        return card(s.name, user.has(s.name) ? "Custom" : "Built-in", h("div", { class: "st-scheme-row" }, chips, h("span", { class: "chev", html: SVG.chevron })),
          { onclick: () => { page = { id: "schemes", scheme: s.name }; render(); } });
      });
      const add = h("button", { class: "btn", onclick: () => {
        const base = clone(all.find((s) => s.name === "Campbell"));
        let n = 1;
        while (all.some((s) => s.name === `Color scheme ${n}`)) n++;
        base.name = `Color scheme ${n}`;
        draft.schemes = [...(draft.schemes || []), base];
        page = { id: "schemes", scheme: base.name };
        touch();
        render();
      } }, "Add new");
      return [crumb("Color schemes"), h("div", { style: { marginBottom: "14px" } }, add), ...rows];
    }

    function schemeEditor() {
      const builtIn = host.defaults.SCHEMES.find((s) => s.name === page.scheme);
      let s = (draft.schemes || []).find((x) => x.name === page.scheme);
      const editable = !!s;
      if (!s) s = clone(builtIn || host.schemes().find((x) => x.name === page.scheme));
      if (!s) { page = { id: "schemes" }; return schemesPage(); }
      const preview = h("div", { class: "st-preview", style: { background: s.background, color: s.foreground } });
      const col = (k) => `<span style="color:${s[k]}">`;
      preview.innerHTML = `${col("green")}you@zorin</span>:${col("blue")}~/projects</span>$ ls --color\n` +
        `${col("blue")}src</span>  ${col("green")}build.sh</span>  ${col("cyan")}link</span>  README.md  ${col("red")}core.dump</span>  ${col("yellow")}notes.txt</span>\n` +
        `${col("purple")}PS</span> /home/you&gt; Get-Process ${col("brightBlack")}| Sort CPU</span>\n` +
        `<span style="background:${s.selectionBackground};color:${s.background}">selected text</span> <span style="background:${s.cursorColor}">&nbsp;</span>`;
      const swatch = (k, label) => {
        const i = h("input", { type: "color", value: s[k] || "#000000", disabled: !editable });
        i.addEventListener("change", () => { s[k] = i.value.toUpperCase(); touch(); render(); });
        return h("label", { class: "st-swatch" }, i, label);
      };
      const names = ["black", "red", "green", "yellow", "blue", "purple", "cyan", "white"];
      const kids = [crumb({ label: "Color schemes", go: () => { page = { id: "schemes" }; render(); } }, s.name), preview];
      if (!editable) {
        kids.push(h("div", { class: "st-note" }, "Built-in schemes can't be changed. ",
          h("button", { class: "btn", onclick: () => {
            const c = clone(s);
            c.name = `${s.name} (copy)`;
            draft.schemes = [...(draft.schemes || []), c];
            page = { id: "schemes", scheme: c.name };
            touch();
            render();
          } }, "Duplicate")));
      } else {
        const nameInput = control("text", s.name, (v) => {
          if (!v || host.schemes().some((x) => x.name === v && x !== s)) return host.toast("That name is taken", true);
          for (const pr of [draft.profiles.defaults, ...draft.profiles.list]) if (pr.colorScheme === s.name) pr.colorScheme = v;
          s.name = v;
          page.scheme = v;
          touch();
          render();
        });
        kids.push(card("Name", "", nameInput),
          card("Delete this color scheme", "Profiles using it fall back to Campbell.", h("button", { class: "btn danger", onclick: () => {
            draft.schemes = draft.schemes.filter((x) => x !== s);
            page = { id: "schemes" };
            touch();
            render();
          } }, "Delete")));
      }
      kids.push(heading("Terminal colors"),
        h("div", { class: "st-swatches" }, ...names.map((n) => swatch(n, n[0].toUpperCase() + n.slice(1)))),
        h("div", { class: "st-swatches" }, ...names.map((n) => swatch("bright" + n[0].toUpperCase() + n.slice(1), "Bright " + n))),
        heading("System colors"),
        h("div", { class: "st-swatches" }, swatch("foreground", "Foreground"), swatch("background", "Background"), swatch("cursorColor", "Cursor"), swatch("selectionBackground", "Selection")));
      return kids;
    }

    function profilePage() {
      const isDefaults = page.profile === "defaults";
      const prof = isDefaults ? draft.profiles.defaults : profileById(page.profile);
      if (!prof) { page = { id: "startup" }; return startupPage(); }
      const fonts = [["", "Default"], ...host.fonts.map((f) => [f, f])];
      const schemes = host.schemes().map((s) => [s.name, s.name]);
      const kids = [crumb(isDefaults ? "Defaults" : prof.name || "Profile")];
      if (isDefaults) kids.push(h("div", { class: "st-note" }, "Settings here apply to every profile unless the profile sets its own value."));
      if (!isDefaults) {
        if (prof.source === "auto") kids.push(h("div", { class: "st-note" }, "Generated from what's installed on this computer. Hide it instead of deleting; it would come back."));
        kids.push(heading("General"),
          p(prof, "text", "name", "Name", "", { wide: true, rerender: true }),
          p(prof, "text", "commandline", "Command line", "The program to run, with its arguments. Leave empty for your login shell.", { wide: true }),
          p(prof, "path", "startingDirectory", "Starting directory", "Leave empty for your home folder.", { kind: "folder", title: "Starting directory", placeholder: "~" }),
          p(prof, "select", "icon", "Icon", "", { options: ICON_CHOICES, rerender: true }),
          p(prof, "text", "tabTitle", "Tab title", "Replaces the title that programs set.", { wide: true }),
          p(prof, "toggle", "hidden", "Hide profile from dropdown", ""),
        );
      }
      kids.push(heading("Appearance"),
        p(prof, "select", "colorScheme", "Color scheme", "", { options: schemes }),
        p(prof, "select", "font.face", "Font face", "", { options: fonts }),
        p(prof, "number", "font.size", "Font size", "In points.", { min: 4, max: 72, step: 0.5 }),
        p(prof, "select", "font.weight", "Font weight", "", { options: WEIGHTS }),
        p(prof, "number", "lineHeight", "Line height", "1.2 is the default.", { min: 0.8, max: 3, step: 0.05 }),
        p(prof, "number", "letterSpacing", "Letter spacing", "In pixels.", { min: -5, max: 10, step: 0.5 }),
        p(prof, "select", "cursorShape", "Cursor shape", "", { options: CURSOR }),
        p(prof, "toggle", "cursorBlink", "Blinking cursor", ""),
        p(prof, "select", "intenseTextStyle", "Intense text style", "", { options: [["bright", "Bright colors"], ["bold", "Bold font"], ["all", "Bold font with bright colors"], ["none", "None"]] }),
        p(prof, "select", "adjustIndistinguishableColors", "Automatically adjust lightness of indistinguishable text", "", { options: [["never", "Never"], ["indexed", "Only for colors in the color scheme"], ["always", "Always"]] }),
        p(prof, "toggle", "retroTerminalEffect", "Retro terminal effects", "Scan lines and a phosphor glow."),
        heading("Transparency"),
        p(prof, "range", "opacity", "Background opacity", "Below 100%, what's behind the window shows through.", { min: 0, max: 100, unit: "%" }),
        p(prof, "toggle", "useAcrylic", "Enable acrylic material", "Frosted glass: a tint and grain, and real blur from the system helper (see Appearance)."),
        heading("Background image"),
        p(prof, "path", "backgroundImage", "Background image path", "Or type desktopWallpaper.", { kind: "image", title: "Background image" }),
        p(prof, "select", "backgroundImageStretchMode", "Background image stretch mode", "", { options: [["uniformToFill", "Fill (crop)"], ["uniform", "Fit"], ["fill", "Stretch"], ["none", "Original size"]] }),
        p(prof, "select", "backgroundImageAlignment", "Background image alignment", "", { options: [["center", "Center"], ["topLeft", "Top left"], ["top", "Top"], ["topRight", "Top right"], ["left", "Left"], ["right", "Right"], ["bottomLeft", "Bottom left"], ["bottom", "Bottom"], ["bottomRight", "Bottom right"]] }),
        p(prof, "range", "backgroundImageOpacity", "Background image opacity", "", { min: 0, max: 1, step: 0.05 }),
        heading("Layout"),
        p(prof, "text", "padding", "Padding", "Pixels around the text: one value, or left,top,right,bottom.", {}),
        p(prof, "select", "scrollbarState", "Scrollbar visibility", "", { options: [["visible", "Visible"], ["hidden", "Hidden"]] }),
        heading("Advanced"),
        p(prof, "number", "historySize", "History size", "Lines kept above the screen.", { min: 0, max: 1000000 }),
        p(prof, "select", "closeOnExit", "Profile termination behavior", "", { options: [["automatic", "Automatic"], ["graceful", "Close only when the process exits successfully"], ["always", "Close when the process exits"], ["never", "Never close automatically"]] }),
        p(prof, "select", "bellStyle", "Bell notification style", "", { options: [["audible", "Audible"], ["window", "Flash window"], ["taskbar", "Flash taskbar"], ["audible,window", "Audible and flash window"], ["all", "All"], ["none", "None"]] }),
        p(prof, "toggle", "suppressApplicationTitle", "Suppress title changes", "Programs can't change the tab title."),
        p(prof, "color", "tabColor", "Tab color", ""),
      );
      if (!isDefaults) {
        const actions = h("div", { style: { display: "flex", gap: "8px", marginTop: "18px" } },
          h("button", { class: "btn", html: `${SVG.copy} Duplicate`, onclick: () => {
            const c = clone(prof);
            c.id = "user." + Math.random().toString(36).slice(2, 10);
            c.name = `${prof.name} (copy)`;
            delete c.source;
            draft.profiles.list.push(c);
            page = { id: "profile", profile: c.id };
            touch();
            render();
          } }),
          prof.source === "auto" ? null : h("button", { class: "btn danger", html: `${SVG.trash} Delete profile`, onclick: async () => {
            if (!(await host.confirm("Delete this profile?", `“${prof.name}” will be removed.`, "Delete"))) return;
            draft.profiles.list = draft.profiles.list.filter((x) => x !== prof);
            if (draft.defaultProfile === prof.id) delete draft.defaultProfile;
            page = { id: "startup" };
            touch();
            render();
          } }));
        kids.push(actions);
      }
      return kids;
    }

    function render() {
      if (!draft.profiles) draft.profiles = { defaults: {}, list: [] };
      if (!draft.profiles.defaults) draft.profiles.defaults = {};
      const top = scroll.scrollTop;
      const samePage = render.last === JSON.stringify(page);
      renderNav();
      const pageEl = h("div", { class: "st-page" });
      if (host.settingsError) pageEl.append(h("div", { class: "st-note bad" }, `settings.json has an error, so saving will replace it: ${host.settingsError}`));
      const builders = { startup: startupPage, interaction: interactionPage, appearance: appearancePage, schemes: schemesPage, rendering: renderingPage, actions: actionsPage, profile: profilePage };
      pageEl.append(...(builders[page.id] || startupPage)());
      if (page.id === "startup") {
        pageEl.append(h("div", { class: "st-hero", style: { marginTop: "34px", opacity: ".85" } }, h("img", { src: "/logo.png", alt: "" }),
          h("div", {}, h("h1", {}, "Axentra Terminal"), h("p", {}, `Version ${host.version} · ${host.settingsPath}`))));
      }
      scroll.replaceChildren(pageEl);
      scroll.scrollTop = samePage ? top : 0;
      render.last = JSON.stringify(page);
      applyFilter();
      touch();
    }

    render();
    return {
      dirty,
      focus: () => {},
      reload: () => { if (!dirty()) { draft = clone(host.settings); render(); } },
    };
  }

  window.AXT_SETTINGS = { mount };
})();
