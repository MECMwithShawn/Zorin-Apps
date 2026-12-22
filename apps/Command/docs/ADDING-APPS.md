# Adding an app to Axentra Command

Every app on the board comes from a small JSON manifest. There are three places it can come from. When two share an `id`, the later one wins:

1. **Built in**: `apps/*.json` in this repo, compiled into the exe (Command, Vault, CrystalWire, Ghost, Horizon, PDF, Spaces, Mail, Archive).
2. **The app's own repo**: an `axentra.app.json` at the top of any folder under the scan roots (default `~/code`; change it in Settings). This is the easiest way for a new app: add the file to its repo and it appears on its own. `source.path` defaults to that folder.
3. **Yours**: `%APPDATA%\Axentra\Command\apps\<id>.json`. The **Add app** and **Edit** buttons write these. Editing a built-in app saves your own copy, which then wins over the built-in one.

**Add app → Fill in from folder** guesses most fields from a repo: the version file, the icon, installers in `dist/`, and an installed copy with the same name.

## Manifest

```json
{
  "id": "notes",
  "name": "Axentra Notes",
  "tagline": "What it does, in a few words",
  "kind": "desktop",
  "order": 60,
  "accent": "#7c8cff",
  "icon": "{source}/assets/notes-512.png",
  "install": {
    "uninstall_key": "{GUID}_is1",
    "display_name": "Axentra Notes*",
    "exe": "%ProgramFiles%/Axentra/Notes/AxentraNotes.exe",
    "extension_path": null
  },
  "launch": { "exe": "%ProgramFiles%/Axentra/Notes/AxentraNotes.exe", "args": [], "url": null },
  "process": ["AxentraNotes.exe"],
  "service": null,
  "source": { "path": "~/code/axentra-notes", "version_file": "Cargo.toml" },
  "dist": { "path": "{source}/dist", "prefix": "AxentraNotes-", "suffix": "-Setup.exe" },
  "docs": "~/code/Notes/docs",
  "links": [{ "label": "Website", "url": "https://example.com" }]
}
```

Every field except `id` and `name` is optional.

| Field | What it does |
|---|---|
| `kind` | `desktop`, `extension`, `web` or `tool`. |
| `install.uninstall_key` | Uninstall registry subkey (for Inno Setup, `{AppId}_is1`). It's searched in HKLM, WOW6432Node and HKCU and gives the installed version and folder. |
| `install.display_name` | Matches the uninstall entry by name instead. A trailing `*` matches a prefix. |
| `install.exe` | The installed exe. Its file version is used when there's no uninstall entry. |
| `install.extension_path` | Unpacked Edge extension folder. Every Edge profile that loads it is listed, with a warning when Edge has turned it off. |
| `launch` | `exe` + `args`, or `url`. A bare exe name (`msedge.exe`) is found by Windows. `edge://` URLs open in Edge. |
| `process` | Exe names that mean "running". |
| `background_args` | Arguments that start the app quietly in the tray (e.g. `["--background"]`). "Start with Command" uses them at sign-in; without them, the app opens normally. |
| `tray` | Items for the app's submenu in Command's tray (see [TRAY-HOST.md](TRAY-HOST.md)). |
| `status_file` | Where the app writes its tray-status.json, if not the default. |
| `service` | A Windows service to report on. |
| `source.version_file` | `Cargo.toml` / `pyproject.toml` (first `version = "…"`), `manifest.json` / `package.json` (`version`), or `*.csproj` (`<Version>`). |
| `dist` | Where builds land. The newest `<prefix><version><suffix>` that's newer than the installed version shows **Install update**. |
| `docs` | Public docs folder. Its highest `releases/<version>.md` is compared with the app's version. |

Paths can use `~`, `%VARIABLES%`, forward slashes and `{source}` (the source folder).

## The checks behind "Needs attention"

- A build in `dist/` newer than what's installed (**Install update** runs that Setup).
- The app's service isn't running.
- Edge turned the extension off in a profile.
- Uncommitted changes, unpushed commits, or a source folder that isn't under git.
- The source version is ahead of both the installed version and the newest build.
- The public docs describe an older version than the app.

## Suite installation folders

Windows desktop apps install under `%ProgramFiles%\Axentra`, each in its own folder:
`Command`, `CrystalWire`, `Ghost`, `Mail`, `Spaces`, `Vault`, `PDF`, and `Archive`.
Setup requires administrator approval. User data stays in its existing profile folders.
Horizon remains a browser extension; its Windows companion installs under `Axentra\Horizon`.

Archive is built into Command as **Axentra Archive**, retaining the `zip` id and
`AxentraZip.exe` for compatibility. Command resolves registered and legacy installs
until they are reinstalled into the new layout. Existing files are not moved by Command.
