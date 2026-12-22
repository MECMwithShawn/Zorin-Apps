"""Windows shell integration: register Axentra as a PDF handler and make it the default PDF app.

Windows 10 and 11 protect the user's default-app choice (the UserChoice key carries a hash only the shell
can write), so no program can silently make itself the default. What an app can do, and what this module
does, is (1) register itself properly, so it is offered in "Open with" and listed under Settings → Default
apps, and (2) open Windows' own "Set default" page for it, where one click makes it the default. Managed PCs
can make it the default silently with a default-associations file (packaging/windows/default-associations.xml)
applied by Group Policy or Intune.

The installers register for all users (HKLM); a source install registers for the current user (HKCU) the
first time the user asks to make Axentra the default.
"""

from __future__ import annotations

import os
import sys
import urllib.parse
from pathlib import Path

APP_NAME = "Axentra PDF"          # the RegisteredApplications name Settings uses
PROG_ID = "AxentraPDF.Document"
CAPABILITIES = r"Software\Axentra\Axentra PDF\Capabilities"
_USER_CHOICE = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\UserChoice"


def supported() -> bool:
    return sys.platform == "win32"


def launch_command() -> str | None:
    """The program that opens PDFs: the packaged axentra.exe, or a source install's launcher."""
    exe = Path(sys.executable)
    if getattr(sys, "frozen", False):
        return str(exe)
    for candidate in (Path(sys.prefix) / "Scripts" / "axentra.exe", exe.with_name("axentra.exe")):
        if candidate.is_file():
            return str(candidate)
    return None


def file_icon(style: str = "flat") -> str | None:
    """The PDF file icon (flat or glossy): installed beside axentra.exe by the installers, or in a source
    checkout's packaging folder."""
    name = f"pdf-file-{style}.ico"
    if getattr(sys, "frozen", False):
        candidate = Path(sys.executable).parent / "icons" / name
    else:
        candidate = Path(__file__).resolve().parents[1] / "packaging" / "icons" / name
    return str(candidate) if candidate.is_file() else None


FILE_ICON_STYLES = ("flat", "glossy", "app")   # the PDF file icon: flat, glossy, or the app's own icon
_ICON_KEY = rf"Software\Classes\{PROG_ID}\DefaultIcon"


def current_file_icon() -> str:
    """The icon PDFs show: the user's choice (HKCU) over the installer's (HKLM); "flat" when unregistered."""
    if not supported():
        return "flat"
    import winreg
    value = (_read(winreg.HKEY_CURRENT_USER, _ICON_KEY) or _read(winreg.HKEY_LOCAL_MACHINE, _ICON_KEY) or "").lower()
    if "pdf-file-glossy" in value:
        return "glossy"
    if "pdf-file-flat" in value or not value:
        return "flat"
    return "app"


def set_file_icon(style: str) -> bool:
    """Show PDFs with ``style``'s icon for the current user (no administrator rights needed: the user's
    setting takes precedence over the installer's). False if that icon isn't available."""
    if not supported() or style not in FILE_ICON_STYLES:
        return False
    value = file_icon(style) if style != "app" else (f"{launch_command()},0" if launch_command() else None)
    if not value:
        return False
    import winreg
    with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, _ICON_KEY, 0, winreg.KEY_SET_VALUE) as k:
        winreg.SetValueEx(k, "", 0, winreg.REG_SZ, value)
    _notify_associations_changed()
    return True


def _read(root, key: str, name: str = "") -> str | None:
    import winreg
    try:
        with winreg.OpenKey(root, key) as k:
            return str(winreg.QueryValueEx(k, name)[0])
    except OSError:
        return None


def registration_scope() -> str | None:
    """"machine" when an installer registered Axentra, "user" for a per-user registration, else None."""
    if not supported():
        return None
    import winreg
    if _read(winreg.HKEY_LOCAL_MACHINE, r"Software\RegisteredApplications", APP_NAME):
        return "machine"
    if _read(winreg.HKEY_CURRENT_USER, r"Software\RegisteredApplications", APP_NAME):
        return "user"
    return None


def is_default_pdf_app() -> bool:
    """Whether the user's chosen app for .pdf files is Axentra."""
    if not supported():
        return False
    import winreg
    prog_id = _read(winreg.HKEY_CURRENT_USER, _USER_CHOICE, "ProgId") or ""
    return prog_id == PROG_ID or prog_id.lower() == r"applications\axentra.exe"


def register_for_user(command: str | None = None) -> bool:
    """Register Axentra as a PDF handler for the current user (no administrator rights needed). Returns
    False when there is no launcher to register."""
    if not supported():
        return False
    command = command or launch_command()
    if not command:
        return False
    import winreg
    icon = f"{command},0"
    values = [
        (rf"Software\Classes\{PROG_ID}", "", "PDF Document"),
        (rf"Software\Classes\{PROG_ID}", "FriendlyTypeName", "PDF Document"),
        (rf"Software\Classes\{PROG_ID}\DefaultIcon", "", file_icon() or icon),   # PDFs: the file icon
        (rf"Software\Classes\{PROG_ID}\shell\open\command", "", f'"{command}" "%1"'),
        (r"Software\Classes\.pdf\OpenWithProgids", PROG_ID, ""),
        (r"Software\Classes\Applications\axentra.exe\SupportedTypes", ".pdf", ""),
        (CAPABILITIES, "ApplicationName", APP_NAME),
        (CAPABILITIES, "ApplicationDescription", "View, edit, convert, compress, sign and protect PDFs"),
        (CAPABILITIES, "ApplicationIcon", icon),
        (CAPABILITIES + r"\FileAssociations", ".pdf", PROG_ID),
        (r"Software\RegisteredApplications", APP_NAME, CAPABILITIES),
    ]
    for key, name, value in values:
        with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_SET_VALUE) as k:
            winreg.SetValueEx(k, name, 0, winreg.REG_SZ, value)
    _notify_associations_changed()
    return True


def _notify_associations_changed() -> None:
    try:
        import ctypes
        ctypes.windll.shell32.SHChangeNotify(0x08000000, 0, None, None)  # SHCNE_ASSOCCHANGED
    except (AttributeError, OSError):
        pass


def default_apps_uri(scope: str | None) -> str:
    """Settings → Default apps, opened at Axentra's own page (with its "Set default" button) when Windows
    supports that, else at the list of apps."""
    name = urllib.parse.quote(APP_NAME)
    if scope == "machine":
        return f"ms-settings:defaultapps?registeredAppMachine={name}"
    if scope == "user":
        return f"ms-settings:defaultapps?registeredAppUser={name}"
    return "ms-settings:defaultapps"


def make_default() -> bool:
    """Register if needed, then open Windows' "Set default" page for Axentra. False if that isn't possible."""
    if not supported():
        return False
    scope = registration_scope()
    if scope is None:
        if not register_for_user():
            return False
        scope = "user"
    os.startfile(default_apps_uri(scope))  # noqa: S606 — a fixed ms-settings: URI
    return True
