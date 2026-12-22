# Building

Everything builds on Zorin OS 18 or Ubuntu 24.04 with a current stable Rust.

```bash
cd apps/Notepad && cargo build --release --locked
```

- **PDF** also needs `cmake`, `libclang-dev`, `qtbase5-dev` and `libqt5svg5-dev`.
- **The apps with windows built on WebKit** (Notepad, Archive, Terminal, Excel, Command) need `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev` and `libxdo-dev`.
- **Horizon** is a browser extension: `python3 apps/Horizon/packaging/package.py --key KEY.pem --output dist`. Signing needs Brave and your own key.
- **Lab Manager** is Python, with nothing to compile: `python3 apps/LabManager/package.py --output dist`.

`tools/refresh-package.py` puts a new build into an app's existing package as its next revision.

## Publishing an update

Command looks for one release per app, tagged `<id>-v<version>`, with a file ending in `_amd64.deb`. The ids are `command`, `space`, `notepad`, `pdf`, `zip` (Archive), `terminal`, `word`, `excel`, `usb`, `horizon` and `lab-manager`. Horizon is listed in `catalog.json`; the others are built into Command.
