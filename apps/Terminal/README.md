# Axentra Terminal

Linux shells and PowerShell in tabs and panes, modelled on Windows Terminal. Rust (tao + wry)
owns the ptys, settings file, clipboard and window; the page (`ui/`) runs xterm.js 6.0 and owns
tabs, panes, the command palette and Settings.

## Features
- Profiles generated from `/etc/shells`, PowerShell (`pwsh`, incl. `~/.local/bin`), Python and
  `~/.ssh/config` hosts; add your own in Settings.
- Tabs (drag to reorder, rename, color, move to new window), split panes (Alt+Shift+D/-/=),
  pane zoom, broadcast input, read-only panes, search (Ctrl+Shift+F).
- Command palette (Ctrl+Shift+P) with nested menus and live color-scheme preview; `>` removed
  switches tabs.
- Appearance: background opacity per profile (Ctrl+Shift+wheel at runtime), acrylic, Mica (blurred
  wallpaper), acrylic tab row, background images, retro effect, window border, focus mode
  (Ctrl+Shift+F11, or `--focus`), full screen (F11 / Alt+Enter), always on top.
- Real acrylic blur comes from the GNOME Shell helper `axentra-terminal-blur@mecmwithshawn.github.io`
  (installed by the package; enable it in Settings > Appearance, then sign out and back in). The
  page writes `~/.config/axentra-terminal/compositor.json`; the helper follows it.
- Settings as a tab (Ctrl+,), or edit `~/.config/axentra-terminal/settings.json` (reloads live).

## Default terminal
The package registers `/usr/bin/axentra-terminal` as the `x-terminal-emulator` alternative at
priority 50 (GNOME Terminal is 40), so Ctrl+Alt+T and apps needing a terminal use it. First launch
also puts it first in `~/.config/xdg-terminals.list` and sets GNOME's terminal key; Settings >
Startup switches back. Files gets "Open in Axentra Terminal" (needs python3-nautilus).

## Command line
    axentra-terminal [-p PROFILE] [-d DIR] [--title T] [--focus|--maximized|--fullscreen] [-e|-x|-- CMD...]
    AxentraTerminal --serve PORT     # page + API on http://127.0.0.1:PORT for development

## Build
    cargo test
    python3 packaging/linux/package.py --output ../../outputs/terminal-linux --revision N

Debug builds serve `ui/` from disk when `AXT_UI_DIR=ui` is set. `AXENTRA_TERMINAL_HOME=<dir>`
moves everything the app writes (tests). Icons come from the suite renderer (`src/suite.rs`,
copied from Axentra Command's `tools/suite-icons`).
