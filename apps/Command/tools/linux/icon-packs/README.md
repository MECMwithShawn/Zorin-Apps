# Axentra Command icon packs on Linux

- **Original** preserves the 18 launcher icons from the existing Axentra set, plus higher-density artwork where available.
- **Neon Etching** gives the same 18 apps fine luminous glyphs in cyan, violet, and other app colors. Its Lucide attribution is included in the pack.

The switcher applies to desktop entries and Axentra Command app manifests detected on the machine. It works with the Axentra Command GNOME launcher when that integration is installed. Other menus or docks can show the same updated desktop icons.

## Install

On Zorin OS or Ubuntu, install the system Python bindings if needed. Zenity is optional for the standalone picker:

```bash
sudo apt install python3 python3-gi zenity
bash tools/linux/icon-packs/install.sh
```

The installer runs as your desktop user. It puts the artwork and switcher in the `icon-packs` directory under `AXENTRA_COMMAND_HOME`, which defaults to `${XDG_DATA_HOME:-$HOME/.local/share}/axentra/command`. It adds an **Axentra Icon Packs** menu shortcut. Installing or updating it keeps your current selection.

## Choose a pack or restore your previous icons

Open **Settings → App icons** in Command, choose **Original** or **Neon Etching**,
and select **Apply**. The board updates immediately. Close and reopen the taskbar
launcher to see the change there. **Restore previous icons** returns to the icon
settings saved before the first switch. The standalone **Axentra Icon Packs**
entry in the applications menu also works with Zenity installed.

For command-line use, run the installed switcher directly:

```bash
pack_dir="${AXENTRA_COMMAND_HOME:-${XDG_DATA_HOME:-$HOME/.local/share}/axentra/command}/icon-packs"
"$pack_dir/switch-pack.py" status
"$pack_dir/switch-pack.py" original
"$pack_dir/switch-pack.py" neon-etching
"$pack_dir/switch-pack.py" restore
```

Both packs are stored separately. Switching changes the icon reference in a user desktop entry or Command manifest. Before removing the installed icon-pack files, run `restore` so the desktop entries no longer reference those files.
