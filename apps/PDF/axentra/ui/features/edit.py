"""Edit tab: edit/add text and images, page design (header/footer, watermark, Bates, background),
links, attachments and layers."""

from __future__ import annotations

import dataclasses
import re
import tempfile
from pathlib import Path

import pymupdf
from PySide6.QtCore import QMimeData, QPoint, QUrl, Qt
from PySide6.QtGui import (
    QColor, QDesktopServices, QFont, QFontDatabase, QKeyEvent, QKeySequence, QTextBlockFormat, QTextCursor,
)
from PySide6.QtWidgets import (
    QApplication, QButtonGroup, QCheckBox, QComboBox, QDialog, QDialogButtonBox, QDoubleSpinBox, QFileDialog,
    QFrame,
    QFormLayout, QGridLayout, QGroupBox, QHBoxLayout, QLabel, QLineEdit, QListWidget, QListWidgetItem,
    QMenu, QMessageBox, QPlainTextEdit, QPushButton, QRadioButton, QSpinBox, QTextEdit, QToolBar, QVBoxLayout,
    QWidget,
)

from axentra.core import editing as ed
from axentra.core import ocr
from axentra.core import stamping as st
from axentra.core.document import Operation, PdfDocument
from axentra.core.tools import app_tessdata_dir, find_tessdata
from axentra.ui.features import Feature
from axentra.ui.icons import icon
from axentra.ui.interactions import HoverPickInteraction, RectInteraction
from axentra.ui.tasks import TaskCancelled, run_task
from axentra.ui.widgets import ColorButton, OpacitySlider, PageRangeEdit

IMAGE_FILTER = "Images (*.png *.jpg *.jpeg *.bmp *.gif *.tif *.tiff *.webp)"
TOKENS = ["<<page>>", "<<pages>>", "<<date>>", "<<time>>", "<<filename>>", "<<title>>"]


def _font_combo(default: str = "helv") -> QComboBox:
    c = QComboBox()
    for label, code in ed.FONT_CHOICES.items():
        c.addItem(label, code)
    i = c.findData(default)
    c.setCurrentIndex(max(i, 0))
    return c


def _buttons(dlg: QDialog, ok_text: str = "OK") -> QDialogButtonBox:
    b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
    b.button(QDialogButtonBox.StandardButton.Ok).setText(ok_text)
    b.accepted.connect(dlg.accept)
    b.rejected.connect(dlg.reject)
    return b


# ============================================================================ dialogs
class _NoCopy:
    """Mixin for the text editors that show page text: when the document forbids copying
    (``copyable = False``) the selection never reaches the clipboard, a drag or the X11 selection,
    Copy/Cut keys do nothing, and the context menu leaves them out. Editing itself still works."""

    copyable = True

    def createMimeDataFromSelection(self) -> QMimeData:  # every route out of the widget: copy, cut, drag
        return super().createMimeDataFromSelection() if self.copyable else QMimeData()

    def _copy_key(self, e: QKeyEvent) -> bool:
        if self.copyable or not (e.matches(QKeySequence.StandardKey.Copy) or e.matches(QKeySequence.StandardKey.Cut)):
            return False
        e.accept()
        return True

    def event(self, e) -> bool:
        # Claim Copy/Cut as shortcuts too, so they reach keyPressEvent instead of the window's Copy action.
        if e.type() == e.Type.ShortcutOverride and self._copy_key(e):
            return True
        return super().event(e)

    def keyPressEvent(self, e: QKeyEvent) -> None:
        if not self._copy_key(e):
            super().keyPressEvent(e)

    def contextMenuEvent(self, e) -> None:
        self.copy_safe_menu().exec(e.globalPos())

    def copy_safe_menu(self) -> QMenu:
        m = self.createStandardContextMenu()
        if not self.copyable:
            for a in m.actions():
                if a.objectName() in ("edit-copy", "edit-cut"):
                    m.removeAction(a)
        return m


class _PageTextEdit(_NoCopy, QPlainTextEdit):
    pass


class EditTextDialog(QDialog):
    def __init__(self, block: ed.TextBlock, parent: QWidget | None = None, recognized: bool = False,
                 copyable: bool = True):
        super().__init__(parent)
        self.setWindowTitle("Edit Text")
        f = QFormLayout(self)
        if recognized:
            note = QLabel("This text was read with OCR (its font doesn't record its letters). "
                          "Check it before applying.")
            note.setWordWrap(True)
            f.addRow(note)
        self.text = _PageTextEdit(block.text)
        self.text.copyable = copyable
        self.text.setMinimumSize(460, 160)
        f.addRow(self.text)
        self.font = QComboBox()
        self.font.addItem(f"Original ({block.font.split('+')[-1]})", None)
        for label, code in ed.FONT_CHOICES.items():
            self.font.addItem(label, code)
        f.addRow("Font:", self.font)
        self.size = QDoubleSpinBox()
        self.size.setRange(4, 144)
        self.size.setValue(block.size)
        f.addRow("Size:", self.size)
        self.color = ColorButton(block.color)
        f.addRow("Colour:", self.color)
        self.align = QComboBox()
        self.align.addItems(["left", "center", "right", "justify"])
        self.align.setCurrentText(block.align)
        f.addRow("Alignment:", self.align)
        hint = QLabel("The original font is reused when it contains every character; otherwise a "
                      "similar standard font is used.")
        hint.setWordWrap(True)
        hint.setStyleSheet("color:#64748B")
        f.addRow(hint)
        f.addRow(_buttons(self, "Apply"))


_BASE14_FAMILY = {"he": "Arial", "ti": "Times New Roman", "co": "Courier New"}


def _screen_font(block: ed.TextBlock, pixel_size: float) -> QFont:
    """The closest installed font to the PDF text, for the on-screen editor."""
    name = block.font.split("+", 1)[-1]
    base = re.split(r"[-,]", name)[0]
    spaced = re.sub(r"(?<=[a-z])(?=[A-Z])", " ", base)  # "SegoeUI" -> "Segoe UI", "ArialMT" -> "Arial MT"
    installed = set(QFontDatabase.families())
    family = next((f for f in (spaced, base, re.sub(r" (PS)?MT$", "", spaced)) if f and f in installed),
                  _BASE14_FAMILY[block.base14[:2]])
    font = QFont(family)
    font.setPixelSize(max(6, round(pixel_size)))
    font.setBold(block.bold)
    font.setItalic(block.italic)
    return font


class _EditorBox(_NoCopy, QTextEdit):  # QTextEdit, not QPlainTextEdit: only it honours a fixed line pitch
    """Borderless, auto-sizing text box laid over the original text."""

    def __init__(self, owner: "InlineTextEditor", parent: QWidget):
        super().__init__(parent)
        self.owner = owner
        self.setObjectName("InlineText")
        self.setAcceptRichText(False)  # paste as plain text
        self.setFrameShape(QFrame.Shape.NoFrame)
        self.setLineWrapMode(QTextEdit.LineWrapMode.NoWrap)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.document().setDocumentMargin(0)
        self.setContentsMargins(0, 0, 0, 0)
        self.setViewportMargins(0, 0, 0, 0)

    def keyPressEvent(self, e: QKeyEvent) -> None:
        if e.key() == Qt.Key.Key_Escape:
            self.owner.close(commit=False)
        elif e.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter) and e.modifiers() & Qt.KeyboardModifier.ControlModifier:
            self.owner.close(commit=True, explicit=True)
        elif self._copy_key(e):
            self.owner.feature.flash("This document's security settings do not allow copying its text")
        else:
            super().keyPressEvent(e)

    def focusOutEvent(self, e) -> None:
        super().focusOutEvent(e)
        if e.reason() != Qt.FocusReason.PopupFocusReason:  # the context menu doesn't end editing
            self.owner.close(commit=True)

    def contextMenuEvent(self, e) -> None:
        m = self.copy_safe_menu()
        m.addSeparator()
        m.addAction("Font, Size && Colour…", self.owner.format_dialog)
        m.exec(e.globalPos())


class InlineTextEditor:
    """Click-and-type editing of page text, like a word processor: an editor sits exactly over the
    original line(s) in a matching font, the caret lands where you clicked, and clicking elsewhere
    (or Ctrl+Enter) applies the change. Esc cancels."""

    PAD = 2

    def __init__(self, feature: "EditFeature"):
        self.feature = feature
        self.box: _EditorBox | None = None
        self.view = None
        self.block: ed.TextBlock | None = None
        self._closing = False
        # Text the page just refused (it didn't fit). Until the user changes it, clicks elsewhere, focus
        # changes and scrolling don't try (and warn about) the same edit again.
        self._rejected: str | None = None

    @property
    def active(self) -> bool:
        return self.box is not None

    def open(self, view, block: ed.TextBlock, point: pymupdf.Point | None = None, text: str | None = None) -> None:
        """Start editing ``block``; ``text``, if given, is what the editor starts with (else the block's)."""
        self.close(commit=True)
        if self.box is not None:  # the previous edit didn't fit and was handed back: stay on it
            return
        self.view, self.block = view, block
        scale = view.pdf_to_viewport_rect(block.page, pymupdf.Rect(0, 0, 100, 100)).width() / 100
        box = _EditorBox(self, view.viewport())
        box.copyable = view.doc.allows(Operation.COPY)
        box.setFont(_screen_font(block, block.size * scale))
        r, g, b = (round(c * 255) for c in block.color)
        box.setStyleSheet(f"QTextEdit#InlineText {{ background: #FFFFFF; color: rgb({r},{g},{b}); "
                          f"border: 1px solid rgba(15,118,110,0.55); border-radius: 2px; padding: 0; "
                          f"selection-background-color: #B5E3DE; selection-color: rgb({r},{g},{b}); }}")
        box.setPlainText(block.text if text is None else text)
        # the PDF's own line spacing (often far wider than the font's), so each line sits on its original
        self.pitch = (block.line_pitch or block.size * ed.LINE_PITCH) * scale
        self._apply_pitch(box)
        self._blocks = box.document().blockCount()
        box.textChanged.connect(self._fit)
        self.box = box
        self._fit()
        box.show()
        box.setFocus()
        if point is not None:  # caret where the user clicked
            vp = view.pdf_to_viewport_rect(block.page, pymupdf.Rect(point, point + (1, 1))).topLeft()
            box.setTextCursor(box.cursorForPosition(box.mapFrom(view.viewport(), vp.toPoint())))
        elif text is not None:
            box.moveCursor(QTextCursor.MoveOperation.End)
        view.verticalScrollBar().valueChanged.connect(self._end_on_move)
        view.horizontalScrollBar().valueChanged.connect(self._end_on_move)
        view.zoom_changed.connect(self._end_on_move)

    def _apply_pitch(self, box: "_EditorBox") -> None:
        """Space every line ``self.pitch`` px apart. Line-distance spacing adds the gap below each line,
        so the first line stays at the top."""
        fmt = QTextBlockFormat()
        fmt.setLineHeight(self.pitch - box.fontMetrics().lineSpacing(),
                          QTextBlockFormat.LineHeightTypes.LineDistanceHeight.value)
        cur = QTextCursor(box.document())
        cur.select(QTextCursor.SelectionType.Document)
        box.blockSignals(True)  # a format change isn't an edit
        cur.mergeBlockFormat(fmt)
        box.blockSignals(False)

    def _fit(self) -> None:
        """Lay the box over the original text, growing it as the user types."""
        box, view, block = self.box, self.view, self.block
        fm = box.fontMetrics()
        rect = view.pdf_to_viewport_rect(block.page, block.rect)
        lines = box.toPlainText().split("\n") or [""]
        if box.document().blockCount() != getattr(self, "_blocks", 0):  # pasted lines lose the spacing
            self._blocks = box.document().blockCount()
            self._apply_pitch(box)
        width = max(rect.width(), max(fm.horizontalAdvance(line) for line in lines) + fm.averageCharWidth())
        height = self.pitch * (len(lines) - 1) + fm.height() + 2
        border = 1
        box.document().setDocumentMargin(0)
        box.setViewportMargins(self.PAD, 0, self.PAD, 0)
        box.setGeometry(round(rect.left()) - border - self.PAD, round(rect.top()) - border,
                        round(width) + 2 * (border + self.PAD), round(height) + 2 * border + 1)
        if block.baseline is not None and block.rotate == 0:
            # Put the editor's first baseline exactly on the PDF's: measure where Qt draws it, then shift.
            want = view.pdf_to_viewport_rect(block.page, pymupdf.Rect(0, block.baseline, 1, block.baseline + 1)).top()
            line_top = box.cursorRect(QTextCursor(box.document())).top()
            drawn = box.viewport().mapTo(view.viewport(), QPoint(0, line_top)).y() + fm.ascent()
            box.move(box.x(), box.y() + round(want - drawn))

    def _end_on_move(self, *_):
        # The editor can't follow the page, and reopening it where the text now is could put it off
        # screen with the keyboard focus: if the edit can't be applied, the text goes to the clipboard.
        self.close(commit=True, keep_on_failure=False)

    def format_dialog(self) -> None:
        """Font, size and colour for the text being edited (the classic dialog)."""
        box, block = self.box, self.block
        if box is None:
            return
        current = dataclasses.replace(block, text=box.toPlainText())
        self._detach()
        self._rejected = None
        dlg = EditTextDialog(current, self.feature.win, recognized=block.ocr,
                             copyable=self.view.doc.allows(Operation.COPY))
        while dlg.exec():  # text that doesn't fit: say so and reopen the dialog with everything as entered
            try:
                ed.replace_text_block(self.view.doc, block, dlg.text.toPlainText(), fontsize=dlg.size.value(),
                                      color=dlg.color.color, font=dlg.font.currentData(),
                                      align=dlg.align.currentText())
                return
            except ed.TextDoesNotFit as e:
                _does_not_fit(dlg, e)

    def _detach(self) -> str:
        box, view = self.box, self.view
        self.box = None
        text = box.toPlainText()
        for sig in (view.verticalScrollBar().valueChanged, view.horizontalScrollBar().valueChanged,
                    view.zoom_changed):
            try:
                sig.disconnect(self._end_on_move)
            except (RuntimeError, TypeError):
                pass
        box.hide()
        box.deleteLater()
        view.setFocus()
        return text

    def close(self, commit: bool, keep_on_failure: bool = True, explicit: bool = False) -> None:
        """End editing, applying the text if ``commit``. Text that doesn't fit leaves the page unchanged
        and goes back into the editor (or, with ``keep_on_failure`` False, when the editor is being torn
        down or the view moved, onto the clipboard, but only if the document allows copying) so nothing the
        user typed is lost. Text already
        refused is not tried again until the user changes it; ``explicit`` (the Apply key, Ctrl+Enter)
        then gets a reminder, so the key doesn't look broken, while focus-out and clicks stay quiet."""
        if self.box is None or self._closing:
            return
        rejected = commit and self.box.toPlainText() == self._rejected
        if rejected and keep_on_failure:  # already refused and unchanged: stay on it, no second warning
            if explicit:
                self.feature.flash("This text still doesn't fit. Shorten it, or use Font, Size & Colour… "
                                   "for a smaller size.")
            return
        self._closing = True
        reopen = None
        try:
            block, view = self.block, self.view
            # The editor holds the page's own text, so it may only go to the clipboard when the document
            # allows copying; otherwise the fallback would bypass the non-copyable editor.
            can_copy = view.doc.allows(Operation.COPY)
            text = self._detach()
            if rejected:  # the user was already told it doesn't fit: just say where the text went
                if can_copy:
                    QApplication.clipboard().setText(text)
                    self.feature.flash("The edit didn't fit and wasn't applied; your text was copied to the clipboard.")
                else:
                    self.feature.flash("The edit didn't fit and wasn't applied. This document doesn't allow "
                                       "copying, so your text wasn't put on the clipboard.")
            elif commit and text != block.text:
                try:
                    ed.replace_text_block(view.doc, block, text)
                except ed.TextDoesNotFit as e:
                    if keep_on_failure:
                        reopen = text
                        hint = "Your text is still in the editor."
                    elif can_copy:
                        QApplication.clipboard().setText(text)
                        hint = "The edit wasn't applied; your text was copied to the clipboard."
                    else:
                        hint = ("The edit wasn't applied. This document doesn't allow copying, so your "
                                "text wasn't put on the clipboard.")
                    _does_not_fit(self.feature.win, e, hint)
        finally:
            self._closing = False
            self._rejected = None
        if reopen is not None:
            self.open(view, block, text=reopen)
            self._rejected = reopen


def _does_not_fit(parent: QWidget, err: Exception, hint: str = "") -> None:
    QMessageBox.warning(parent, "Text Doesn't Fit", f"{err}\n\n{hint}".strip())


class AddTextDialog(QDialog):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Add Text")
        f = QFormLayout(self)
        self.text = QPlainTextEdit()
        self.text.setMinimumSize(400, 120)
        f.addRow(self.text)
        self.font = _font_combo()
        self.size = QDoubleSpinBox()
        self.size.setRange(4, 144)
        self.size.setValue(12)
        self.color = ColorButton((0, 0, 0))
        self.align = QComboBox()
        self.align.addItems(["left", "center", "right", "justify"])
        f.addRow("Font:", self.font)
        f.addRow("Size:", self.size)
        f.addRow("Colour:", self.color)
        f.addRow("Alignment:", self.align)
        f.addRow(_buttons(self, "Add"))


class HeaderFooterDialog(QDialog):
    def __init__(self, page_count: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Header & Footer")
        v = QVBoxLayout(self)
        grid = QGridLayout()
        self.edits: dict[str, QLineEdit] = {}
        for c, h in enumerate(("Left", "Center", "Right")):
            grid.addWidget(QLabel(f"<b>{h}</b>"), 0, c + 1)
        for r, vert in enumerate(("top", "bottom")):
            grid.addWidget(QLabel("Header" if vert == "top" else "Footer"), r + 1, 0)
            for c, horiz in enumerate(("left", "center", "right")):
                e = QLineEdit()
                self.edits[f"{vert}-{horiz}"] = e
                grid.addWidget(e, r + 1, c + 1)
        self.edits["bottom-center"].setText("Page <<page>> of <<pages>>")
        v.addLayout(grid)
        tok = QHBoxLayout()
        tok.addWidget(QLabel("Insert:"))
        for t in TOKENS:
            b = QPushButton(t.strip("<>"))
            b.clicked.connect(lambda _=False, t=t: self._insert(t))
            tok.addWidget(b)
        tok.addStretch(1)
        v.addLayout(tok)
        f = QFormLayout()
        self.font = _font_combo()
        self.size = QDoubleSpinBox()
        self.size.setRange(4, 72)
        self.size.setValue(10)
        self.color = ColorButton((0.2, 0.2, 0.2))
        self.mx = QDoubleSpinBox()
        self.mx.setRange(0, 200)
        self.mx.setValue(36)
        self.mx.setSuffix(" pt")
        self.my = QDoubleSpinBox()
        self.my.setRange(0, 200)
        self.my.setValue(24)
        self.my.setSuffix(" pt")
        self.start = QSpinBox()
        self.start.setRange(1, 100000)
        self.pages = PageRangeEdit(page_count)
        f.addRow("Font:", self.font)
        f.addRow("Size:", self.size)
        f.addRow("Colour:", self.color)
        f.addRow("Side margin:", self.mx)
        f.addRow("Top/bottom margin:", self.my)
        f.addRow("Start page number at:", self.start)
        f.addRow("Pages:", self.pages)
        v.addLayout(f)
        v.addWidget(_buttons(self, "Apply"))
        self._last: QLineEdit = self.edits["bottom-center"]
        for e in self.edits.values():
            e.installEventFilter(self)

    def eventFilter(self, obj, event):
        from PySide6.QtCore import QEvent
        if event.type() == QEvent.Type.FocusIn and isinstance(obj, QLineEdit):
            self._last = obj
        return False

    def _insert(self, token: str) -> None:
        self._last.insert(token)
        self._last.setFocus()

    def settings(self) -> st.HeaderFooter:
        return st.HeaderFooter(texts={k: e.text() for k, e in self.edits.items()}, font=self.font.currentData(),
                               size=self.size.value(), color=self.color.color, margin_x=self.mx.value(),
                               margin_y=self.my.value(), start_number=self.start.value(), pages=self.pages.pages())


class WatermarkDialog(QDialog):
    def __init__(self, page_count: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Watermark")
        f = QFormLayout(self)
        self.use_text = QRadioButton("Text")
        self.use_image = QRadioButton("Image")
        self.use_text.setChecked(True)
        row = QHBoxLayout()
        row.addWidget(self.use_text)
        row.addWidget(self.use_image)
        row.addStretch(1)
        f.addRow("Source:", row)
        self.text = QLineEdit("CONFIDENTIAL")
        f.addRow("Text:", self.text)
        img_row = QHBoxLayout()
        self.image = QLineEdit()
        browse = QPushButton("Browse…")
        browse.clicked.connect(self._browse)
        img_row.addWidget(self.image, 1)
        img_row.addWidget(browse)
        f.addRow("Image:", img_row)
        self.font = _font_combo("hebo")
        self.size = QDoubleSpinBox()
        self.size.setRange(6, 300)
        self.size.setValue(60)
        self.color = ColorButton((0.75, 0.1, 0.1))
        self.opacity = OpacitySlider(0.25)
        self.angle = QSpinBox()
        self.angle.setRange(-180, 180)
        self.angle.setValue(45)
        self.angle.setSuffix("°")
        self.position = QComboBox()
        self.position.addItems(["center", "top", "bottom"])
        self.scale = QSpinBox()
        self.scale.setRange(5, 100)
        self.scale.setValue(50)
        self.scale.setSuffix(" % of page width")
        self.behind = QCheckBox("Place behind page content")
        self.pages = PageRangeEdit(page_count)
        f.addRow("Font:", self.font)
        f.addRow("Size:", self.size)
        f.addRow("Colour:", self.color)
        f.addRow("Image size:", self.scale)
        f.addRow("Opacity:", self.opacity)
        f.addRow("Rotation:", self.angle)
        f.addRow("Position:", self.position)
        f.addRow(self.behind)
        f.addRow("Pages:", self.pages)
        f.addRow(_buttons(self, "Apply"))

    def _browse(self) -> None:
        p, _ = QFileDialog.getOpenFileName(self, "Watermark Image", str(Path.home()), IMAGE_FILTER)
        if p:
            self.image.setText(p)
            self.use_image.setChecked(True)

    def settings(self) -> st.Watermark:
        return st.Watermark(
            text=self.text.text(), image=self.image.text() if self.use_image.isChecked() else None,
            font=self.font.currentData(), size=self.size.value(), color=self.color.color,
            opacity=self.opacity.value, angle=self.angle.value(), position=self.position.currentText(),
            behind=self.behind.isChecked(), scale=self.scale.value() / 100, pages=self.pages.pages())


class BatesDialog(QDialog):
    def __init__(self, page_count: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Bates Numbering")
        f = QFormLayout(self)
        self.prefix = QLineEdit()
        self.suffix = QLineEdit()
        self.start = QSpinBox()
        self.start.setRange(0, 10 ** 9)
        self.start.setValue(1)
        self.digits = QSpinBox()
        self.digits.setRange(1, 15)
        self.digits.setValue(6)
        self.position = QComboBox()
        self.position.addItems(list(st.POSITIONS))
        self.position.setCurrentText("bottom-right")
        self.size = QDoubleSpinBox()
        self.size.setRange(4, 48)
        self.size.setValue(10)
        self.color = ColorButton((0, 0, 0))
        self.pages = PageRangeEdit(page_count)
        self.preview = QLabel()
        for w in (self.prefix, self.suffix):
            w.textChanged.connect(self._update)
        for w in (self.start, self.digits):
            w.valueChanged.connect(self._update)
        f.addRow("Prefix:", self.prefix)
        f.addRow("Start number:", self.start)
        f.addRow("Digits:", self.digits)
        f.addRow("Suffix:", self.suffix)
        f.addRow("Position:", self.position)
        f.addRow("Size:", self.size)
        f.addRow("Colour:", self.color)
        f.addRow("Pages:", self.pages)
        f.addRow("Preview:", self.preview)
        f.addRow(_buttons(self, "Apply"))
        self._update()

    def settings(self) -> st.Bates:
        return st.Bates(prefix=self.prefix.text(), suffix=self.suffix.text(), start=self.start.value(),
                        digits=self.digits.value(), position=self.position.currentText(), size=self.size.value(),
                        color=self.color.color, pages=self.pages.pages())

    def _update(self) -> None:
        self.preview.setText(f"<b>{st.bates_label(self.settings_preview(), self.start.value())}</b>")

    def settings_preview(self) -> st.Bates:
        return st.Bates(prefix=self.prefix.text(), suffix=self.suffix.text(), digits=self.digits.value())


class BackgroundDialog(QDialog):
    def __init__(self, page_count: int, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Background")
        f = QFormLayout(self)
        self.color = ColorButton((1.0, 0.98, 0.9))
        self.opacity = OpacitySlider(1.0)
        self.pages = PageRangeEdit(page_count)
        f.addRow("Colour:", self.color)
        f.addRow("Opacity:", self.opacity)
        f.addRow("Pages:", self.pages)
        f.addRow(_buttons(self, "Apply"))


class LinkDialog(QDialog):
    def __init__(self, page_count: int, link: dict | None = None, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Edit Link" if link else "Add Link")
        self.deleted = False
        f = QFormLayout(self)
        self.goto = QRadioButton("Go to a page in this document")
        self.web = QRadioButton("Open a web page")
        group = QButtonGroup(self)
        group.addButton(self.goto)
        group.addButton(self.web)
        self.page = QSpinBox()
        self.page.setRange(1, page_count)
        self.url = QLineEdit()
        self.url.setPlaceholderText("https://")
        if link and link.get("kind") == pymupdf.LINK_URI:
            self.web.setChecked(True)
            self.url.setText(link.get("uri", ""))
        else:
            self.goto.setChecked(True)
            if link and link.get("page", -1) >= 0:
                self.page.setValue(link["page"] + 1)
        f.addRow(self.goto)
        f.addRow("Page:", self.page)
        f.addRow(self.web)
        f.addRow("Address:", self.url)
        b = _buttons(self)
        if link:
            delete = b.addButton("Delete Link", QDialogButtonBox.ButtonRole.DestructiveRole)
            delete.clicked.connect(self._delete)
        f.addRow(b)

    def _delete(self) -> None:
        self.deleted = True
        self.accept()


# ============================================================================ panes
class AttachmentsPane(QWidget):
    def __init__(self, feature: "EditFeature"):
        super().__init__()
        self.feature = feature
        self.doc: PdfDocument | None = None
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        bar = QToolBar()
        bar.addAction(icon("attach"), "Add", feature.add_attachment)
        bar.addAction(icon("save"), "Save As…", self.save)
        bar.addAction(icon("open"), "Open", self.open)
        bar.addAction(icon("trash"), "Delete", self.delete)
        v.addWidget(bar)
        self.list = QListWidget()
        self.list.itemDoubleClicked.connect(lambda _: self.open())
        v.addWidget(self.list)

    def set_document(self, doc: PdfDocument | None) -> None:
        if self.doc is not None:
            try:
                self.doc.changed.disconnect(self.rebuild)
            except (RuntimeError, TypeError):
                pass
        self.doc = doc
        if doc:
            doc.changed.connect(self.rebuild)
        self.rebuild()

    def rebuild(self) -> None:
        self.list.clear()
        if not self.doc:
            return
        for att in ed.list_attachments(self.doc):
            it = QListWidgetItem(icon("attach"), f"{att.filename}  ({att.size:,} bytes)")
            it.setToolTip(att.description)
            it.setData(Qt.ItemDataRole.UserRole, att.name)
            self.list.addItem(it)

    def _name(self) -> str | None:
        it = self.list.currentItem()
        return it.data(Qt.ItemDataRole.UserRole) if it else None

    def save(self) -> None:
        name = self._name()
        if not name:
            return
        path, _ = QFileDialog.getSaveFileName(self, "Save Attachment", str(Path.home() / name))
        if path:
            Path(path).write_bytes(ed.get_attachment(self.doc, name))

    def open(self) -> None:
        name = self._name()
        if not name:
            return
        if QMessageBox.question(self, "Open Attachment",
                                f"Open '{name}' with its default application?\n"
                                "Only open attachments from sources you trust.") != QMessageBox.StandardButton.Yes:
            return
        tmp = Path(tempfile.mkdtemp(prefix="axentra-att-")) / Path(name).name
        tmp.write_bytes(ed.get_attachment(self.doc, name))
        QDesktopServices.openUrl(QUrl.fromLocalFile(str(tmp)))

    def delete(self) -> None:
        name = self._name()
        if name:
            ed.delete_attachment(self.doc, name)


class LayersPane(QListWidget):
    def __init__(self):
        super().__init__()
        self.doc: PdfDocument | None = None
        self.itemChanged.connect(self._toggled)

    def set_document(self, doc: PdfDocument | None) -> None:
        self.doc = doc
        self.rebuild()

    def rebuild(self) -> None:
        self.blockSignals(True)
        self.clear()
        if self.doc:
            layers = ed.list_layers(self.doc)
            for layer in layers:
                it = QListWidgetItem("    " * layer.depth + layer.name)
                it.setFlags(it.flags() | Qt.ItemFlag.ItemIsUserCheckable)
                it.setCheckState(Qt.CheckState.Checked if layer.on else Qt.CheckState.Unchecked)
                it.setData(Qt.ItemDataRole.UserRole, layer.number)
                if layer.locked:
                    it.setFlags(it.flags() & ~Qt.ItemFlag.ItemIsEnabled)
                self.addItem(it)
            if not layers:
                it = QListWidgetItem("This document has no layers")
                it.setFlags(Qt.ItemFlag.NoItemFlags)
                self.addItem(it)
        self.blockSignals(False)

    def _toggled(self, item: QListWidgetItem) -> None:
        number = item.data(Qt.ItemDataRole.UserRole)
        if self.doc is not None and number is not None:
            ed.set_layer_visible(self.doc, number, item.checkState() == Qt.CheckState.Checked)


# ============================================================================ feature
class EditFeature(Feature):
    name = "Edit"
    doc_actions = ("edit_text", "add_text", "add_image", "edit_images", "header_footer", "watermark", "bates",
                   "background", "add_link", "edit_links", "add_attachment")

    def create_actions(self) -> None:
        A = self.act
        tool = lambda name, factory: (lambda: self.win.activate_tool(name, factory))  # noqa: E731
        A("edit_text", "Edit Text", "edit-text", self._start_edit_text,
          checkable=True, tip="Click any text to edit it in place")
        A("add_text", "Add Text", "add-text", tool("add_text", lambda v: RectInteraction(
            v, self._add_text, default_size=(220, 40))), checkable=True, tip="Type new text onto the page")
        A("add_image", "Add Image", "add-image", self.add_image, checkable=True, tip="Place an image on the page")
        A("edit_images", "Edit Images", "edit-image", tool("edit_images", lambda v: HoverPickInteraction(
            v, lambda pg: [(im, im.rect) for im in ed.page_images(v.doc, pg)], self._image_menu,
            QColor(33, 107, 217), show_all=True)), checkable=True, tip="Replace, extract or delete images")
        A("header_footer", "Header & Footer", "header-footer", self.header_footer)
        A("watermark", "Watermark", "watermark", self.watermark)
        A("bates", "Bates Numbering", "bates", self.bates)
        A("background", "Background", "background", self.background)
        A("add_link", "Add Link", "link", tool("add_link", lambda v: RectInteraction(v, self._add_link)),
          checkable=True, tip="Drag a rectangle to create a link")
        A("edit_links", "Edit Links", "link", tool("edit_links", lambda v: HoverPickInteraction(
            v, lambda pg: [(i, pymupdf.Rect(lk["from"])) for i, lk in enumerate(v.page_meta(pg).links)],
            self._edit_link, show_all=True)), checkable=True, tip="Click a link to change or delete it")
        A("add_attachment", "Attach File", "attach", self.add_attachment, tip="Embed a file in the PDF")
        A("toggle_attachments_pane", "Attachments", "attach", lambda: self.win._toggle_dock(self.att_dock),
          checkable=True)
        A("toggle_layers_pane", "Layers", "layers", lambda: self.win._toggle_dock(self.layers_dock), checkable=True)

    def create_panes(self) -> None:
        self.att_pane = AttachmentsPane(self)
        self.att_dock = self.win.add_pane("Attachments", self.att_pane, "toggle_attachments_pane", visible=False)
        self.layers_pane = LayersPane()
        self.layers_dock = self.win.add_pane("Layers", self.layers_pane, "toggle_layers_pane", visible=False)

    def tab_changed(self, tab) -> None:
        if getattr(self, "_text_editor", None) is not None:
            self._text_editor.close(commit=True, keep_on_failure=False)
        self.att_pane.set_document(tab.doc if tab else None)
        self.layers_pane.set_document(tab.doc if tab else None)

    # ------------------------------------------------------------------ text
    def _no_text_on_page(self, page: int) -> None:
        self.flash(f"Page {page + 1} has no editable text; it's an image (e.g. a scan). "
                   "Use Convert → OCR to make its text editable.")

    def _installed_tessdata(self) -> str | None:
        for folder in (find_tessdata(self.win.settings.value("tools/tessdata", "") or None), app_tessdata_dir()):
            if folder and Path(folder, "eng.traineddata").exists():
                return str(folder)
        return None

    def _english_tessdata(self) -> str | None:
        """A folder with English OCR data, downloading it once (with the user's OK) if needed."""
        installed = self._installed_tessdata()
        if installed:
            return installed
        r = QMessageBox.question(
            self.win, "Edit Text",
            "This text's font doesn't record which letters it draws, so Axentra reads the text with OCR.\n\n"
            "OCR needs English language data: about 4 MB, downloaded once from the Tesseract project "
            "(github.com/tesseract-ocr/tessdata_fast).\n\nDownload it now?")
        if r != QMessageBox.StandardButton.Yes:
            return None
        try:
            run_task(self.win, "Downloading OCR language data", ocr.download_language, lang="eng")
        except TaskCancelled:
            return None
        except Exception as e:  # noqa: BLE001
            self.error("Download failed", e)
            return None
        return str(app_tessdata_dir())

    def _start_edit_text(self) -> None:
        # Refuse up front: the editor shows the page text in a copyable widget, which a document that
        # forbids changes (and perhaps copying) must not get to.
        if not self.win.permitted(Operation.MODIFY, self.doc):
            self.win.actions_["edit_text"].setChecked(False)
            return
        self.win.activate_tool("edit_text", self._edit_text_tool)

    def _edit_text_tool(self, view) -> HoverPickInteraction:
        self._pick = HoverPickInteraction(
            view, lambda pg: [(b, b.rect) for b in self._frames(view, pg)], self._edit_block,
            on_empty=self._no_text_on_page, keep_active=True, soft_hover=True,
            cursor=Qt.CursorShape.IBeamCursor,
            on_cancel=lambda: self.text_editor.close(commit=True, keep_on_failure=False))
        return self._pick

    def _frames(self, view, page: int) -> list[ed.TextBlock]:
        """Editable text on a page; text whose font can't be read back comes from OCR when available."""
        tess = self._installed_tessdata()
        if tess is None:
            return ed.text_blocks(view.doc, page)
        QApplication.setOverrideCursor(Qt.CursorShape.WaitCursor)
        try:
            return ed.text_blocks(view.doc, page, tessdata=tess)
        finally:
            QApplication.restoreOverrideCursor()

    def _edit_block(self, page: int, block: ed.TextBlock, _rect) -> None:
        view = self.view
        if view is None or not self.win.permitted(Operation.MODIFY, view.doc):
            return
        point = self._pick.last_point if getattr(self, "_pick", None) else None
        if not block.readable:  # no OCR data yet: get it, then find the same text again, now readable
            if self._english_tessdata() is None:
                return
            self._pick.invalidate()
            frames = [b for b in self._frames(view, page) if b.readable]
            hit = [b for b in frames if point is not None and b.rect.contains(point)]
            block = hit[0] if hit else min(frames, key=lambda b: abs(b.rect.y0 - block.rect.y0), default=None)
            if block is None:
                QMessageBox.information(self.win, "Edit Text", "No text could be recognized here.")
                return
        self.text_editor.open(view, block, point)

    @property
    def text_editor(self) -> "InlineTextEditor":
        if getattr(self, "_text_editor", None) is None:
            self._text_editor = InlineTextEditor(self)
        return self._text_editor

    def _add_text(self, page: int, rect: pymupdf.Rect) -> None:
        dlg = AddTextDialog(self.win)
        while dlg.exec() and dlg.text.toPlainText().strip():  # doesn't fit: say so, reopen as entered
            try:
                ed.add_text(self.doc, page, rect, dlg.text.toPlainText(), font=dlg.font.currentData(),
                            fontsize=dlg.size.value(), color=dlg.color.color, align=dlg.align.currentText())
                return
            except ed.TextDoesNotFit as e:
                _does_not_fit(dlg, e)

    # ------------------------------------------------------------------ images
    def add_image(self) -> None:
        path, _ = QFileDialog.getOpenFileName(self.win, "Add Image", str(self.win.last_dir()), IMAGE_FILTER)
        if not path:
            self.win.activate_base_tool()
            return
        try:
            pix = pymupdf.Pixmap(path)
            w = 200.0
            h = w * pix.height / max(pix.width, 1)
        except Exception as e:  # noqa: BLE001
            self.error("Add Image", e)
            self.win.activate_base_tool()
            return
        self.win.activate_tool("add_image", lambda v: RectInteraction(
            v, lambda pg, r: ed.add_image(self.doc, pg, r, path), default_size=(w, h)))
        self.flash("Click or drag on the page to place the image")

    def _image_menu(self, page: int, img: ed.PageImage, rect) -> None:
        m = QMenu(self.win)
        m.addAction(icon("edit-image"), "Replace Image…", lambda: self._replace_image(page, img))
        m.addAction(icon("export"), "Save Image As…", lambda: self._extract_image(img))
        m.addSeparator()
        m.addAction(icon("trash"), "Delete Image", lambda: ed.delete_image(self.doc, page, img.xref))
        view = self.view
        pos = view.viewport().mapToGlobal(view.pdf_to_viewport_rect(page, rect).bottomLeft().toPoint())
        m.exec(pos)

    def _replace_image(self, page: int, img: ed.PageImage) -> None:
        path, _ = QFileDialog.getOpenFileName(self.win, "Replace Image", str(self.win.last_dir()), IMAGE_FILTER)
        if path:
            ed.replace_image(self.doc, page, img.xref, path)

    def _extract_image(self, img: ed.PageImage) -> None:
        if not self.win.permitted(Operation.COPY, self.doc):
            return
        data, ext = ed.extract_image(self.doc, img.xref)
        path, _ = QFileDialog.getSaveFileName(self.win, "Save Image", str(self.win.last_dir() / f"image.{ext}"))
        if path:
            Path(path).write_bytes(data)

    # ------------------------------------------------------------------ page design
    def header_footer(self) -> None:
        dlg = HeaderFooterDialog(self.doc.page_count, self.win)
        if dlg.exec():
            st.apply_header_footer(self.doc, dlg.settings())

    def watermark(self) -> None:
        dlg = WatermarkDialog(self.doc.page_count, self.win)
        if dlg.exec():
            st.apply_watermark(self.doc, dlg.settings())

    def bates(self) -> None:
        dlg = BatesDialog(self.doc.page_count, self.win)
        if dlg.exec():
            first, last = st.apply_bates(self.doc, dlg.settings())
            self.flash(f"Bates numbers {first} – {last} applied")

    def background(self) -> None:
        dlg = BackgroundDialog(self.doc.page_count, self.win)
        if dlg.exec():
            st.apply_background(self.doc, st.Background(color=dlg.color.color, opacity=dlg.opacity.value,
                                                        pages=dlg.pages.pages()))

    # ------------------------------------------------------------------ links
    def _add_link(self, page: int, rect: pymupdf.Rect) -> None:
        dlg = LinkDialog(self.doc.page_count, parent=self.win)
        if dlg.exec():
            if dlg.web.isChecked() and dlg.url.text().strip():
                ed.add_link(self.doc, page, rect, uri=dlg.url.text().strip())
            else:
                ed.add_link(self.doc, page, rect, target_page=dlg.page.value() - 1)

    def _edit_link(self, page: int, index: int, rect: pymupdf.Rect) -> None:
        link = self.view.page_meta(page).links[index]
        dlg = LinkDialog(self.doc.page_count, link, self.win)
        if not dlg.exec():
            return
        if dlg.deleted:
            ed.delete_link(self.doc, page, rect)
        elif dlg.web.isChecked():
            ed.update_link(self.doc, page, rect, uri=dlg.url.text().strip())
        else:
            ed.update_link(self.doc, page, rect, target_page=dlg.page.value() - 1)

    # ------------------------------------------------------------------ attachments
    def add_attachment(self) -> None:
        if not self.doc:
            return
        paths, _ = QFileDialog.getOpenFileNames(self.win, "Attach Files", str(self.win.last_dir()))
        for p in paths:
            ed.add_attachment(self.doc, p)
        if paths:
            self.att_dock.show()
            self.att_dock.raise_()
