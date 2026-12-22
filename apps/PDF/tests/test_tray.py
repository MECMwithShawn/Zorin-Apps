"""Tray icon (hidden while Axentra Command hosts it) and single-instance hand-off."""

import subprocess
import sys
import uuid
from pathlib import Path

import pytest
from PySide6.QtWidgets import QSystemTrayIcon

from axentra.ui import tray


def test_tray_hides_while_command_hosts_it(win, monkeypatch):
    monkeypatch.setattr(QSystemTrayIcon, "isSystemTrayAvailable", staticmethod(lambda: True))
    hosted = [True]
    t = tray.AppTray(win, lambda: [], win.open_path, hosted=lambda: hosted[0])
    assert not t.icon.isVisible()          # Command shows Axentra PDF in its own tray icon
    hosted[0] = False
    t.update_visibility()
    assert t.icon.isVisible()              # Command gone: Axentra PDF's own icon comes back
    t._fill_menu()
    labels = [a.text() for a in t.menu.actions() if a.text()]
    assert labels[0] == "Open Axentra PDF" and "Open File…" in labels and labels[-1] == "Exit"


def test_command_host_check_is_false_without_command(monkeypatch):
    monkeypatch.setattr(tray, "TRAY_HOST_MUTEXES", (rf"Local\Axentra.Test.{uuid.uuid4().hex}",))
    assert tray.command_hosts_tray() is False


@pytest.mark.parametrize("command", [None, "--open", "--exit"])
def test_second_launch_hands_files_and_command_to_the_running_copy(qtbot, monkeypatch, tmp_path, command):
    """A second launch (a separate process, as when a PDF is double-clicked) reaches the running copy."""
    name = f"Axentra.PDF.test.{uuid.uuid4().hex}"
    monkeypatch.setattr(tray, "SERVER_NAME", name)
    server = tray.InstanceServer()
    pdf = tmp_path / "a.pdf"
    pdf.write_bytes(b"%PDF-1.4")
    code = ("import sys; from PySide6.QtCore import QCoreApplication; app = QCoreApplication([]); "
            "from axentra.ui import tray; tray.SERVER_NAME = sys.argv[1]; "
            "sys.exit(0 if tray.hand_off([sys.argv[2]], sys.argv[3] or None) else 3)")
    with qtbot.waitSignal(server.received, timeout=10000) as got:
        proc = subprocess.Popen([sys.executable, "-c", code, name, str(pdf), command or ""],
                                cwd=Path(tray.__file__).resolve().parents[2])
    assert proc.wait(10) == 0
    qtbot.wait(50)
    server.close()
    files, cmd = got.args
    assert files == [str(pdf.resolve())] and cmd == (command or "")


def test_nothing_running_means_no_hand_off(monkeypatch):
    monkeypatch.setattr(tray, "SERVER_NAME", f"Axentra.PDF.test.{uuid.uuid4().hex}")
    assert tray.hand_off([], timeout_ms=200) is False
