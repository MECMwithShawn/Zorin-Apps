import pymupdf
import pytest
from PySide6.QtCore import QPoint, QPointF, Qt
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QDialog, QMessageBox

from axentra.core import annotations as an
from axentra.core import forms as fm
from axentra.ui.page_view import Tool


def _vp(view, page, x, y) -> QPoint:
    return view.pdf_to_viewport_point(page, pymupdf.Point(x, y)).toPoint()


def _drag(view, a: QPoint, b: QPoint):
    vp = view.viewport()
    QTest.mousePress(vp, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, a)
    for i in range(1, 6):
        QTest.mouseMove(vp, a + (b - a) * i / 5)
    QTest.mouseRelease(vp, Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, b)


@pytest.fixture
def opened(win, sample_pdf, qtbot):
    tab = win.open_path(sample_pdf)
    qtbot.waitUntil(lambda: tab.view._rects != [])
    tab.view.set_zoom(1.0)
    tab.view.go_to_page(0)
    return tab


def test_ribbon_has_all_tabs(win):
    titles = [win.ribbon.tabs.tabText(i) for i in range(win.ribbon.tabs.count())]
    assert titles == ["Home", "Convert", "Review", "Page Layout", "Forms", "Share",
                      "Erase", "Protect", "Accessibility", "View", "Help"]


def test_highlight_and_shape_tools_with_mouse(win, opened):
    view, doc = opened.view, opened.doc
    win.actions_["highlight"].trigger()
    assert win.actions_["highlight"].isChecked() and view.interaction is not None
    words = doc.fitz[0].search_for("Hello World")[0]
    _drag(view, _vp(view, 0, words.x0 + 1, words.y0 + 5), _vp(view, 0, words.x1 - 1, words.y0 + 5))
    comments = an.list_comments(doc)
    assert [c.type_name for c in comments] == ["Highlight"]
    assert view.interaction is None and win.actions_["tool_hand"].isChecked()  # tool released
    win.actions_["rectangle"].trigger()
    _drag(view, _vp(view, 0, 100, 300), _vp(view, 0, 250, 400))
    rect_annot = next(c for c in an.list_comments(doc) if c.type_name == "Square")
    assert rect_annot.rect.width > 140
    # select it with the hand tool, drag to move, then delete with the keyboard
    center = _vp(view, 0, 175, 302)
    _drag(view, center, center + QPoint(40, 40))
    moved = next(c for c in an.list_comments(doc) if c.type_name == "Square")
    assert moved.rect.x0 > rect_annot.rect.x0 + 10
    assert view.selected_annotation is not None
    QTest.keyClick(view, Qt.Key.Key_Delete)
    assert not [c for c in an.list_comments(doc) if c.type_name == "Square"]


def test_note_textbox_and_comments_pane(win, opened, monkeypatch):
    from axentra.ui.features import review
    monkeypatch.setattr(review.TextEntryDialog, "exec", lambda self: (self.edit.setPlainText("A note"), 1)[1])
    view, doc = opened.view, opened.doc
    win.actions_["note"].trigger()
    pos = _vp(view, 0, 400, 200)
    QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, pos)
    win.actions_["textbox"].trigger()
    _drag(view, _vp(view, 0, 300, 500), _vp(view, 0, 500, 560))
    types = sorted(c.type_name for c in an.list_comments(doc))
    assert types == ["FreeText", "Text"]
    pane = win._feature("Review").pane
    assert pane.tree.topLevelItemCount() == 1  # one page group
    assert pane.tree.topLevelItem(0).childCount() == 2


def test_form_fill_in_place(win, opened, qtbot):
    doc, view = opened.doc, opened.view
    x = fm.create_field(doc, 0, pymupdf.Rect(72, 200, 300, 222), "text")
    c = fm.create_field(doc, 0, pymupdf.Rect(72, 240, 90, 258), "checkbox")
    QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, _vp(view, 0, 80, 249))
    assert fm.field_at(doc, 0, c).value not in ("Off", False, None, "")
    QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, _vp(view, 0, 150, 210))
    filler = win._feature("Forms").filler
    assert filler.editor is not None
    QTest.keyClicks(filler.editor, "Jane Doe")
    QTest.keyClick(filler.editor, Qt.Key.Key_Return)
    assert fm.field_at(doc, 0, x).value == "Jane Doe"


def test_radio_buttons_placed_in_a_row_form_a_group(win, opened):
    doc, view = opened.doc, opened.view
    forms = win._feature("Forms")
    forms._create("radio", 0, pymupdf.Rect(72, 300, 86, 314))
    forms._create("radio", 0, pymupdf.Rect(72, 330, 86, 344))
    radios = [f for f in fm.list_fields(doc) if f.kind == "radio"]
    assert len(radios) == 2 and len({f.name for f in radios}) == 1
    for y in (307, 337):
        QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, _vp(view, 0, 79, y))
    on = [f.rect.y0 for f in fm.list_fields(doc) if f.kind == "radio" and f.value not in ("Off", False, None, "")]
    assert on == [330]


def test_bookmarks_editing(win, opened):
    bm = win.bookmarks
    assert bm.tree.topLevelItemCount() == 1
    opened.view.go_to_page(2)
    bm.add_bookmark()
    toc = opened.doc.fitz.get_toc()
    assert [t[1] for t in toc][-1] == "Page 3"
    assert bm.tree.currentItem().text(0) == "Page 3"
    bm._shift(-1)
    assert opened.doc.fitz.get_toc()[-1][:2] == [1, "Page 3"]
    assert bm.tree.currentItem().text(0) == "Page 3"
    bm._move(-1)
    assert [t[1] for t in opened.doc.fitz.get_toc()] == ["Page 3", "Start", "Second"]
    bm.delete()
    assert len(opened.doc.fitz.get_toc()) == 2


def test_password_security_roundtrip(win, opened, tmp_path, monkeypatch):
    from axentra.core.document import PasswordRequired, PdfDocument, SecuritySettings
    opened.doc.set_security(SecuritySettings(user_password="open", owner_password="owner",
                                             permissions=pymupdf.PDF_PERM_PRINT))
    out = tmp_path / "secured.pdf"
    opened.doc.save(out)
    with pytest.raises(PasswordRequired):
        PdfDocument(out)
    restricted = PdfDocument(out, password="open")
    assert restricted.restricted
    from axentra.core.document import EditNotPermitted
    with pytest.raises(EditNotPermitted):
        with restricted.edit("x"):
            pass
    assert restricted.unlock("owner") and not restricted.restricted


def test_task_runner_and_recovery(win, opened, tmp_path):
    from axentra.ui.tasks import run_task

    def work(n, progress=None):
        for i in range(n):
            progress(i, n)
        return n * 2
    assert run_task(win, "Working", work, n=5) == 10
    with pytest.raises(ZeroDivisionError):
        run_task(win, "Failing", lambda: 1 / 0)
    from axentra.core import pages
    pages.rotate_pages(opened.doc, [0], 90)
    win._autosave()
    stored = win.recovery.pending()
    assert len(stored) == 1 and stored[0].name == "sample.pdf"
    win.save()
    assert win.recovery.pending() == []


def test_redaction_tool_and_apply(win, opened, monkeypatch):
    doc, view = opened.doc, opened.view
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: QMessageBox.StandardButton.Yes)
    win.actions_["mark_redact_area"].trigger()
    r = doc.fitz[0].search_for("Hello World")[0]
    _drag(view, _vp(view, 0, r.x0 - 2, r.y0 - 2), _vp(view, 0, r.x1 + 2, r.y1 + 2))
    from axentra.core import redaction as rd
    assert len(rd.pending(doc)) == 1
    win._feature("Protect").apply_redactions()
    assert "Hello World" not in doc.fitz[0].get_text()


def test_every_action_has_tooltip_and_icon(win):
    missing = [n for n, a in win.actions_.items() if not a.toolTip() or (a.icon().isNull() and n not in (
        "select_all", "find_next", "find_prev"))]
    assert missing == []


@pytest.mark.skipif(not __import__("axentra.core.tools", fromlist=["x"]).find_tessdata(), reason="no OCR data")
def test_ocr_through_the_ui(win, tmp_path, monkeypatch, qtbot):
    from axentra.ui.features import convert as conv_ui
    src = pymupdf.open()
    page = src.new_page()
    page.insert_text((72, 120), "Quarterly invoice 4711 for Axentra", fontsize=20)
    scan = pymupdf.open()
    scan.new_page(width=page.rect.width, height=page.rect.height).insert_image(
        page.rect, pixmap=page.get_pixmap(dpi=200))
    path = tmp_path / "scan.pdf"
    scan.save(path)
    tab = win.open_path(path)
    assert tab.doc.fitz[0].get_text().strip() == ""
    monkeypatch.setattr(conv_ui.OcrDialog, "exec", lambda self: 1)
    win.actions_["ocr"].trigger()
    assert "invoice" in tab.doc.fitz[0].get_text().lower()
    assert tab.doc.undo_label == "OCR" and tab.doc.modified
    win.show_find()
    win.find_bar.edit.setText("4711")
    win.find_bar.run_search()
    assert win.find_bar.status.text() == "1 of 1"
    tab.doc.undo()
    assert tab.doc.fitz[0].get_text().strip() == ""


def test_edit_text_explains_image_only_page(win, tmp_path, qtbot):
    import pymupdf
    from PySide6.QtCore import QPointF

    d = pymupdf.open()
    pg = d.new_page()
    pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 60, 80), False)
    pix.clear_with(200)
    pg.insert_image(pg.rect, pixmap=pix)  # a "scan": the page is one image, no text
    d.save(tmp_path / "scan.pdf")
    win.open_path(tmp_path / "scan.pdf")
    view = win.tabs.currentWidget().view
    win.actions_["edit_text"].trigger()
    pos = view.pdf_to_viewport_rect(0, pymupdf.Rect(100, 100, 120, 120)).center()
    QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, pos.toPoint())
    assert "no editable text" in win.status_msg.text()


def test_edit_text_inline_like_a_word_processor(win, opened, qtbot):
    from axentra.core import editing as ed

    doc, view = opened.doc, opened.view
    feature = win._feature("Edit")
    win.actions_["edit_text"].trigger()
    block = ed.text_blocks(doc, 0)[0]
    first_word = block.text.split()[0]
    click = view.pdf_to_viewport_rect(0, block.rect).center().toPoint()
    QTest.mouseMove(view.viewport(), click)
    QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, click)
    box = feature.text_editor.box
    assert box is not None and box.toPlainText() == block.text and box.textCursor().position() > 0  # caret at click
    box.moveCursor(box.textCursor().MoveOperation.End)
    QTest.keyClicks(box, " edited")
    QTest.keyClick(box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)  # apply
    assert feature.text_editor.box is None
    assert block.text.split("\n")[-1] + " edited" in doc.fitz[0].get_text()
    assert win.actions_["edit_text"].isChecked()  # still editing: click the next bit of text

    # Esc cancels
    block = next(b for b in ed.text_blocks(doc, 0) if first_word in b.text)
    click = view.pdf_to_viewport_rect(0, block.rect).center().toPoint()
    QTest.mouseMove(view.viewport(), click)
    QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, click)
    QTest.keyClicks(feature.text_editor.box, "XYZ")
    QTest.keyClick(feature.text_editor.box, Qt.Key.Key_Escape)
    assert feature.text_editor.box is None and "XYZ" not in doc.fitz[0].get_text()


def test_view_keeps_scroll_position_after_an_edit(win, opened):
    from axentra.core import editing as ed

    doc, view = opened.doc, opened.view
    view.go_to_page(1)
    vs = view.verticalScrollBar()
    vs.setValue(vs.value() + 40)  # somewhere mid-document, not at a page top
    before = vs.value()
    block = ed.text_blocks(doc, 1)[0]
    ed.replace_text_block(doc, block, block.text + " edited")
    assert vs.value() == before


def test_edit_text_that_does_not_fit_stays_in_the_editor(win, opened, monkeypatch):
    from PySide6.QtWidgets import QApplication

    from axentra.core import editing as ed

    doc, view = opened.doc, opened.view
    warnings = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    feature = win._feature("Edit")
    win.actions_["edit_text"].trigger()
    block = ed.text_blocks(doc, 0)[0]
    original = doc.fitz[0].get_text()
    too_long = "\n".join(f"overflowing line {i}" for i in range(400))  # more lines than the page holds at 4pt

    feature.text_editor.open(view, block)
    feature.text_editor.box.setPlainText(too_long)
    QTest.keyClick(feature.text_editor.box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)
    assert warnings and "doesn't fit" in warnings[-1]
    box = feature.text_editor.box
    assert box is not None and box.toPlainText() == too_long  # what was typed is still there
    assert doc.fitz[0].get_text() == original and doc.undo_label is None

    # leaving the tool can't keep the editor open: the text goes to the clipboard instead (and as the
    # user already knows it doesn't fit, that's said in the status bar, not in a second warning)
    feature.text_editor.close(commit=True, keep_on_failure=False)
    assert feature.text_editor.box is None and QApplication.clipboard().text() == too_long
    assert doc.fitz[0].get_text() == original and len(warnings) == 1 and "clipboard" in win.status_msg.text()

    # text that was never refused gets the full warning when the editor is torn down
    feature.text_editor.open(view, block)
    feature.text_editor.box.setPlainText(too_long + "!")
    feature.text_editor.close(commit=True, keep_on_failure=False)
    assert len(warnings) == 2 and "clipboard" in warnings[-1] and QApplication.clipboard().text() == too_long + "!"


def _overflowing_editor(win, opened, monkeypatch):
    """Edit Text open on page 1's first line with more lines than the page holds; warnings recorded."""
    from axentra.core import editing as ed

    warnings = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    feature = win._feature("Edit")
    win.actions_["edit_text"].trigger()
    feature.text_editor.open(opened.view, ed.text_blocks(opened.doc, 0)[0])
    too_long = "\n".join(f"overflowing line {i}" for i in range(400))  # more than the page holds at 4pt
    feature.text_editor.box.setPlainText(too_long)
    return feature, warnings, too_long


def test_scrolling_after_an_overflow_warns_once_and_keeps_the_text(win, opened, monkeypatch):
    from PySide6.QtWidgets import QApplication

    doc, view = opened.doc, opened.view
    original = doc.fitz[0].get_text()
    feature, warnings, too_long = _overflowing_editor(win, opened, monkeypatch)
    QTest.keyClick(feature.text_editor.box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)
    assert len(warnings) == 1 and feature.text_editor.box.toPlainText() == too_long

    vs = view.verticalScrollBar()
    for _ in range(5):  # the editor can't follow the page: one notice, text on the clipboard, editor gone
        vs.setValue(vs.value() + 20)
    assert len(warnings) == 1 and feature.text_editor.box is None
    assert QApplication.clipboard().text() == too_long and "clipboard" in win.status_msg.text()
    assert doc.fitz[0].get_text() == original and doc.undo_label is None


def test_scrolling_with_overflowing_text_never_reopens_off_screen(win, opened, monkeypatch):
    from PySide6.QtWidgets import QApplication

    view = opened.view
    feature, warnings, too_long = _overflowing_editor(win, opened, monkeypatch)
    vs = view.verticalScrollBar()
    for step in (30, 30, 3000):
        vs.setValue(vs.value() + step)
    assert len(warnings) == 1 and "clipboard" in warnings[0]
    assert feature.text_editor.box is None and QApplication.clipboard().text() == too_long


def test_clicking_other_text_after_an_overflow_warns_once(win, opened, monkeypatch):
    from axentra.core import editing as ed

    doc, view = opened.doc, opened.view
    feature, warnings, too_long = _overflowing_editor(win, opened, monkeypatch)
    feature.text_editor.box.setFocus()
    other = ed.text_blocks(doc, 0)[1]
    click = view.pdf_to_viewport_rect(0, other.rect).center().toPoint()
    for _ in range(2):  # clicking away (focus-out, then the pick) and again: one warning, editor kept
        QTest.mouseMove(view.viewport(), click)
        QTest.mouseClick(view.viewport(), Qt.MouseButton.LeftButton, Qt.KeyboardModifier.NoModifier, click)
    assert len(warnings) == 1
    box = feature.text_editor.box
    assert box is not None and box.toPlainText() == too_long and feature.text_editor.block.text != other.text
    QTest.keyClicks(box, "!")  # changed text is tried again
    QTest.keyClick(box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)
    assert len(warnings) == 2 and feature.text_editor.box.toPlainText() == too_long + "!"


def test_dialogs_reopen_with_text_that_does_not_fit(win, opened, monkeypatch):
    from axentra.core import editing as ed
    from axentra.ui.features import edit as edit_ui

    doc, view = opened.doc, opened.view
    warnings, seen = [], []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    too_long = "overflowing words " * 3000

    def fake_exec(dlg):  # first time: the user types too much and OKs; then they cancel
        seen.append(dlg.text.toPlainText())
        if len(seen) % 2:
            dlg.text.setPlainText(too_long)
            return 1
        return 0

    original = doc.fitz[0].get_text()
    monkeypatch.setattr(edit_ui.AddTextDialog, "exec", fake_exec)
    win._feature("Edit")._add_text(0, pymupdf.Rect(72, 300, 300, 340))
    assert len(warnings) == 1 and seen[1] == too_long  # reopened with what was typed
    assert doc.fitz[0].get_text() == original

    monkeypatch.setattr(edit_ui.EditTextDialog, "exec", fake_exec)
    feature = win._feature("Edit")
    feature.text_editor.open(view, ed.text_blocks(doc, 0)[0])
    feature.text_editor.format_dialog()
    assert len(warnings) == 2 and seen[3] == too_long
    assert doc.fitz[0].get_text() == original and doc.undo_label is None


def test_ctrl_enter_on_refused_text_says_it_still_does_not_fit(win, opened, monkeypatch):
    feature, warnings, too_long = _overflowing_editor(win, opened, monkeypatch)
    box = feature.text_editor.box
    QTest.keyClick(box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)
    assert len(warnings) == 1
    win.status_msg.setText("")
    box = feature.text_editor.box
    QTest.keyClick(box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)  # again, unchanged
    assert len(warnings) == 1 and "still doesn't fit" in win.status_msg.text()
    assert feature.text_editor.box is box and box.toPlainText() == too_long
    win.status_msg.setText("")
    feature.text_editor.close(commit=True)  # focus-out and clicks stay quiet
    assert win.status_msg.text() == "" and feature.text_editor.box is box


def test_compress_pdf_applies_the_chosen_level(win, tmp_path, monkeypatch):
    from axentra.ui.features import share as share_mod
    from test_convert import _photo_pdf
    path = tmp_path / "scan.pdf"
    path.write_bytes(_photo_pdf())
    tab = win.open_path(path)
    before = len(tab.doc.to_bytes(3))
    seen = {}

    def fake_exec(dlg):
        seen["sizes"] = [rb.text() for rb in dlg.levels.values()]
        dlg.levels["Extreme"].setChecked(True)
        dlg.choice = "apply"
        return True
    monkeypatch.setattr(share_mod.OptimizeDialog, "exec", fake_exec)
    win._feature("Share").optimize()
    assert all("%" in text for text in seen["sizes"])
    assert tab.doc.undo_label == "Compress PDF" and len(tab.doc.to_bytes(3)) < before
