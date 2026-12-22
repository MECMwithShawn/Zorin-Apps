#!/usr/bin/env python3
"""Build the Axentra Word .deb for Zorin OS 18 / Ubuntu 24.04 x86_64.

Development packaging only; no Python ships in the package. The layout follows the rest
of the Axentra suite, so Axentra Command and the desktop find it:

  /opt/axentra/word/AxentraWord        program (stripped)
  /opt/axentra/word/VERSION            upstream version, read by Axentra Command
  /usr/bin/axentra-word                symlink to the program
  /usr/share/applications/axentra-word.desktop
  /usr/share/icons/hicolor/<n>x<n>/apps/axentra-word.png   (16 ... 512)
  /usr/share/metainfo/io.github.MECMwithShawn.AxentraWord.metainfo.xml
  /usr/share/axentra/command/apps/word.json                 Command app manifest
  /usr/share/doc/axentra-word/                              README, licences, changelog
  /usr/share/doc/axentra-word/egui-fonts/                   licences of the built-in UI fonts

Installing changes no file-type defaults (checked against this computer's desktop
entries with gio before a package is built) and touches no user data; removing the
package leaves ~/.config/axentra/word and ~/.local/share/axentra/word alone.

Usage:
  python3 packaging/linux/package.py --output dist            # cargo build --release, then package
  python3 packaging/linux/package.py --output dist --binary PATH --skip-build
  python3 packaging/linux/package.py --output dist --revision 2   # rebuild of the same version

A version is never reused: when the output folder already holds this version at the same
or a higher revision, packaging stops and names the next free --revision. apt and Axentra
Command compare version numbers, so a rebuilt package under an old number would never be
offered to anyone who installed the first one. --replace overwrites anyway (only for a
scratch folder whose packages were never installed).

Afterwards install from a normal terminal:  sudo apt install ./dist/axentra-word_<v>-<r>_amd64.deb
"""
import argparse
import hashlib
import json
import os
import pathlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import tomllib

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]

PACKAGE = "axentra-word"
BINARY = "AxentraWord"
CARGO_PACKAGE = "axentra-word"
INSTALL = pathlib.PurePosixPath("/opt/axentra/word")
APPSTREAM_ID = "io.github.MECMwithShawn.AxentraWord"
COMMAND_ID = "word"
PNG_SIZES = [16, 22, 24, 32, 48, 64, 96, 128, 192, 256, 512]
ICONS = ROOT / "assets" / "icons"

# Libraries the binary loads at run time. eframe/winit/glutin dlopen most of them, so
# readelf/ldd do not list them (research/suite-conventions.md §5.1 and §5.2); the
# SONAMEs are in DLOPENED_LIBRARIES. AccessKit talks D-Bus through zbus in pure Rust,
# but rfd's desktop-portal file chooser (Open, Save As) dlopens libdbus-1.so.3 and
# falls back to zenity without it, so libdbus-1-3 is a dependency like libgl1.
# Programs it runs: fc-list (fontconfig) fills the font box's "All Fonts" list and
# xdg-open (xdg-utils) opens links, as Axentra Notepad and Excel declare them.
DEPENDS = ", ".join([
    "libc6 (>= 2.39)",
    "libgcc-s1",
    "libgl1",
    "libegl1",
    "libwayland-client0",
    "libwayland-cursor0",
    "libwayland-egl1",
    "libxkbcommon0",
    "libx11-6",
    "libx11-xcb1",
    "libxcb1",
    "libxcursor1",
    "libxi6",
    "libxrandr2",
    "libxkbcommon-x11-0",
    "libxrender1",
    "libdbus-1-3",
    "fontconfig",
    "xdg-utils",
])
# SONAME -> package for every library the program dlopens instead of linking, so
# dpkg-shlibdeps could not find them; test_package.py checks a built program's strings
# against this table. glutin's GLX code loads libXrender for transparent visuals. The
# research list (§5.2) also names libwayland-cursor0, libxrandr2 and libxcb1, which the
# current crates reach in pure Rust or through libX11-xcb; they stay declared.
DLOPENED_LIBRARIES = {
    "libGL.so.1": "libgl1",
    "libEGL.so.1": "libegl1",
    "libwayland-client.so.0": "libwayland-client0",
    "libwayland-egl.so.1": "libwayland-egl1",
    "libxkbcommon.so.0": "libxkbcommon0",
    "libxkbcommon-x11.so.0": "libxkbcommon-x11-0",
    "libX11.so.6": "libx11-6",
    "libX11-xcb.so.1": "libx11-xcb1",
    "libXcursor.so.1": "libxcursor1",
    "libXi.so.6": "libxi6",
    "libXrender.so.1": "libxrender1",
    "libdbus-1.so.3": "libdbus-1-3",
}
# Metric-compatible document fonts, the en_US dictionary, the file-dialog portal (zenity is
# rfd's chooser when no portal answers), cups-client for lp/lpstat (printing) and
# libglib2.0-bin for gsettings/gdbus (following the desktop's light or dark setting). Each
# has a fallback, so none is a hard dependency.
RECOMMENDS = ", ".join([
    "fonts-crosextra-carlito",
    "fonts-crosextra-caladea",
    "fonts-liberation",
    "hunspell-en-us",
    "xdg-desktop-portal",
    "xdg-desktop-portal-gnome | xdg-desktop-portal-gtk",
    "zenity",
    "cups-client",
    "libglib2.0-bin",
])
# The suite's Maintainer field (Command, Excel, Notepad and the other axentra-* packages).
MAINTAINER = "Axentra"
# Zorin-only font packages (Intos substitutes Aptos, Selawik substitutes Segoe UI).
SUGGESTS = "fonts-intos-zorin-os, fonts-selawik-zorin-os"

DESCRIPTION = """\
Native Rust word processor with a Word-style ribbon (preview)
 Axentra Word edits documents on a paginated print layout. It opens and
 saves .docx documents, starts new documents from .dotx templates and
 opens plain text files and macro-enabled .docm and .dotm files (macros
 are kept, never run). Spelling is checked with the system's Hunspell
 dictionaries. Built for Zorin OS 18 and Ubuntu 24.04 on x86_64. Feature
 parity with Microsoft Word is not claimed; Axentra Word is not
 affiliated with Microsoft."""
# Width the extended description is filled to (test_package.py checks it).
DESCRIPTION_WIDTH = 72

# Documentation copied to /usr/share/doc/axentra-word when present.
DOC_FILES = [
    ("README.md", "README.md"),
    ("LICENSE", "LICENSE"),
    ("CHANGELOG.md", "CHANGELOG.md"),
    ("VALIDATION.txt", "VALIDATION.txt"),
    ("THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt"),
    ("AXENTRA-PATCHES.md", "AXENTRA-PATCHES.md"),
    ("docs/USER-GUIDE.md", "USER-GUIDE.md"),
]
REQUIRED_DOCS = {"README.md", "LICENSE", "THIRD-PARTY-NOTICES.txt"}

# eframe's "default_fonts" feature compiles egui's interface fonts into the program
# (epaint_default_fonts, Cargo.lock). Their licences require the texts to travel with the
# fonts, so egui-fonts/ holds byte-identical copies of the crate's fonts/*.txt.
EMBEDDED_FONTS_CRATE = ("epaint_default_fonts", "0.36.2")
EGUI_FONT_LICENCES = HERE / "egui-fonts"
EGUI_FONT_LICENCE_FILES = [
    "UFL.txt", "OFL.txt", "Hack-Regular.txt", "emoji-icon-font-mit-license.txt"]

COPYRIGHT = """\
Axentra Word
Copyright (c) 2026 Axentra
License: MIT (see /usr/share/doc/axentra-word/LICENSE)

Ribbon icons: Fluent UI System Icons, Copyright (c) 2020 Microsoft Corporation,
  MIT License (text in THIRD-PARTY-NOTICES.txt).
Spell checking: spellbook 0.4.2, Mozilla Public License 2.0, used unmodified;
  licence text in /usr/share/common-licenses/MPL-2.0, source at
  https://github.com/helix-editor/spellbook and https://crates.io/crates/spellbook.
Windowing and OpenGL: winit 0.30, glutin 0.32 and accesskit_winit are under the
  Apache License 2.0 (text in /usr/share/common-licenses/Apache-2.0); egui and
  eframe 0.36.2 are MIT OR Apache-2.0, and egui-winit is a modified copy whose
  changes are listed in AXENTRA-PATCHES.md.
Other Rust crates and their licences: THIRD-PARTY-NOTICES.txt.

Fonts built into the program (egui's default interface fonts, from
epaint_default_fonts 0.36.2). Licence texts are in
/usr/share/doc/axentra-word/egui-fonts/:
  Ubuntu Light: Copyright 2011 Canonical Ltd.
    Ubuntu Font Licence 1.0 (UFL.txt)
  Hack Regular: Copyright (c) 2018 Source Foundry Authors, MIT License; based on
    Bitstream Vera Sans Mono, Copyright (c) 2003 Bitstream, Inc., Bitstream Vera
    License, and DejaVu (public domain) (Hack-Regular.txt)
  Noto Emoji: Copyright 2013 Google Inc.
    SIL Open Font License 1.1 (OFL.txt)
  emoji-icon-font: Copyright (c) 2014 John Slegers
    MIT License (emoji-icon-font-mit-license.txt)
Document fonts (Carlito, Caladea, Liberation, Intos and others) and Hunspell
dictionaries are not included; they come from the system's own packages.

"Microsoft Word" and "Microsoft 365" are trademarks of Microsoft Corporation.
Axentra Word is an independent application and is not affiliated with or
endorsed by Microsoft.
"""


class PackagingError(Exception):
    """A problem that stops packaging; the message is shown to the user."""


def read_version(root: pathlib.Path = ROOT) -> str:
    """The workspace version from the root Cargo.toml."""
    meta = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    version = meta.get("package", {}).get("version") or (
        meta.get("workspace", {}).get("package", {}).get("version"))
    if not isinstance(version, str):
        raise PackagingError("Cargo.toml has no [workspace.package] version")
    check_version(version)
    return version


def check_version(version: str) -> None:
    """Command reads VERSION and ignores anything that is not plain dotted numbers."""
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise PackagingError(
            f"version {version!r} must be plain numeric like 0.1.0 (Command rejects ~ and tags)")


def check_revision(revision: int) -> None:
    if revision < 1:
        raise PackagingError("--revision must be 1 or higher")


def check_elf(path: pathlib.Path) -> None:
    """Refuse anything that is not an x86-64 ELF executable."""
    if not path.is_file():
        raise PackagingError(f"{path} does not exist; build first: cargo build --release --locked")
    with path.open("rb") as f:
        head = f.read(20)
    if len(head) < 20 or head[:6] != b"\x7fELF\x02\x01" or head[18:20] != b"\x3e\x00":
        raise PackagingError(f"{path} is not an x86-64 ELF executable")


def png_size(path: pathlib.Path) -> tuple:
    """Width and height from a PNG's IHDR chunk."""
    with path.open("rb") as f:
        head = f.read(24)
    if len(head) < 24 or head[:8] != b"\x89PNG\r\n\x1a\n" or head[12:16] != b"IHDR":
        raise PackagingError(f"{path} is not a PNG")
    return struct.unpack(">II", head[16:24])


def check_manifest(path: pathlib.Path) -> dict:
    """The Command manifest must be valid JSON with the suite's fixed identity."""
    data = json.loads(path.read_text(encoding="utf-8"))
    expected = {
        "id": COMMAND_ID,
        "name": "Axentra Word",
        "kind": "desktop",
        "order": 44,
        "icon": "/usr/share/icons/hicolor/256x256/apps/axentra-word.png",
        "docs": f"/usr/share/doc/{PACKAGE}",
        "process": [BINARY],
    }
    for key, value in expected.items():
        if data.get(key) != value:
            raise PackagingError(f"{path.name}: {key} must be {value!r}")
    if not re.fullmatch(r"#[0-9a-fA-F]{6}", str(data.get("accent", ""))):
        raise PackagingError(f"{path.name}: accent must be #RRGGBB")
    exe = str(INSTALL / BINARY)
    if data.get("install", {}).get("exe") != exe or data.get("launch", {}).get("exe") != exe:
        raise PackagingError(f"{path.name}: install.exe and launch.exe must be {exe}")
    if data.get("install", {}).get("uninstall_key") != PACKAGE:
        raise PackagingError(f"{path.name}: install.uninstall_key must be {PACKAGE}")
    check_tray(data, path.name)
    return data


def check_tray(data: dict, name: str) -> None:
    """Command's tray menu: Word's one item is a new blank document (`--new`), the same as
    the desktop entry's New Document action and the dev user manifest."""
    tray = data.get("tray")
    if tray != [{"label": "New document", "args": ["--new"]}]:
        raise PackagingError(
            f"{name}: tray must be one 'New document' item with args ['--new'], not {tray!r}")


# The file types the desktop entry offers (research/GAPS.md D2: no Markdown in 0.1).
DESKTOP_MIME_TYPES = {
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "text/plain",
}
# Macro-enabled documents and templates open too (macros kept, never run; a .dotm, like a
# .dotx, starts a new document from Files). The desktop entry leaves them out: listing
# them made Axentra Word their default app, because gnome-mimeapps.list names their
# default (LibreOffice Writer) under lower-case keys that GIO does not match. They are
# sub-classes of .docx and .dotx in shared-mime-info, so Files still offers Axentra Word
# for them under Open With.
MACRO_MIME_TYPES = {
    "application/vnd.ms-word.document.macroEnabled.12",
    "application/vnd.ms-word.template.macroEnabled.12",
}
# Everything the app opens: the AppStream <provides> list.
MIME_TYPES = DESKTOP_MIME_TYPES | MACRO_MIME_TYPES


def check_desktop_mime_types(path: pathlib.Path) -> None:
    """The desktop entry offers exactly DESKTOP_MIME_TYPES."""
    allowed = DESKTOP_MIME_TYPES
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("MimeType="):
            types = {t for t in line[len("MimeType="):].split(";") if t}
            if types != allowed:
                raise PackagingError(f"{path.name}: MimeType must be exactly {sorted(allowed)}")
            return
    raise PackagingError(f"{path.name}: no MimeType line")


def check_metainfo_mime_types(path: pathlib.Path) -> None:
    """The AppStream <provides> list names exactly MIME_TYPES."""
    found = set(re.findall(r"<mediatype>([^<]+)</mediatype>", path.read_text(encoding="utf-8")))
    if found != MIME_TYPES:
        raise PackagingError(f"{path.name}: <mediatype> must be exactly {sorted(MIME_TYPES)}")


SYSTEM_DATA_DIR = pathlib.Path("/usr/share")


def can_check_file_type_defaults() -> bool:
    """gio, update-desktop-database and the system's desktop entries are present."""
    return (shutil.which("gio") is not None
            and shutil.which("update-desktop-database") is not None
            and (SYSTEM_DATA_DIR / "applications").is_dir()
            and (SYSTEM_DATA_DIR / "mime").is_dir())


def file_type_apps(desktop, types) -> dict:
    """What GIO offers for each MIME type in `types` when /usr/share/applications holds this
    computer's desktop entries with `desktop` installed as axentra-word.desktop (None:
    Axentra Word not installed): {type: (default desktop id or None, [registered ids])}.
    The registered apps are the ones Files lists under Open With, those of the type's
    parent types (a .docx app for a .docm) included.

    The entries are linked into a scratch copy of /usr/share that stands in for the real
    one in $XDG_DATA_DIRS; $XDG_CONFIG_DIRS and $XDG_CURRENT_DESKTOP are the session's, so
    the desktop's own *-mimeapps.list files count. Personal choices in ~/.config are left
    out: they would hide what the package itself changes."""
    system_apps = SYSTEM_DATA_DIR / "applications"
    with tempfile.TemporaryDirectory(prefix=f"{PACKAGE}-mime-") as td:
        scratch = pathlib.Path(td)
        share = scratch / "share"
        apps = share / "applications"
        apps.mkdir(parents=True)
        for entry in sorted(system_apps.iterdir()):
            if entry.name not in (f"{PACKAGE}.desktop", "mimeinfo.cache"):
                (apps / entry.name).symlink_to(entry)
        (share / "mime").symlink_to(SYSTEM_DATA_DIR / "mime")
        if desktop is not None:
            shutil.copyfile(desktop, apps / f"{PACKAGE}.desktop")
        run(["update-desktop-database", str(apps)])
        dirs = [d for d in os.environ.get("XDG_DATA_DIRS", "/usr/local/share:/usr/share").split(":")
                if d]
        real = SYSTEM_DATA_DIR.resolve()
        dirs = [str(share) if pathlib.Path(d).resolve() == real else d for d in dirs]
        if str(share) not in dirs:
            dirs.append(str(share))
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": str(scratch / "home"),
            "LANG": "C.UTF-8",
            "XDG_DATA_HOME": str(scratch / "home/data"),
            "XDG_CONFIG_HOME": str(scratch / "home/config"),
            "XDG_DATA_DIRS": ":".join(dirs),
            "XDG_CONFIG_DIRS": os.environ.get("XDG_CONFIG_DIRS", "/etc/xdg"),
            "XDG_CURRENT_DESKTOP": os.environ.get("XDG_CURRENT_DESKTOP", "GNOME"),
        }
        found = {}
        for mime in sorted(types):
            out = run(["gio", "mime", mime], env=env).stdout
            default = re.search(r"^Default application for .*?: (\S+)\s*$", out, re.M)
            registered = re.search(r"^Registered applications:\n((?:\t.*\n?)*)", out, re.M)
            found[mime] = (default.group(1) if default else None,
                           registered.group(1).split() if registered else [])
        return found


def file_type_defaults(desktop, types) -> dict:
    """{type: default desktop id or None}, as file_type_apps finds them."""
    return {mime: apps[0] for mime, apps in file_type_apps(desktop, types).items()}


def check_file_type_defaults(desktop: pathlib.Path) -> None:
    """Installing must not take a file type from the app that is its default today
    (README.md, research/suite-conventions.md §6.2 rule 2). Every type the desktop entry
    names, and every type the app opens, is compared before and after; a type nothing
    opened before may go to Axentra Word."""
    before = file_type_defaults(None, MIME_TYPES)
    after = file_type_defaults(desktop, MIME_TYPES)
    taken = [f"{mime} ({before[mime]} -> {after[mime]})" for mime in sorted(MIME_TYPES)
             if before[mime] is not None and after[mime] != before[mime]]
    if taken:
        raise PackagingError(
            f"{desktop.name} would change the default app for: " + ", ".join(taken))


DEB_NAME = re.compile(
    re.escape(PACKAGE) + r"_(?P<version>\d+\.\d+\.\d+)-(?P<revision>\d+)_amd64\.deb")


def check_new_revision(out: pathlib.Path, version: str, revision: int) -> None:
    """Refuses to build `version`-`revision` when `out` already holds that version at the
    same or a higher revision. A published version string must never name other content:
    apt and Axentra Command compare versions, so a fixed package under an old number is
    never offered to anyone who installed the first one."""
    if not out.is_dir():
        return
    taken = sorted(
        int(m["revision"]) for p in out.iterdir()
        if (m := DEB_NAME.fullmatch(p.name)) and m["version"] == version)
    if taken and revision <= taken[-1]:
        raise PackagingError(
            f"{out / f'{PACKAGE}_{version}-{taken[-1]}_amd64.deb'} already exists; build with "
            f"--revision {taken[-1] + 1} (a version is never reused, or apt and Axentra "
            "Command would not offer the new package as an update), or pass --replace if no "
            "package from that folder was ever installed")


def run(cmd: list, **kwargs) -> subprocess.CompletedProcess:
    """Runs a command, turning a failure into a PackagingError with its output."""
    try:
        return subprocess.run(cmd, check=True, text=True, capture_output=True, **kwargs)
    except FileNotFoundError as e:
        raise PackagingError(f"{cmd[0]} is not installed") from e
    except subprocess.CalledProcessError as e:
        raise PackagingError(
            f"{' '.join(map(str, cmd))} failed:\n{e.stdout}{e.stderr}".rstrip()) from e


def target_dir() -> pathlib.Path:
    configured = os.environ.get("CARGO_TARGET_DIR")
    if configured:
        path = pathlib.Path(configured)
        return path if path.is_absolute() else ROOT / path
    return ROOT / "target"


def cargo_build(revision: int) -> pathlib.Path:
    """cargo build --release --locked for the app; returns the binary path. The Debian
    revision is passed in AXENTRA_WORD_REVISION so About shows the package version."""
    print(f"AXENTRA_WORD_REVISION={revision} cargo build --release --locked -p",
          CARGO_PACKAGE, flush=True)
    env = dict(os.environ, AXENTRA_WORD_REVISION=str(revision))
    result = subprocess.run(
        ["cargo", "build", "--release", "--locked", "-p", CARGO_PACKAGE], cwd=ROOT, env=env)
    if result.returncode != 0:
        raise PackagingError("cargo build failed")
    return target_dir() / "release" / BINARY


def copy_file(src: pathlib.Path, dest: pathlib.Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dest)


def payload_entries(tree: pathlib.Path):
    """(relative path, lstat result) for everything under `tree` except the top-level
    DEBIAN/ control folder, sorted. Nothing is followed: a symlink is reported as a link."""
    found = []
    for top, dirs, files in os.walk(tree):
        if pathlib.Path(top) == tree and "DEBIAN" in dirs:
            dirs.remove("DEBIAN")
        dirs.sort()
        for name in dirs + sorted(files):
            path = pathlib.Path(top) / name
            found.append((path.relative_to(tree).as_posix(), os.lstat(path)))
    return sorted(found)


def installed_size(tree: pathlib.Path) -> int:
    """Installed-Size in KiB of the payload under `tree`, computed as dpkg-gencontrol does:
    each regular file or symlink adds its own size rounded up to a whole KiB (hard links
    once); directories and anything else, the root included, add 1. Entries are lstat'ed,
    so usr/bin/axentra-word counts as a short link, never as the /opt program it names."""
    total, seen = 1, set()
    for _, st in payload_entries(tree):
        if stat.S_ISREG(st.st_mode) or stat.S_ISLNK(st.st_mode):
            key = (st.st_dev, st.st_ino)
            if key in seen:
                continue
            if st.st_nlink > 1:
                seen.add(key)
            total += -(-st.st_size // 1024)
        else:
            total += 1
    return total


def md5sums(tree: pathlib.Path) -> str:
    """DEBIAN/md5sums for the payload: one "<md5>  <path>" line per regular file, as
    dh_md5sums writes it (symlinks and directories are not listed)."""
    lines = []
    for rel, st in payload_entries(tree):
        if stat.S_ISREG(st.st_mode):
            digest = hashlib.md5(usedforsecurity=False)
            with (tree / rel).open("rb") as f:
                for block in iter(lambda: f.read(1 << 20), b""):
                    digest.update(block)
            lines.append(f"{digest.hexdigest()}  {rel}\n")
    return "".join(lines)


def stage_tree(stage: pathlib.Path, binary: pathlib.Path, version: str, revision: int,
               validate: bool = True, strip: bool = True) -> pathlib.Path:
    """Lays out the package under `stage` (including DEBIAN/control); returns the staged
    program path. `validate` runs desktop-file-validate and appstreamcli."""
    check_version(version)
    check_revision(revision)
    check_elf(binary)

    app = stage / INSTALL.relative_to("/")
    program = app / BINARY
    copy_file(binary, program)
    if strip:
        run(["strip", "--strip-unneeded", str(program)])
    (app / "VERSION").write_text(version + "\n", encoding="utf-8")

    bin_link = stage / "usr/bin" / PACKAGE
    bin_link.parent.mkdir(parents=True, exist_ok=True)
    bin_link.symlink_to(str(INSTALL / BINARY))

    desktop = stage / "usr/share/applications" / f"{PACKAGE}.desktop"
    copy_file(HERE / f"{PACKAGE}.desktop", desktop)
    check_desktop_mime_types(desktop)
    if validate:
        run(["desktop-file-validate", str(desktop)])
        if can_check_file_type_defaults():
            check_file_type_defaults(desktop)

    hicolor = stage / "usr/share/icons/hicolor"
    for n in PNG_SIZES:
        src = ICONS / "hicolor" / f"{n}x{n}" / "apps" / f"{PACKAGE}.png"
        if not src.is_file():
            raise PackagingError(f"missing icon {src}; run packaging/linux/render_icons.py")
        if png_size(src) != (n, n):
            raise PackagingError(f"{src} is {png_size(src)}, expected {n}x{n}")
        copy_file(src, hicolor / f"{n}x{n}" / "apps" / f"{PACKAGE}.png")

    metainfo = stage / "usr/share/metainfo" / f"{APPSTREAM_ID}.metainfo.xml"
    copy_file(HERE / f"{APPSTREAM_ID}.metainfo.xml", metainfo)
    check_metainfo_mime_types(metainfo)
    if validate:
        run(["appstreamcli", "validate", "--no-net", str(metainfo)])

    manifest = stage / "usr/share/axentra/command/apps" / f"{COMMAND_ID}.json"
    check_manifest(HERE / f"{COMMAND_ID}.json")
    copy_file(HERE / f"{COMMAND_ID}.json", manifest)

    doc = stage / "usr/share/doc" / PACKAGE
    doc.mkdir(parents=True, exist_ok=True)
    for src_name, dest_name in DOC_FILES:
        src = ROOT / src_name
        if src.is_file():
            copy_file(src, doc / dest_name)
        elif dest_name in REQUIRED_DOCS:
            raise PackagingError(f"missing {src}")
    (doc / "copyright").write_text(COPYRIGHT, encoding="utf-8")
    for name in EGUI_FONT_LICENCE_FILES:
        src = EGUI_FONT_LICENCES / name
        if not src.is_file():
            raise PackagingError(f"missing {src} (licence of a font built into the program)")
        copy_file(src, doc / "egui-fonts" / name)

    control_dir = stage / "DEBIAN"
    control_dir.mkdir(parents=True, exist_ok=True)
    size_kib = installed_size(stage)
    (control_dir / "control").write_text(
        f"Package: {PACKAGE}\n"
        f"Version: {version}-{revision}\n"
        "Section: editors\n"
        "Priority: optional\n"
        "Architecture: amd64\n"
        f"Maintainer: {MAINTAINER}\n"
        f"Installed-Size: {size_kib}\n"
        f"Depends: {DEPENDS}\n"
        f"Recommends: {RECOMMENDS}\n"
        f"Suggests: {SUGGESTS}\n"
        "Homepage: https://github.com/MECMwithShawn/Zorin-Apps\n"
        f"Description: {DESCRIPTION}\n",
        encoding="utf-8")
    (control_dir / "md5sums").write_text(md5sums(stage), encoding="utf-8")

    # TemporaryDirectory is 0700 and copies keep the source modes; normalise everything,
    # the staging root included (it becomes ./ in the package, i.e. the modes of /).
    stage.chmod(0o755)
    for path in stage.rglob("*"):
        if path.is_symlink():
            continue
        path.chmod(0o755 if path.is_dir() or path == program else 0o644)
    return program


def expected_paths(version: str) -> set:
    """Every path the .deb must contain, as dpkg-deb -c prints them (without ./)."""
    paths = {
        f"opt/axentra/word/{BINARY}",
        "opt/axentra/word/VERSION",
        f"usr/bin/{PACKAGE}",
        f"usr/share/applications/{PACKAGE}.desktop",
        f"usr/share/metainfo/{APPSTREAM_ID}.metainfo.xml",
        f"usr/share/axentra/command/apps/{COMMAND_ID}.json",
        f"usr/share/doc/{PACKAGE}/copyright",
    }
    paths |= {f"usr/share/doc/{PACKAGE}/{name}" for name in REQUIRED_DOCS}
    paths |= {f"usr/share/doc/{PACKAGE}/egui-fonts/{name}" for name in EGUI_FONT_LICENCE_FILES}
    paths |= {f"usr/share/icons/hicolor/{n}x{n}/apps/{PACKAGE}.png" for n in PNG_SIZES}
    return paths


def build_deb(stage: pathlib.Path, out: pathlib.Path, version: str, revision: int) -> pathlib.Path:
    deb = out / f"{PACKAGE}_{version}-{revision}_amd64.deb"
    run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", str(stage), str(deb)])
    return deb


def sha256(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def verify(deb: pathlib.Path, staged_program: pathlib.Path, version: str, revision: int,
           simulate_install: bool = True) -> None:
    """dpkg-deb -I / -c, contents and binary checks, then apt-get -s install."""
    info = run(["dpkg-deb", "-I", str(deb)]).stdout
    for needle in (f"Package: {PACKAGE}", f"Version: {version}-{revision}", "Architecture: amd64"):
        if needle not in info:
            raise PackagingError(f"dpkg-deb -I: {needle!r} missing")
    if not re.search(r"^ Maintainer: " + re.escape(MAINTAINER) + "$", info, re.M):
        raise PackagingError(f"dpkg-deb -I: Maintainer must be {MAINTAINER!r}")
    if not re.search(r"^\s+\d+ bytes,\s+\d+ lines\s+md5sums\s*$", info, re.M):
        raise PackagingError("dpkg-deb -I: the package has no md5sums")
    listing = run(["dpkg-deb", "-c", str(deb)]).stdout
    present = set()
    for line in listing.splitlines():
        fields = line.split()
        if len(fields) < 6:
            continue
        owner = fields[1]
        if owner != "root/root":
            raise PackagingError(f"dpkg-deb -c: {line.strip()} is not owned by root/root")
        name = fields[5]
        if name == "./" and fields[0] != "drwxr-xr-x":
            raise PackagingError(f"dpkg-deb -c: ./ must be drwxr-xr-x, not {fields[0]}")
        name = name[2:] if name.startswith("./") else name
        present.add(name.rstrip("/"))
        if name == f"usr/bin/{PACKAGE}" and fields[-1] != str(INSTALL / BINARY):
            raise PackagingError(f"usr/bin/{PACKAGE} must link to {INSTALL / BINARY}")
    missing = expected_paths(version) - present
    if missing:
        raise PackagingError("missing from the package: " + ", ".join(sorted(missing)))

    with tempfile.TemporaryDirectory(prefix=f"{PACKAGE}-verify-") as td:
        root = pathlib.Path(td) / "root"
        control = pathlib.Path(td) / "control"
        run(["dpkg-deb", "-x", str(deb), str(root)])
        run(["dpkg-deb", "-e", str(deb), str(control)])
        extracted = root / INSTALL.relative_to("/") / BINARY
        if sha256(extracted) != sha256(staged_program):
            raise PackagingError("the packaged program differs from the staged build")
        if (root / "opt/axentra/word/VERSION").read_text() != version + "\n":
            raise PackagingError("VERSION file content is wrong")
        if (control / "md5sums").read_text(encoding="utf-8") != md5sums(root):
            raise PackagingError("DEBIAN/md5sums does not match the packaged files")
        size = re.search(r"^Installed-Size: (\d+)$",
                         (control / "control").read_text(encoding="utf-8"), re.M)
        if not size or int(size.group(1)) != installed_size(root):
            raise PackagingError(
                f"Installed-Size {size and size.group(1)} differs from the unpacked payload "
                f"({installed_size(root)} KiB)")

    if simulate_install:
        # Resolves dependencies without installing anything (works without root).
        result = run(["apt-get", "-s", "install", str(deb)])
        if f"Inst {PACKAGE} " not in result.stdout:
            raise PackagingError("apt-get -s install did not plan to install " + PACKAGE
                                 + ":\n" + result.stdout)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", type=pathlib.Path, required=True,
                        help="folder for the .deb and SHA256SUMS.txt")
    parser.add_argument("--revision", type=int, default=1,
                        help="Debian revision (default 1); each new build of the same "
                             "version for --output needs the next one")
    parser.add_argument("--binary", type=pathlib.Path,
                        help="use this AxentraWord binary instead of target/release")
    parser.add_argument("--skip-build", action="store_true",
                        help="do not run cargo build (use with --binary or a fresh build)")
    parser.add_argument("--no-simulate", action="store_true",
                        help="skip the apt-get -s install dependency check")
    parser.add_argument("--replace", action="store_true",
                        help="overwrite a .deb of this version and revision already in --output "
                             "(only for packages that were never installed)")
    args = parser.parse_args(argv)

    try:
        check_revision(args.revision)
        version = read_version()
        out = args.output.resolve()
        if not args.replace:
            check_new_revision(out, version, args.revision)
        if args.binary:
            binary = args.binary.resolve()
        elif args.skip_build:
            binary = target_dir() / "release" / BINARY
        else:
            binary = cargo_build(args.revision)
        check_elf(binary)
        with tempfile.TemporaryDirectory(prefix=f"{PACKAGE}-package-") as td:
            stage = pathlib.Path(td) / "root"
            stage.mkdir()
            program = stage_tree(stage, binary, version, args.revision)
            out.mkdir(parents=True, exist_ok=True)
            deb = build_deb(stage, out, version, args.revision)
            verify(deb, program, version, args.revision, simulate_install=not args.no_simulate)
            program_digest = sha256(program)
        digest = sha256(deb)
        # Exactly one current .deb per SHA256SUMS.txt (register-local-packages.py requires it).
        (out / "SHA256SUMS.txt").write_text(f"{digest}  {deb.name}\n", encoding="utf-8")
    except PackagingError as e:
        print(f"package.py: {e}", file=sys.stderr)
        return 1
    print(deb)
    print(f"sha256 {digest}")
    print(f"program sha256 {program_digest}  ({INSTALL / BINARY})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
