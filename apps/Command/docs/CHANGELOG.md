# Changelog

## 0.1.19 - 2026-12-21
### Changed
- Browser extensions say "In your browser" instead of naming Edge.

## 0.1.18 - 2026-12-21
### Added
- Pick several apps and install them together with one password prompt. Each download is checked against GitHub's SHA-256, then checked again before it's installed.
- A download that stalls or slows to a crawl reconnects and carries on from where it stopped (0.1.18-5).
### Changed
- The app list is the ten apps in the Zorin-Apps repo.

## 0.1.17 - 2026-10-21
### Fixed
- An app's card and details pick up its new icon within a few seconds when the icon file changes, without restarting Command.
- An installed browser-extension package, such as Horizon 0.6.3-1, is no longer offered as an update to itself. Linux `.deb` builds and releases are compared with the installed package version, not the version the browser reports.
- The details panel's update button and Horizon's new-tab app list follow the same comparison, so neither offers a GitHub release that the installed package already has (Linux package 0.1.17-3; Horizon picks it up when its bundled bridge is next rebuilt).
- Updates are compared in Debian version order everywhere: the details panel, Horizon's app list, the tray's update list and local builds. A pre-release such as Axentra PDF 0.3.8~rust-preview.12 is no longer offered an older 0.3.x release, a release that only raises the package revision (0.6.3-3 over 0.6.3-2) is offered, and a package epoch is kept rather than ignored. A release tag without a revision, such as horizon-v0.6.3, is still not offered over the installed 0.6.3-2 (0.1.17-4).
- After a GitHub download finishes or fails, the details panel offers that release again only while it is still newer than the installed version (0.1.17-4).
- The Linux package's Installed-Size counts only the package's own files, rounded up per file like dpkg-gencontrol, instead of following `/usr/bin/axentra-command` into the build PC's installed copy. The package root is mode 0755 instead of 0700 (0.1.17-4).
- A GitHub release is compared by its `.deb` package's own Debian version, not only its tag. On the testing channel, horizon-v0.6.20 with `axentra-horizon_0.6.20-2_amd64.deb` is now offered over the installed 0.6.20-1. A `.deb` named for a different version than its tag still uses the tag's version. After the SHA-256 check, Command opens the package only if its control-file Version matches its file name (0.1.17-5).
- Horizon's mail card errors and status text say Mail instead of Outlook. The `axentra-outlook` data folder and `outlook:` message ids are unchanged (0.1.17-5).
### Changed
- The suite icons use the new outline style, including Axentra Excel's folded sheet.
- The Linux package takes its catalog icons from the suite renderer instead of from each app's own package, so regenerating the catalog no longer brings back older artwork. `--packaged-catalog-icons` restores the old behaviour (0.1.17-3).
- The USB master icon is 69 KB instead of 1.4 MB. Its embedded image is only recompressed; every pixel is unchanged (0.1.17-3).

## 0.1.15 - 2026-10-20
### Fixed
- Command uses the same Linux desktop identity for direct launches, launcher shortcuts and tray activation, so Zorin displays the Command icon instead of a generic gear.

## 0.1.14 - 2026-10-20
### Changed
- Minimize, maximize/restore and close now live in the app header, without a separate system title bar.
- Drag the header to move the window; double-click it to maximize or restore. Restored windows resize from their edges and corners.
- Opening Command from the tray preserves the window's restored size. Closing still follows the close-to-tray setting.
### Fixed
- Linux USB status and launch use the package's `/usr/bin/axentra-usb` executable.

## 0.1.13 - 2026-10-18
### Fixed
- App icons now bypass stale WebView2 cache entries when Command opens after an update. Cards and details use the running version and a fresh page-session URL, and icon responses disable browser caching.

## 0.1.12 - 2026-10-18
### New
- Axentra USB joins the suite with its approved mint USB icon, installed status, version, launch action and source/build links.

## 0.1.11 - 2026-10-16
### Changed
- Horizon cards and details use the approved warm gold sunrise, glass tile and luminous rim, matching the updated browser extension.

## 0.1.10 - 2026-10-16
### Changed
- Command opens maximized on launch, when opened from the tray, and when an existing instance is activated. Installer shortcuts and the post-install launch also request a maximized window; sign-in startup stays in the tray.
- CrystalWire cards and details use the lavender faceted diamond outline from the CrystalWire interface.

## 0.1.9 - 2026-10-14
### New
- Command updates itself: it's on its own board (command-v releases); updating starts Setup and Command steps aside so Setup can replace it.
- Update checks run in the background from the tray, not only with the window open. A cyan dot on the tray icon, the tooltip and one-click 'Update … to …' menu items show what's available.
- Testing channel (Settings): this PC also gets GitHub pre-releases, so new versions can be tried before everyone gets them.
- scripts/release.ps1 (pre-release first, then -Promote; refuses notes without the file's SHA-256) and scripts/sign.ps1 + docs/CODE-SIGNING.md (signs builds once signing is set up).

## 0.1.8 - 2026-10-14
### Changed
- The developer counters (builds ready to install, unsaved git work) only show on a PC that has an app's source folder.

## 0.1.7 - 2026-10-14
### Fixed
- A leftover tray-status.json from an app that isn't installed no longer raises a badge or a Needs attention note.
- Cards and the details panel use Command's built-in suite icons even when a manifest names no icon file (catalog apps, fresh PCs).

## 0.1.6 - 2026-10-14
### New
- Get more Axentra apps: apps that aren't installed show as cards with a Get button. Command downloads the installer from the app's GitHub release, checks it against GitHub's SHA-256 for that file, and only then runs Setup (docs/GETTING-APPS.md).
- Installed apps show when a newer release is out on GitHub.
- A remote catalog.json (Axentra-Software) can add new apps without a Command update.
- Axentra Ghost is built in, so it can be offered to people who don't have it.
### Changed
- Manifests from an app's repo now merge with the built-in ones instead of replacing them.
- The 'Open' button in Needs attention no longer reads 'launch'.

## 0.1.5 - 2026-10-14
### New
- Start with Command: pick apps (on each app's details panel or in Settings) that Command starts when it starts at sign-in, quietly in the tray when the app supports it (manifest `background_args`). Apps already running are skipped, and opening Command yourself never starts anything.
- The details panel says when an app also starts at sign-in by itself, so one switch can be turned off.
- Glass + Precision icons for Command and every app card.

## 0.1.4 - 2026-10-14
### Changed
- Tray menu items for AxentraPDF (Open File…, Exit) and Axentra Vault (Lock vault, Exit); Vault's entry points at its real install.

## 0.1.3 - 2026-10-14
### New
- Badges: apps can report counts in %LOCALAPPDATA%\Axentra\<App>\tray-status.json. Command's tray icon gets a red (danger) or amber (review) dot, and the counts show on the app's menu entry, its board card, the tooltip and "Needs attention".

## 0.1.2 - 2026-10-14
### New
- One tray icon for the whole suite. Each app has a submenu in Command's tray menu (Open/Show, the app's own items, details), with ● for running apps; the tooltip lists what's running.
- Apps that follow docs/TRAY-HOST.md (Axentra Spaces 0.1.2 and later) hide their own tray icon while Command is running and bring it back if Command closes. Turn this off with "Group Axentra tray icons" in the tray menu or Settings.
- Manifests can list `tray` items: arguments sent to the app's exe, or a URL.

## 0.1.1 - 2026-10-14
### Changed
- New suite icon set in the Axentra Ghost style: Command's own icon (window, tray, Start menu) and every suite app card (Vault, CrystalWire, Horizon, PDF, Spaces, Ghost). The set is drawn in code (tools/suite-icons), with simpler tiers at small sizes.

## 0.1.0 - 2026-10-14
### New
- One board for every Axentra app: installed version, running, service state, source version and git state, newest build in dist/, public docs version.
- "Needs attention": builds ready to install, stopped services, extensions Edge turned off, uncommitted or unpushed work, docs behind the app.
- Launch, open install/source/docs folders, run a ready installer, build (build.ps1) and open a terminal in the source folder.
- Add apps three ways: the Add app form (with "fill in from a folder"), a JSON file in %APPDATA%\Axentra\Command\apps, or an axentra.app.json in the app's own repo.
- Tray icon with a Launch menu for every app; Start with Windows; close to tray.
- Search box: type to filter, Enter launches the first match. Ctrl+K focuses it.
