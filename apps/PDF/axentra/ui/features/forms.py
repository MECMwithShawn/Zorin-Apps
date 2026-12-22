"""Forms tab: fill in place, create & edit fields, import/export data, reset, flatten."""

from __future__ import annotations

from pathlib import Path

import pymupdf
from PySide6.QtCore import QEvent, QObject, Qt
from PySide6.QtGui import QColor, QGuiApplication, QKeyEvent
from PySide6.QtWidgets import (
    QCheckBox, QDialog, QDialogButtonBox, QDoubleSpinBox, QFileDialog, QFormLayout, QLabel, QLineEdit,
    QMenu, QMessageBox, QPlainTextEdit, QWidget,
)

from axentra.core import forms as fm
from axentra.ui.features import Feature
from axentra.ui.interactions import HoverPickInteraction, RectInteraction

DEFAULT_SIZES = {"text": (180, 22), "checkbox": (14, 14), "radio": (14, 14), "combo": (160, 22),
                 "list": (160, 60), "button": (90, 24), "signature": (200, 50)}


class FieldDialog(QDialog):
    def __init__(self, info: fm.FieldInfo, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle(f"{fm.NAME_PREFIX[info.kind]} Properties")
        self.deleted = False
        f = QFormLayout(self)
        self.name = QLineEdit(info.name)
        self.tooltip = QLineEdit(info.tooltip)
        self.required = QCheckBox("Required")
        self.required.setChecked(info.required)
        self.readonly = QCheckBox("Read only")
        self.readonly.setChecked(info.readonly)
        self.multiline = QCheckBox("Multi-line")
        self.multiline.setChecked(info.multiline)
        self.fontsize = QDoubleSpinBox()
        self.fontsize.setRange(0, 72)
        self.fontsize.setSpecialValueText("Auto")
        self.fontsize.setValue(info.fontsize)
        self.choices = QPlainTextEdit("\n".join(info.choices))
        self.choices.setMaximumHeight(110)
        f.addRow("Name:", self.name)
        f.addRow("Tooltip:", self.tooltip)
        f.addRow(self.required)
        f.addRow(self.readonly)
        if info.kind == "text":
            f.addRow(self.multiline)
        if info.kind in ("text", "combo", "list"):
            f.addRow("Font size:", self.fontsize)
        if info.kind in ("combo", "list"):
            f.addRow("Choices (one per line):", self.choices)
        b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        delete = b.addButton("Delete Field", QDialogButtonBox.ButtonRole.DestructiveRole)
        delete.clicked.connect(self._delete)
        b.accepted.connect(self.accept)
        b.rejected.connect(self.reject)
        f.addRow(b)
        self.kind = info.kind

    def _delete(self) -> None:
        self.deleted = True
        self.accept()


class _EditorFilter(QObject):
    """Commit inline text edits on Enter / focus-out; cancel on Escape."""

    def __init__(self, filler: "FormFiller"):
        super().__init__()
        self.filler = filler

    def eventFilter(self, obj, event) -> bool:
        if event.type() == QEvent.Type.KeyPress:
            ke: QKeyEvent = event
            if ke.key() == Qt.Key.Key_Escape:
                self.filler.close_editor(commit=False)
                return True
            if ke.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter) and (
                    isinstance(obj, QLineEdit) or ke.modifiers() & Qt.KeyboardModifier.ControlModifier):
                self.filler.close_editor(commit=True)
                return True
            if ke.key() == Qt.Key.Key_Tab:
                self.filler.close_editor(commit=True, advance=True)
                return True
        elif event.type() == QEvent.Type.FocusOut:
            self.filler.close_editor(commit=True)
        return False


class FormFiller:
    """In-place editing of form fields on a PageView."""

    def __init__(self, feature: "FormsFeature"):
        self.feature = feature
        self.editor: QWidget | None = None
        self.target: tuple[object, int, int] | None = None  # (view, page, xref)
        self.filter = _EditorFilter(self)

    def activate(self, view, page: int, xref: int) -> None:
        doc = view.doc
        info = fm.field_at(doc, page, xref)
        if info.readonly:
            return
        if info.kind == "checkbox":
            fm.set_field_value(doc, page, xref, info.value in (None, "", "Off", False))
        elif info.kind == "radio":
            fm.set_field_value(doc, page, xref, True)
        elif info.kind in ("combo", "list"):
            m = QMenu(view)
            for choice in info.choices:
                act = m.addAction(choice, lambda c=choice: fm.set_field_value(doc, page, xref, c))
                act.setCheckable(True)
                act.setChecked(choice == info.value or (isinstance(info.value, list) and choice in info.value))
            r = view.pdf_to_viewport_rect(page, info.rect)
            m.exec(view.viewport().mapToGlobal(r.bottomLeft().toPoint()))
        elif info.kind == "signature":
            self.feature.win.sign_field(info.name)
        elif info.kind == "text":
            self.open_editor(view, page, info)

    def open_editor(self, view, page: int, info: fm.FieldInfo) -> None:
        self.close_editor(commit=True)
        r = view.pdf_to_viewport_rect(page, info.rect).toRect()
        ed: QWidget = QPlainTextEdit(view.viewport()) if info.multiline else QLineEdit(view.viewport())
        if isinstance(ed, QLineEdit):
            ed.setText("" if info.value is None else str(info.value))
            ed.selectAll()
        else:
            ed.setPlainText("" if info.value is None else str(info.value))
        ed.setGeometry(r.adjusted(-1, -1, 1, 1))
        ed.setStyleSheet("border: 2px solid #1E6FB8; background: #F0F7FF;")
        f = ed.font()
        f.setPointSizeF(max(8.0, (info.fontsize or min(info.rect.height * 0.6, 14)) * view.zoom))
        ed.setFont(f)
        ed.installEventFilter(self.filter)
        ed.show()
        ed.setFocus()
        self.editor = ed
        self.target = (view, page, info.xref)
        view.verticalScrollBar().valueChanged.connect(self._scrolled)

    def _scrolled(self, *_):
        self.close_editor(commit=True)

    def close_editor(self, commit: bool, advance: bool = False) -> None:
        ed, target = self.editor, self.target
        if ed is None or target is None:
            return
        self.editor = self.target = None
        view, page, xref = target
        try:
            view.verticalScrollBar().valueChanged.disconnect(self._scrolled)
        except (RuntimeError, TypeError):
            pass
        value = ed.text() if isinstance(ed, QLineEdit) else ed.toPlainText()
        ed.removeEventFilter(self.filter)
        ed.hide()
        ed.deleteLater()
        if commit:
            current = fm.field_at(view.doc, page, xref).value
            if (current or "") != value:
                fm.set_field_value(view.doc, page, xref, value)
        view.setFocus()
        if advance:
            self._advance(view, page, xref)

    def _advance(self, view, page: int, xref: int) -> None:
        fields = [f for f in fm.list_fields(view.doc) if f.kind == "text" and not f.readonly]
        for i, f in enumerate(fields):
            if f.page == page and f.xref == xref and i + 1 < len(fields):
                nxt = fields[i + 1]
                view.reveal(nxt.page, nxt.rect)
                self.open_editor(view, nxt.page, nxt)
                return


class FormsFeature(Feature):
    name = "Forms"
    doc_actions = ("highlight_fields", "reset_form", "check_required", "field_text", "field_checkbox",
                   "field_radio", "field_combo", "field_list", "field_button", "field_signature", "edit_fields",
                   "import_form", "export_form", "flatten_form")

    def __init__(self, win):
        super().__init__(win)
        self._last_radio: dict[int, str] = {}  # id(doc) -> group the next radio button joins

    def create_actions(self) -> None:
        A = self.act
        A("highlight_fields", "Highlight Fields", "fields", self.toggle_highlight, checkable=True,
          tip="Show where the form fields are")
        A("reset_form", "Reset Form", "reset", self.reset)
        A("check_required", "Check Required", "check", self.check_required, tip="List required fields still empty")
        for kind, label, ic in (("text", "Text Field", "form-text"), ("checkbox", "Check Box", "form-check"),
                                ("radio", "Radio Button", "form-radio"), ("combo", "Combo Box", "form-combo"),
                                ("list", "List Box", "form-list"), ("button", "Button", "form-button"),
                                ("signature", "Signature Field", "form-signature")):
            A(f"field_{kind}", label, ic,
              (lambda k=kind: self.win.activate_tool(f"field_{k}", lambda v: RectInteraction(
                  v, lambda pg, r: self._create(k, pg, r), default_size=DEFAULT_SIZES[k],
                  color=QColor(33, 107, 217)))),
              checkable=True, tip=("Draw a radio button; it joins the last group (Shift+drag starts a new group)"
                                   if kind == "radio" else f"Draw a {label.lower()}"))
        A("edit_fields", "Edit Fields", "fields", lambda: self.win.activate_tool("edit_fields", lambda v: HoverPickInteraction(
            v, lambda pg: [(x, r) for x, r, _ in v.page_meta(pg).widgets], self._edit_field, QColor(33, 107, 217),
            show_all=True)), checkable=True, tip="Click a field to change its properties")
        A("import_form", "Import Data", "import", self.import_data, tip="Fill the form from JSON, XFDF or FDF")
        A("export_form", "Export Data", "export", self.export_data, tip="Save form data as JSON or XFDF")
        A("flatten_form", "Flatten Form", "flatten", self.flatten, tip="Turn fields into fixed page content")
        self.filler = FormFiller(self)

    def tab_added(self, tab) -> None:
        tab.view.widget_clicked.connect(lambda page, xref, v=tab.view: self.filler.activate(v, page, xref))
        tab.view.highlight_fields = self.a("highlight_fields").isChecked() or tab.doc.fitz.is_form_pdf

    def tab_changed(self, tab) -> None:
        self.filler.close_editor(commit=True)
        if tab:
            self.a("highlight_fields").setChecked(tab.view.highlight_fields)

    def toggle_highlight(self) -> None:
        v = self.view
        if v:
            v.highlight_fields = self.a("highlight_fields").isChecked()
            v.viewport().update()

    def _create(self, kind: str, page: int, rect: pymupdf.Rect) -> None:
        choices = None
        if kind in ("combo", "list"):
            choices = ["Option 1", "Option 2", "Option 3"]
        name = None
        if kind == "radio":
            name = self._radio_group(self.doc)
        xref = fm.create_field(self.doc, page, rect, kind, name=name, choices=choices)
        if kind == "radio":
            self._last_radio[id(self.doc)] = fm.field_at(self.doc, page, xref).name
        v = self.view
        v.highlight_fields = True
        self.a("highlight_fields").setChecked(True)
        if kind in ("combo", "list"):
            self._edit_field(page, xref, rect)

    def _radio_group(self, doc) -> str:
        """Consecutive radio buttons join one group, as in Acrobat/Nitro; Shift starts a new one."""
        last = self._last_radio.get(id(doc))
        new = QGuiApplication.keyboardModifiers() & Qt.KeyboardModifier.ShiftModifier
        if last and not new and any(f.kind == "radio" and f.name == last for f in fm.list_fields(doc)):
            return last
        return fm.unique_name(doc, "radio")

    def _edit_field(self, page: int, xref: int, _rect) -> None:
        info = fm.field_at(self.doc, page, xref)
        dlg = FieldDialog(info, self.win)
        if not dlg.exec():
            return
        if dlg.deleted:
            fm.delete_field(self.doc, page, xref)
            return
        choices = [c.strip() for c in dlg.choices.toPlainText().splitlines() if c.strip()] \
            if dlg.kind in ("combo", "list") else None
        fm.update_field(self.doc, page, xref, name=dlg.name.text().strip() or None, tooltip=dlg.tooltip.text(),
                        choices=choices, required=dlg.required.isChecked(), readonly=dlg.readonly.isChecked(),
                        multiline=dlg.multiline.isChecked() if dlg.kind == "text" else None,
                        fontsize=dlg.fontsize.value() if dlg.kind in ("text", "combo", "list") else None)

    def reset(self) -> None:
        if QMessageBox.question(self.win, "Reset Form", "Clear every form field?") == QMessageBox.StandardButton.Yes:
            fm.reset_form(self.doc)

    def check_required(self) -> None:
        missing = fm.validate_required(self.doc)
        if missing:
            QMessageBox.information(self.win, "Required Fields",
                                    "These required fields are empty:\n\n• " + "\n• ".join(missing))
        else:
            QMessageBox.information(self.win, "Required Fields", "All required fields are filled in.")

    def import_data(self) -> None:
        path, _ = QFileDialog.getOpenFileName(self.win, "Import Form Data", str(self.win.last_dir()),
                                              "Form data (*.json *.xfdf *.fdf *.xml);;All files (*)")
        if not path:
            return
        try:
            values = fm.parse_data(Path(path).read_text(encoding="utf-8", errors="replace"))
        except Exception as e:  # noqa: BLE001
            self.error("Import Form Data", e)
            return
        n = fm.import_values(self.doc, values)
        self.flash(f"Filled {n} field(s) from {Path(path).name}")

    def export_data(self) -> None:
        doc = self.doc
        stem = doc.path.stem if doc.path else "form"
        path, flt = QFileDialog.getSaveFileName(self.win, "Export Form Data", str(self.win.last_dir() / f"{stem}.json"),
                                                "JSON (*.json);;XFDF (*.xfdf)")
        if not path:
            return
        text = fm.to_xfdf(doc) if path.lower().endswith(".xfdf") or "XFDF" in flt else fm.to_json(doc)
        Path(path).write_text(text, encoding="utf-8")
        self.flash(f"Exported form data to {Path(path).name}")

    def flatten(self) -> None:
        if QMessageBox.question(self.win, "Flatten Form",
                                "Replace all form fields with their current appearance?\n"
                                "The form can no longer be filled in (you can still Undo).") == \
                QMessageBox.StandardButton.Yes:
            fm.flatten_forms(self.doc)
