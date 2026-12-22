# One tray icon for the Axentra suite

Windows gives every program its own notification-area icon, and one program can't absorb another's. So the suite cooperates: **Axentra Command shows one icon for everyone**, and each app hides its own icon while Command is hosting.

## The contract

**Command (the host)** holds a named mutex while grouping is on:

```
Local\Axentra.TrayHost          (test mode: Local\Axentra.TrayHost.Test)
```

The mutex is released when grouping is turned off, and Windows releases it if Command exits or crashes.

**Each app** with a tray icon:

1. Checks every ~2 seconds whether the mutex exists (`OpenMutex(SYNCHRONIZE, …)` / .NET `Mutex.TryOpenExisting`). If it exists, the app hides its tray icon. If not, it shows the icon. Never hide on any other signal; the user must always have a way back into the app.
2. Keeps its notifications and everything else working as before. Only the icon is hidden.
3. Accepts its tray actions as command-line arguments and forwards them to the running copy (most Axentra apps are already single-instance). Examples from Spaces: `--new`, `--toggle`, `--show`, `--exit`.
4. Lists those actions in its manifest so they appear in Command's menu:

```json
"tray": [
  { "label": "New window…", "args": ["--new"] },
  { "label": "Show / hide windows", "args": ["--toggle"], "running_only": true },
  { "label": "Exit Axentra Spaces", "args": ["--exit"], "running_only": true, "separator": true }
]
```

`url` can be used instead of `args`. `running_only` hides the item while the app is closed, and `separator` draws a line above the item. Command always adds **Open/Show** (the manifest's `launch`) and **Details in Axentra Command**.

## Badges: tray-status.json

An app can report counts for Command to show. It writes this file whenever the counts change, replacing the whole file (write a temp file, then rename):

```
%LOCALAPPDATA%\Axentra\<App>\tray-status.json
```

```json
{ "app": "crystalwire", "danger": 0, "review": 3, "updated": 1792000000, "tooltip": "116 of 117 protected" }
```

- `<App>` is the app's name without "Axentra" or spaces: `CrystalWire`, `Ghost`, `Spaces`, `PDF`, `Vault`. To use another path, set `status_file` in the manifest.
- `danger` > 0 shows a red dot and `review` > 0 an amber dot. Both appear on Command's tray icon (rolled up across apps), on the app's submenu label, on its board card and in "Needs attention".
- `tooltip` is optional and at most 80 characters. Command shows it next to the counts, or as a green pill when both are 0.
- `updated` is Unix seconds. A file older than 24 hours is ignored while the app isn't running, so a closed app can't leave a stale badge.
- When the app shows its own icon (Command not hosting), it should badge that icon the same way.
- The file is plaintext and readable by any process running as you. Never put anything derived from private content in it (vault entries, file names, documents). Axentra Vault writes no status file for this reason.

## Rust (tray-icon) sketch

```rust
// every 2 s on the event loop
let hosted = unsafe {
    let h = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, w!("Local\\Axentra.TrayHost"));
    if !h.is_null() { CloseHandle(h); true } else { false }
};
tray.set_visible(!hosted)?;
```

## Status

| App | Tray icon | Follows the contract |
|---|---|---|
| Axentra Command | the host | — |
| Axentra Spaces | yes | 0.1.2 |
| Axentra Ghost | yes | 0.1.3 |
| Axentra CrystalWire | yes | 0.8.0 (also writes tray-status.json) |
| AxentraPDF | yes | 0.3.8 (built): Open File… / Exit |
| Axentra Vault | yes | installed (ae0a6e0): Show / Lock vault / Exit; no badges, by design |
| Axentra Horizon | Edge extension: can't own a Windows tray icon | hosted in Command only (Open = new Edge window) |

Every app is listed in Command's tray menu even before it follows the contract. Until then, it also keeps its own icon.
