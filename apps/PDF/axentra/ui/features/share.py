"""Share tab: email, Compress PDF (one document or many files), file location helpers."""

from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

from PySide6.QtCore import QUrl
from PySide6.QtGui import QDesktopServices, QGuiApplication
from PySide6.QtWidgets import (
    QCheckBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout, QInputDialog, QLabel, QMessageBox,
    QRadioButton, QSpinBox, QVBoxLayout, QWidget,
)

from axentra.core import optimize as opt
from axentra.core.document import Operation
from axentra.ui.features import Feature
from axentra.ui.tasks import TaskCancelled, run_task


def _size(n: int) -> str:
    return f"{n / 1024 / 1024:.2f} MB" if n > 1024 * 1024 else f"{n / 1024:.0f} KB"


class OptimizeDialog(QDialog):
    """Compress PDF: the three levels with the size each one actually gives, or custom settings."""

    def __init__(self, before: int, sizes: dict[str, int], can_save_copy: bool, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Compress PDF")
        self.choice = "apply"
        v = QVBoxLayout(self)
        v.addWidget(QLabel(f"Current size: <b>{_size(before)}</b>. Choose a compression level:"))
        self.levels: dict[str, QRadioButton] = {}
        for level in opt.LEVELS:
            after = sizes.get(level.name, before)
            result = (f"{_size(after)}  (−{100 - after * 100 // before}%)" if after < before
                      else "no smaller")
            rb = QRadioButton(f"{level.name} compression — {level.description}\n      {result}")
            rb.setProperty("level", level.name)
            self.levels[level.name] = rb
            v.addWidget(rb)
        self.custom = QRadioButton("Custom settings")
        v.addWidget(self.custom)
        self.advanced = QWidget()
        f = QFormLayout(self.advanced)
        f.setContentsMargins(24, 0, 0, 0)
        self.dpi = QSpinBox()
        self.dpi.setRange(50, 600)
        self.dpi.setSuffix(" dpi")
        self.dpi.setValue(144)
        self.quality = QSpinBox()
        self.quality.setRange(10, 100)
        self.quality.setValue(70)
        f.addRow("Downsample images to:", self.dpi)
        f.addRow("JPEG quality:", self.quality)
        self.gray = QCheckBox("Convert images to grayscale")
        self.fonts = QCheckBox("Subset embedded fonts")
        self.fonts.setChecked(True)
        self.meta = QCheckBox("Remove metadata")
        self.js = QCheckBox("Remove JavaScript")
        for cb in (self.gray, self.fonts, self.meta, self.js):
            f.addRow(cb)
        v.addWidget(self.advanced)
        self.custom.toggled.connect(self.advanced.setVisible)
        self.advanced.setVisible(False)
        self.levels["Recommended"].setChecked(True)
        bb = QDialogButtonBox(QDialogButtonBox.StandardButton.Cancel)
        apply = bb.addButton("Compress", QDialogButtonBox.ButtonRole.AcceptRole)
        apply.setToolTip("Compress this document (you can Undo, and Save when you're happy)")
        apply.clicked.connect(lambda: self._done("apply"))
        if can_save_copy:
            copy = bb.addButton("Save Compressed Copy…", QDialogButtonBox.ButtonRole.ActionRole)
            copy.setToolTip("Save the compressed version as a new file; this document is unchanged")
            copy.clicked.connect(lambda: self._done("copy"))
        bb.rejected.connect(self.reject)
        v.addWidget(bb)

    def _done(self, choice: str) -> None:
        self.choice = choice
        self.accept()

    def level(self) -> str | None:
        """The chosen level's name, or None for custom settings."""
        return next((name for name, rb in self.levels.items() if rb.isChecked()), None)

    def options(self) -> opt.OptimizeOptions:
        return opt.OptimizeOptions(image_dpi=self.dpi.value(), jpeg_quality=self.quality.value(),
                                   grayscale=self.gray.isChecked(), subset_fonts=self.fonts.isChecked(),
                                   remove_metadata=self.meta.isChecked(), remove_javascript=self.js.isChecked())


class ShareFeature(Feature):
    name = "Share"
    doc_actions = ("email", "optimize", "open_folder", "copy_path")

    def create_actions(self) -> None:
        A = self.act
        A("email", "Email", "email", self.email, tip="Send the document as an email attachment")
        A("optimize", "Compress PDF", "optimize", self.optimize,
          tip="Make the document smaller: choose Extreme, Recommended or Less compression")
        A("compress_files", "Compress Files…", "optimize", self.compress_files,
          tip="Compress several PDFs at once into _compressed copies (the originals are kept)")
        A("open_folder", "Open Folder", "folder-open", self.open_folder, tip="Show the file in its folder")
        A("copy_path", "Copy Path", "copy", self.copy_path)

    def _saved_path(self) -> Path | None:
        doc = self.doc
        if doc.modified or doc.path is None:
            if QMessageBox.question(self.win, "Save Document", "Save the document first?") != \
                    QMessageBox.StandardButton.Yes or not self.win.save():
                return None
        return doc.path

    def email(self) -> None:
        path = self._saved_path()
        if path is None:
            return
        xdg = shutil.which("xdg-email")
        if xdg and sys.platform.startswith("linux"):
            subprocess.Popen([xdg, "--subject", path.name, "--attach", str(path)])
            return
        if sys.platform == "win32":
            try:
                import ctypes  # Simple MAPI: hands the attachment to the default mail program
                from ctypes import wintypes

                class MapiFileDesc(ctypes.Structure):
                    _fields_ = [("ulReserved", wintypes.ULONG), ("flFlags", wintypes.ULONG),
                                ("nPosition", wintypes.ULONG), ("lpszPathName", wintypes.LPSTR),
                                ("lpszFileName", wintypes.LPSTR), ("lpFileType", ctypes.c_void_p)]

                class MapiMessage(ctypes.Structure):
                    _fields_ = [("ulReserved", wintypes.ULONG), ("lpszSubject", wintypes.LPSTR),
                                ("lpszNoteText", wintypes.LPSTR), ("lpszMessageType", wintypes.LPSTR),
                                ("lpszDateReceived", wintypes.LPSTR), ("lpszConversationID", wintypes.LPSTR),
                                ("flFlags", wintypes.ULONG), ("lpOriginator", ctypes.c_void_p),
                                ("nRecipCount", wintypes.ULONG), ("lpRecips", ctypes.c_void_p),
                                ("nFileCount", wintypes.ULONG), ("lpFiles", ctypes.POINTER(MapiFileDesc))]
                f = MapiFileDesc(0, 0, 0xFFFFFFFF, str(path).encode("mbcs"), path.name.encode("mbcs"), None)
                msg = MapiMessage(0, path.name.encode("mbcs"), b"", None, None, None, 0, None, 0, None, 1,
                                  ctypes.pointer(f))
                rc = ctypes.windll.mapi32.MAPISendMail(0, 0, ctypes.byref(msg), 0x8 | 0x1, 0)  # DIALOG|LOGON_UI
                if rc in (0, 1):  # success / user cancelled
                    return
            except Exception:  # noqa: BLE001 — fall back below
                pass
        QDesktopServices.openUrl(QUrl(f"mailto:?subject={path.name}"))
        self.open_folder()
        self.flash("Attach the file from the folder that just opened")

    def optimize(self) -> None:
        doc = self.doc
        # Refuse before the (possibly long) run: the result could only replace the content with MODIFY.
        if not self.win.permitted(Operation.MODIFY, doc):
            return
        before = doc.to_bytes(3)
        try:
            results = run_task(self.win, "Working out compression levels", opt.compress_levels, data=before)
        except TaskCancelled:
            return
        sizes = {name: len(data) for name, data in results.items()}
        # a protected document is compressed in place (its security is kept on save), never copied out
        can_copy = not doc.is_encrypted and doc.security is None
        dlg = OptimizeDialog(len(before), sizes, can_copy, self.win)
        if not dlg.exec():
            return
        level = dlg.level()
        if level is not None and level in results:
            after = results[level]
        else:
            try:
                after = run_task(self.win, "Compressing", opt.optimize, data=before, opts=dlg.options())
            except TaskCancelled:
                return
        if len(after) >= len(before):
            QMessageBox.information(self.win, "Compress PDF",
                                    f"The document is already compact ({_size(len(before))}).")
            return
        pct = 100 - len(after) * 100 // len(before)
        summary = f"{_size(len(before))} → {_size(len(after))} (−{pct}%)"
        if dlg.choice == "copy":
            base = doc.path.with_name(f"{doc.path.stem}_compressed.pdf") if doc.path else Path("compressed.pdf")
            path, _ = QFileDialog.getSaveFileName(self.win, "Save Compressed Copy", str(base), "PDF files (*.pdf)")
            if not path:
                return
            Path(path).write_bytes(after)
            self.flash(f"Saved {Path(path).name}: {summary}")
            return
        doc.replace_content("Compress PDF", after)
        self.flash(f"Compressed: {summary}. Save to keep it, or Undo.")

    def compress_files(self) -> None:
        paths, _ = QFileDialog.getOpenFileNames(self.win, "Compress PDF Files", "", "PDF files (*.pdf)")
        if not paths:
            return
        names = [f"{lv.name} — {lv.description}" for lv in opt.LEVELS]
        choice, ok = QInputDialog.getItem(self.win, "Compress Files", f"Compress {len(paths)} file(s):",
                                          names, 1, False)
        if not ok:
            return
        level = opt.LEVELS[names.index(choice)]
        try:
            results = run_task(self.win, "Compressing files", opt.compress_files, paths=[Path(p) for p in paths],
                               opts=opt.OptimizeOptions.for_level(level))
        except TaskCancelled:
            return
        lines, saved = [], 0
        for r in results:
            if r.target is None:
                lines.append(f"{r.source.name}: {r.note}")
            else:
                saved += r.before - r.after
                lines.append(f"{r.source.name} → {r.target.name}: {_size(r.before)} → {_size(r.after)}")
        done = sum(r.target is not None for r in results)
        QMessageBox.information(self.win, "Compress Files",
                                f"Compressed {done} of {len(paths)} file(s), saving {_size(saved)}.\n\n"
                                + "\n".join(lines))

    def open_folder(self) -> None:
        doc = self.doc
        if not doc or not doc.path:
            return
        if sys.platform == "win32":
            subprocess.Popen(["explorer", "/select,", str(doc.path)])
        else:
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(doc.path.parent)))

    def copy_path(self) -> None:
        if self.doc and self.doc.path:
            QGuiApplication.clipboard().setText(str(self.doc.path))
            self.flash("Path copied")

    def update_actions(self, tab) -> None:
        has_path = bool(tab and tab.doc.path)
        self.a("open_folder").setEnabled(has_path)
        self.a("copy_path").setEnabled(has_path)
