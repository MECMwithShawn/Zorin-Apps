"""Accessibility tab: checker with fixes, title/language, read aloud."""

from __future__ import annotations

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QDialog, QDialogButtonBox, QHeaderView, QInputDialog, QLabel, QMessageBox, QPushButton, QTreeWidget,
    QTreeWidgetItem, QVBoxLayout, QWidget,
)

from axentra.core import accessibility as acc
from axentra.core.text import TEXT_FLAGS
from axentra.ui.features import Feature
from axentra.ui.icons import icon

STATUS = {"pass": ("check", "#15803D", "Passed"), "warn": ("info", "#B45309", "Warning"),
          "fail": ("close", "#B91C1C", "Failed")}

try:
    from PySide6.QtTextToSpeech import QTextToSpeech
except ImportError:  # module not available on this platform/build
    QTextToSpeech = None


class ReportDialog(QDialog):
    def __init__(self, feature: "AccessibilityFeature", parent: QWidget | None = None):
        super().__init__(parent)
        self.feature = feature
        self.setWindowTitle("Accessibility Check")
        self.resize(720, 460)
        v = QVBoxLayout(self)
        self.summary = QLabel()
        v.addWidget(self.summary)
        self.tree = QTreeWidget()
        self.tree.setHeaderLabels(["Check", "Result", "Details", ""])
        self.tree.header().setSectionResizeMode(2, QHeaderView.ResizeMode.Stretch)
        self.tree.setRootIsDecorated(False)
        self.tree.setWordWrap(True)
        v.addWidget(self.tree)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Close)
        b.rejected.connect(self.reject)
        v.addWidget(b)
        self.refresh()

    def refresh(self) -> None:
        self.tree.clear()
        results = acc.check(self.feature.doc)
        counts = {k: sum(1 for r in results if r.status == k) for k in STATUS}
        self.summary.setText(f"<b>{counts['pass']}</b> passed · <b>{counts['warn']}</b> warnings · "
                             f"<b>{counts['fail']}</b> failed")
        for r in results:
            ic, color, label = STATUS[r.status]
            it = QTreeWidgetItem(self.tree, [r.name, label, r.detail, ""])
            it.setIcon(1, icon(ic, color))
            it.setToolTip(2, r.detail)
            if r.fix:
                btn = QPushButton("Fix…")
                btn.clicked.connect(lambda _=False, fix=r.fix: self._fix(fix))
                self.tree.setItemWidget(it, 3, btn)
        for c in range(3):
            self.tree.resizeColumnToContents(c)

    def _fix(self, fix: str) -> None:
        if self.feature.apply_fix(fix, self):
            self.refresh()


class AccessibilityFeature(Feature):
    name = "Accessibility"
    doc_actions = ("accessibility_check", "set_title", "set_language", "read_aloud", "tab_order")

    def __init__(self, win):
        super().__init__(win)
        self.tts = None

    def create_actions(self) -> None:
        A = self.act
        A("accessibility_check", "Full Check", "accessibility", self.full_check,
          tip="Check the document for accessibility problems")
        A("set_title", "Document Title", "title", lambda: self.apply_fix("title", self.win))
        A("set_language", "Language", "language", lambda: self.apply_fix("language", self.win))
        A("tab_order", "Tab Order", "form-list", lambda: self.apply_fix("tab_order", self.win),
          tip="Use document structure for tab order")
        A("read_aloud", "Read Aloud", "read-aloud", self.read_aloud, tip="Read the current page aloud")
        A("stop_reading", "Stop", "stop", self.stop_reading)

    def update_actions(self, tab) -> None:
        available = QTextToSpeech is not None
        self.a("read_aloud").setEnabled(bool(tab) and available)
        self.a("stop_reading").setEnabled(available and self.tts is not None)
        if not available:
            self.a("read_aloud").setToolTip("Text-to-speech is not available on this system")

    def full_check(self) -> None:
        ReportDialog(self, self.win).exec()

    def apply_fix(self, fix: str, parent: QWidget) -> bool:
        doc = self.doc
        if fix == "title":
            current = (doc.fitz.metadata or {}).get("title", "")
            title, ok = QInputDialog.getText(parent, "Document Title", "Title:", text=current or
                                             (doc.path.stem if doc.path else ""))
            if ok and title.strip():
                acc.set_title(doc, title.strip())
                acc.set_display_title(doc)
                return True
        elif fix == "language":
            lang, ok = QInputDialog.getText(parent, "Document Language",
                                            "Primary language (e.g. en-US, de-DE, fr-FR):", text="en-US")
            if ok and lang.strip():
                acc.set_language(doc, lang.strip())
                return True
        elif fix == "display_title":
            acc.set_display_title(doc)
            return True
        elif fix == "tab_order":
            n = acc.set_tab_order(doc)
            if n:
                self.flash(f"Tab order set on {n} page{'s' * (n != 1)}")
            else:
                QMessageBox.information(parent, "Tab Order", "Every page with form fields, links or comments "
                                        "already has a tab order.")
            return bool(n)
        elif fix == "ocr":
            self.a("ocr").trigger()
            return True
        return False

    def read_aloud(self) -> None:
        if QTextToSpeech is None or not self.view:
            return
        text = self.view.selected_text() or self.doc.fitz[self.view.current_page].get_text(flags=TEXT_FLAGS)
        if not text.strip():
            self.flash("No text on this page to read")
            return
        if self.tts is None:
            self.tts = QTextToSpeech(self.win)
        self.tts.say(" ".join(text.split()))
        self.a("stop_reading").setEnabled(True)

    def stop_reading(self) -> None:
        if self.tts is not None:
            self.tts.stop()
