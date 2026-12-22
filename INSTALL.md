# Install

You need **Zorin OS 18** (64-bit). You don't need a GitHub account.

## The easy way: let Claude Code or Codex do it

Open Claude Code or Codex on your Zorin computer and paste this:

```text
Install Axentra Command on this computer from https://github.com/MECMwithShawn/Zorin-Apps

1. Check that this is Zorin OS 18 or Ubuntu 24.04 on x86_64. Stop and tell me if it isn't.
2. Read INSTALL.md in that repo and follow "By hand". I'll type passwords myself.
3. Before installing, show me the package name and version, and check the downloaded file's SHA-256
   against the digest GitHub shows for it. Ask me before you run anything with sudo.
4. When it's done, open Axentra Command and tell me how to pick the other apps.

Don't install the other apps, change other settings or remove anything.
```

## By hand

Run these in a terminal, one at a time:

```bash
wget -T 15 -P ~/Downloads https://github.com/MECMwithShawn/Zorin-Apps/releases/download/command-v0.1.19/axentra-command_0.1.19-1_amd64.deb
```

```bash
sudo apt install ~/Downloads/axentra-command_0.1.19-1_amd64.deb
```

## Pick your apps

1. Open **Axentra Command** from the Start menu.
2. Under **Get more apps**, tick what you want.
3. Press **Install selected** and type your password once.

Updates show up in the same window.

If you install **Horizon**, close Brave completely and open it again. Brave will say it can read and change data on all websites; [here is why](apps/Horizon/README.md#what-it-can-access).

If you install **Lab Manager**, sign out and back in once before you use it.

## If something goes wrong

- **"Could not reach GitHub"**: check your connection, wait a minute, then press Refresh.
- **Anything else**: send Shawn the exact message.

## Remove an app

For example, to remove Space:

```bash
sudo apt remove axentra-space
```

The package names are `axentra-` followed by `command`, `space`, `notepad`, `pdf`, `archive`, `terminal`, `word`, `excel`, `usb` or `lab-manager`. Your own files stay.
