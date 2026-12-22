# axentra-word (app shell)

The eframe 0.36.2 window around the document: Word's title bar, classic ribbon, Backstage,
dialogs, status bar and Navigation pane. The binary is `AxentraWord`; everything lives in
the `axentra_word` library so it can be tested without a window.


## Plugging in the document engine

The shell owns no document. It talks to a `host::DocumentHost`:

- reads `ribbon_state()` (toggle states, font and size, style gallery, undo labels,
  contextual-tab flags) and `status()` (page, words, proofing, language);
- forwards document commands (`command::AppCommand`) to `apply()`. View, dialog, file and
  window commands are handled by the shell (`app::WordApp::dispatch`); dialogs answer with
  "apply" commands such as `ApplyFont(FontSettings)`;
- gives the central area to `ui_canvas(ui, &ViewState)` every frame;
- calls `open` / `save` / `export_pdf` / `print` / `autorecover` for files.

`engine::EditorHost` (aw-edit, aw-layout, the page renderer, aw-docx, aw-pdf, aw-spell) is
the host `main.rs` uses (`Startup { host: Box::new(host), .. }`). Controls whose command the
host does not `supports()` are hidden from the ribbon, as Word's P0 list asks. The shell
also calls `settings_changed` after File > Options, and the Navigation pane asks the host
for `outline`, `search_results`, `page_sizes` and `paint_page_thumbnail`.

Keyboard shortcuts (`keymap.rs`, research/word-features.md §4 and research/GAPS.md §2.4)
are translated and their events removed before `ui_canvas` runs; the canvas sees plain
typing, navigation keys and IME. The vendored egui-winit patch (AXENTRA-PATCHES.md at the
workspace root) makes Ctrl+Shift+V, Ctrl+Alt+C/V, image paste and keypad dashes work.

## Modules

| Module | What it does |
|---|---|
| `app` | Panels, dispatch, close guard, file choosers (rfd on a worker thread), settings, AutoSave/AutoRecover timers, QA hooks |
| `chrome`, `window_chrome` | Title bar: icon, AutoSave, Quick Access Toolbar, document name, Search (Alt+Q), account; caption buttons, drag, resize grips, `AXENTRA_CHROME_REPORT` |
| `ribbon/` | `model.rs` (tabs, groups, controls and menus as data), `mod.rs` (renderer, galleries, colour pickers, collapse rules), `colors.rs` (theme grid) |
| `backstage` | File tab: Home, New, Open, Info, Save As, Print (lpstat printers), Export, Account |
| `dialogs` | Modal framework and Font, Paragraph, Page Setup, Insert Table, Find and Replace, Word Count, Zoom, Symbol, Hyperlink, Language, Options, About, Shortcuts, save prompt |
| `statusbar`, `navpane` | Status bar with zoom slider and Customize menu; Navigation pane |
| `command`, `keymap`, `host` | The command vocabulary, Word's shortcuts, the host contract |
| `theme`, `fonts`, `icons` | Suite tokens (light/dark), Selawik UI fonts, Fluent SVG icons rasterised with vello_cpu |
| `settings`, `recent`, `paths`, `instance`, `desktop` | JSON settings, Recent list, XDG paths, per-window socket, GNOME integration |

## Visual QA

```sh
xvfb-run -a -s "-screen 0 1600x1000x24" env -u WAYLAND_DISPLAY WINIT_UNIX_BACKEND=x11 \
  LIBGL_ALWAYS_SOFTWARE=1 AXENTRA_WORD_HOME=/tmp/aw target/debug/AxentraWord \
  --theme light --size 1440x900 --screenshot shot.png
```

Add `--tab insert`, `--backstage print`, `--dialog font`, `--popup home.font.color`,
`--context table,header,picture`, `--navigation-pane` or `--collapsed-ribbon` to capture
other states (`AxentraWord --help`). Screenshot runs ignore the pointer so hover states do
not depend on where the virtual display's cursor is.
