"""Application entry point."""

from __future__ import annotations

import sys
import traceback

from PySide6.QtCore import QTimer
from PySide6.QtWidgets import QApplication, QMessageBox

from axentra import APP_NAME, ORG_NAME, __version__
from axentra.core.document import EditNotPermitted, SecurityRequired
from axentra.ui.icons import app_icon
from axentra.ui.main_window import MainWindow
from axentra.ui.theme import apply_theme


def _install_excepthook() -> None:
    """Show unexpected errors in a dialog instead of silently printing them."""
    def hook(exc_type, exc, tb):
        if issubclass(exc_type, KeyboardInterrupt):
            sys.__excepthook__(exc_type, exc, tb)
            return
        traceback.print_exception(exc_type, exc, tb)
        app = QApplication.instance()
        if app is None:
            return
        parent = app.activeWindow()
        if isinstance(exc, (EditNotPermitted, SecurityRequired)):
            QMessageBox.warning(parent, APP_NAME, str(exc))
            return
        box = QMessageBox(QMessageBox.Icon.Critical, APP_NAME, f"Something went wrong:\n\n{exc}", parent=parent)
        box.setDetailedText("".join(traceback.format_exception(exc_type, exc, tb)))
        box.exec()
    sys.excepthook = hook


def _set_windows_app_id() -> None:
    """Give the process its own taskbar identity. Without it, a source install (running as python.exe)
    is grouped under Python and shows Python's icon instead of Axentra's."""
    if sys.platform != "win32":
        return
    try:
        import ctypes
        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("Axentra.PDF")
    except (AttributeError, OSError):
        pass


def _register_restart() -> None:
    """Let Restart Manager reopen Axentra after an installer closed it (not after crashes or hangs)."""
    if sys.platform != "win32":
        return
    try:
        import ctypes
        ctypes.windll.kernel32.RegisterApplicationRestart(None, 1 | 2)  # RESTART_NO_CRASH | RESTART_NO_HANG
    except (AttributeError, OSError):
        pass


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv if argv is None else argv)
    if "--self-test" in argv:
        from axentra.selftest import run
        return run()
    if "--version" in argv:
        print(f"{APP_NAME} {__version__}")
        return 0
    if "--make-default" in argv:  # the installers' "Make Axentra PDF the default PDF app" option
        from axentra import windows_integration
        if windows_integration.is_default_pdf_app():   # e.g. an upgrade: nothing to ask
            return 0
        return 0 if windows_integration.make_default() else 1
    _set_windows_app_id()
    app = QApplication.instance() or QApplication(argv)
    app.setApplicationName(APP_NAME)
    app.setOrganizationName(ORG_NAME)
    app.setApplicationVersion(__version__)
    app.setDesktopFileName("axentra")
    app.setWindowIcon(app_icon())
    apply_theme(app)
    _install_excepthook()

    files = [a for a in argv[1:] if not a.startswith("-")]
    smoke = "--smoke-test" in argv
    command = next((a for a in argv[1:] if a in ("--show", "--open", "--exit")), None)
    if not smoke:
        from axentra.ui import tray
        if tray.hand_off(files, command):   # already running: it opens the files and comes to the front
            return 0
        if command == "--exit":             # nothing running to close
            return 0

    window = MainWindow()
    window.restore_layout()
    window.show()
    # An installer (Restart Manager) or Windows shutting down: park open work for recovery, close without
    # prompts, and let Windows reopen Axentra after an upgrade.
    app.commitDataRequest.connect(lambda _manager: window.prepare_for_session_end())
    _register_restart()
    if not smoke:
        server = tray.InstanceServer(app)

        def handed(paths: list[str], cmd: str) -> None:
            if cmd == "--exit":
                window.close()
                return
            for path in paths:
                window.open_path(path)
            tray.bring_to_front(window)
            if cmd == "--open":
                window.actions_["open"].trigger()
        server.received.connect(handed)
        window.tray = tray.AppTray(window, window._recent, window.open_path)
    for path in files:
        window.open_path(path)
    QTimer.singleShot(400, window.offer_recovery)
    if command == "--open":
        QTimer.singleShot(0, window.actions_["open"].trigger)
    if "--smoke-test" not in argv:
        QTimer.singleShot(1200, window.offer_default_pdf_app)
    if "--smoke-test" in argv:  # used by packaging checks: start, then quit
        QTimer.singleShot(1500, app.quit)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
