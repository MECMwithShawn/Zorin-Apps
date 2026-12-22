"""Locate optional external programs (LibreOffice, Ghostscript, OCR language data)."""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
from pathlib import Path


class ToolMissing(RuntimeError):
    """An optional external program is not installed."""


def _first_existing(paths: list[Path]) -> str | None:
    for p in paths:
        if p.is_file():
            return str(p)
    return None


def _program_files() -> list[Path]:
    return [Path(os.environ.get(v, "")) for v in ("ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA")
            if os.environ.get(v)]


def find_soffice(override: str | None = None) -> str | None:
    if override and Path(override).is_file():
        return override
    for name in ("soffice", "libreoffice"):
        found = shutil.which(name)
        if found:
            return found
    if sys.platform == "win32":
        return _first_existing([pf / "LibreOffice" / "program" / "soffice.exe" for pf in _program_files()])
    if sys.platform == "darwin":
        return _first_existing([Path("/Applications/LibreOffice.app/Contents/MacOS/soffice")])
    return None


def find_ghostscript(override: str | None = None) -> str | None:
    if override and Path(override).is_file():
        return override
    for name in ("gs", "gswin64c", "gswin32c"):
        found = shutil.which(name)
        if found:
            return found
    if sys.platform == "win32":
        found = [exe for pf in _program_files() if (pf / "gs").is_dir()
                 for name in ("gswin64c.exe", "gswin32c.exe") for exe in (pf / "gs").glob(f"gs*/bin/{name}")]
        if found:  # newest version first (gs10.x sorts before gs9.x as text), 64-bit preferred
            return str(max(found, key=lambda e: (_version(e.parents[1].name), e.name == "gswin64c.exe")))
    return None


def _version(dirname: str) -> tuple[int, ...]:
    """'gs10.03.1' -> (10, 3, 1)."""
    return tuple(int(n) for n in re.findall(r"\d+", dirname))


def app_tessdata_dir() -> Path:
    """Where Axentra keeps downloaded OCR language files."""
    if sys.platform == "win32":
        base = Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData" / "Local"))
    else:
        base = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local" / "share"))
    return base / "Axentra" / "tessdata"


def find_tessdata(override: str | None = None) -> str | None:
    """Directory containing ``*.traineddata`` files (MuPDF bundles the OCR engine itself)."""
    candidates: list[Path] = []
    if override:
        candidates.append(Path(override))
    if os.environ.get("TESSDATA_PREFIX"):
        candidates.append(Path(os.environ["TESSDATA_PREFIX"]))
    candidates.append(app_tessdata_dir())
    exe = shutil.which("tesseract")
    if exe:
        try:
            out = run([exe, "--list-langs"], timeout=10).stdout
            if '"' in out:
                candidates.append(Path(out.split('"')[1]))
        except (OSError, subprocess.SubprocessError):
            pass
    for base in ("/usr/share/tesseract-ocr/5/tessdata", "/usr/share/tesseract-ocr/4.00/tessdata",
                 "/usr/share/tessdata", "/usr/local/share/tessdata", "/opt/homebrew/share/tessdata"):
        candidates.append(Path(base))
    for pf in _program_files():
        candidates.append(pf / "Tesseract-OCR" / "tessdata")
    for c in candidates:
        if c.is_dir() and any(c.glob("*.traineddata")):
            return str(c)
    return None


def ocr_languages(tessdata: str | None) -> list[str]:
    if not tessdata:
        return []
    return sorted(p.stem for p in Path(tessdata).glob("*.traineddata") if p.stem != "osd")


TESSDATA_URL = "https://github.com/tesseract-ocr/tessdata_fast/raw/main/{lang}.traineddata"

INSTALL_HINTS = {
    "soffice": ("LibreOffice is needed to convert Office documents.\n"
                "Linux: install the 'libreoffice' package.  Windows: install from libreoffice.org."),
    "gs": ("Ghostscript is needed for PDF/A conversion.\n"
           "Linux: install the 'ghostscript' package.  Windows: install from ghostscript.com."),
    "tessdata": ("OCR needs language data. Use Convert → OCR → Download language data, or install the\n"
                 "'tesseract-ocr' package (Linux) / Tesseract from UB Mannheim (Windows)."),
}


def run(cmd: list[str], timeout: int = 600) -> subprocess.CompletedProcess:
    kwargs = {}
    if sys.platform == "win32":
        kwargs["creationflags"] = 0x08000000  # CREATE_NO_WINDOW
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, **kwargs)
