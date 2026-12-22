"""Main application window: ribbon, document tabs, panes, status bar and the core commands.
Feature tabs (Convert, Edit, Review, Forms, Protect, Share, Accessibility) live in ui/features."""

from __future__ import annotations

import os
from pathlib import Path
from typing import Callable

import pymupdf
from PySide6.QtCore import QSettings, QSize, QStandardPaths, Qt, QTimer, QUrl
from PySide6.QtGui import (
    QAction, QActionGroup, QCloseEvent, QDesktopServices, QDragEnterEvent, QDropEvent, QGuiApplication, QKeySequence,
    QPainter,
)
from PySide6.QtPrintSupport import QPrintDialog, QPrinter
from PySide6.QtWidgets import (
    QApplication, QComboBox, QDockWidget, QFileDialog, QHBoxLayout, QInputDialog, QLabel, QLineEdit,
    QMainWindow, QMenu, QMessageBox, QSizePolicy, QStackedWidget, QTabWidget, QToolBar, QToolButton, QVBoxLayout,
    QWidget,
)

from axentra import APP_NAME, ORG_NAME, PROJECT_URL
from axentra.core import pages
from axentra.core.annotations import default_author
from axentra.core.convert import OFFICE_SUFFIXES
from axentra.core.document import (
    CONVERTIBLE_SUFFIXES, EditNotPermitted, Operation, PasswordRequired, PdfDocument, SecurityRequired,
    SourceNotPermitted,
)
from axentra.core.recovery import RecoveryStore
from axentra.ui import preferences, theme
from axentra.ui.backstage import Backstage, StartPage
from axentra.ui.dialogs import (
    AboutDialog, InsertBlankDialog, InsertPositionDialog, PageRangeDialog, PropertiesDialog, SplitDialog,
)
from axentra.ui.doc_tab import DocumentTab
from axentra.ui.features.accessibility import AccessibilityFeature
from axentra.ui.features.convert import ConvertFeature
from axentra.ui.features.edit import EditFeature
from axentra.ui.features.forms import FormsFeature
from axentra.ui.features.protect import ProtectFeature
from axentra.ui.features.review import ReviewFeature
from axentra.ui.features.share import ShareFeature
from axentra.ui.find_bar import FindBar
from axentra.ui.icons import app_icon, icon
from axentra.ui.page_view import FitMode, Tool, ViewMode
from axentra.ui.panes import BookmarkPane, ThumbnailPane
from axentra.ui.ribbon import Ribbon

MAX_RECENT = 15
OPEN_FILTER = (
    "All supported files (*.pdf " + " ".join(f"*{s}" for s in sorted(CONVERTIBLE_SUFFIXES | OFFICE_SUFFIXES))
    + ");;"
    "PDF files (*.pdf);;Images (*.png *.jpg *.jpeg *.tif *.tiff *.bmp *.gif);;All files (*)"
)
TOOL_ACTIONS = {
    "highlight", "underline", "strikeout", "squiggly", "note", "textbox", "rectangle", "ellipse", "line", "arrow",
    "pencil", "stamp", "eraser", "edit_text", "add_text", "add_image", "edit_images", "add_link", "edit_links",
    "field_text", "field_checkbox", "field_radio", "field_combo", "field_list", "field_button", "field_signature",
    "edit_fields", "mark_redact_area", "mark_redact_text",
}
MODE_KEYS = {ViewMode.SINGLE: "mode_single", ViewMode.CONTINUOUS: "mode_continuous",
             ViewMode.FACING: "mode_facing", ViewMode.CONTINUOUS_FACING: "mode_cont_facing"}


class MainWindow(QMainWindow):
    def __init__(self, settings: QSettings | None = None, data_root: str | os.PathLike | None = None) -> None:
        super().__init__()
        self.setWindowTitle(APP_NAME)
        self.setWindowIcon(app_icon())
        self.resize(1400, 900)
        self.setAcceptDrops(True)
        self.settings = settings or QSettings(ORG_NAME, APP_NAME)
        self._data_root = Path(data_root) if data_root else Path(
            QStandardPaths.writableLocation(QStandardPaths.StandardLocation.AppDataLocation))
        self.actions_: dict[str, QAction] = {}
        self._docks: list[QDockWidget] = []
        self.features = [ConvertFeature(self), EditFeature(self), ReviewFeature(self), FormsFeature(self),
                         ProtectFeature(self), ShareFeature(self), AccessibilityFeature(self)]
        self.recovery = RecoveryStore(self.data_dir("recovery"))

        self._create_actions()
        self._build_ui()
        self.apply_appearance()
        QGuiApplication.styleHints().colorSchemeChanged.connect(lambda _s: self._sync_dark_mode())
        self._update_actions()
        self._refresh_recent()
        self._autosave_timer = QTimer(self)
        self._autosave_timer.timeout.connect(self._autosave)
        self._apply_autosave_interval()

    # ================================================================ shared services
    @property
    def author(self) -> str:
        return preferences.get(self.settings, "author") or default_author()

    def data_dir(self, sub: str) -> Path:
        p = self._data_root / sub
        p.mkdir(parents=True, exist_ok=True)
        return p

    def last_dir(self) -> Path:
        d = Path(self.settings.value("last_dir", str(Path.home())))
        return d if d.is_dir() else Path.home()

    # ================================================================ actions
    def _act(self, name: str, text: str, icon_name: str | None, slot: Callable[[], object],
             shortcut: str | QKeySequence.StandardKey | list | None = None, tip: str | None = None,
             checkable: bool = False) -> QAction:
        a = QAction(text.replace(" & ", " && "), self)  # a lone & would be read as a mnemonic
        if icon_name:
            a.setIcon(icon(icon_name))
            a.setProperty("icon_name", icon_name)
        if shortcut is not None:
            if isinstance(shortcut, list):
                a.setShortcuts([QKeySequence(s) if isinstance(s, str) else s for s in shortcut])
            else:
                a.setShortcut(QKeySequence(shortcut) if isinstance(shortcut, str) else shortcut)
        tip_text = tip or text.replace("&", "").replace("…", "")
        if a.shortcut().toString():
            tip_text += f"  ({a.shortcut().toString(QKeySequence.SequenceFormat.NativeText)})"
        a.setToolTip(tip_text)
        a.setCheckable(checkable)
        a.triggered.connect(lambda checked=False: slot())
        self.addAction(a)
        self.actions_[name] = a
        return a

    def _create_actions(self) -> None:
        A, K = self._act, QKeySequence.StandardKey
        # File
        A("new", "New", "new", self.new_document, K.New, "Create a blank PDF")
        A("open", "Open…", "open", self.open_dialog, K.Open, "Open a PDF or image")
        A("save", "Save", "save", self.save, K.Save)
        A("save_as", "Save As…", "save-as", self.save_as, K.SaveAs)
        A("print", "Print…", "print", self.print_document, K.Print)
        A("properties", "Properties", "info", self.show_properties, "Ctrl+D", "Document properties")
        A("close", "Close", "close", self.close_current, K.Close, "Close document")
        A("close_all", "Close All", "close", self.close_all)
        A("preferences", "Preferences", "preferences", self.show_preferences)
        A("exit", "Exit", "exit", self.close, K.Quit)
        A("about", "About", "info", lambda: AboutDialog(self).exec())
        A("user_guide", "User Guide", "document",
          lambda: QDesktopServices.openUrl(QUrl(PROJECT_URL + "/tree/main/axentra-pdf#readme")),
          tip="Open the Axentra PDF guide in your browser")
        A("make_default", "Make Default PDF App", "document", self.make_default_pdf_app,
          tip="Open PDF files with Axentra PDF (Windows asks you to confirm)")
        A("report_problem", "Report a Problem", "comments",
          lambda: QDesktopServices.openUrl(QUrl(PROJECT_URL + "/issues/new")),
          tip="Open a new issue on the project's GitHub page")
        A("merge", "Combine Files…", "merge", self.combine_files, None,
          "Combine several PDFs or images into a new document")
        # Edit
        A("undo", "Undo", "undo", lambda: self._doc_call("undo"), K.Undo)
        A("redo", "Redo", "redo", lambda: self._doc_call("redo"), [K.Redo, "Ctrl+Y"])
        A("copy", "Copy", "copy", self.copy_text, K.Copy, "Copy selected text")
        A("select_all", "Select All", None, lambda: self._view() and self._view().select_all_on_page(), K.SelectAll)
        A("find", "Find", "search", self.show_find, K.Find, "Find text in the document")
        A("find_next", "Find Next", None, lambda: self.find_bar.find_next(), "F3")
        A("find_prev", "Find Previous", None, lambda: self.find_bar.find_prev(), "Shift+F3")
        # Tools
        A("tool_hand", "Hand", "hand", lambda: self._set_tool(Tool.HAND), "H", "Hand tool — drag to scroll",
          checkable=True)
        A("tool_select", "Select", "select-text", lambda: self._set_tool(Tool.SELECT), "V",
          "Select text and comments", checkable=True)
        self.actions_["tool_hand"].setChecked(True)
        # View
        A("zoom_in", "Zoom In", "zoom-in", lambda: self._view() and self._view().zoom_in(), [K.ZoomIn, "Ctrl+="])
        A("zoom_out", "Zoom Out", "zoom-out", lambda: self._view() and self._view().zoom_out(), K.ZoomOut)
        A("actual_size", "Actual Size", "actual-size", lambda: self._view() and self._view().set_zoom(1.0), "Ctrl+1")
        A("fit_page", "Fit Page", "fit-page", lambda: self._fit(FitMode.PAGE), "Ctrl+0", checkable=True)
        A("fit_width", "Fit Width", "fit-width", lambda: self._fit(FitMode.WIDTH), "Ctrl+2", checkable=True)
        A("rotate_view_cw", "Rotate View Right", "rotate-cw",
          lambda: self._view() and self._view().rotate_view(90), "Ctrl+Shift+=")
        A("rotate_view_ccw", "Rotate View Left", "rotate-ccw",
          lambda: self._view() and self._view().rotate_view(-90), "Ctrl+Shift+-")
        modes = QActionGroup(self)
        for key, text, ic, mode in (
            ("mode_single", "Single Page", "view-single", ViewMode.SINGLE),
            ("mode_continuous", "Continuous", "view-continuous", ViewMode.CONTINUOUS),
            ("mode_facing", "Facing", "view-facing", ViewMode.FACING),
            ("mode_cont_facing", "Continuous Facing", "view-continuous-facing", ViewMode.CONTINUOUS_FACING),
        ):
            modes.addAction(A(key, text, ic, lambda m=mode: self._view() and self._view().set_view_mode(m),
                              checkable=True))
        self.actions_["mode_continuous"].setChecked(True)
        A("fullscreen", "Full Screen", "fullscreen", self.toggle_fullscreen, "F11", checkable=True)
        A("first_page", "First Page", "first", lambda: self._view() and self._view().go_to_page(0), "Ctrl+Home")
        A("prev_page", "Previous Page", "prev", lambda: self._view() and self._view().prev_page(), "Ctrl+PgUp")
        A("next_page", "Next Page", "next", lambda: self._view() and self._view().next_page(), "Ctrl+PgDown")
        A("last_page", "Last Page", "last",
          lambda: self._view() and self._view().go_to_page(self._view().doc.page_count - 1), "Ctrl+End")
        # Page Layout
        A("rotate_left", "Rotate Left", "rotate-page-ccw", lambda: self.rotate_pages(-90), None,
          "Rotate selected pages 90° counter-clockwise")
        A("rotate_right", "Rotate Right", "rotate-page-cw", lambda: self.rotate_pages(90), None,
          "Rotate selected pages 90° clockwise")
        A("rotate_pages", "Rotate…", "rotate-cw", self.rotate_pages_dialog, None, "Rotate a range of pages")
        A("delete_pages", "Delete", "trash", self.delete_pages, None, "Delete pages")
        A("insert_file", "Insert from File…", "insert-page", self.insert_from_file, None, "Insert pages from another file")
        A("insert_blank", "Insert Blank Page…", "insert-blank", self.insert_blank, None, "Insert blank pages")
        A("extract_pages", "Extract", "extract", self.extract_pages, None, "Save pages as a new PDF")
        A("split", "Split", "split", self.split_document, None, "Split into several PDFs")
        A("duplicate_pages", "Duplicate", "duplicate", self.duplicate_pages, None, "Duplicate selected pages")
        A("dark_mode", "Dark Mode", "theme", self._toggle_dark_mode, None, "Switch between light and dark theme",
          checkable=True)
        A("compact_ribbon", "Compact Ribbon", "ribbon", self._toggle_compact_ribbon, None,
          "Two rows of smaller buttons instead of large ones", checkable=True)
        # Panes
        A("toggle_pages_pane", "Pages", "pages", lambda: self._toggle_dock(self.pages_dock), None,
          "Show/hide page thumbnails", checkable=True)
        A("toggle_bookmarks_pane", "Bookmarks", "bookmark", lambda: self._toggle_dock(self.bookmarks_dock), None,
          "Show/hide bookmarks", checkable=True)
        A("add_bookmark", "Add Bookmark", "bookmark", lambda: self.bookmarks.add_bookmark(), "Ctrl+B",
          "Bookmark the current page")

        for f in self.features:
            f.create_actions()

        self.tool_group = QActionGroup(self)
        self.tool_group.setExclusionPolicy(QActionGroup.ExclusionPolicy.ExclusiveOptional)
        for name in ["tool_hand", "tool_select", *sorted(TOOL_ACTIONS)]:
            self.tool_group.addAction(self.actions_[name])

    # ================================================================ UI
    def _build_ui(self) -> None:
        a = self.actions_
        self.ribbon = Ribbon(self)
        for name in ("save", "undo", "redo", "print"):
            self.ribbon.add_quick_access(a[name])
        self.ribbon.file_requested.connect(self.show_backstage)
        self._build_ribbon()

        # --- Central area
        self.find_bar = FindBar(self)
        self.find_bar.hide()
        self.tabs = QTabWidget(self)
        self.tabs.setObjectName("Documents")
        self.tabs.setDocumentMode(True)
        self.tabs.setMovable(True)
        self.tabs.currentChanged.connect(self._on_tab_changed)
        tab_bar = self.tabs.tabBar()
        tab_bar.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        tab_bar.customContextMenuRequested.connect(self._tab_context_menu)

        self.start_page = StartPage(self.actions_, self)
        self.start_page.recent.open_requested.connect(self.open_path)
        self.content = QStackedWidget(self)
        self.content.addWidget(self.start_page)
        self.content.addWidget(self.tabs)

        workspace = QWidget(self)
        wv = QVBoxLayout(workspace)
        wv.setContentsMargins(0, 0, 0, 0)
        wv.setSpacing(0)
        wv.addWidget(self.ribbon)
        wv.addWidget(self.find_bar)
        wv.addWidget(self.content, 1)

        self.backstage = Backstage(self.actions_, self)
        self.backstage.back_requested.connect(self.hide_backstage)
        self.backstage.recent.open_requested.connect(lambda p: (self.hide_backstage(), self.open_path(p)))
        self.root = QStackedWidget(self)
        self.root.addWidget(workspace)
        self.root.addWidget(self.backstage)
        self.setCentralWidget(self.root)

        # --- Panes
        self.thumbs = ThumbnailPane(self)
        self.thumbs.page_activated.connect(lambda i: self._view() and self._view().go_to_page(i))
        self.thumbs.pages_moved.connect(self.move_pages)
        self.thumbs.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        self.thumbs.customContextMenuRequested.connect(self._thumb_context_menu)
        self.pages_dock = self._dock("Pages", self.thumbs, "toggle_pages_pane")
        self.bookmarks = BookmarkPane(self)
        self.bookmarks.page_activated.connect(self._go_bookmark)
        self.bookmarks_dock = self._dock("Bookmarks", self.bookmarks, "toggle_bookmarks_pane")
        for f in self.features:
            f.create_panes()
        self._build_pane_rail()
        self._show_only_dock(self.pages_dock)
        self.resizeDocks([self.pages_dock], [200], Qt.Orientation.Horizontal)  # a saved layout overrides this

        self._build_status_bar()

    def _build_pane_rail(self) -> None:
        """Nitro-style strip of pane buttons down the left edge; one side pane is open at a time."""
        rail = QToolBar("Panels", self)
        rail.setObjectName("PaneRail")
        rail.setOrientation(Qt.Orientation.Vertical)
        rail.setMovable(False)
        rail.setFloatable(False)
        rail.setIconSize(QSize(18, 18))
        rail.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonIconOnly)
        rail.toggleViewAction().setVisible(False)
        a = self.actions_
        for name in ("toggle_pages_pane", "toggle_bookmarks_pane", "find", "toggle_signatures_pane"):
            if name in a:
                rail.addAction(a[name])
        spacer = QWidget(rail)
        spacer.setSizePolicy(QSizePolicy.Policy.Preferred, QSizePolicy.Policy.Expanding)
        rail.addWidget(spacer)
        for name in ("toggle_comments_pane", "toggle_attachments_pane", "toggle_layers_pane"):
            if name in a:
                rail.addAction(a[name])
        self.addToolBar(Qt.ToolBarArea.LeftToolBarArea, rail)
        self.pane_rail = rail

    def _left_docks(self) -> list[QDockWidget]:
        return [d for d in self._docks if not d.isFloating()
                and self.dockWidgetArea(d) == Qt.DockWidgetArea.LeftDockWidgetArea]

    def _show_only_dock(self, dock: QDockWidget | None) -> None:
        """Open ``dock`` and close the other side panes, so no tab strip appears under them."""
        for d in self._left_docks():
            if d is not dock:
                d.hide()
        if dock is not None:
            dock.show()
            dock.raise_()

    def _build_ribbon(self) -> None:
        """Tabs, groups and their order follow Nitro PDF Pro's ribbon (see research/nitro-pdf/ribbon-map.md);
        the look is Axentra's own. Hand and Edit Text sit at the left of every tab, as in Nitro."""
        a = self.actions_
        review = self._feature("Review")

        def tab(title: str):
            t = self.ribbon.add_tab(title)
            t.add_group("").add_small_column([a["tool_hand"], a["edit_text"]])
            return t

        def insert_button(g) -> None:
            menu = QMenu(self)
            menu.addAction(a["insert_file"])
            menu.addAction(a["insert_blank"])
            g.add_large(a["insert_file"], "Insert", menu)

        # --- Home
        t = tab("Home")
        g = t.add_group("Tools")
        g.add_small_column([a["tool_select"], a["add_text"]])
        g.add_small_column([a["quicksign"]])
        g = t.add_group("Create")
        g.add_large(a["create_from_file"], "PDF")
        g.add_large(a["merge"], "Combine")
        g = t.add_group("Convert")
        g.add_small_column([a["to_word"], a["to_excel"]])
        g = t.add_group("Review & Page Layout")
        insert_button(g)
        g.add_small_column([a["rotate_pages"], a["delete_pages"]])
        g.add_small_column([a["highlight"], a["extract_pages"]])
        g = t.add_group("Document")
        g.add_large(a["optimize"], "Compress\nPDF")
        zoom = QMenu(self)
        for name in ("zoom_in", "zoom_out", None, "fit_page", "fit_width", "actual_size"):
            zoom.addSeparator() if name is None else zoom.addAction(a[name])
        g.add_small_column([a["find"]])
        g.add_large(a["zoom_in"], "Zoom", zoom)

        # --- Convert
        t = tab("Convert")
        g = t.add_group("Formats")
        g.add_large(a["to_word"])
        g.add_large(a["to_excel"])
        g.add_large(a["to_powerpoint"])
        g.add_large(a["to_image"])
        g.add_small_column([a["to_text"], a["to_html"], a["to_pdfa"]])
        g = t.add_group("Create")
        g.add_large(a["create_from_file"], "From\nFile")
        g.add_small_column([a["create_from_clipboard"], a["merge"]])

        # --- Review
        t = tab("Review")
        g = t.add_group("Markup")
        g.add_large(a["highlight"])
        g.add_small_column([a["note"], a["textbox"]])
        g.add_small_column([a["underline"], a["strikeout"], a["squiggly"]])
        g = t.add_group("Review Tools")
        g.add_large(a["stamp"], menu=review._stamp_menu())
        g.add_small_column([a["rectangle"], a["ellipse"], a["pencil"]])
        g.add_small_column([a["line"], a["arrow"], a["eraser"]])
        g.add_small_column([a["add_image"], a["edit_images"], a["add_attachment"]])
        g = t.add_group("Document")
        g.add_large(a["ocr"])
        g.add_small_column([a["compare"], a["ocr_languages"]])
        g = t.add_group("Comments")
        g.add_large(a["toggle_comments_pane"])
        g.add_small_column([a["summarize_comments"], a["flatten_comments"], a["delete_all_comments"]])

        # --- Page Layout
        t = tab("Page Layout")
        g = t.add_group("Pages")
        insert_button(g)
        g.add_small_column([a["insert_blank"], a["delete_pages"], a["duplicate_pages"]])
        g.add_small_column([a["rotate_left"], a["rotate_right"], a["rotate_pages"]])
        g.add_small_column([a["extract_pages"], a["split"]])
        g = t.add_group("Page Marks")
        g.add_large(a["header_footer"], "Header &&\nFooter")
        g.add_large(a["watermark"])
        g.add_small_column([a["bates"], a["background"]])
        g = t.add_group("Navigation")
        g.add_small_column([a["add_bookmark"], a["add_link"], a["edit_links"]])

        # --- Forms
        t = tab("Forms")
        g = t.add_group("Form Fields")
        g.add_large(a["edit_fields"])
        g.add_small_column([a["field_text"], a["field_checkbox"], a["field_radio"]])
        g.add_small_column([a["field_combo"], a["field_list"], a["field_button"]])
        g.add_small_column([a["field_signature"]])
        g = t.add_group("Document Setup")
        g.add_small_column([a["tab_order"]])
        g = t.add_group("Form Data")
        g.add_small_column([a["import_form"], a["export_form"], a["reset_form"]])
        g = t.add_group("Fill & Finish")
        g.add_large(a["highlight_fields"])
        g.add_small_column([a["check_required"], a["flatten_form"]])

        # --- Share
        t = tab("Share")
        g = t.add_group("Email")
        g.add_large(a["email"])
        g = t.add_group("Compress")
        g.add_large(a["optimize"], "Compress\nPDF")
        g.add_small_column([a["compress_files"]])
        g = t.add_group("Archive")
        g.add_large(a["to_pdfa"], "Save as\nPDF/A")
        g = t.add_group("File")
        g.add_small_column([a["open_folder"], a["copy_path"]])

        # --- Erase (redaction)
        t = tab("Erase")
        g = t.add_group("Redact")
        g.add_small_column([a["mark_redact_area"], a["mark_redact_text"], a["search_redact"]])
        g.add_large(a["apply_redactions"], "Apply\nRedactions")
        g.add_small_column([a["clear_redactions"]])
        g = t.add_group("Sanitize")
        g.add_large(a["sanitize"], "Remove\nHidden Info")

        # --- Protect
        t = tab("Protect")
        g = t.add_group("Secure Document")
        g.add_large(a["password_security"], "Password\nSecurity")
        g.add_small_column([a["remove_security"], a["unlock_document"]])
        g = t.add_group("Sign & Certify")
        g.add_large(a["digital_sign"], "Digital\nSignature")
        g.add_small_column([a["certify"], a["quicksign"], a["toggle_signatures_pane"]])
        g = t.add_group("Identification")
        g.add_small_column([a["create_id"]])

        # --- Accessibility
        t = tab("Accessibility")
        g = t.add_group("Read")
        g.add_large(a["read_aloud"])
        g.add_small_column([a["stop_reading"]])
        g = t.add_group("Check")
        g.add_large(a["accessibility_check"])
        g = t.add_group("Properties")
        g.add_small_column([a["set_title"], a["set_language"]])

        # --- View (Nitro keeps these in its status bar; Axentra also gives them a tab)
        t = tab("View")
        g = t.add_group("Panes")
        g.add_small_column([a["toggle_pages_pane"], a["toggle_bookmarks_pane"], a["toggle_comments_pane"]])
        g.add_small_column([a["toggle_attachments_pane"], a["toggle_layers_pane"], a["toggle_signatures_pane"]])
        g = t.add_group("Navigation")
        g.add_small_column([a["first_page"], a["prev_page"]])
        g.add_small_column([a["next_page"], a["last_page"]])
        g = t.add_group("Zoom")
        g.add_large(a["fit_page"])
        g.add_large(a["fit_width"])
        g.add_small_column([a["actual_size"], a["zoom_in"], a["zoom_out"]])
        g = t.add_group("Page Display")
        g.add_large(a["mode_single"])
        g.add_large(a["mode_continuous"])
        g.add_large(a["mode_facing"])
        g.add_large(a["mode_cont_facing"], "Continuous\nFacing")
        g = t.add_group("Appearance")
        g.add_large(a["dark_mode"])
        g.add_large(a["compact_ribbon"])

        # --- Help (local: no accounts or online services)
        t = tab("Help")
        g = t.add_group("Help")
        g.add_large(a["user_guide"])
        g.add_small_column([a["report_problem"]])
        g = t.add_group("Product")
        g.add_large(a["about"])
        g.add_small_column([a["make_default"]])

        self.ribbon.select_tab("Home")

    def _dock(self, title: str, widget: QWidget, action_name: str, visible: bool = True) -> QDockWidget:
        dock = QDockWidget(title, self)
        dock.setObjectName(title.replace(" ", "") + "Dock")
        dock.setWidget(widget)
        dock.setFeatures(QDockWidget.DockWidgetFeature.DockWidgetClosable |
                         QDockWidget.DockWidgetFeature.DockWidgetMovable)
        self.addDockWidget(Qt.DockWidgetArea.LeftDockWidgetArea, dock)
        if self._docks:
            self.tabifyDockWidget(self._docks[0], dock)
        self._docks.append(dock)
        act = self.actions_[action_name]
        dock.visibilityChanged.connect(lambda _vis: act.setChecked(dock.isVisible()))
        dock.setVisible(visible)
        act.setChecked(visible)
        return dock

    def add_pane(self, title: str, widget: QWidget, action_name: str, visible: bool = True) -> QDockWidget:
        return self._dock(title, widget, action_name, visible)

    def _toggle_dock(self, dock: QDockWidget) -> None:
        if dock.isVisible():
            dock.hide()
        elif dock in self._left_docks():
            self._show_only_dock(dock)
        else:
            dock.show()
            dock.raise_()

    def _build_status_bar(self) -> None:
        sb = self.statusBar()
        nav = QWidget()
        h = QHBoxLayout(nav)
        h.setContentsMargins(4, 0, 4, 0)
        h.setSpacing(2)
        for name in ("first_page", "prev_page"):
            h.addWidget(self._status_button(name))
        self.page_edit = QLineEdit()
        self.page_edit.setFixedWidth(56)
        self.page_edit.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.page_edit.returnPressed.connect(self._goto_typed_page)
        h.addWidget(self.page_edit)
        self.page_total = QLabel("of 0")
        h.addWidget(self.page_total)
        for name in ("next_page", "last_page"):
            h.addWidget(self._status_button(name))
        self.status_msg = QLabel("")
        self.status_msg.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Preferred)

        right = QWidget()
        r = QHBoxLayout(right)
        r.setContentsMargins(0, 0, 4, 0)
        r.setSpacing(2)
        for name in ("mode_single", "mode_continuous", "mode_facing", "mode_cont_facing"):
            r.addWidget(self._status_button(name))
        r.addSpacing(10)
        r.addWidget(self._status_button("zoom_out"))
        self.zoom_box = QComboBox()
        self.zoom_box.setEditable(True)
        self.zoom_box.setFixedWidth(90)
        for z in (25, 50, 75, 100, 125, 150, 200, 300, 400, 800):
            self.zoom_box.addItem(f"{z}%", z / 100)
        self.zoom_box.addItem("Fit Page", "page")
        self.zoom_box.addItem("Fit Width", "width")
        self.zoom_box.activated.connect(self._zoom_box_activated)
        self.zoom_box.lineEdit().returnPressed.connect(self._zoom_box_typed)
        r.addWidget(self.zoom_box)
        r.addWidget(self._status_button("zoom_in"))
        # message | page navigation (centred) | layout & zoom
        bar = QWidget()
        b = QHBoxLayout(bar)
        b.setContentsMargins(6, 0, 0, 0)
        b.setSpacing(0)
        b.addWidget(self.status_msg, 1)
        b.addWidget(nav)
        b.addWidget(right, 1, Qt.AlignmentFlag.AlignRight)
        self.status_msg.setMinimumWidth(right.sizeHint().width())
        sb.addWidget(bar, 1)

    def _status_button(self, name: str) -> QToolButton:
        b = QToolButton()
        b.setDefaultAction(self.actions_[name])
        b.setIconSize(QSize(16, 16))
        b.setAutoRaise(True)
        return b

    # ================================================================ helpers
    def _tab(self) -> DocumentTab | None:
        w = self.tabs.currentWidget()
        return w if isinstance(w, DocumentTab) else None

    def _view(self):
        t = self._tab()
        return t.view if t else None

    def _doc(self) -> PdfDocument | None:
        t = self._tab()
        return t.doc if t else None

    def _doc_call(self, method: str) -> None:
        d = self._doc()
        if d:
            getattr(d, method)()

    def _set_tool(self, tool: Tool) -> None:
        for i in range(self.tabs.count()):
            self.tabs.widget(i).view.set_tool(tool)
        self.actions_["tool_hand" if tool is Tool.HAND else "tool_select"].setChecked(True)

    def activate_tool(self, name: str, factory: Callable) -> None:
        """Switch the current view to a pluggable tool (called by tool actions)."""
        action = self.actions_.get(name)
        view = self._view()
        if view is None:
            if action is not None:
                action.setChecked(False)
            return
        if action is not None and action.isCheckable() and not action.isChecked():
            # clicking an active tool again turns it off
            self.activate_base_tool()
            return
        view.set_interaction(factory(view))
        view.retain_tools = preferences.get(self.settings, "retain_tools")
        if action is not None and action.isCheckable():
            action.setChecked(True)
        else:
            checked = self.tool_group.checkedAction()
            if checked:
                checked.setChecked(False)
        view.setFocus()

    def activate_base_tool(self) -> None:
        view = self._view()
        if view is not None and view.interaction is not None:
            view.set_interaction(None)
        tool = view.tool if view else (Tool.SELECT if self.actions_["tool_select"].isChecked() else Tool.HAND)
        self.actions_["tool_hand" if tool is Tool.HAND else "tool_select"].setChecked(True)

    def sign_field(self, field_name: str) -> None:
        self._feature("Protect").digital_sign(field_name=field_name)

    def _feature(self, title: str):
        return next(f for f in self.features if f.name == title)

    def _fit(self, mode: FitMode) -> None:
        v = self._view()
        if v:
            v.set_fit(mode)

    def _target_pages(self) -> list[int]:
        """Pages a page command applies to: thumbnail selection, else the current page."""
        sel = self.thumbs.selected_pages()
        if sel:
            return sel
        v = self._view()
        return [v.current_page] if v else []

    def _error(self, title: str, err: BaseException | str) -> None:
        QMessageBox.critical(self, title, str(err))

    def permitted(self, operation: Operation, doc: PdfDocument | None = None) -> bool:
        """Whether the document's permissions allow ``operation``; explains the refusal if not."""
        doc = doc or self._doc()
        if doc is None or doc.allows(operation):
            return True
        QMessageBox.warning(self, APP_NAME, str(EditNotPermitted(operation)))
        return False

    def read_source(self, path: str | Path, title: str) -> bytes | None:
        """PDF bytes of a file whose content goes into another document (Combine, Insert from File, Compare).
        A protected file is checked like an open one: its open password, and its permissions password when
        it forbids copying, are asked for (passwords of the same file open in a tab are tried first).
        None when the user cancels or the file cannot be read; the reason has been shown."""
        path = Path(path)
        known = []
        for i in range(self.tabs.count()):
            d = self.tabs.widget(i).doc
            if d.path and d.password and d.path.resolve() == path.resolve() and d.password not in known:
                known.append(d.password)
        password: str | None = None
        typed: type[Exception] | None = None   # what the user's typed password was asked for (None: not typed)
        while True:
            try:
                QApplication.setOverrideCursor(Qt.CursorShape.WaitCursor)
                try:
                    return pages.read_source(path, password)
                finally:
                    QApplication.restoreOverrideCursor()
            except (PasswordRequired, SourceNotPermitted) as e:
                if known:
                    password, typed = known.pop(0), None
                    continue
                # Say a password failed only when the user typed it; a SourceNotPermitted after an open
                # password (typed or from a tab) means that password worked and only copying is missing.
                if isinstance(e, PasswordRequired):
                    prompt = f"{path.name} is password protected.\nEnter the password to open it:"
                    if typed:
                        prompt = f"That password did not work.\n{prompt}"
                elif typed is SourceNotPermitted:
                    prompt = f"That is not its permissions password.\n{e}"
                elif password is not None:
                    prompt = f"The open password was accepted, but the file is restricted.\n{e}"
                else:
                    prompt = str(e)
                password, ok = QInputDialog.getText(self, f"{title} - {path.name}", prompt,
                                                    QLineEdit.EchoMode.Password)
                typed = type(e)
                if not ok:
                    return None
            except Exception as e:  # noqa: BLE001
                self._error(title, f"Could not read {path.name}:\n{e}")
                return None

    def _save_doc(self, tab: DocumentTab, title: str, path: str | None = None) -> bool:
        """Save, turning a refused downgrade of a protected document into a prompt to choose security."""
        while True:
            try:
                tab.doc.save(path)
                return True
            except SecurityRequired as e:
                r = QMessageBox.warning(self, title, f"{e}\n\nSet password security now?",
                                        QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.Cancel,
                                        QMessageBox.StandardButton.Yes)
                if r != QMessageBox.StandardButton.Yes:
                    return False
                self._feature("Protect").password_security()
                if tab.doc.security_required:   # the user cancelled the security dialog
                    return False
            except Exception as e:  # noqa: BLE001
                self._error(title, e)
                return False

    def _flash(self, text: str) -> None:
        self.status_msg.setText(text)
        label = self.status_msg  # as the timer's context, Qt drops the callback if the window is gone
        QTimer.singleShot(6000, label, lambda: label.text() == text and label.setText(""))

    # ================================================================ state sync
    def _on_tab_changed(self, index: int) -> None:
        tab = self._tab()
        for i in range(self.tabs.count()):
            other = self.tabs.widget(i)
            if other is not tab and other.view.interaction is not None:
                other.view.set_interaction(None)
        self.content.setCurrentIndex(1 if tab else 0)
        self.thumbs.set_document(tab.doc if tab else None)
        self.bookmarks.set_document(tab.doc if tab else None, tab.view if tab else None)
        self.find_bar.set_view(tab.view if tab else None)
        for f in self.features:
            f.tab_changed(tab)
        if tab:
            if tab.view.interaction is None:
                self.activate_base_tool()
            self._sync_page(tab)
            self._sync_zoom(tab)
            self._sync_view_state(tab)
            tab.view.setFocus()
        self._update_actions()
        self._update_title()

    def _wire_tab(self, tab: DocumentTab) -> None:
        v = tab.view
        v.current_page_changed.connect(lambda _i, t=tab: self._is_current(t) and self._sync_page(t))
        v.zoom_changed.connect(lambda _z, t=tab: self._is_current(t) and self._sync_zoom(t))
        v.view_state_changed.connect(lambda t=tab: self._is_current(t) and self._sync_view_state(t))
        v.selection_changed.connect(lambda _s, t=tab: self._is_current(t) and self._update_actions())
        v.interaction_finished.connect(lambda t=tab: self._is_current(t) and self.activate_base_tool())
        v.link_clicked.connect(self._follow_link)
        v.context_menu_requested.connect(lambda pos, hit, t=tab: self._view_context_menu(t, pos, hit))
        tab.doc.modified_changed.connect(lambda _m, t=tab: self._update_tab_title(t))
        tab.doc.undo_state_changed.connect(lambda t=tab: self._is_current(t) and self._update_actions())
        tab.doc.changed.connect(lambda t=tab: self._is_current(t) and self._sync_page(t))

    def _is_current(self, tab: DocumentTab) -> bool:
        return self.tabs.currentWidget() is tab

    def _sync_page(self, tab: DocumentTab) -> None:
        idx = tab.view.current_page
        if tab.doc.page_count == 0:
            return
        label = tab.doc.page_label(idx)
        self.page_edit.setText(label)
        self.page_total.setText(f"({idx + 1} of {tab.doc.page_count})" if label != str(idx + 1)
                                else f"of {tab.doc.page_count}")
        self.thumbs.select_page(idx)
        self._update_actions()

    def _sync_zoom(self, tab: DocumentTab) -> None:
        self.zoom_box.setEditText(f"{tab.view.zoom * 100:.0f}%")

    def _sync_view_state(self, tab: DocumentTab) -> None:
        v = tab.view
        self.actions_["fit_page"].setChecked(v.fit_mode is FitMode.PAGE)
        self.actions_["fit_width"].setChecked(v.fit_mode is FitMode.WIDTH)
        self.actions_[MODE_KEYS[v.view_mode]].setChecked(True)
        self._sync_zoom(tab)

    CORE_DOC_ACTIONS = (
        "save", "save_as", "print", "properties", "close", "close_all", "find", "find_next", "find_prev",
        "select_all", "tool_hand", "tool_select", "zoom_in", "zoom_out", "actual_size", "fit_page", "fit_width",
        "rotate_view_cw", "rotate_view_ccw", "mode_single", "mode_continuous", "mode_facing", "mode_cont_facing",
        "rotate_left", "rotate_right", "rotate_pages", "delete_pages", "insert_file", "insert_blank",
        "extract_pages", "split", "duplicate_pages", "add_bookmark",
    )

    def _update_actions(self) -> None:
        tab = self._tab()
        has = tab is not None
        doc = tab.doc if tab else None
        for name in self.CORE_DOC_ACTIONS:
            self.actions_[name].setEnabled(has)
        for f in self.features:
            for name in f.doc_actions:
                self.actions_[name].setEnabled(has)
        if doc:
            idx = tab.view.current_page
            self.actions_["first_page"].setEnabled(idx > 0)
            self.actions_["prev_page"].setEnabled(idx > 0)
            self.actions_["next_page"].setEnabled(idx < doc.page_count - 1)
            self.actions_["last_page"].setEnabled(idx < doc.page_count - 1)
            self.actions_["delete_pages"].setEnabled(doc.page_count > 1)
            self.actions_["copy"].setEnabled(tab.view.has_selection)
        else:
            for name in ("first_page", "prev_page", "next_page", "last_page", "copy"):
                self.actions_[name].setEnabled(False)
        undo = doc.undo_label if doc else None
        redo = doc.redo_label if doc else None
        self.actions_["undo"].setEnabled(bool(undo))
        self.actions_["undo"].setToolTip(f"Undo {undo}" if undo else "Undo")
        self.actions_["redo"].setEnabled(bool(redo))
        self.actions_["redo"].setToolTip(f"Redo {redo}" if redo else "Redo")
        for f in self.features:
            f.update_actions(tab)
        if not has:
            self.page_edit.clear()
            self.page_total.setText("of 0")
            self.zoom_box.setEditText("")

    def _update_tab_title(self, tab: DocumentTab) -> None:
        i = self.tabs.indexOf(tab)
        if i >= 0:
            self.tabs.setTabText(i, tab.title)
            self.tabs.setTabToolTip(i, str(tab.doc.path) if tab.doc.path else tab.doc.display_name)
        self._update_title()

    def _update_title(self) -> None:
        tab = self._tab()
        self.setWindowTitle(f"{tab.title} - {APP_NAME}" if tab else APP_NAME)

    def _goto_typed_page(self) -> None:
        v = self._view()
        if not v:
            return
        text = self.page_edit.text().strip()
        doc = v.doc
        for i in range(doc.page_count):  # page labels first, then plain numbers
            if doc.page_label(i) == text:
                v.go_to_page(i)
                return
        if text.isdigit():
            v.go_to_page(int(text) - 1)
        v.setFocus()

    def _zoom_box_activated(self, index: int) -> None:
        v = self._view()
        data = self.zoom_box.itemData(index)
        if not v:
            return
        if data == "page":
            v.set_fit(FitMode.PAGE)
        elif data == "width":
            v.set_fit(FitMode.WIDTH)
        else:
            v.set_zoom(float(data))
        v.setFocus()

    def _zoom_box_typed(self) -> None:
        v = self._view()
        text = self.zoom_box.currentText().strip().rstrip("%")
        try:
            if v:
                v.set_zoom(float(text) / 100)
        except ValueError:
            pass

    def _go_bookmark(self, page: int, point) -> None:
        v = self._view()
        if v:
            v.go_to_page(page, point.y if point is not None else None)

    def _follow_link(self, page: int, link: dict) -> None:
        v = self._view()
        kind = link.get("kind")
        if kind in (pymupdf.LINK_GOTO, pymupdf.LINK_NAMED) and link.get("page", -1) >= 0:
            to = link.get("to")
            v.go_to_page(link["page"], to.y if to is not None and kind == pymupdf.LINK_GOTO else None)
        elif kind == pymupdf.LINK_URI and link.get("uri"):
            uri = link["uri"]
            if QMessageBox.question(self, "Open Link", f"Open this address in your browser?\n\n{uri}") == \
                    QMessageBox.StandardButton.Yes:
                QDesktopServices.openUrl(QUrl(uri))
        elif kind in (pymupdf.LINK_GOTOR, pymupdf.LINK_LAUNCH) and link.get("file"):
            target = Path(link["file"])
            if not target.is_absolute() and self._doc() and self._doc().path:
                target = self._doc().path.parent / target
            if target.suffix.lower() == ".pdf" and target.exists():
                self.open_path(target)
            else:
                self._flash(f"Linked file not opened: {link['file']}")

    def _view_context_menu(self, tab: DocumentTab, pos, hit) -> None:
        v = tab.view
        m = QMenu(self)
        if v.has_selection:
            m.addAction(self.actions_["copy"])
        m.addAction(self.actions_["select_all"])
        for f in self.features:
            f.context_menu(m, v, hit)
        if hit is not None:
            m.addSeparator()
            m.addAction(self.actions_["rotate_right"])
            m.addAction(self.actions_["add_bookmark"])
            m.addAction(self.actions_["properties"])
        m.exec(pos)

    # ================================================================ documents
    def add_document(self, doc: PdfDocument, title: str | None = None) -> DocumentTab:
        if title:
            doc.untitled_name = title
        tab = DocumentTab(doc, self.tabs)
        tab.view.set_tool(Tool.SELECT if self.actions_["tool_select"].isChecked() else Tool.HAND)
        self._apply_view_defaults(tab)
        self._wire_tab(tab)
        for f in self.features:
            f.tab_added(tab)
        i = self.tabs.addTab(tab, tab.title)
        self.tabs.setTabToolTip(i, str(doc.path) if doc.path else doc.display_name)
        close = QToolButton(self.tabs)
        close.setObjectName("TabClose")
        close.setIcon(icon("close"))
        close.setIconSize(QSize(12, 12))
        close.setAutoRaise(True)
        close.setToolTip("Close")
        close.clicked.connect(lambda _=False, t=tab: self.close_tab(t))
        self.tabs.tabBar().setTabButton(i, self.tabs.tabBar().ButtonPosition.RightSide, close)
        self.tabs.setCurrentIndex(i)
        return tab

    def _apply_view_defaults(self, tab: DocumentTab) -> None:
        zoom = preferences.get(self.settings, "default_zoom")
        layout = preferences.get(self.settings, "default_layout")
        mode = next((m for m in ViewMode if m.value == layout), ViewMode.CONTINUOUS)
        if mode is not ViewMode.CONTINUOUS:
            tab.view.set_view_mode(mode)
        if zoom == "page":
            tab.view.set_fit(FitMode.PAGE)
        elif zoom == "100":
            tab.view.set_zoom(1.0)

    def open_dialog(self) -> None:
        files, _ = QFileDialog.getOpenFileNames(self, "Open", str(self.last_dir()), OPEN_FILTER)
        for f in files:
            self.open_path(f)

    def open_path(self, path: str | Path) -> DocumentTab | None:
        path = Path(path).expanduser().resolve()
        for i in range(self.tabs.count()):
            t = self.tabs.widget(i)
            if t.doc.path and t.doc.path.resolve() == path and not t.doc.source_was_converted:
                self.tabs.setCurrentIndex(i)
                return t
        if not path.exists():
            self._error("Open", f"File not found:\n{path}")
            self._remove_recent(str(path))
            return None
        if path.suffix.lower() in OFFICE_SUFFIXES:
            return self._feature("Convert").create_from_file_path(path)
        password = None
        for attempt in range(4):
            try:
                QApplication.setOverrideCursor(Qt.CursorShape.WaitCursor)
                try:
                    doc = PdfDocument(path, password=password)
                finally:
                    QApplication.restoreOverrideCursor()
                break
            except PasswordRequired:
                prompt = "This document is password protected.\nEnter the password to open it:"
                if attempt:
                    prompt = "Incorrect password. Try again:"
                password, ok = QInputDialog.getText(self, f"Password - {path.name}", prompt,
                                                    QLineEdit.EchoMode.Password)
                if not ok:
                    return None
            except Exception as e:  # noqa: BLE001 — surface any open failure to the user
                self._error("Open", f"Could not open {path.name}:\n{e}")
                return None
        else:
            return None
        self.settings.setValue("last_dir", str(path.parent))
        if not doc.source_was_converted:
            self._add_recent(str(path))
        return self.add_document(doc)

    def new_document(self) -> None:
        with pymupdf.open() as d:
            w, h = pymupdf.paper_size("a4")
            d.new_page(width=w, height=h)
            data = d.tobytes()
        doc = PdfDocument(data=data)
        doc.mark_modified()
        self.add_document(doc)

    def combine_files(self) -> None:
        files, _ = QFileDialog.getOpenFileNames(self, "Combine Files", str(self.last_dir()), OPEN_FILTER)
        if not files:
            return
        sources = []
        for f in files:
            source = self.read_source(f, "Combine Files")
            if source is None:
                return
            sources.append(source)
        try:
            QApplication.setOverrideCursor(Qt.CursorShape.WaitCursor)
            data = pages.merge_files(sources)
        except Exception as e:  # noqa: BLE001
            self._error("Combine Files", e)
            return
        finally:
            QApplication.restoreOverrideCursor()
        doc = PdfDocument(data=data)
        doc.mark_modified()
        self.add_document(doc, title="Combined.pdf")
        self._flash(f"Combined {len(files)} files into a new document")

    def _confirm_signed_save(self, tab: DocumentTab) -> bool:
        if not tab.doc.has_signatures:
            return True
        r = QMessageBox.warning(
            self, "Signed Document",
            "This document is digitally signed. Saving your changes will invalidate the existing "
            "signature(s).\n\nSave anyway?",
            QMessageBox.StandardButton.Save | QMessageBox.StandardButton.Cancel)
        return r == QMessageBox.StandardButton.Save

    def save(self, tab: DocumentTab | None = None) -> bool:
        tab = tab or self._tab()
        if not tab:
            return False
        if tab.doc.path is None or tab.doc.source_was_converted:
            return self.save_as(tab)
        if not self._confirm_signed_save(tab):
            return False
        if not self._save_doc(tab, "Save"):
            return False
        self.recovery.discard(tab.recovery_id)
        self._flash(f"Saved {tab.doc.path.name}")
        return True

    def save_as(self, tab: DocumentTab | None = None) -> bool:
        tab = tab or self._tab()
        if not tab:
            return False
        suggested = str(tab.doc.path) if tab.doc.path else str(self.last_dir() / tab.doc.display_name)
        path, _ = QFileDialog.getSaveFileName(self, "Save As", suggested, "PDF files (*.pdf)")
        if not path:
            return False
        if not path.lower().endswith(".pdf"):
            path += ".pdf"
        if not self._confirm_signed_save(tab):
            return False
        if not self._save_doc(tab, "Save As", path):
            return False
        self.recovery.discard(tab.recovery_id)
        self._add_recent(path)
        self._update_tab_title(tab)
        self._flash(f"Saved {Path(path).name}")
        return True

    def close_tab(self, tab: DocumentTab) -> bool:
        if tab.doc.modified:
            self.tabs.setCurrentWidget(tab)
            r = QMessageBox.question(
                self, APP_NAME, f"Save changes to {tab.doc.display_name} before closing?",
                QMessageBox.StandardButton.Save | QMessageBox.StandardButton.Discard |
                QMessageBox.StandardButton.Cancel, QMessageBox.StandardButton.Save)
            if r == QMessageBox.StandardButton.Cancel:
                return False
            if r == QMessageBox.StandardButton.Save and not self.save(tab):
                return False
        self.recovery.discard(tab.recovery_id)
        self.tabs.removeTab(self.tabs.indexOf(tab))
        tab.doc.close()
        tab.deleteLater()
        if self.tabs.count() == 0:
            self._on_tab_changed(-1)
        return True

    def close_current(self) -> None:
        tab = self._tab()
        if tab:
            self.close_tab(tab)

    def close_all(self) -> bool:
        while self.tabs.count():
            if not self.close_tab(self.tabs.widget(self.tabs.count() - 1)):
                return False
        return True

    def prepare_for_session_end(self) -> None:
        """Windows is shutting down or an installer is closing Axentra: park every modified document for
        recovery now, so closing doesn't wait on "Save changes?" and the work is offered back next time."""
        self._autosave()
        self._session_ending = True

    def closeEvent(self, event: QCloseEvent) -> None:
        if getattr(self, "_session_ending", False):
            self.settings.setValue("window_state", self.saveState())
            self.settings.setValue("window_geometry", self.saveGeometry())
            event.accept()   # modified documents stay parked in recovery
            return
        if self.close_all():
            self.settings.setValue("window_state", self.saveState())
            self.settings.setValue("window_geometry", self.saveGeometry())
            event.accept()
        else:
            event.ignore()

    def restore_layout(self) -> None:
        geo = self.settings.value("window_geometry")
        state = self.settings.value("window_state")
        if geo:
            self.restoreGeometry(geo)
        if state:
            self.restoreState(state)
        shown = [d for d in self._left_docks() if d.isVisible()]
        if len(shown) > 1:
            front = next((d for d in shown if not d.widget().visibleRegion().isEmpty()), shown[0])
            self._show_only_dock(front)

    def _tab_context_menu(self, pos) -> None:
        i = self.tabs.tabBar().tabAt(pos)
        if i < 0:
            return
        tab = self.tabs.widget(i)
        m = QMenu(self)
        m.addAction("Close", lambda: self.close_tab(tab))
        m.addAction("Close Other Tabs", lambda: [self.close_tab(self.tabs.widget(j)) for j in
                                                 reversed(range(self.tabs.count())) if self.tabs.widget(j) is not tab])
        m.addAction("Close All Tabs", self.close_all)
        if tab.doc.path:
            m.addSeparator()
            m.addAction("Copy as Path", lambda: QApplication.clipboard().setText(str(tab.doc.path)))
        m.exec(self.tabs.tabBar().mapToGlobal(pos))

    def _thumb_context_menu(self, pos) -> None:
        if not self._tab():
            return
        m = QMenu(self)
        for name in ("rotate_left", "rotate_right", None, "insert_file", "insert_blank", "duplicate_pages",
                     None, "extract_pages", "delete_pages"):
            if name is None:
                m.addSeparator()
            else:
                m.addAction(self.actions_[name])
        m.exec(self.thumbs.viewport().mapToGlobal(pos))

    # ================================================================ recent files
    def _recent(self) -> list[str]:
        val = self.settings.value("recent_files", [])
        if isinstance(val, str):
            val = [val]
        return list(val or [])

    def _add_recent(self, path: str) -> None:
        files = [f for f in self._recent() if f != path]
        files.insert(0, path)
        self.settings.setValue("recent_files", files[:MAX_RECENT])
        self._refresh_recent()

    def _remove_recent(self, path: str) -> None:
        self.settings.setValue("recent_files", [f for f in self._recent() if f != path])
        self._refresh_recent()

    def _refresh_recent(self) -> None:
        files = self._recent()
        self.start_page.recent.set_files(files)
        self.backstage.recent.set_files(files)

    # ================================================================ preferences & recovery
    def apply_appearance(self) -> None:
        theme.apply_theme(QApplication.instance(), preferences.get(self.settings, "appearance"))
        self._sync_dark_mode()
        compact = preferences.get(self.settings, "ribbon") == "compact"
        self.ribbon.set_compact(compact)
        self.actions_["compact_ribbon"].setChecked(compact)

    def _toggle_compact_ribbon(self) -> None:
        self.settings.setValue("ribbon", "compact" if self.actions_["compact_ribbon"].isChecked() else "classic")
        self.apply_appearance()

    def _sync_dark_mode(self) -> None:
        self.actions_["dark_mode"].setChecked(theme.is_dark())

    def _toggle_dark_mode(self) -> None:
        self.settings.setValue("appearance", "dark" if self.actions_["dark_mode"].isChecked() else "light")
        self.apply_appearance()

    def show_preferences(self) -> None:
        if preferences.PreferencesDialog(self.settings, self).exec():
            self.apply_appearance()
            self._apply_autosave_interval()
            for i in range(self.tabs.count()):
                self.tabs.widget(i).view.retain_tools = preferences.get(self.settings, "retain_tools")

    def _apply_autosave_interval(self) -> None:
        minutes = preferences.get(self.settings, "autosave_minutes")
        if minutes > 0:
            self._autosave_timer.start(minutes * 60_000)
        else:
            self._autosave_timer.stop()

    def _autosave(self) -> None:
        for i in range(self.tabs.count()):
            tab = self.tabs.widget(i)
            if tab.doc.modified:
                try:
                    # Protected documents are parked with their own (or the pending) encryption, never
                    # decrypted. A state that cannot be protected is not parked; an earlier parked copy
                    # stays, as it is encrypted and the best recovery there is.
                    parked = tab.doc.protected_bytes()
                    if parked is None:
                        continue
                    data, protected = parked
                    self.recovery.save(tab.recovery_id, data, protected=protected,
                                       original_path=str(tab.doc.path) if tab.doc.path else None,
                                       name=tab.doc.display_name)
                except Exception:  # noqa: BLE001 — never interrupt the user for recovery problems
                    pass

    def make_default_pdf_app(self) -> None:
        from axentra import windows_integration as wi
        if not wi.supported():
            QMessageBox.information(self, APP_NAME, "Choose Axentra PDF as the default PDF app in your desktop's "
                                    "settings (for example: right-click a PDF → Open With → Other Application).")
            return
        if wi.is_default_pdf_app():
            QMessageBox.information(self, APP_NAME, "Axentra PDF is already your default PDF app.")
            return
        if not wi.make_default():
            QMessageBox.warning(self, APP_NAME, "Axentra PDF couldn't register itself with Windows. Right-click a "
                                "PDF, choose Open with → Choose another app, and pick Axentra PDF.")
            return
        self.statusBar().showMessage("In Windows Settings, click \"Set default\" for Axentra PDF", 15000)

    def offer_default_pdf_app(self) -> None:
        """Once, on Windows: offer to make Axentra the default PDF app (as other PDF editors do)."""
        from axentra import windows_integration as wi
        if not wi.supported() or not preferences.get(self.settings, "ask_default_pdf") or wi.is_default_pdf_app():
            return
        box = QMessageBox(QMessageBox.Icon.Question, APP_NAME,
                          "Axentra PDF isn't your default app for PDF files.\n\n"
                          "Make it the default? Windows will ask you to confirm with one click.", parent=self)
        yes = box.addButton("Make Default", QMessageBox.ButtonRole.AcceptRole)
        box.addButton("Not Now", QMessageBox.ButtonRole.RejectRole)
        never = box.addButton("Don't Ask Again", QMessageBox.ButtonRole.DestructiveRole)
        box.exec()
        if box.clickedButton() is never:
            self.settings.setValue("ask_default_pdf", False)
        elif box.clickedButton() is yes:
            self.settings.setValue("ask_default_pdf", False)
            self.make_default_pdf_app()

    def offer_recovery(self) -> None:
        pending = self.recovery.pending(exclude_pid=os.getpid())
        if not pending:
            return
        names = "\n".join(f"• {p.name}" for p in pending[:10])
        r = QMessageBox.question(self, "Recover Documents",
                                 f"{APP_NAME} closed unexpectedly. Recover these unsaved documents?\n\n{names}",
                                 QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No)
        for p in pending:
            if r == QMessageBox.StandardButton.Yes:
                try:
                    doc = self._open_recovered(p)
                except Exception:  # noqa: BLE001
                    self.recovery.discard(p.id)
                    continue
                if doc is None:   # password prompt cancelled: keep it for the next start
                    continue
                doc.untitled_name = f"{Path(p.name).stem} (Recovered).pdf"
                if p.original_path:
                    doc.path = None
                doc.mark_modified()
                self.add_document(doc)
            self.recovery.discard(p.id)

    def _open_recovered(self, p) -> PdfDocument | None:
        """Load parked recovery data. Protected data stays encrypted at rest and keeps its encryption when
        reopened, so it needs the password that was in effect when it was parked."""
        data = p.data_path.read_bytes()
        try:
            return PdfDocument(data=data)
        except PasswordRequired:
            pass
        prompt = (f"The recovered copy of {p.name} is password protected.\n"
                  "Enter its password (the one in effect when it was last autosaved):")
        while True:
            password, ok = QInputDialog.getText(self, "Recover Documents", prompt, QLineEdit.EchoMode.Password)
            if not ok:
                QMessageBox.information(self, "Recover Documents",
                                        f"The recovered copy of {p.name} was kept; it is offered again at "
                                        "the next start.")
                return None
            try:
                return PdfDocument(data=data, password=password)
            except PasswordRequired:
                prompt = f"Incorrect password for the recovered copy of {p.name}. Try again:"

    # ================================================================ backstage / view
    def show_backstage(self) -> None:
        self._refresh_recent()
        self._docks_visible = [d.isVisible() for d in self._docks]
        for d in self._docks:
            d.hide()
        self.pane_rail.hide()
        self.root.setCurrentIndex(1)

    def hide_backstage(self) -> None:
        if self.root.currentIndex() != 1:
            return
        self.root.setCurrentIndex(0)
        self.pane_rail.show()
        for d, vis in zip(self._docks, getattr(self, "_docks_visible", [True] * len(self._docks))):
            d.setVisible(vis)

    def keyPressEvent(self, event) -> None:
        if event.key() == Qt.Key.Key_Escape and self.root.currentIndex() == 1:
            self.hide_backstage()
            return
        super().keyPressEvent(event)

    def toggle_fullscreen(self) -> None:
        if self.isFullScreen():
            self.showNormal()
            self.ribbon.show()
            self.statusBar().show()
        else:
            self.showFullScreen()
            self.ribbon.hide()
            self.statusBar().hide()
        self.actions_["fullscreen"].setChecked(self.isFullScreen())

    def show_find(self) -> None:
        v = self._view()
        if v:
            self.find_bar.set_view(v)
            # The find box is a copyable text field: seed it from the selection only where copying is allowed.
            doc = self._doc()
            seed = v.selected_text().split("\n")[0][:100] if doc is None or doc.allows(Operation.COPY) else ""
            self.find_bar.show_bar(seed or None)

    def copy_text(self) -> None:
        v = self._view()
        if v is None:
            return
        try:
            copied = v.copy_selection()
        except EditNotPermitted as e:
            QMessageBox.warning(self, "Copy", str(e))
            return
        if copied:
            self._flash("Copied selected text")

    # ================================================================ page commands
    def rotate_pages(self, degrees: int) -> None:
        doc = self._doc()
        if doc:
            targets = self._target_pages()
            pages.rotate_pages(doc, targets, degrees)
            self._flash(f"Rotated {len(targets)} page(s)")

    def rotate_pages_dialog(self) -> None:
        doc = self._doc()
        if not doc:
            return
        dlg = PageRangeDialog("Rotate Pages", "Rotate which pages?", doc.page_count, self._target_pages(), self,
                              ["90° clockwise", "90° counter-clockwise", "180°"], "Direction:")
        if dlg.exec():
            pages.rotate_pages(doc, dlg.pages, [90, -90, 180][dlg.option.currentIndex()])

    def delete_pages(self) -> None:
        doc = self._doc()
        if not doc:
            return
        dlg = PageRangeDialog("Delete Pages", "Delete which pages?", doc.page_count, self._target_pages(), self)
        if not dlg.exec():
            return
        try:
            pages.delete_pages(doc, dlg.pages)
        except ValueError as e:
            self._error("Delete Pages", e)
            return
        self._flash(f"Deleted {len(dlg.pages)} page(s)")

    def duplicate_pages(self) -> None:
        doc = self._doc()
        if doc:
            pages.duplicate_pages(doc, self._target_pages())

    def move_pages(self, indices: list[int], dest: int) -> None:
        doc = self._doc()
        if doc:
            new = pages.move_pages(doc, indices, dest)
            if new:
                self._view().go_to_page(new[0])

    def insert_from_file(self) -> None:
        doc, v = self._doc(), self._view()
        if not doc:
            return
        if not self.permitted(Operation.ASSEMBLE, doc):
            return
        path, _ = QFileDialog.getOpenFileName(self, "Insert Pages From", str(self.last_dir()), OPEN_FILTER)
        if not path:
            return
        source = self.read_source(path, "Insert Pages")
        if source is None:
            return
        dlg = InsertPositionDialog(Path(path), doc.page_count, v.current_page, self)
        if not dlg.exec():
            return
        try:
            n = pages.insert_from_file(doc, source, dlg.position())
        except Exception as e:  # noqa: BLE001
            self._error("Insert Pages", e)
            return
        v.go_to_page(dlg.position())
        self._flash(f"Inserted {n} page(s)")

    def insert_blank(self) -> None:
        doc, v = self._doc(), self._view()
        if not doc:
            return
        dlg = InsertBlankDialog(doc.page_count, v.current_page, self)
        if dlg.exec():
            at = dlg.position()
            pages.insert_blank_pages(doc, at, dlg.count.value(), dlg.page_size(doc.page_size(v.current_page)))
            v.go_to_page(at)

    def extract_pages(self) -> None:
        doc = self._doc()
        if not doc or not self.permitted(Operation.COPY, doc):
            return
        dlg = PageRangeDialog("Extract Pages", "Save which pages as a new PDF?", doc.page_count,
                              self._target_pages(), self, ["Save to a file", "Open in a new tab"], "Then:")
        if not dlg.exec():
            return
        if dlg.option.currentIndex() == 1:
            with pymupdf.open() as new:
                for i in dlg.pages:
                    new.insert_pdf(doc.fitz, from_page=i, to_page=i)
                data = new.tobytes(garbage=3, deflate=True)
            nd = PdfDocument(data=data)
            nd.mark_modified()
            self.add_document(nd, title=f"{Path(doc.display_name).stem} (extract).pdf")
            return
        stem = doc.path.stem if doc.path else "document"
        suggested = str((doc.path.parent if doc.path else self.last_dir()) / f"{stem}_extract.pdf")
        out, _ = QFileDialog.getSaveFileName(self, "Save Extracted Pages", suggested, "PDF files (*.pdf)")
        if out:
            pages.extract_pages(doc, dlg.pages, out)
            self._flash(f"Extracted {len(dlg.pages)} page(s) to {Path(out).name}")

    def split_document(self) -> None:
        doc = self._doc()
        if not doc or not self.permitted(Operation.COPY, doc):
            return
        dlg = SplitDialog(doc.page_count, self)
        if not dlg.exec():
            return
        start = str(doc.path.parent) if doc.path else str(self.last_dir())
        out_dir = QFileDialog.getExistingDirectory(self, "Save Split Files To", start)
        if out_dir:
            files = pages.split_document(doc, dlg.every.value(), out_dir)
            self._flash(f"Created {len(files)} files in {out_dir}")

    def show_properties(self) -> None:
        doc = self._doc()
        if not doc:
            return
        dlg = PropertiesDialog(doc, self)
        if dlg.exec():
            changed = dlg.changed_metadata()
            if changed:
                doc.set_metadata(changed)

    # ================================================================ printing
    def print_document(self) -> None:
        doc, v = self._doc(), self._view()
        if not doc:
            return
        if not self.permitted(Operation.PRINT, doc):
            return
        printer = QPrinter(QPrinter.PrinterMode.HighResolution)
        printer.setDocName(doc.display_name)
        printer.setFromTo(1, doc.page_count)
        dlg = QPrintDialog(printer, self)
        dlg.setOption(QPrintDialog.PrintDialogOption.PrintCurrentPage, True)
        dlg.setMinMax(1, doc.page_count)
        if not dlg.exec():
            return
        if printer.printRange() == QPrinter.PrintRange.PageRange:
            indices = list(range(printer.fromPage() - 1, printer.toPage()))
        elif printer.printRange() == QPrinter.PrintRange.CurrentPage:
            indices = [v.current_page]
        else:
            indices = list(range(doc.page_count))
        dpi = min(printer.resolution(), 300)
        painter = QPainter()
        if not painter.begin(printer):
            self._error("Print", "Could not start the print job.")
            return
        QApplication.setOverrideCursor(Qt.CursorShape.WaitCursor)
        try:
            for n, i in enumerate(indices):
                if n:
                    printer.newPage()
                img = doc.render(i, dpi / 72.0)
                target = painter.viewport()
                size = img.size()
                size.scale(target.size(), Qt.AspectRatioMode.KeepAspectRatio)
                x = (target.width() - size.width()) // 2
                y = (target.height() - size.height()) // 2
                painter.setViewport(x, y, size.width(), size.height())
                painter.setWindow(img.rect())
                painter.drawImage(0, 0, img)
                painter.setViewport(target)
                painter.setWindow(target)
        finally:
            painter.end()
            QApplication.restoreOverrideCursor()
        self._flash(f"Sent {len(indices)} page(s) to {printer.printerName() or 'printer'}")

    # ================================================================ drag & drop
    def dragEnterEvent(self, event: QDragEnterEvent) -> None:
        if event.mimeData().hasUrls() and any(u.isLocalFile() for u in event.mimeData().urls()):
            event.acceptProposedAction()

    def dropEvent(self, event: QDropEvent) -> None:
        for url in event.mimeData().urls():
            if url.isLocalFile():
                self.open_path(url.toLocalFile())
        event.acceptProposedAction()
