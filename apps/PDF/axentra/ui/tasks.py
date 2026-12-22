"""Run slow operations on a worker thread behind a modal progress dialog."""

from __future__ import annotations

import inspect
import threading
from typing import Any, Callable

from PySide6.QtCore import QEventLoop, QThread, Qt, Signal
from PySide6.QtWidgets import QApplication, QProgressDialog, QWidget


class TaskCancelled(Exception):
    pass


class _Worker(QThread):
    progressed = Signal(int, int)

    def __init__(self, fn: Callable[..., Any], kwargs: dict, cancel: threading.Event):
        super().__init__()
        self.fn, self.kwargs, self.cancel = fn, kwargs, cancel
        self.result: Any = None
        self.error: BaseException | None = None

    def run(self) -> None:
        try:
            self.result = self.fn(**self.kwargs)
        except BaseException as e:  # noqa: BLE001 — re-raised on the GUI thread
            self.error = e


def run_task(parent: QWidget | None, title: str, fn: Callable[..., Any], /, **kwargs) -> Any:
    """Run ``fn(**kwargs)`` off the GUI thread. If ``fn`` accepts ``progress``/``cancel``
    they are supplied. Returns the result or re-raises the worker's exception."""
    cancel = threading.Event()
    params = inspect.signature(fn).parameters
    worker = _Worker(fn, kwargs, cancel)
    if "progress" in params:
        kwargs["progress"] = lambda done, total: worker.progressed.emit(int(done), int(total))
    if "cancel" in params:
        kwargs["cancel"] = cancel

    dlg = QProgressDialog(title, "Cancel" if "cancel" in params else "", 0, 0, parent)
    dlg.setWindowTitle(title)
    dlg.setWindowModality(Qt.WindowModality.WindowModal)
    dlg.setMinimumDuration(300)
    dlg.setAutoClose(False)
    dlg.setAutoReset(False)
    if "cancel" not in params:
        dlg.setCancelButton(None)

    def on_progress(done: int, total: int) -> None:
        if total > 0:
            dlg.setMaximum(total)
            dlg.setValue(min(done, total))
            dlg.setLabelText(f"{title}  ({done}/{total})")

    worker.progressed.connect(on_progress)
    user_cancelled = []

    def on_cancel() -> None:
        if worker.isRunning():
            user_cancelled.append(True)
            cancel.set()
    dlg.canceled.connect(on_cancel)
    loop = QEventLoop()
    worker.finished.connect(loop.quit)
    QApplication.setOverrideCursor(Qt.CursorShape.BusyCursor)
    worker.start()
    try:
        if worker.isRunning():
            loop.exec()
        worker.wait()
    finally:
        QApplication.restoreOverrideCursor()
        dlg.canceled.disconnect(on_cancel)
        dlg.close()
        dlg.deleteLater()
    if user_cancelled:
        raise TaskCancelled()
    if worker.error is not None:
        raise worker.error
    return worker.result
