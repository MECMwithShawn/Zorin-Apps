"""System tray icon and single-instance hand-off.

Every Axentra app has a tray icon. While Axentra Command groups them in its own tray icon (Windows can't merge
icons from separate programs) it holds the named mutex ``TRAY_HOST_MUTEXES``; Axentra PDF hides its own icon then
and shows it again when Command stops grouping or exits (spec: axentra-command/docs/TRAY-HOST.md).

Only one Axentra PDF runs per user: a later launch hands its files and command to the running window, which
opens the files as tabs and comes to the front. Commands (Command's tray menu runs ``axentra.exe <args>``):
``--show`` (come to the front), ``--open`` (the Open dialog), ``--exit`` (close, asking to save as usual).
"""

from __future__ import annotations

import getpass
import json
import sys
from pathlib import Path
from typing import Callable

from PySide6.QtCore import QObject, QTimer, Signal
from PySide6.QtGui import QAction
from PySide6.QtNetwork import QLocalServer, QLocalSocket
from PySide6.QtWidgets import QMenu, QSystemTrayIcon, QWidget

TRAY_HOST_MUTEXES = (r"Local\Axentra.TrayHost", r"Local\Axentra.TrayHost.Test")   # Command; its test mode
COMMANDS = ("--show", "--open", "--exit")
SERVER_NAME = f"Axentra.PDF.{getpass.getuser()}"


def command_hosts_tray() -> bool:
    """Whether Axentra Command is running and showing Axentra PDF in its own tray icon."""
    if sys.platform != "win32":
        return False
    try:
        import ctypes
        k32 = ctypes.windll.kernel32
        k32.OpenMutexW.restype = ctypes.c_void_p
        for name in TRAY_HOST_MUTEXES:
            handle = k32.OpenMutexW(0x00100000, False, name)  # SYNCHRONIZE
            if handle:
                k32.CloseHandle(ctypes.c_void_p(handle))
                return True
    except (AttributeError, OSError):
        pass
    return False


# ---------------------------------------------------------------- single instance
def hand_off(files: list[str], command: str | None = None, timeout_ms: int = 1500) -> bool:
    """Send ``files`` and ``command`` (one of COMMANDS; none: come to the front) to an Axentra PDF that's already
    running. True if one took them, so this launch can exit."""
    sock = QLocalSocket()
    sock.connectToServer(SERVER_NAME)
    if not sock.waitForConnected(timeout_ms):
        return False
    if sys.platform == "win32":
        try:
            import ctypes
            ctypes.windll.user32.AllowSetForegroundWindow(-1)  # ASFW_ANY: let it take the foreground
        except (AttributeError, OSError):
            pass
    sock.write(json.dumps({"files": [str(Path(f).resolve()) for f in files], "command": command}).encode("utf-8"))
    sock.flush()
    sock.waitForBytesWritten(timeout_ms)
    sock.disconnectFromServer()
    return True


class InstanceServer(QObject):
    """Receives later launches' files and command; ``received`` carries (files, command or "")."""
    received = Signal(list, str)

    def __init__(self, parent: QObject | None = None):
        super().__init__(parent)
        self.server = QLocalServer(self)
        self.server.setSocketOptions(QLocalServer.SocketOption.UserAccessOption)
        if not self.server.listen(SERVER_NAME):         # a stale name left by a crash
            QLocalServer.removeServer(SERVER_NAME)
            self.server.listen(SERVER_NAME)
        self.server.newConnection.connect(self._accept)

    def _accept(self) -> None:
        while self.server.hasPendingConnections():
            self._watch(self.server.nextPendingConnection())

    def _watch(self, conn: QLocalSocket) -> None:
        buf = bytearray()
        state = {"done": False}

        def read() -> None:
            if not state["done"]:
                buf.extend(bytes(conn.readAll()))

        def done() -> None:
            # once only, and detached before the socket goes: a socket being destroyed emits disconnected too
            if state["done"]:
                return
            read()
            state["done"] = True
            conn.readyRead.disconnect(read)
            conn.disconnected.disconnect(done)
            conn.deleteLater()
            try:
                msg = json.loads(buf.decode("utf-8") or "{}")
            except ValueError:
                msg = {}
            msg = msg if isinstance(msg, dict) else {}
            files = [f for f in msg.get("files") or [] if isinstance(f, str)]
            command = msg.get("command") if msg.get("command") in COMMANDS else ""
            self.received.emit(files, command)

        conn.readyRead.connect(read)
        conn.disconnected.connect(done)
        if conn.state() != QLocalSocket.LocalSocketState.ConnectedState:   # already gone: read what came
            done()

    def close(self) -> None:
        self.server.close()


def bring_to_front(window: QWidget) -> None:
    if window.isMinimized():
        window.showNormal()
    window.show()
    window.raise_()
    window.activateWindow()


# ---------------------------------------------------------------- tray icon
class AppTray(QObject):
    """Axentra PDF's own tray icon, hidden while Axentra Command hosts it."""

    POLL_MS = 2000

    def __init__(self, window, recent: Callable[[], list[str]], open_file: Callable[[str], None],
                 hosted: Callable[[], bool] = command_hosts_tray):
        super().__init__(window)
        self.window, self._recent, self._open_file, self._hosted = window, recent, open_file, hosted
        self.icon = QSystemTrayIcon(window.windowIcon(), self)
        self.icon.setToolTip("Axentra PDF")
        self.menu = QMenu()
        self.menu.aboutToShow.connect(self._fill_menu)
        self.icon.setContextMenu(self.menu)
        self.icon.activated.connect(self._activated)
        self.timer = QTimer(self)
        self.timer.timeout.connect(self.update_visibility)
        self.timer.start(self.POLL_MS)
        self.update_visibility()

    def update_visibility(self) -> None:
        self.icon.setVisible(QSystemTrayIcon.isSystemTrayAvailable() and not self._hosted())

    def _activated(self, reason) -> None:
        if reason in (QSystemTrayIcon.ActivationReason.Trigger, QSystemTrayIcon.ActivationReason.DoubleClick):
            bring_to_front(self.window)

    def _fill_menu(self) -> None:
        m = self.menu
        m.clear()
        show = QAction("Open Axentra PDF", m)
        show.triggered.connect(lambda: bring_to_front(self.window))
        m.addAction(show)
        open_file = self.window.actions_.get("open") if hasattr(self.window, "actions_") else None
        if open_file is not None:
            act = QAction("Open File…", m)
            act.triggered.connect(lambda: (bring_to_front(self.window), open_file.trigger()))
            m.addAction(act)
        recent = [f for f in self._recent() if Path(f).exists()][:8]
        if recent:
            sub = m.addMenu("Recent")
            for f in recent:
                a = QAction(Path(f).name, sub)
                a.setToolTip(f)
                a.triggered.connect(lambda _=False, p=f: (bring_to_front(self.window), self._open_file(p)))
                sub.addAction(a)
        m.addSeparator()
        quit_ = QAction("Exit", m)
        quit_.triggered.connect(self.window.close)
        m.addAction(quit_)
