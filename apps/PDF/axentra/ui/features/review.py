"""Review tab: comments, markup, drawing, stamps, comment management and document compare."""

from __future__ import annotations

from pathlib import Path

import pymupdf
from PySide6.QtCore import Qt
from PySide6.QtGui import QColor, QIcon, QPixmap
from PySide6.QtWidgets import (
    QCheckBox, QComboBox, QDialog, QDialogButtonBox, QDoubleSpinBox, QFileDialog, QFormLayout,
    QHBoxLayout, QInputDialog, QLabel, QLineEdit, QMenu, QMessageBox, QPlainTextEdit, QPushButton,
    QRadioButton, QToolBar, QTreeWidget, QTreeWidgetItem, QVBoxLayout, QWidget,
)

from axentra.core import annotations as an
from axentra.core import compare as cmp
from axentra.core.document import Operation, PdfDocument
from axentra.ui.features import Feature
from axentra.ui.icons import icon
from axentra.ui.interactions import (
    HoverPickInteraction, InkInteraction, LineInteraction, PointInteraction, RectInteraction,
    TextMarkupInteraction,
)
from axentra.ui.tasks import TaskCancelled, run_task
from axentra.ui.widgets import ColorButton, NoneableColor, OpacitySlider, to_qcolor

TEXT_TYPES = {pymupdf.PDF_ANNOT_TEXT, pymupdf.PDF_ANNOT_FREE_TEXT}
NO_WIDTH = {pymupdf.PDF_ANNOT_HIGHLIGHT, pymupdf.PDF_ANNOT_TEXT, pymupdf.PDF_ANNOT_STAMP,
            pymupdf.PDF_ANNOT_UNDERLINE, pymupdf.PDF_ANNOT_STRIKE_OUT, pymupdf.PDF_ANNOT_SQUIGGLY}
HAS_FILL = {pymupdf.PDF_ANNOT_SQUARE, pymupdf.PDF_ANNOT_CIRCLE, pymupdf.PDF_ANNOT_FREE_TEXT}


# ============================================================================ dialogs
class TextEntryDialog(QDialog):
    def __init__(self, title: str, text: str = "", parent: QWidget | None = None, extra: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle(title)
        v = QVBoxLayout(self)
        self.edit = QPlainTextEdit(text)
        self.edit.setMinimumSize(360, 140)
        v.addWidget(self.edit)
        if extra is not None:
            v.addWidget(extra)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        b.accepted.connect(self.accept)
        b.rejected.connect(self.reject)
        v.addWidget(b)
        self.edit.setFocus()

    @property
    def text(self) -> str:
        return self.edit.toPlainText()


class TextBoxStyle(QWidget):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        f = QFormLayout(self)
        f.setContentsMargins(0, 0, 0, 0)
        self.size = QDoubleSpinBox()
        self.size.setRange(4, 144)
        self.size.setValue(12)
        self.text_color = ColorButton((0, 0, 0))
        self.fill = NoneableColor((1.0, 1.0, 0.85))
        self.border = NoneableColor((0.3, 0.3, 0.3))
        f.addRow("Font size:", self.size)
        f.addRow("Text colour:", self.text_color)
        f.addRow("Fill:", self.fill)
        f.addRow("Border:", self.border)


class AnnotationDialog(QDialog):
    def __init__(self, doc: PdfDocument, page: int, xref: int, parent: QWidget | None = None):
        super().__init__(parent)
        p = doc.fitz[page]
        a = p.load_annot(xref)
        self.atype = a.type[0]
        self.setWindowTitle(f"{a.type[1]} Properties")
        props = an.read_props(doc, page, xref)
        f = QFormLayout(self)
        self.author = QLineEdit(props.author or "")
        self.subject = QLineEdit(props.subject or "")
        self.contents = QPlainTextEdit(props.contents or "")
        self.contents.setMinimumHeight(90)
        self.stroke = ColorButton(props.stroke or (0, 0, 0))
        self.fill = NoneableColor(props.fill)
        self.opacity = OpacitySlider(props.opacity or 1.0)
        self.width = QDoubleSpinBox()
        self.width.setRange(0, 20)
        self.width.setSingleStep(0.5)
        self.width.setValue(props.width or 1.0)
        f.addRow("Author:", self.author)
        f.addRow("Subject:", self.subject)
        f.addRow("Comment:", self.contents)
        f.addRow("Colour:", self.stroke)
        if self.atype in HAS_FILL:
            f.addRow("Fill:", self.fill)
        f.addRow("Opacity:", self.opacity)
        if self.atype not in NO_WIDTH:
            f.addRow("Line width:", self.width)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        b.accepted.connect(self.accept)
        b.rejected.connect(self.reject)
        f.addRow(b)

    def props(self) -> an.AnnotProps:
        return an.AnnotProps(
            stroke=self.stroke.color, fill=self.fill.color if self.atype in HAS_FILL else None,
            opacity=self.opacity.value, width=self.width.value() if self.atype not in NO_WIDTH else None,
            author=self.author.text(), subject=self.subject.text(), contents=self.contents.toPlainText())


class CompareDialog(QDialog):
    def __init__(self, current: Path | None, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Compare Documents")
        f = QFormLayout(self)
        self.old = QLineEdit()
        self.new = QLineEdit(str(current) if current else "")
        for label, edit in (("Old document:", self.old), ("New document:", self.new)):
            row = QHBoxLayout()
            row.addWidget(edit, 1)
            b = QPushButton("Browse…")
            b.clicked.connect(lambda _=False, e=edit: self._browse(e))
            row.addWidget(b)
            f.addRow(label, row)
        self.text_mode = QRadioButton("Text comparison — marks inserted, changed and deleted text")
        self.visual_mode = QRadioButton("Visual comparison — highlights pixel differences")
        self.text_mode.setChecked(True)
        f.addRow(self.text_mode)
        f.addRow(self.visual_mode)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        b.button(QDialogButtonBox.StandardButton.Ok).setText("Compare")
        b.accepted.connect(self._ok)
        b.rejected.connect(self.reject)
        f.addRow(b)
        self.resize(560, 0)

    def _browse(self, edit: QLineEdit) -> None:
        path, _ = QFileDialog.getOpenFileName(self, "Choose PDF", edit.text() or str(Path.home()), "PDF files (*.pdf)")
        if path:
            edit.setText(path)

    def _ok(self) -> None:
        if not Path(self.old.text()).is_file() or not Path(self.new.text()).is_file():
            QMessageBox.warning(self, "Compare", "Choose two existing PDF files.")
            return
        self.accept()


# ============================================================================ comments pane
class CommentsPane(QWidget):
    def __init__(self, feature: "ReviewFeature"):
        super().__init__()
        self.feature = feature
        self.doc: PdfDocument | None = None
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        v.setSpacing(0)
        bar = QToolBar()
        bar.setIconSize(bar.iconSize() * 0.8)
        self.reply_act = bar.addAction(icon("comments"), "Reply", self.reply)
        self.edit_act = bar.addAction(icon("info"), "Properties", self.edit)
        self.delete_act = bar.addAction(icon("trash"), "Delete", self.delete)
        bar.addSeparator()
        self.filter = QComboBox()
        self.filter.addItems(["All comments", "Notes & text", "Markup", "Drawings & stamps"])
        self.filter.currentIndexChanged.connect(self.rebuild)
        bar.addWidget(self.filter)
        v.addWidget(bar)
        self.tree = QTreeWidget()
        self.tree.setHeaderLabels(["Comment", "Author", "Date"])
        self.tree.setColumnWidth(0, 220)
        self.tree.setRootIsDecorated(True)
        self.tree.itemClicked.connect(self._go)
        self.tree.itemDoubleClicked.connect(lambda it, _c: self.edit())
        v.addWidget(self.tree)

    def set_document(self, doc: PdfDocument | None) -> None:
        if self.doc is not None:
            try:
                self.doc.changed.disconnect(self.rebuild)
            except (RuntimeError, TypeError):
                pass
        self.doc = doc
        if doc is not None:
            doc.changed.connect(self.rebuild)
        self.rebuild()

    def _matches(self, c: an.Comment) -> bool:
        f = self.filter.currentIndex()
        t = c.type_name
        if f == 1:
            return t in ("Text", "FreeText")
        if f == 2:
            return t in ("Highlight", "Underline", "StrikeOut", "Squiggly")
        if f == 3:
            return t in ("Square", "Circle", "Line", "Ink", "Polygon", "PolyLine", "Stamp")
        return True

    def rebuild(self) -> None:
        self.tree.clear()
        if self.doc is None:
            return
        comments = an.list_comments(self.doc)
        items: dict[int, QTreeWidgetItem] = {}
        pages: dict[int, QTreeWidgetItem] = {}
        for c in comments:
            if c.irt or not self._matches(c):
                continue
            page_item = pages.get(c.page)
            if page_item is None:
                page_item = QTreeWidgetItem([f"Page {self.doc.page_label(c.page)}"])
                page_item.setFirstColumnSpanned(True)
                f = page_item.font(0)
                f.setBold(True)
                page_item.setFont(0, f)
                self.tree.addTopLevelItem(page_item)
                pages[c.page] = page_item
            items[c.xref] = self._item(c, page_item)
        for c in comments:
            if c.irt and c.irt in items:
                self._item(c, items[c.irt])
        self.tree.expandAll()

    def _item(self, c: an.Comment, parent: QTreeWidgetItem) -> QTreeWidgetItem:
        label = c.subject or c.type_name
        text = c.contents.replace("\n", " ").strip()
        it = QTreeWidgetItem([f"{label}: {text}" if text else label, c.author,
                              c.date.strftime("%Y-%m-%d %H:%M") if c.date else ""])
        it.setToolTip(0, c.contents or label)
        it.setData(0, Qt.ItemDataRole.UserRole, (c.page, c.xref))
        if c.color:
            pm = QPixmap(10, 10)
            pm.fill(to_qcolor(c.color))
            it.setIcon(0, QIcon(pm))
        parent.addChild(it)
        return it

    def _current(self) -> tuple[int, int] | None:
        it = self.tree.currentItem()
        return it.data(0, Qt.ItemDataRole.UserRole) if it else None

    def _go(self, item: QTreeWidgetItem) -> None:
        data = item.data(0, Qt.ItemDataRole.UserRole)
        view = self.feature.view
        if not data or view is None:
            return
        page, xref = data
        p = self.doc.fitz[page]
        a = p.load_annot(xref)
        if a.flags & pymupdf.PDF_ANNOT_IS_HIDDEN and a.irt_xref:
            xref = a.irt_xref
            a = p.load_annot(xref)
        view.reveal(page, a.rect)
        view.select_annotation(page, xref)

    def reply(self) -> None:
        cur = self._current()
        if cur:
            self.feature.reply(*cur)

    def edit(self) -> None:
        cur = self._current()
        if cur:
            self.feature.edit_annotation(*cur)

    def delete(self) -> None:
        cur = self._current()
        if cur:
            self.feature.delete_annotation(*cur)


# ============================================================================ feature
class ReviewFeature(Feature):
    name = "Review"
    doc_actions = ("highlight", "underline", "strikeout", "squiggly", "note", "textbox", "rectangle",
                   "ellipse", "line", "arrow", "pencil", "stamp", "eraser", "summarize_comments",
                   "flatten_comments", "delete_all_comments", "compare")

    def create_actions(self) -> None:
        A = self.act
        tool = lambda name, factory: (lambda: self.win.activate_tool(name, factory))  # noqa: E731
        A("highlight", "Highlight", "highlight",
          tool("highlight", lambda v: TextMarkupInteraction(v, lambda p, r: self._markup("highlight", p, r))),
          checkable=True, tip="Highlight text (drag across text, or drag an area)")
        A("underline", "Underline", "underline",
          tool("underline", lambda v: TextMarkupInteraction(v, lambda p, r: self._markup("underline", p, r),
                                                            QColor(33, 107, 217))), checkable=True)
        A("strikeout", "Strikeout", "strikeout",
          tool("strikeout", lambda v: TextMarkupInteraction(v, lambda p, r: self._markup("strikeout", p, r),
                                                            QColor(220, 38, 38))), checkable=True)
        A("squiggly", "Squiggly", "squiggly",
          tool("squiggly", lambda v: TextMarkupInteraction(v, lambda p, r: self._markup("squiggly", p, r),
                                                           QColor(25, 150, 75))), checkable=True)
        A("note", "Note", "note", tool("note", lambda v: PointInteraction(v, self._add_note)),
          checkable=True, tip="Add a sticky note")
        A("textbox", "Text Box", "textbox",
          tool("textbox", lambda v: RectInteraction(v, self._add_textbox, default_size=(200, 40))),
          checkable=True, tip="Add a text box comment")
        A("rectangle", "Rectangle", "rectangle",
          tool("rectangle", lambda v: RectInteraction(v, lambda p, r: self._shape("rectangle", p, r))), checkable=True)
        A("ellipse", "Oval", "ellipse",
          tool("ellipse", lambda v: RectInteraction(v, lambda p, r: self._shape("ellipse", p, r), ellipse=True)),
          checkable=True)
        A("line", "Line", "line", tool("line", lambda v: LineInteraction(v, lambda p, a, b: self._line(p, a, b, False))),
          checkable=True, tip="Draw a line (Shift snaps to 45°)")
        A("arrow", "Arrow", "arrow",
          tool("arrow", lambda v: LineInteraction(v, lambda p, a, b: self._line(p, a, b, True))), checkable=True)
        A("pencil", "Pencil", "pencil", tool("pencil", lambda v: InkInteraction(v, self._ink)), checkable=True,
          tip="Freehand drawing")
        self._stamp = pymupdf.STAMP_Approved
        A("stamp", "Stamp", "stamp", tool("stamp", lambda v: RectInteraction(v, self._place_stamp,
                                                                          default_size=(160, 45))),
          checkable=True, tip="Place a stamp (choose the stamp from the arrow menu)")
        A("eraser", "Eraser", "eraser", tool("eraser", lambda v: HoverPickInteraction(
            v, lambda pg: [(x, r) for x, r, _ in v.page_meta(pg).annots], self._erase, QColor(220, 38, 38))),
          checkable=True, tip="Click a comment to delete it")
        A("toggle_comments_pane", "Comments", "comments", lambda: self.win._toggle_dock(self.dock),
          checkable=True, tip="Show/hide the comments list")
        A("summarize_comments", "Summarize", "summarize", self.summarize, tip="Create a PDF summary of all comments")
        A("flatten_comments", "Flatten", "flatten", self.flatten, tip="Make comments part of the page content")
        A("delete_all_comments", "Delete All", "trash", self.delete_all, tip="Delete every comment")
        A("compare", "Compare", "compare", self.compare, tip="Compare two versions of a document")

    def _stamp_menu(self) -> QMenu:
        m = QMenu(self.win)
        for name, value in an.STAMPS:
            m.addAction(name, lambda v=value, n=name: self._choose_stamp(v, n))
        return m

    def _choose_stamp(self, value: int, name: str) -> None:
        self._stamp = value
        self.a("stamp").setToolTip(f"Place stamp: {name}")
        self.a("stamp").trigger()

    def create_panes(self) -> None:
        self.pane = CommentsPane(self)
        self.dock = self.win.add_pane("Comments", self.pane, "toggle_comments_pane", visible=False)

    def tab_added(self, tab) -> None:
        v = tab.view
        v.annotation_activated.connect(self.edit_annotation)
        v.annotation_moved.connect(self._moved)
        v.annotation_delete_requested.connect(self.delete_annotation)

    def tab_changed(self, tab) -> None:
        self.pane.set_document(tab.doc if tab else None)

    def context_menu(self, menu: QMenu, view, hit) -> None:
        sel = view.selected_annotation
        if sel:
            page, xref = sel
            menu.addSeparator()
            menu.addAction(icon("info"), "Comment Properties…", lambda: self.edit_annotation(page, xref))
            menu.addAction(icon("comments"), "Reply…", lambda: self.reply(page, xref))
            menu.addAction(icon("trash"), "Delete Comment", lambda: self.delete_annotation(page, xref))
        elif hit is not None:
            menu.addSeparator()
            menu.addAction(icon("note"), "Add Note Here", lambda: self._add_note(hit.index, hit.point))
            sel_text = view.selection
            if sel_text:
                menu.addAction(icon("highlight"), "Highlight Selection",
                               lambda: self._markup("highlight", sel_text.page, list(sel_text.rects)))

    # ------------------------------------------------------------------ creation callbacks
    def _markup(self, kind: str, page: int, rects) -> None:
        an.add_text_markup(self.doc, page, kind, rects, author=self.author)

    def _add_note(self, page: int, point: pymupdf.Point) -> None:
        dlg = TextEntryDialog("Add Note", parent=self.win)
        if dlg.exec() and dlg.text.strip():
            an.add_note(self.doc, page, point, dlg.text, author=self.author)

    def _add_textbox(self, page: int, rect: pymupdf.Rect) -> None:
        style = TextBoxStyle()
        dlg = TextEntryDialog("Add Text Box", parent=self.win, extra=style)
        if dlg.exec() and dlg.text.strip():
            border = style.border.color
            an.add_textbox(self.doc, page, rect, dlg.text, fontsize=style.size.value(),
                           text_color=style.text_color.color, fill_color=style.fill.color,
                           border_color=border, border_width=1 if border else 0, author=self.author)

    def _shape(self, kind: str, page: int, rect: pymupdf.Rect) -> None:
        an.add_shape(self.doc, page, kind, rect, author=self.author)

    def _line(self, page: int, a: pymupdf.Point, b: pymupdf.Point, arrow: bool) -> None:
        an.add_line(self.doc, page, a, b, arrow=arrow, author=self.author)

    def _ink(self, page: int, strokes) -> None:
        an.add_ink(self.doc, page, strokes, author=self.author)

    def _place_stamp(self, page: int, rect: pymupdf.Rect) -> None:
        an.add_stamp(self.doc, page, rect, self._stamp, author=self.author)

    def _erase(self, page: int, xref, _rect) -> None:
        an.delete_annot(self.doc, page, xref)

    # ------------------------------------------------------------------ editing
    def edit_annotation(self, page: int, xref: int) -> None:
        doc = self.doc
        if doc is None:
            return
        dlg = AnnotationDialog(doc, page, xref, self.win)
        if dlg.exec():
            an.update_annot(doc, page, xref, dlg.props())

    def reply(self, page: int, xref: int) -> None:
        text, ok = QInputDialog.getMultiLineText(self.win, "Reply", "Your reply:")
        if ok and text.strip():
            an.add_reply(self.doc, page, xref, text, author=self.author)
            self.dock.show()

    def delete_annotation(self, page: int, xref: int) -> None:
        an.delete_annot(self.doc, page, xref)

    def _moved(self, page: int, xref: int, dx: float, dy: float) -> None:
        try:
            new = an.move_annot(self.doc, page, xref, dx, dy)
        except ValueError as e:
            self.flash(str(e))
            return
        if self.view:
            self.view.select_annotation(page, new)

    # ------------------------------------------------------------------ manage
    def summarize(self) -> None:
        doc = self.doc
        if not self.win.permitted(Operation.COPY, doc):
            return
        data = an.summarize_comments(doc)
        new = PdfDocument(data=data)
        new.mark_modified()
        self.win.add_document(new, title=f"Comments - {doc.display_name}")

    def flatten(self) -> None:
        if QMessageBox.question(self.win, "Flatten Comments",
                                "Make all comments a permanent part of the page content?\n"
                                "They can no longer be edited (you can still Undo).") == QMessageBox.StandardButton.Yes:
            an.flatten_annotations(self.doc)

    def delete_all(self) -> None:
        doc = self.doc
        comments = [c for c in an.list_comments(doc) if not c.irt]
        if not comments:
            self.flash("No comments to delete")
            return
        if QMessageBox.question(self.win, "Delete All Comments",
                                f"Delete all {len(comments)} comments?") != QMessageBox.StandardButton.Yes:
            return
        with doc.edit("Delete all comments", Operation.ANNOTATE) as d:
            for page in d:
                for a in list(page.annots()):
                    if a.type[0] not in an.NON_COMMENT_TYPES:
                        page.delete_annot(a)

    def compare(self) -> None:
        doc = self.doc
        dlg = CompareDialog(doc.path if doc and doc.path else None, self.win)
        if not dlg.exec():
            return
        old_p, new_p = Path(dlg.old.text()), Path(dlg.new.text())
        # Both reports are new, unprotected PDFs: protected inputs need their passwords and copy permission.
        old = self.win.read_source(old_p, "Compare")
        new = None if old is None else self.win.read_source(new_p, "Compare")
        if new is None:
            return
        try:
            if dlg.text_mode.isChecked():
                def work():
                    result = cmp.compare_text(old, new)
                    return cmp.build_report(new, result, old_p.name, new_p.name), result
                data, result = run_task(self.win, "Comparing documents", work)
                msg = (f"{result.count('inserted')} inserted, {result.count('changed')} changed, "
                       f"{result.count('deleted')} deleted")
            else:
                data, fractions = run_task(self.win, "Comparing pages", cmp.visual_compare, old=old, new=new)
                changed = sum(1 for f in fractions if f > 0.0005)
                msg = f"{changed} of {len(fractions)} page(s) differ visually"
        except TaskCancelled:
            return
        out = PdfDocument(data=data)
        out.mark_modified()
        self.win.add_document(out, title=f"Comparison - {new_p.stem}.pdf")
        self.flash(f"Comparison complete: {msg}")
