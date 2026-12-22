"""Preferences dialog (stored in QSettings)."""

from __future__ import annotations

from PySide6.QtCore import QSettings, QSize, Qt
from PySide6.QtGui import QIcon
from PySide6.QtWidgets import (
    QButtonGroup, QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout, QHBoxLayout, QLabel,
    QLineEdit, QPushButton, QSpinBox, QTabWidget, QToolButton, QVBoxLayout, QWidget,
)

from axentra import windows_integration as wi

from axentra.core.annotations import default_author
from axentra.core.tools import find_ghostscript, find_soffice, find_tessdata

DEFAULTS = {
    "author": "", "appearance": "system", "ribbon": "compact", "retain_tools": False, "default_zoom": "width", "default_layout": "continuous",
    "autosave_minutes": 5, "tools/soffice": "", "tools/gs": "", "tools/tessdata": "",
    "ask_default_pdf": True,
}


def get(settings: QSettings, key: str):
    default = DEFAULTS[key]
    value = settings.value(key, default)
    if isinstance(default, bool):
        return value in (True, "true", "1", 1)
    if isinstance(default, int):
        try:
            return int(value)
        except (TypeError, ValueError):
            return default
    return value or default


class PreferencesDialog(QDialog):
    def __init__(self, settings: QSettings, parent: QWidget | None = None):
        super().__init__(parent)
        self.settings = settings
        self.setWindowTitle("Preferences")
        self.resize(560, 0)
        v = QVBoxLayout(self)
        tabs = QTabWidget()
        general = QWidget()
        f = QFormLayout(general)
        self.author = QLineEdit(get(settings, "author") or default_author())
        f.addRow("Author name for comments:", self.author)
        self.appearance = QComboBox()
        for label, key in (("Follow Windows", "system"), ("Light", "light"), ("Dark", "dark")):
            self.appearance.addItem(label, key)
        self.appearance.setCurrentIndex(max(self.appearance.findData(get(settings, "appearance")), 0))
        f.addRow("Theme:", self.appearance)
        self.ribbon = QComboBox()
        for label, key in (("Compact (two rows)", "compact"), ("Classic (large buttons)", "classic")):
            self.ribbon.addItem(label, key)
        self.ribbon.setCurrentIndex(max(self.ribbon.findData(get(settings, "ribbon")), 0))
        f.addRow("Ribbon:", self.ribbon)
        self.retain = QCheckBox("Keep tools selected after use")
        self.retain.setChecked(get(settings, "retain_tools"))
        f.addRow(self.retain)
        self.zoom = QComboBox()
        for label, key in (("Fit width", "width"), ("Fit page", "page"), ("Actual size", "100")):
            self.zoom.addItem(label, key)
        self.zoom.setCurrentIndex(max(self.zoom.findData(get(settings, "default_zoom")), 0))
        f.addRow("Default zoom:", self.zoom)
        self.layout = QComboBox()
        for label, key in (("Single page", "single"), ("Continuous", "continuous"), ("Facing", "facing"),
                           ("Continuous facing", "continuous-facing")):
            self.layout.addItem(label, key)
        self.layout.setCurrentIndex(max(self.layout.findData(get(settings, "default_layout")), 0))
        f.addRow("Default page layout:", self.layout)
        self.autosave = QSpinBox()
        self.autosave.setRange(0, 60)
        self.autosave.setSpecialValueText("Off")
        self.autosave.setSuffix(" min")
        self.autosave.setValue(get(settings, "autosave_minutes"))
        f.addRow("Auto-recovery interval:", self.autosave)
        tabs.addTab(general, "General")

        tools = QWidget()
        t = QFormLayout(tools)
        self.soffice = self._path_row(t, "LibreOffice (soffice):", "tools/soffice", find_soffice(None))
        self.gs = self._path_row(t, "Ghostscript:", "tools/gs", find_ghostscript(None))
        self.tess = self._path_row(t, "OCR language data folder:", "tools/tessdata", find_tessdata(None), folder=True)
        tabs.addTab(tools, "External Tools")
        self.file_icon: QButtonGroup | None = None
        if wi.supported():
            tabs.addTab(self._windows_tab(), "Windows")
        v.addWidget(tabs)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        b.accepted.connect(self._save)
        b.rejected.connect(self.reject)
        v.addWidget(b)

    def _windows_tab(self) -> QWidget:
        """How PDF files look in File Explorer, and the default PDF app."""
        from axentra.ui.icons import app_icon
        w = QWidget()
        v = QVBoxLayout(w)
        v.addWidget(QLabel("<b>PDF file icon</b><br>How PDF files look in File Explorer and on the desktop "
                           "(the app keeps its own icon)."))
        row = QHBoxLayout()
        self.file_icon = QButtonGroup(self)
        current = wi.current_file_icon()
        for style, label in (("flat", "Flat"), ("glossy", "Glossy"), ("app", "App icon")):
            path = wi.file_icon(style) if style != "app" else None
            if style != "app" and not path:
                continue
            b = QToolButton()
            b.setObjectName(f"fileIcon_{style}")
            b.setIcon(QIcon(path) if path else app_icon())
            b.setIconSize(QSize(72, 72))
            b.setText(label)
            b.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextUnderIcon)
            b.setCheckable(True)
            b.setChecked(style == current)
            b.setMinimumSize(110, 112)
            self.file_icon.addButton(b)
            b.setProperty("style", style)
            row.addWidget(b)
        row.addStretch(1)
        v.addLayout(row)
        default = QPushButton("Make Axentra PDF the Default PDF App…")
        default.clicked.connect(lambda: self.parent() and hasattr(self.parent(), "make_default_pdf_app")
                                and self.parent().make_default_pdf_app())
        v.addSpacing(12)
        v.addWidget(default, 0, Qt.AlignmentFlag.AlignLeft)
        v.addStretch(1)
        return w

    def _path_row(self, form: QFormLayout, label: str, key: str, detected: str | None,
                  folder: bool = False) -> QLineEdit:
        row = QHBoxLayout()
        edit = QLineEdit(get(self.settings, key))
        edit.setPlaceholderText(f"auto-detected: {detected}" if detected else "not found")
        b = QPushButton("…")

        def browse():
            p = QFileDialog.getExistingDirectory(self, label) if folder else QFileDialog.getOpenFileName(self, label)[0]
            if p:
                edit.setText(p)
        b.clicked.connect(browse)
        row.addWidget(edit, 1)
        row.addWidget(b)
        form.addRow(label, row)
        return edit

    def _save(self) -> None:
        s = self.settings
        s.setValue("author", self.author.text().strip())
        s.setValue("appearance", self.appearance.currentData())
        s.setValue("ribbon", self.ribbon.currentData())
        s.setValue("retain_tools", self.retain.isChecked())
        s.setValue("default_zoom", self.zoom.currentData())
        s.setValue("default_layout", self.layout.currentData())
        s.setValue("autosave_minutes", self.autosave.value())
        s.setValue("tools/soffice", self.soffice.text().strip())
        s.setValue("tools/gs", self.gs.text().strip())
        s.setValue("tools/tessdata", self.tess.text().strip())
        chosen = self.file_icon.checkedButton() if self.file_icon else None
        if chosen is not None and chosen.property("style") != wi.current_file_icon():
            wi.set_file_icon(chosen.property("style"))
        self.accept()
