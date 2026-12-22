"""Dialogs: document properties, page-range prompts, split, insert blank pages."""

from __future__ import annotations

from pathlib import Path

import pymupdf
from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QComboBox, QDialog, QDialogButtonBox, QFormLayout, QHeaderView, QLabel, QLineEdit,
    QPlainTextEdit, QSpinBox, QTableWidget, QTableWidgetItem, QTabWidget, QVBoxLayout, QWidget,
)

from axentra.core.document import PdfDocument
from axentra.core.pages import format_page_range, parse_page_range


def _human_size(n: int) -> str:
    for unit in ("bytes", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n:.0f} {unit}" if unit == "bytes" else f"{n:.2f} {unit}"
        n /= 1024
    return str(n)


class PropertiesDialog(QDialog):
    """Summary (editable metadata), description, security and fonts."""

    FIELDS = [("title", "Title"), ("author", "Author"), ("subject", "Subject"),
              ("keywords", "Keywords"), ("creator", "Creator"), ("producer", "Producer")]

    def __init__(self, doc: PdfDocument, parent: QWidget | None = None):
        super().__init__(parent)
        self.doc = doc
        self.setWindowTitle(f"{doc.display_name} - Properties")
        self.resize(560, 480)
        tabs = QTabWidget(self)
        meta = doc.fitz.metadata or {}

        summary = QWidget()
        form = QFormLayout(summary)
        self.edits: dict[str, QLineEdit] = {}
        for key, label in self.FIELDS:
            e = QLineEdit(meta.get(key, "") or "")
            self.edits[key] = e
            form.addRow(label + ":", e)
        tabs.addTab(summary, "Summary")

        info = QWidget()
        f2 = QFormLayout(info)
        f = doc.fitz
        w, h = doc.page_size(0) if doc.page_count else (0, 0)
        size = doc.path.stat().st_size if doc.path and doc.path.exists() else len(doc.to_bytes())
        rows = [
            ("File", str(doc.path) if doc.path else "(not saved)"),
            ("File size", _human_size(size)),
            ("Pages", str(doc.page_count)),
            ("Page size", f"{w / 72 * 25.4:.0f} × {h / 72 * 25.4:.0f} mm  ({w:.0f} × {h:.0f} pt)"),
            ("PDF version", meta.get("format", "")),
            ("Created", self._date(meta.get("creationDate", ""))),
            ("Modified", self._date(meta.get("modDate", ""))),
            ("Tagged PDF", "Yes" if f.xref_get_key(f.pdf_catalog(), "MarkInfo")[0] != "null" else "No"),
            ("Form fields", "Yes" if f.is_form_pdf else "No"),
            ("Repaired", "Yes" if f.is_repaired else "No"),
        ]
        for label, value in rows:
            lab = QLabel(value)
            lab.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            f2.addRow(label + ":", lab)
        tabs.addTab(info, "Description")

        sec = QWidget()
        f3 = QFormLayout(sec)
        # As opened: a protected document is edited as a decrypted copy (PdfDocument), whose own
        # permissions and encryption entry say nothing about the file's.
        perms = doc.file_permissions
        enc = doc.encryption_method or "None"
        f3.addRow("Security method:", QLabel("Password security" if f.is_encrypted or doc.is_encrypted else "No security"))
        f3.addRow("Encryption:", QLabel(enc))
        checks = [
            ("Printing", pymupdf.PDF_PERM_PRINT), ("High-quality printing", pymupdf.PDF_PERM_PRINT_HQ),
            ("Changing the document", pymupdf.PDF_PERM_MODIFY), ("Copying content", pymupdf.PDF_PERM_COPY),
            ("Commenting", pymupdf.PDF_PERM_ANNOTATE), ("Filling form fields", pymupdf.PDF_PERM_FORM),
            ("Content accessibility", pymupdf.PDF_PERM_ACCESSIBILITY),
            ("Document assembly", pymupdf.PDF_PERM_ASSEMBLE),
        ]
        for label, bit in checks:
            f3.addRow(label + ":", QLabel("Allowed" if perms & bit else "Not allowed"))
        tabs.addTab(sec, "Security")

        fonts = QTableWidget(0, 4)
        fonts.setHorizontalHeaderLabels(["Font", "Type", "Encoding", "Embedded"])
        fonts.horizontalHeader().setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        seen = set()
        for pno in range(min(doc.page_count, 500)):
            for xref, ext, ftype, basefont, name, encoding, *_ in f.get_page_fonts(pno):
                key = (basefont, ftype)
                if key in seen:
                    continue
                seen.add(key)
                r = fonts.rowCount()
                fonts.insertRow(r)
                clean = basefont.split("+", 1)[-1] if "+" in basefont else basefont
                embedded = "Embedded subset" if "+" in basefont else ("Embedded" if ext and ext != "n/a" else "No")
                for c, v in enumerate([clean, ftype, encoding, embedded]):
                    fonts.setItem(r, c, QTableWidgetItem(v))
        tabs.addTab(fonts, "Fonts")

        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        v = QVBoxLayout(self)
        v.addWidget(tabs)
        v.addWidget(buttons)

    @staticmethod
    def _date(s: str) -> str:
        # PDF date: D:YYYYMMDDHHmmSS
        s = s[2:] if s.startswith("D:") else s
        if len(s) >= 8 and s[:8].isdigit():
            out = f"{s[0:4]}-{s[4:6]}-{s[6:8]}"
            if len(s) >= 12 and s[8:12].isdigit():
                out += f" {s[8:10]}:{s[10:12]}"
            return out
        return s

    def changed_metadata(self) -> dict[str, str]:
        meta = self.doc.fitz.metadata or {}
        return {k: e.text() for k, e in self.edits.items() if (meta.get(k) or "") != e.text()}


class PageRangeDialog(QDialog):
    """Prompt for a page range (with an optional extra option combo)."""

    def __init__(self, title: str, prompt: str, page_count: int, default: list[int],
                 parent: QWidget | None = None, options: list[str] | None = None,
                 option_label: str = ""):
        super().__init__(parent)
        self.setWindowTitle(title)
        self.page_count = page_count
        form = QFormLayout(self)
        form.addRow(QLabel(prompt))
        self.range_edit = QLineEdit(format_page_range(default))
        self.range_edit.setPlaceholderText("e.g. 1-3, 5, 8-  (all, odd, even)")
        form.addRow(f"Pages (1-{page_count}):", self.range_edit)
        self.option = None
        if options:
            self.option = QComboBox()
            self.option.addItems(options)
            form.addRow(option_label, self.option)
        self.error = QLabel("")
        self.error.setStyleSheet("color: #B91C1C")
        form.addRow(self.error)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self._validate)
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)
        self.pages: list[int] = []

    def _validate(self) -> None:
        try:
            self.pages = parse_page_range(self.range_edit.text(), self.page_count)
        except ValueError as e:
            self.error.setText(str(e))
            return
        self.accept()


class SplitDialog(QDialog):
    def __init__(self, page_count: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Split Document")
        form = QFormLayout(self)
        self.every = QSpinBox()
        self.every.setRange(1, max(page_count, 1))
        self.every.setValue(1)
        form.addRow("Pages per file:", self.every)
        self.info = QLabel()
        form.addRow(self.info)
        self.every.valueChanged.connect(lambda v: self.info.setText(f"Creates {-(-page_count // v)} file(s)"))
        self.every.valueChanged.emit(1)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)


class InsertBlankDialog(QDialog):
    SIZES = ["Same as current page", "A4", "Letter", "Legal", "A3", "A5"]

    def __init__(self, page_count: int, current: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Insert Blank Pages")
        form = QFormLayout(self)
        self.count = QSpinBox()
        self.count.setRange(1, 999)
        form.addRow("Number of pages:", self.count)
        self.size = QComboBox()
        self.size.addItems(self.SIZES)
        form.addRow("Page size:", self.size)
        self.orientation = QComboBox()
        self.orientation.addItems(["Portrait", "Landscape"])
        form.addRow("Orientation:", self.orientation)
        self.where = QComboBox()
        self.where.addItems([f"After current page ({current + 1})", f"Before current page ({current + 1})",
                             "At end of document", "At start of document"])
        form.addRow("Location:", self.where)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)
        self._current, self._count = current, page_count

    def position(self) -> int:
        return [self._current + 1, self._current, self._count, 0][self.where.currentIndex()]

    def page_size(self, current_size: tuple[float, float]) -> tuple[float, float]:
        name = self.size.currentText()
        if name.startswith("Same"):
            w, h = current_size
        else:
            w, h = pymupdf.paper_size(name.lower())
        portrait = self.orientation.currentIndex() == 0
        return (min(w, h), max(w, h)) if portrait else (max(w, h), min(w, h))


class InsertPositionDialog(QDialog):
    def __init__(self, source: Path, page_count: int, current: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Insert Pages")
        form = QFormLayout(self)
        form.addRow("From file:", QLabel(source.name))
        self.where = QComboBox()
        self.where.addItems([f"After current page ({current + 1})", f"Before current page ({current + 1})",
                             "At end of document", "At start of document"])
        form.addRow("Location:", self.where)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        form.addRow(buttons)
        self._current, self._count = current, page_count

    def position(self) -> int:
        return [self._current + 1, self._current, self._count, 0][self.where.currentIndex()]


class AboutDialog(QDialog):
    def __init__(self, parent: QWidget | None = None):
        from axentra import APP_NAME, __version__
        super().__init__(parent)
        self.setWindowTitle(f"About {APP_NAME}")
        v = QVBoxLayout(self)
        text = QPlainTextEdit(self)
        text.setReadOnly(True)
        text.setPlainText(
            f"{APP_NAME} {__version__}\n\n"
            "A desktop PDF editor for Linux and Windows.\n\n"
            f"PDF engine: MuPDF {pymupdf.VersionFitz} via PyMuPDF {pymupdf.VersionBind} (AGPL-3.0)\n"
            "UI toolkit: Qt for Python (PySide6, LGPL-3.0)\n\n"
            f"{APP_NAME} is free software, licensed under the GNU Affero General Public License v3 or later."
        )
        v.addWidget(text)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Close)
        b.rejected.connect(self.reject)
        v.addWidget(b)
        self.resize(460, 260)
