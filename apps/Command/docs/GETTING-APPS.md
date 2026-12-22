# Getting apps from GitHub

Apps that aren't installed appear under **Get more apps**. The packages come from the releases of **MECMwithShawn/Zorin-Apps**.

## How installing works

1. Command reads the repo's public releases, with no GitHub account. The list is cached for 15 minutes.
2. For each app it picks the newest release tagged `<tag_prefix><version>`. Drafts are skipped, and so are pre-releases unless **Settings → Testing channel** is on.
3. It downloads the file ending in `_amd64.deb` to `~/.local/share/axentra/command/Downloads`.
4. It checks the file's SHA-256 against the digest GitHub publishes. If they don't match, or GitHub has no digest, nothing is installed.
5. It asks for your password once and installs everything you ticked.

## Publishing an update

| App | Tag |
|---|---|
| Command | `command-v<version>` |
| Space | `space-v<version>` |
| Notepad | `notepad-v<version>` |
| PDF | `pdf-v<version>` |
| Archive | `zip-v<version>` |
| Terminal | `terminal-v<version>` |
| Word | `word-v<version>` |
| Excel | `excel-v<version>` |
| USB | `usb-v<version>` |
| Lab Manager | `lab-manager-v<version>` |

Attach the app's `.deb` to a release with that tag. GitHub works out the digest itself. To try it first, mark it as a pre-release: only people with the testing channel on will see it.

## New apps without a Command update

Command also reads `catalog.json` from the root of this repo. It's refreshed hourly, cached for offline use, and uses the same format as the files in `apps/Command/apps`. Catalog entries can't set local folders, may only point to repos owned by MECMwithShawn, and keep only `https://` links.

Set `AXENTRA_COMMAND_NO_CATALOG=1` to skip it in tests.
