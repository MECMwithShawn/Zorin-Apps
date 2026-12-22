import pymupdf
import pytest
from PySide6.QtCore import QSettings

from axentra.ui.main_window import MainWindow
from axentra.ui.page_view import FitMode, Tool, ViewMode
from axentra.ui.theme import apply_theme


def test_open_navigate_zoom(win, sample_pdf, qtbot):
    tab = win.open_path(sample_pdf)
    assert tab is not None and win.tabs.count() == 1
    assert win.content.currentIndex() == 1
    v = tab.view
    qtbot.waitUntil(lambda: v._rects != [])
    v.go_to_page(2)
    assert v.current_page == 2
    assert win.page_edit.text() == "3"
    v.set_zoom(2.0)
    assert v.zoom == 2.0 and v.fit_mode is FitMode.NONE
    v.set_fit(FitMode.PAGE)
    assert v.fit_mode is FitMode.PAGE
    for mode in ViewMode:
        v.set_view_mode(mode)
        v.go_to_page(1)
        assert v.current_page == 1
    v.rotate_view(90)
    v.grab()  # paint path incl. overlays
    # opening same file again just focuses it
    assert win.open_path(sample_pdf) is tab and win.tabs.count() == 1


def test_page_commands_and_undo(win, sample_pdf, qtbot):
    tab = win.open_path(sample_pdf)
    win.rotate_pages(90)
    assert tab.doc.fitz[0].rotation == 90 and tab.doc.modified
    assert win.tabs.tabText(0).endswith("*")
    assert win.actions_["undo"].isEnabled()
    win.actions_["undo"].trigger()
    assert tab.doc.fitz[0].rotation == 0
    win.move_pages([0], 3)
    assert "Page 1" in tab.doc.fitz[2].get_text()
    win.duplicate_pages()
    assert tab.doc.page_count == 4
    qtbot.waitUntil(lambda: win.thumbs.count() == 4)


def test_search_and_select(win, sample_pdf, qtbot):
    tab = win.open_path(sample_pdf)
    win.show_find()
    win.find_bar.edit.setText("hello")
    win.find_bar.run_search()
    assert win.find_bar.status.text() == "1 of 3"
    win.find_bar.find_next()
    assert win.find_bar.status.text() == "2 of 3"
    tab.view.set_tool(Tool.SELECT)
    tab.view.select_all_on_page()
    assert "Hello World" in tab.view.selected_text()
    assert win.actions_["copy"].isEnabled()


def test_save_as_and_close(win, sample_pdf, tmp_path, monkeypatch):
    from PySide6.QtWidgets import QFileDialog
    tab = win.open_path(sample_pdf)
    win.rotate_pages(180)
    out = tmp_path / "out.pdf"
    monkeypatch.setattr(QFileDialog, "getSaveFileName", lambda *a, **k: (str(out), ""))
    assert win.save_as()
    assert not tab.doc.modified and tab.doc.path == out
    with pymupdf.open(out) as d:
        assert d[0].rotation == 180
    assert win.close_all() and win.tabs.count() == 0
    assert win.content.currentIndex() == 0
    assert str(out) in win._recent()


def test_new_and_backstage(win):
    win.new_document()
    assert win.tabs.count() == 1 and win._doc().modified
    win.show_backstage()
    assert win.root.currentIndex() == 1
    win.hide_backstage()
    assert win.root.currentIndex() == 0


def test_dark_mode_toggle_retints_live(win):
    from PySide6.QtGui import QPalette
    from PySide6.QtWidgets import QApplication

    from axentra.ui import icons, theme

    def ink_of(ic):
        img = ic.pixmap(32, 32).toImage()
        return next(img.pixelColor(x, y).name().upper() for y in range(32) for x in range(32)
                    if img.pixelColor(x, y).alpha() == 255)

    act = win.actions_["dark_mode"]
    win.settings.setValue("appearance", "light")
    win.apply_appearance()
    assert not theme.is_dark() and not act.isChecked()
    close = icons.icon("close")
    assert ink_of(close) == theme.LIGHT["ink"]
    act.trigger()
    assert theme.is_dark() and act.isChecked() and win.settings.value("appearance") == "dark"
    assert QApplication.palette().color(QPalette.ColorRole.Window).name().upper() == theme.DARK["window"]
    assert ink_of(close) == theme.DARK["ink"]  # same QIcon, re-tinted without being rebuilt
    act.trigger()
    assert not theme.is_dark() and win.settings.value("appearance") == "light"


def test_pane_rail_opens_one_side_pane_at_a_time(win):
    a = win.actions_
    rail_actions = win.pane_rail.actions()
    assert a["toggle_pages_pane"] in rail_actions and a["toggle_bookmarks_pane"] in rail_actions
    assert win.pages_dock.isVisible() and not win.bookmarks_dock.isVisible()
    a["toggle_bookmarks_pane"].trigger()
    assert win.bookmarks_dock.isVisible() and not win.pages_dock.isVisible()
    assert a["toggle_bookmarks_pane"].isChecked() and not a["toggle_pages_pane"].isChecked()
    a["toggle_bookmarks_pane"].trigger()  # clicking the open pane's button closes it
    assert not any(d.isVisible() for d in win._left_docks())


def test_compact_ribbon_keeps_every_command(win):
    from PySide6.QtCore import QEvent
    from PySide6.QtWidgets import QApplication, QToolButton

    def flush():  # let the replaced buttons actually be deleted
        QApplication.sendPostedEvents(None, QEvent.Type.DeferredDelete)

    def commands():
        buttons = [b for b in win.ribbon.findChildren(QToolButton) if b.objectName() in ("RibbonLarge", "RibbonSmall")]
        return buttons, {b.defaultAction() for b in buttons}

    win.settings.setValue("ribbon", "classic")
    win.apply_appearance()
    flush()
    classic_buttons, classic = commands()
    assert any(b.objectName() == "RibbonLarge" for b in classic_buttons)
    win.actions_["compact_ribbon"].trigger()
    flush()
    compact_buttons, compact = commands()
    assert win.settings.value("ribbon") == "compact" and win.ribbon.compact
    assert all(b.objectName() == "RibbonSmall" for b in compact_buttons)
    assert compact == classic
    win.actions_["compact_ribbon"].trigger()
    flush()
    assert commands()[1] == classic and not win.ribbon.compact


def test_app_icon_matches_packaged_icon(qapp):
    """The window/taskbar icon is the same suite artwork as the .exe, installers and Linux packages."""
    from pathlib import Path

    from axentra.ui import icons

    packaging = Path(__file__).resolve().parents[1] / "packaging" / "icons"
    for size in icons.APP_ICON_SIZES:
        assert icons.app_icon_file(size).read_bytes() == (packaging / f"axentra-{size}.png").read_bytes(), size
    ic = icons.app_icon()
    assert not ic.isNull() and {16, 32, 256} <= {s.width() for s in ic.availableSizes()}
