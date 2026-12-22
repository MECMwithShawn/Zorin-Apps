# Axentra Command on Linux

For Zorin OS 18 or Ubuntu 24.04 on x86_64. The package installs to `/opt/axentra/command` and adds `axentra-command` to the application menu. Settings stay in your home folder.

## Build and test

```bash
cargo test --locked
cargo build --release --locked
python3 packaging/linux/package.py --output dist
```

## Installing apps

Downloads come from this repo's public releases and happen as you, with no GitHub account. Only the last step runs as an administrator: `/opt/axentra/command/install-apps`. It copies each package to a root-only folder, checks its SHA-256 again, refuses anything that isn't an `axentra-` package, and hands the rest to `apt-get`.

## Limits

- Building projects from the board and the Windows terminal action don't work on Linux.
- Each app keeps its own tray icon.
