"""Regression checks for the Axentra Word Linux packaging (no root, no install).

Run: python3 -m unittest discover -s packaging/linux -v
"""
import hashlib
import json
import os
import pathlib
import re
import shutil
import stat
import subprocess
import tempfile
import tomllib
import unittest

import package

TRUE = pathlib.Path("/bin/true")  # any real x86-64 ELF works as a stand-in program


def have(tool: str) -> bool:
    return shutil.which(tool) is not None


def runtime_programs(source: str) -> list:
    """The `name: "..."` entries of `pub const RUNTIME_PROGRAMS` in app/src/programs.rs,
    in order (comments left out)."""
    block = re.search(r"pub const RUNTIME_PROGRAMS: &\[Program\] = &\[(.*?)\n\s*\];",
                      source, re.S)
    assert block is not None, "programs.rs has no RUNTIME_PROGRAMS list"
    code = re.sub(r"//[^\n]*", "", block.group(1))
    return re.findall(r'\bname:\s*"([A-Za-z][\w.+-]*)"', code)


class VersionTest(unittest.TestCase):
    def test_workspace_version_is_plain_numeric(self):
        package.check_version(package.read_version())

    def test_bad_versions_are_rejected(self):
        for bad in ("", "0.1", "0.1.0~rc1", "0.1.0-1", "v0.1.0", "0.1.0\n", "1.2.3.4.5"):
            with self.subTest(version=bad), self.assertRaises(package.PackagingError):
                package.check_version(bad)
        package.check_version("1.2.3")
        package.check_version("10.20.30")

    def test_revision_must_be_positive(self):
        with self.assertRaises(package.PackagingError):
            package.check_revision(0)
        package.check_revision(1)


class BinaryCheckTest(unittest.TestCase):
    def test_non_elf_binary_is_rejected_before_any_output(self):
        with tempfile.TemporaryDirectory() as td:
            fake = pathlib.Path(td) / "AxentraWord"
            fake.write_text("#!/bin/sh\necho not elf\n")
            out = pathlib.Path(td) / "dist"
            code = package.main(["--output", str(out), "--binary", str(fake), "--skip-build"])
            self.assertEqual(code, 1)
            self.assertFalse(out.exists())

    def test_missing_binary_is_rejected(self):
        with self.assertRaises(package.PackagingError):
            package.check_elf(pathlib.Path("/nonexistent/AxentraWord"))

    @unittest.skipUnless(TRUE.is_file(), "needs /bin/true")
    def test_real_elf_is_accepted(self):
        package.check_elf(TRUE.resolve())


class SourceFilesTest(unittest.TestCase):
    def test_desktop_file_lists_only_openable_formats(self):
        package.check_desktop_mime_types(package.HERE / "axentra-word.desktop")
        text = (package.HERE / "axentra-word.desktop").read_text()
        self.assertNotIn("text/markdown", text)
        # Listing .docm and .dotm made Axentra Word their default app on install (0.1.0-2
        # before release); Files offers it for them through .docx and .dotx instead.
        for mime in package.MACRO_MIME_TYPES:
            self.assertNotIn(mime, text)
        self.assertEqual(package.MIME_TYPES - package.DESKTOP_MIME_TYPES,
                         package.MACRO_MIME_TYPES)
        self.assertIn("StartupWMClass=axentra-word\n", text)
        self.assertIn("Icon=axentra-word\n", text)
        self.assertIn("Exec=/usr/bin/axentra-word %F\n", text)
        self.assertIn("Actions=new-document;\n", text)

    def test_markdown_mime_type_is_refused(self):
        with tempfile.TemporaryDirectory() as td:
            bad = pathlib.Path(td) / "x.desktop"
            original = (package.HERE / "axentra-word.desktop").read_text()
            bad.write_text(original.replace("text/plain;", "text/plain;text/markdown;"))
            with self.assertRaises(package.PackagingError):
                package.check_desktop_mime_types(bad)

    def test_metainfo_provides_every_type_the_app_opens(self):
        source = package.HERE / f"{package.APPSTREAM_ID}.metainfo.xml"
        package.check_metainfo_mime_types(source)
        with tempfile.TemporaryDirectory() as td:
            bad = pathlib.Path(td) / source.name
            bad.write_text(source.read_text().replace(
                "    <mediatype>application/vnd.ms-word.template.macroEnabled.12</mediatype>\n",
                ""))
            with self.assertRaises(package.PackagingError):
                package.check_metainfo_mime_types(bad)

    def test_description_is_filled_evenly(self):
        # apt and Software show the extended description as written: every line but the
        # last is filled, so no line ends early (a scratch 0.1.0-2 build had a line
        # "dictionaries. Built for").
        synopsis, *body = package.DESCRIPTION.splitlines()
        self.assertLessEqual(len(synopsis), 80)
        width = package.DESCRIPTION_WIDTH
        for line, following in zip(body, body[1:]):
            self.assertTrue(line.startswith(" ") and not line.startswith("  "), line)
            self.assertLessEqual(len(line), width, line)
            self.assertGreater(len(line) + 1 + len(following.split()[0]), width,
                               f"{line!r} ends early: {following.split()[0]!r} fits")
        self.assertLessEqual(len(body[-1]), width)

    def test_command_manifest(self):
        data = package.check_manifest(package.HERE / "word.json")
        self.assertEqual(data["accent"].lower(), "#2e64e6")
        # The tray offers a new blank document, as the dev user manifest and the desktop
        # entry's New Document action do (the packaged copy used to have "tray": []).
        self.assertEqual(data["tray"], [{"label": "New document", "args": ["--new"]}])

    def test_manifest_without_the_tray_item_is_refused(self):
        data = json.loads((package.HERE / "word.json").read_text())
        for tray in ([], None, [{"label": "New document", "args": []}]):
            data["tray"] = tray
            with self.subTest(tray=tray), tempfile.TemporaryDirectory() as td:
                bad = pathlib.Path(td) / "word.json"
                bad.write_text(json.dumps(data))
                with self.assertRaises(package.PackagingError):
                    package.check_manifest(bad)

    def test_manifest_with_wrong_identity_is_refused(self):
        data = json.loads((package.HERE / "word.json").read_text())
        data["order"] = 40
        with tempfile.TemporaryDirectory() as td:
            bad = pathlib.Path(td) / "word.json"
            bad.write_text(json.dumps(data))
            with self.assertRaises(package.PackagingError):
                package.check_manifest(bad)

    def test_icons_have_the_right_sizes(self):
        for n in package.PNG_SIZES:
            png = package.ICONS / "hicolor" / f"{n}x{n}" / "apps" / "axentra-word.png"
            self.assertEqual(package.png_size(png), (n, n))
        # The suite renderer draws every size; no scalable SVG is installed, so the desktop
        # never mixes the retired outline artwork with the current icon.
        self.assertFalse(any("scalable" in p for p in package.expected_paths("0.1.0")))

    # Package that provides each program the app starts (app/src/programs.rs).
    PROGRAM_PROVIDERS = {
        "fc-list": "fontconfig",
        "xdg-open": "xdg-utils",
        "gsettings": "libglib2.0-bin",
        "gdbus": "libglib2.0-bin",
        "lp": "cups-client",
        "lpstat": "cups-client",
        "zenity": "zenity",
    }

    def test_programs_the_app_runs_are_declared(self):
        """Every program the app starts must come from a package it depends on or
        recommends (fc-list, xdg-open, gsettings and gdbus once were not). The list is
        app/src/programs.rs RUNTIME_PROGRAMS, which the app's own test
        (programs::tests::every_program_the_app_starts_is_listed) checks against its
        non-test code; test fixtures may start other programs (dbus-daemon, sleep)."""
        found = set(runtime_programs(
            (package.ROOT / "app" / "src" / "programs.rs").read_text(encoding="utf-8")))
        self.assertTrue({"fc-list", "xdg-open", "gsettings", "gdbus", "lp", "lpstat",
                         "zenity"} <= found, found)
        unknown = found - self.PROGRAM_PROVIDERS.keys()
        self.assertEqual(unknown, set(), "add these programs' packages to Depends/Recommends")
        relations = package.DEPENDS + ", " + package.RECOMMENDS
        declared = {alt.strip().split(" ")[0] for part in relations.split(",")
                    for alt in part.split("|")}
        for program in found:
            self.assertIn(self.PROGRAM_PROVIDERS[program], declared, program)
        for hard in ("fontconfig", "xdg-utils"):
            self.assertIn(hard, [d.strip() for d in package.DEPENDS.split(",")])

    def test_runtime_programs_are_read_from_the_list_only(self):
        """The program list is the RUNTIME_PROGRAMS constant: a program a test module
        starts, or one named in a comment, is not a runtime program, and a list the
        parser cannot find is an error rather than an empty list."""
        source = '''
            /// Not this one: Program { name: "in-a-doc-comment", ... }
            pub const RUNTIME_PROGRAMS: &[Program] = &[
                Program { name: "fc-list", purpose: "fonts", via: None },
                Program {
                    // name: "commented-out",
                    name: "zenity",
                    purpose: "the chooser",
                    via: Some("rfd"),
                },
            ];
            #[cfg(test)]
            mod tests {
                fn bus() { Command::new("dbus-daemon"); }
                const X: &[Program] = &[Program { name: "sleep", purpose: "", via: None }];
            }
        '''
        self.assertEqual(runtime_programs(source), ["fc-list", "zenity"])
        with self.assertRaises(AssertionError):
            runtime_programs("pub const OTHER: &[Program] = &[];")

    def test_dlopened_libraries_are_declared(self):
        """Libraries the program dlopens are invisible to ldd and dpkg-shlibdeps, so each
        must be in Depends (libdbus-1-3, which rfd's portal chooser loads, once was not).
        With a built program at hand, every versioned SONAME it names that it does not
        link must be in DLOPENED_LIBRARIES, and dpkg must agree on the package."""
        depends = [d.strip() for d in package.DEPENDS.split(",")]
        for soname, pkg in package.DLOPENED_LIBRARIES.items():
            self.assertIn(pkg, depends, soname)
        self.assertEqual(package.DLOPENED_LIBRARIES["libdbus-1.so.3"], "libdbus-1-3")
        candidates = [pathlib.Path(p) for p in (os.environ.get("AXENTRA_WORD_BINARY"),) if p]
        candidates.append(package.target_dir() / "release" / package.BINARY)
        binary = next((c for c in candidates if c.is_file()), None)
        if binary is None or not have("readelf"):
            self.skipTest("no release build of the program (or no readelf) to scan")
        named = set(m.decode() for m in re.findall(
            rb"lib(?:(?!\.so)[A-Za-z0-9_+.-])+\.so\.\d+", binary.read_bytes()))
        dynamic = package.run(["readelf", "-d", str(binary)]).stdout
        linked = set(re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", dynamic))
        self.assertIn("libc.so.6", linked)
        loaded = named - linked
        self.assertIn("libdbus-1.so.3", loaded)
        self.assertEqual(loaded - package.DLOPENED_LIBRARIES.keys(), set(),
                         f"{binary} loads these; add them to DLOPENED_LIBRARIES and Depends")
        if not have("dpkg-query"):
            return
        for soname in sorted(loaded):
            owner = subprocess.run(["dpkg-query", "-S", f"*/{soname}"],
                                   capture_output=True, text=True)
            if owner.returncode != 0:
                continue  # not installed here; the table is the record
            owners = {line.split(":")[0] for line in owner.stdout.splitlines()}
            self.assertIn(package.DLOPENED_LIBRARIES[soname], owners, soname)

    def test_embedded_font_licences_are_the_crates_own(self):
        """eframe's default_fonts feature compiles egui's fonts into the program; the
        packaged licence texts must be the ones from the epaint_default_fonts in use."""
        lock = tomllib.loads((package.ROOT / "Cargo.lock").read_text(encoding="utf-8"))
        name, version = package.EMBEDDED_FONTS_CRATE
        versions = [p["version"] for p in lock["package"] if p["name"] == name]
        self.assertEqual(versions, [version], "update egui-fonts/ and the copyright text")
        manifest = tomllib.loads((package.ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        eframe = manifest["workspace"]["dependencies"]["eframe"]
        self.assertIn("default_fonts", eframe["features"])
        for licence in package.EGUI_FONT_LICENCE_FILES:
            self.assertTrue((package.EGUI_FONT_LICENCES / licence).is_file(), licence)
        registry = pathlib.Path(os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo"))
        crates = sorted(registry.glob(f"registry/src/*/{name}-{version}/fonts"))
        if not crates:
            self.skipTest(f"{name} {version} is not in the local Cargo registry")
        for licence in package.EGUI_FONT_LICENCE_FILES:
            self.assertEqual((package.EGUI_FONT_LICENCES / licence).read_bytes(),
                             (crates[0] / licence).read_bytes(), licence)

    def test_copyright_names_the_built_in_fonts(self):
        text = package.COPYRIGHT
        self.assertNotIn("Fonts and Hunspell dictionaries are provided by the system", text)
        for needle in ("Ubuntu Font Licence 1.0", "SIL Open Font License 1.1", "Hack",
                       "Noto Emoji", "emoji-icon-font", "Bitstream Vera",
                       "/usr/share/common-licenses/Apache-2.0",
                       "/usr/share/common-licenses/MPL-2.0", "not affiliated"):
            self.assertIn(needle, text)
        for licence in package.EGUI_FONT_LICENCE_FILES:
            self.assertIn(f"({licence})", text)
        notices = (package.ROOT / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
        for needle in ("/usr/share/doc/axentra-word/egui-fonts/",
                       "/usr/share/common-licenses/Apache-2.0"):
            self.assertTrue(needle in notices, f"THIRD-PARTY-NOTICES.txt must mention {needle}")
        self.assertFalse("Licence texts ship in the crate's fonts/ folder" in notices)

    def test_notices_count_the_egui_winit_changes(self):
        """THIRD-PARTY-NOTICES.txt once said "three" changes after the fourth (WM_CLASS)
        was added; the number must match the AXENTRA PATCH markers in the vendored crate."""
        src = package.ROOT / "vendor" / "egui-winit-0.36.2" / "src"
        marks = set()
        for source in src.rglob("*.rs"):
            marks |= set(re.findall(r"AXENTRA PATCH (\d+)", source.read_text(encoding="utf-8")))
        count = len(marks)
        self.assertEqual(marks, {str(n) for n in range(1, count + 1)})
        words = {1: "one", 2: "two", 3: "three", 4: "four", 5: "five", 6: "six"}
        notices = (package.ROOT / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
        said = re.search(r"egui-winit-0\.36\.2\) with (\w+)\s+changes", notices)
        self.assertIsNotNone(said, "THIRD-PARTY-NOTICES.txt must say how many changes")
        self.assertEqual(said.group(1), words[count])

    @unittest.skipUnless(have("cargo"), "cargo missing")
    def test_notices_name_every_crate_that_needs_apache(self):
        """Every crate compiled into the program whose licence leaves no choice but
        Apache-2.0 (alone, or with AND) is named in THIRD-PARTY-NOTICES.txt; dpi 0.1.2
        (Apache-2.0 AND MIT, through winit) once was not. The crates are cargo tree's
        normal dependencies of the program as built for x86-64 Linux, read offline from
        Cargo.lock (cargo metadata would also count crates only a dev-dependency's
        features pull in, such as eframe's wgpu backend)."""
        with tempfile.TemporaryDirectory() as td:
            result = subprocess.run(
                ["cargo", "tree", "--locked", "--offline", "-p", package.CARGO_PACKAGE,
                 "-e", "normal", "--target", "x86_64-unknown-linux-gnu", "--prefix", "none",
                 "-f", "{p}|{l}"],
                cwd=package.ROOT, capture_output=True, text=True,
                env={**os.environ, "CARGO_TARGET_DIR": td})
        if result.returncode != 0:
            self.skipTest("cargo tree failed offline: " + result.stderr.strip()[-200:])
        notices = (package.ROOT / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
        needs = set()
        for line in result.stdout.splitlines():
            crate, _, licence = line.partition("|")
            if not licence or "(proc-macro)" in crate or " (/" in crate:
                continue  # the workspace's own crates; macros run at build time only
            licence = licence.removesuffix(" (*)").replace("(", "").replace(")", "")
            if all("Apache-2.0" in choice for choice in re.split(r"\s+OR\s+|/", licence)):
                needs.add(crate.split(" ")[0])
        self.assertTrue({"winit", "glutin"} <= needs, needs)
        self.assertIn("winit", needs)
        missing = sorted(n for n in needs if not re.search(rf"(?<![\w-]){re.escape(n)}(?![\w-])",
                                                          notices))
        self.assertEqual(missing, [], "name these Apache-2.0 crates in THIRD-PARTY-NOTICES.txt")

    @unittest.skipUnless(have("desktop-file-validate"), "desktop-file-validate missing")
    def test_desktop_file_validates(self):
        package.run(["desktop-file-validate", str(package.HERE / "axentra-word.desktop")])

    @unittest.skipUnless(have("appstreamcli"), "appstreamcli missing")
    def test_metainfo_validates(self):
        package.run(["appstreamcli", "validate", "--no-net",
                     str(package.HERE / f"{package.APPSTREAM_ID}.metainfo.xml")])


@unittest.skipUnless(TRUE.is_file() and have("strip"), "needs /bin/true and strip")
class StageTreeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.stage = pathlib.Path(self.tmp.name) / "root"
        self.stage.mkdir()
        self.stage.chmod(0o700)  # as package.main's TemporaryDirectory leaves it
        validate = have("desktop-file-validate") and have("appstreamcli")
        self.program = package.stage_tree(self.stage, TRUE.resolve(), "0.1.0", 3,
                                          validate=validate)

    def tearDown(self):
        self.tmp.cleanup()

    def test_layout(self):
        present = {
            str(p.relative_to(self.stage)) for p in self.stage.rglob("*")
            if p.is_file() or p.is_symlink()
        }
        missing = package.expected_paths("0.1.0") - present
        self.assertEqual(missing, set())
        self.assertEqual(self.program, self.stage / "opt/axentra/word/AxentraWord")
        self.assertEqual((self.stage / "opt/axentra/word/VERSION").read_text(), "0.1.0\n")

    def test_launcher_symlink(self):
        link = self.stage / "usr/bin/axentra-word"
        self.assertTrue(link.is_symlink())
        self.assertEqual(os.readlink(link), "/opt/axentra/word/AxentraWord")

    def test_permissions(self):
        for path in self.stage.rglob("*"):
            if path.is_symlink():
                continue
            mode = stat.S_IMODE(path.stat().st_mode)
            if path.is_dir() or path == self.program:
                self.assertEqual(mode, 0o755, path)
            else:
                self.assertEqual(mode, 0o644, path)
        self.assertEqual(stat.S_IMODE(self.stage.stat().st_mode), 0o755)

    def test_control_file(self):
        control = (self.stage / "DEBIAN/control").read_text()
        self.assertIn("Package: axentra-word\n", control)
        # The suite's Maintainer, exactly as Command, Excel and Notepad write it.
        self.assertIn("Maintainer: Axentra\n", control)
        self.assertIn("Version: 0.1.0-3\n", control)
        self.assertIn("Section: editors\n", control)
        self.assertIn("Architecture: amd64\n", control)
        self.assertIn("libc6 (>= 2.39)", control)
        self.assertIn("hunspell-en-us", control)
        self.assertNotIn("Markdown", control)
        self.assertTrue(control.endswith("\n"))
        for line in control.splitlines():
            self.assertFalse(line.startswith(" ") and len(line) > 80, line)

    def test_package_relations_match_the_research(self):
        fields = {}
        for line in (self.stage / "DEBIAN/control").read_text().splitlines():
            if ": " in line and not line.startswith(" "):
                key, value = line.split(": ", 1)
                fields[key] = [part.strip() for part in value.split(",")]
        # research/suite-conventions.md §5.2 (runtime libraries, dlopen'd ones included).
        self.assertEqual(fields["Depends"], [
            "libc6 (>= 2.39)", "libgcc-s1", "libgl1", "libegl1", "libwayland-client0",
            "libwayland-cursor0", "libwayland-egl1", "libxkbcommon0", "libx11-6",
            "libx11-xcb1", "libxcb1", "libxcursor1", "libxi6", "libxrandr2",
            "libxkbcommon-x11-0", "libxrender1", "libdbus-1-3", "fontconfig", "xdg-utils",
        ])
        # research/GAPS.md §2.5 plus the file-dialog portal from §5.2, its zenity fallback,
        # printing and the desktop-theme tools.
        for name in ("fonts-crosextra-carlito", "fonts-crosextra-caladea", "fonts-liberation",
                     "hunspell-en-us", "xdg-desktop-portal", "zenity", "cups-client",
                     "libglib2.0-bin"):
            self.assertIn(name, fields["Recommends"])
        self.assertEqual(fields["Suggests"], ["fonts-intos-zorin-os", "fonts-selawik-zorin-os"])

    def test_docs_and_copyright(self):
        doc = self.stage / "usr/share/doc/axentra-word"
        for name in ("README.md", "LICENSE", "THIRD-PARTY-NOTICES.txt", "copyright"):
            self.assertTrue((doc / name).is_file(), name)
        self.assertIn("not affiliated", (doc / "copyright").read_text())
        self.assertIn("Ubuntu Font Licence", (doc / "copyright").read_text())
        for name in package.EGUI_FONT_LICENCE_FILES:
            self.assertEqual((doc / "egui-fonts" / name).read_bytes(),
                             (package.EGUI_FONT_LICENCES / name).read_bytes(), name)

    def test_md5sums(self):
        lines = (self.stage / "DEBIAN/md5sums").read_text().splitlines()
        listed = {}
        for line in lines:
            digest, rel = line.split("  ", 1)
            self.assertRegex(digest, r"^[0-9a-f]{32}$")
            listed[rel] = digest
        self.assertEqual(len(listed), len(lines))
        files = {
            str(p.relative_to(self.stage)) for p in self.stage.rglob("*")
            if p.is_file() and not p.is_symlink() and p.parts[len(self.stage.parts)] != "DEBIAN"
        }
        # Every regular payload file once; no symlink, directory or control file.
        self.assertEqual(set(listed), files)
        self.assertNotIn("usr/bin/axentra-word", listed)
        self.assertEqual(lines, sorted(lines, key=lambda l: l.split("  ", 1)[1]))
        for rel, digest in listed.items():
            self.assertEqual(hashlib.md5((self.stage / rel).read_bytes()).hexdigest(), digest)
        mode = stat.S_IMODE((self.stage / "DEBIAN/md5sums").stat().st_mode)
        self.assertEqual(mode, 0o644)

    def test_installed_size_counts_the_payload_like_dpkg(self):
        control = (self.stage / "DEBIAN/control").read_text()
        size = int(re.search(r"^Installed-Size: (\d+)$", control, re.M).group(1))
        # dpkg-gencontrol: ceil(size / 1 KiB) per file or link, 1 per directory (root too).
        expected = 1
        for top, dirs, files in os.walk(self.stage):
            if pathlib.Path(top) == self.stage:
                dirs.remove("DEBIAN")
            expected += len(dirs)
            for name in files:
                expected += -(-os.lstat(os.path.join(top, name)).st_size // 1024)
        self.assertEqual(size, expected)


@unittest.skipUnless(package.can_check_file_type_defaults(),
                     "needs gio, update-desktop-database and /usr/share/applications")
class FileTypeDefaultsTest(unittest.TestCase):
    """Installing must not make Axentra Word the default app for any file type. 0.1.0-2 did
    for .docm and .dotm: gnome-mimeapps.list names their default under lower-case keys GIO
    does not match, so the first desktop entry by name (axentra-word) won."""

    def test_installing_changes_no_defaults(self):
        desktop = package.HERE / "axentra-word.desktop"
        package.check_file_type_defaults(desktop)
        before = package.file_type_apps(None, package.MIME_TYPES)
        after = package.file_type_apps(desktop, package.MIME_TYPES)
        for mime in sorted(package.MIME_TYPES):
            with self.subTest(mime=mime):
                if before[mime][0] is not None:
                    self.assertEqual(after[mime][0], before[mime][0])
                self.assertNotIn("axentra-word.desktop", before[mime][1])
                # Files still offers it under Open With, .docm/.dotm via .docx/.dotx.
                self.assertIn("axentra-word.desktop", after[mime][1])

    def test_listing_the_macro_types_is_refused(self):
        before = package.file_type_defaults(None, package.MACRO_MIME_TYPES)
        if not any(before.values()):
            self.skipTest("no app is the default for .docm/.dotm on this computer")
        source = (package.HERE / "axentra-word.desktop").read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as td:
            bad = pathlib.Path(td) / "axentra-word.desktop"
            bad.write_text(source.replace("text/plain;", "text/plain;" + "".join(
                f"{mime};" for mime in sorted(package.MACRO_MIME_TYPES))), encoding="utf-8")
            with self.assertRaisesRegex(package.PackagingError, "macroEnabled"):
                package.check_file_type_defaults(bad)


class InstalledSizeTest(unittest.TestCase):
    def test_dpkg_gencontrol_rules(self):
        with tempfile.TemporaryDirectory() as td:
            tree = pathlib.Path(td) / "root"
            big = pathlib.Path(td) / "outside.bin"
            big.write_bytes(b"x" * (64 * 1024))          # what the link points at
            (tree / "opt/app").mkdir(parents=True)        # root, opt, opt/app: 3
            (tree / "opt/app/empty").write_bytes(b"")     # 0
            (tree / "opt/app/one").write_bytes(b"1")      # 1
            (tree / "opt/app/kib").write_bytes(b"k" * 1024)       # 1
            (tree / "opt/app/more").write_bytes(b"m" * 1025)      # 2
            os.link(tree / "opt/app/more", tree / "opt/app/hard")  # hard link: once
            (tree / "usr/bin").mkdir(parents=True)        # usr, usr/bin: 2
            (tree / "usr/bin/app").symlink_to(big)        # a link counts its own length: 1
            (tree / "usr/lib").symlink_to(pathlib.Path(td))  # a link to a folder: 1, not walked
            (tree / "DEBIAN").mkdir()                     # control files are not payload
            (tree / "DEBIAN/control").write_bytes(b"c" * 5000)
            self.assertEqual(package.installed_size(tree), 3 + 0 + 1 + 1 + 2 + 2 + 1 + 1)
            sums = package.md5sums(tree).splitlines()
            self.assertEqual([line.split("  ")[1] for line in sums], [
                "opt/app/empty", "opt/app/hard", "opt/app/kib", "opt/app/more", "opt/app/one"])


class RevisionReuseTest(unittest.TestCase):
    """A version string names one package for ever: the 0.1.0-1 built before the
    packaging fixes and the fixed build were both 0.1.0-1, so apt and Command would never
    have offered the fix to anyone who installed the first."""

    def test_a_used_or_older_revision_is_refused(self):
        with tempfile.TemporaryDirectory() as td:
            out = pathlib.Path(td)
            package.check_new_revision(out / "missing", "0.1.0", 1)   # no folder yet
            package.check_new_revision(out, "0.1.0", 1)               # empty folder
            (out / "axentra-word_0.1.0-1_amd64.deb").write_bytes(b"old")
            (out / "axentra-word_0.0.9-7_amd64.deb").write_bytes(b"other version")
            (out / "axentra-excel_0.1.0-9_amd64.deb").write_bytes(b"other package")
            (out / "axentra-word_0.1.0-5_amd64.deb.partial").write_bytes(b"not a package")
            with self.assertRaisesRegex(package.PackagingError, r"--revision 2\b"):
                package.check_new_revision(out, "0.1.0", 1)
            package.check_new_revision(out, "0.1.0", 2)
            package.check_new_revision(out, "0.1.1", 1)
            (out / "axentra-word_0.1.0-3_amd64.deb").write_bytes(b"newer")
            for revision in (1, 2, 3):
                with self.subTest(revision=revision), \
                        self.assertRaisesRegex(package.PackagingError, r"--revision 4\b"):
                    package.check_new_revision(out, "0.1.0", revision)
            package.check_new_revision(out, "0.1.0", 4)

    def test_main_stops_before_building_over_a_published_version(self):
        version = package.read_version()
        with tempfile.TemporaryDirectory() as td:
            out = pathlib.Path(td)
            old = out / f"axentra-word_{version}-1_amd64.deb"
            old.write_bytes(b"published")
            sums = out / "SHA256SUMS.txt"
            sums.write_text("x  " + old.name + "\n")
            # A binary that does not exist: the revision check comes first.
            code = package.main(["--output", str(out), "--binary", str(out / "nope"),
                                 "--skip-build", "--no-simulate"])
            self.assertEqual(code, 1)
            self.assertEqual(old.read_bytes(), b"published")
            self.assertEqual(sums.read_text(), "x  " + old.name + "\n")
            self.assertEqual({p.name for p in out.iterdir()}, {old.name, sums.name})

    @unittest.skipUnless(TRUE.is_file() and have("strip") and have("dpkg-deb"),
                         "needs /bin/true, strip and dpkg-deb")
    def test_replace_overwrites_a_scratch_build(self):
        version = package.read_version()
        with tempfile.TemporaryDirectory() as td:
            out = pathlib.Path(td)
            old = out / f"axentra-word_{version}-1_amd64.deb"
            old.write_bytes(b"scratch")
            code = package.main(["--output", str(out), "--binary", str(TRUE.resolve()),
                                 "--skip-build", "--no-simulate", "--replace"])
            self.assertEqual(code, 0)
            self.assertNotEqual(old.read_bytes(), b"scratch")
            self.assertEqual((out / "SHA256SUMS.txt").read_text(),
                             f"{package.sha256(old)}  {old.name}\n")


@unittest.skipUnless(TRUE.is_file() and have("strip") and have("dpkg-deb"),
                     "needs /bin/true, strip and dpkg-deb")
class DebBuildTest(unittest.TestCase):
    """Builds a .deb around /bin/true and runs package.verify on it (no install)."""

    def test_build_and_verify(self):
        with tempfile.TemporaryDirectory() as td:
            stage = pathlib.Path(td) / "root"
            stage.mkdir()
            stage.chmod(0o700)
            validate = have("desktop-file-validate") and have("appstreamcli")
            program = package.stage_tree(stage, TRUE.resolve(), "0.1.0", 7, validate=validate)
            out = pathlib.Path(td) / "dist"
            out.mkdir()
            deb = package.build_deb(stage, out, "0.1.0", 7)
            package.verify(deb, program, "0.1.0", 7, simulate_install=False)
            info = package.run(["dpkg-deb", "-I", str(deb)]).stdout
            self.assertRegex(info, r"(?m)^ Maintainer: Axentra$")
            self.assertRegex(info, r"(?m)^\s+\d+ bytes,\s+\d+ lines\s+md5sums\s*$")
            root = package.run(["dpkg-deb", "-c", str(deb)]).stdout.splitlines()[0].split()
            self.assertEqual((root[0], root[1], root[5]), ("drwxr-xr-x", "root/root", "./"))


if __name__ == "__main__":
    unittest.main()
