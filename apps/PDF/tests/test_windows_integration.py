"""Default-PDF-app registration, against a fake registry (the real one is never touched)."""

import sys
import types

import pytest

from axentra import windows_integration as wi


class FakeRegistry:
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_SZ = "HKCU", "HKLM", 2, 1

    def __init__(self):
        self.data: dict[tuple[str, str], dict[str, str]] = {}

    class _Key:
        def __init__(self, reg, root, key):
            self.reg, self.path = reg, (root, key.lower())

        def __enter__(self):
            return self

        def __exit__(self, *exc):
            return False

    def OpenKey(self, root, key):
        if (root, key.lower()) not in self.data:
            raise OSError("no such key")
        return self._Key(self, root, key)

    def CreateKeyEx(self, root, key, reserved, access):
        self.data.setdefault((root, key.lower()), {})
        return self._Key(self, root, key)

    def QueryValueEx(self, k, name):
        try:
            return self.data[k.path][name], self.REG_SZ
        except KeyError:
            raise OSError("no such value") from None

    def SetValueEx(self, k, name, reserved, kind, value):
        self.data[k.path][name] = value


@pytest.fixture
def reg(monkeypatch):
    fake = FakeRegistry()
    module = types.ModuleType("winreg")
    for name in ("HKEY_CURRENT_USER", "HKEY_LOCAL_MACHINE", "KEY_SET_VALUE", "REG_SZ"):
        setattr(module, name, getattr(fake, name))
    for name in ("OpenKey", "CreateKeyEx", "QueryValueEx", "SetValueEx"):
        setattr(module, name, getattr(fake, name))
    monkeypatch.setitem(sys.modules, "winreg", module)
    monkeypatch.setattr(wi, "supported", lambda: True)
    monkeypatch.setattr(wi, "_notify_associations_changed", lambda: None)
    return fake


def test_register_for_user_lists_axentra_as_a_pdf_app(reg):
    assert wi.registration_scope() is None
    assert wi.register_for_user(r"C:\Apps\Axentra\axentra.exe")
    assert wi.registration_scope() == "user"
    get = lambda key, name="": reg.data[("HKCU", key.lower())][name]  # noqa: E731
    assert get(r"Software\RegisteredApplications", "Axentra PDF") == wi.CAPABILITIES
    assert get(wi.CAPABILITIES + r"\FileAssociations", ".pdf") == wi.PROG_ID
    assert get(rf"Software\Classes\{wi.PROG_ID}\shell\open\command") == r'"C:\Apps\Axentra\axentra.exe" "%1"'
    assert wi.PROG_ID in reg.data[("HKCU", r"software\classes\.pdf\openwithprogids")]
    assert get(rf"Software\Classes\{wi.PROG_ID}\DefaultIcon").endswith("pdf-file-flat.ico")  # PDFs: own icon


def test_default_detection_reads_the_users_choice(reg):
    assert not wi.is_default_pdf_app()
    reg.data[("HKCU", wi._USER_CHOICE.lower())] = {"ProgId": "MSEdgePDF"}
    assert not wi.is_default_pdf_app()
    reg.data[("HKCU", wi._USER_CHOICE.lower())] = {"ProgId": wi.PROG_ID}
    assert wi.is_default_pdf_app()


def test_make_default_opens_axentras_settings_page(reg, monkeypatch):
    opened = []
    monkeypatch.setattr(wi.os, "startfile", opened.append, raising=False)
    monkeypatch.setattr(wi, "launch_command", lambda: r"C:\Apps\Axentra\axentra.exe")
    reg.data[("HKLM", r"software\registeredapplications")] = {"Axentra PDF": wi.CAPABILITIES}   # installer did it
    assert wi.make_default()
    assert opened == ["ms-settings:defaultapps?registeredAppMachine=Axentra%20PDF"]
    assert ("HKCU", r"software\registeredapplications") not in reg.data                    # nothing re-registered


def test_make_default_registers_a_source_install_first(reg, monkeypatch):
    opened = []
    monkeypatch.setattr(wi.os, "startfile", opened.append, raising=False)
    monkeypatch.setattr(wi, "launch_command", lambda: r"C:\src\.venv\Scripts\axentra.exe")
    assert wi.make_default()
    assert wi.registration_scope() == "user"
    assert opened == ["ms-settings:defaultapps?registeredAppUser=Axentra%20PDF"]


def test_startup_offer_respects_dont_ask_again(win, monkeypatch):
    from PySide6.QtWidgets import QMessageBox
    monkeypatch.setattr(wi, "supported", lambda: True)
    monkeypatch.setattr(wi, "is_default_pdf_app", lambda: False)
    shown = []
    monkeypatch.setattr(QMessageBox, "exec", lambda self: shown.append(self.text()) or 0)
    win.settings.setValue("ask_default_pdf", False)
    win.offer_default_pdf_app()
    assert not shown
    win.settings.setValue("ask_default_pdf", True)
    win.offer_default_pdf_app()
    assert shown and "default app for PDF files" in shown[0]


def test_installer_shutdown_parks_work_and_closes_without_prompts(win, sample_pdf, monkeypatch):
    """When an installer (Restart Manager) or Windows closes Axentra, modified documents go to recovery and
    no "Save changes?" prompt blocks the close."""
    from PySide6.QtWidgets import QMessageBox

    from axentra.core import pages
    prompts = []
    monkeypatch.setattr(QMessageBox, "question", lambda *a, **k: prompts.append(a) or QMessageBox.StandardButton.Cancel)
    tab = win.open_path(sample_pdf)
    pages.rotate_pages(tab.doc, [0], 90)
    win.prepare_for_session_end()
    assert win.close()
    assert not prompts
    (item,) = win.recovery.pending()
    assert item.original_path == str(sample_pdf)


def test_file_icon_choice_is_per_user_and_overrides_the_installer(reg, monkeypatch):
    monkeypatch.setattr(wi, "launch_command", lambda: r"C:\Apps\Axentra\axentra.exe")
    key = ("HKLM", wi._ICON_KEY.lower())
    reg.data[key] = {"": r"C:\Program Files\Axentra PDF\icons\pdf-file-flat.ico"}     # the installer's choice
    assert wi.current_file_icon() == "flat"
    assert wi.set_file_icon("glossy")
    assert wi.current_file_icon() == "glossy"
    assert reg.data[key][""].endswith("pdf-file-flat.ico")                             # machine setting untouched
    assert wi.set_file_icon("app")
    assert wi.current_file_icon() == "app"
    assert reg.data[("HKCU", wi._ICON_KEY.lower())][""] == r"C:\Apps\Axentra\axentra.exe,0"
    assert not wi.set_file_icon("sparkly")


def test_preferences_show_the_icon_picker(qtbot, tmp_path, monkeypatch):
    from PySide6.QtCore import QSettings
    from PySide6.QtWidgets import QToolButton

    from axentra.ui import preferences
    monkeypatch.setattr(wi, "supported", lambda: True)
    monkeypatch.setattr(wi, "current_file_icon", lambda: "glossy")
    chosen = []
    monkeypatch.setattr(wi, "set_file_icon", chosen.append)
    dlg = preferences.PreferencesDialog(QSettings(str(tmp_path / "p.ini"), QSettings.Format.IniFormat))
    qtbot.addWidget(dlg)
    buttons = {b.objectName(): b for b in dlg.findChildren(QToolButton) if b.objectName().startswith("fileIcon_")}
    assert set(buttons) == {"fileIcon_flat", "fileIcon_glossy", "fileIcon_app"}
    assert buttons["fileIcon_glossy"].isChecked()
    dlg._save()
    assert chosen == []                                   # unchanged: nothing written
    buttons["fileIcon_flat"].click()
    dlg._save()
    assert chosen == ["flat"]
