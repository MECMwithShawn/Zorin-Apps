# PyInstaller spec — build with:  pyinstaller packaging/axentra.spec --noconfirm
import os
import site
import sys
from pathlib import Path

from PyInstaller.utils.hooks import collect_data_files, collect_submodules

ROOT = Path(SPECPATH).parent

# Only Python, this environment and Windows may supply DLLs. PyInstaller also searches PATH, and a stray
# folder there (a JDK, an image library, another app's runtime) can hand it its own copies of the Windows
# C runtime (ucrtbase, api-ms-win-*). The build then "succeeds" but the app can't load QtCore
# ("The specified procedure could not be found").
# Trusted roots: this Python and environment, every site-packages folder in use (user-site installs and
# Microsoft Store Python keep packages outside sys.prefix), and Windows.
_roots = [sys.prefix, sys.base_prefix, os.environ.get("SystemRoot", r"C:\Windows"), *site.getsitepackages()]
if site.ENABLE_USER_SITE:
    _roots.append(site.getusersitepackages())


def _forms(path: str) -> set[str]:
    """The path as written and with links resolved: PyInstaller's Qt hook resolves junctions, symlinks,
    SUBST drives and 8.3 short names, while sys.prefix keeps the form the build was started from."""
    return {os.path.normcase(os.path.abspath(path)), os.path.normcase(os.path.realpath(path))}


TRUSTED = sorted({form.rstrip(os.sep) for root in _roots if root for form in _forms(root)})


def _trusted(path: str) -> bool:
    return any(p == t or p.startswith(t + os.sep) for p in _forms(path) for t in TRUSTED)


if sys.platform == "win32":
    entries = [p for p in os.environ.get("PATH", "").split(os.pathsep) if p]
    os.environ["PATH"] = os.pathsep.join(p for p in entries if _trusted(p))
    print(f"axentra.spec: collecting DLLs with {sum(not _trusted(p) for p in entries)} PATH entries "
          "outside Python/Windows ignored")
icon = str(ROOT / "packaging" / "icons" / ("axentra.ico" if sys.platform == "win32" else "axentra-256.png"))

datas = [(str(ROOT / "axentra" / "ui" / "brand" / "*.png"), "axentra/ui/brand")]  # the window icon
for pkg in ("pyhanko", "pyhanko_certvalidator", "pdf2docx", "pptx", "docx"):
    datas += collect_data_files(pkg)

hiddenimports = (
    collect_submodules("axentra")
    + collect_submodules("pyhanko.sign")
    + ["pyhanko.sign.timestamps.requests_client", "PySide6.QtTextToSpeech", "PySide6.QtSvg"]
)

a = Analysis(
    [str(ROOT / "packaging" / "launcher.py")],
    pathex=[str(ROOT)],
    datas=datas,
    hiddenimports=hiddenimports,
    excludes=["tkinter", "matplotlib", "IPython", "PySide6.QtWebEngineCore", "PySide6.QtWebEngineWidgets",
              "PySide6.Qt3DCore", "PySide6.QtQuick", "PySide6.QtQml", "PySide6.QtMultimedia", "PySide6.QtCharts",
              "PySide6.QtDataVisualization", "PySide6.QtGraphs", "PySide6.QtLocation", "PySide6.QtPositioning"],
    noarchive=False,
    # these packages find their XML templates via paths relative to their modules
    module_collection_mode={"pptx": "py", "docx": "py", "pdf2docx": "py"},
)
if sys.platform == "win32":
    foreign = sorted({src for _name, src, kind in a.binaries if kind == "BINARY" and src and not _trusted(src)})
    if foreign:
        raise SystemExit("axentra.spec: refusing to bundle DLLs from outside Python/Windows:\n  "
                         + "\n  ".join(foreign))

pyz = PYZ(a.pure)
exe = EXE(
    pyz, a.scripts, [], exclude_binaries=True, name="axentra", console=False, icon=icon,
    version=str(ROOT / "packaging" / "windows" / "version_info.txt") if sys.platform == "win32" else None,
)
coll = COLLECT(exe, a.binaries, a.datas, strip=False, upx=False, name="axentra")
