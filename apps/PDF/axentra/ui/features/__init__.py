"""Feature modules. Each Feature contributes actions, dialogs and panes; the main window lays out the ribbon."""

from __future__ import annotations

from typing import TYPE_CHECKING, Callable

from PySide6.QtGui import QAction

if TYPE_CHECKING:
    from axentra.core.document import PdfDocument
    from axentra.ui.doc_tab import DocumentTab
    from axentra.ui.main_window import MainWindow
    from axentra.ui.page_view import PageView


class Feature:
    name: str | None = None  # how the main window finds this feature
    doc_actions: tuple[str, ...] = ()     # enabled only with an open document

    def __init__(self, win: "MainWindow"):
        self.win = win

    # -- lifecycle hooks
    def create_actions(self) -> None: ...
    def create_panes(self) -> None: ...
    def tab_added(self, tab: "DocumentTab") -> None: ...
    def tab_changed(self, tab: "DocumentTab | None") -> None: ...
    def update_actions(self, tab: "DocumentTab | None") -> None: ...
    def context_menu(self, menu, view: "PageView", hit) -> None: ...

    # -- helpers
    def act(self, name: str, text: str, icon: str | None, slot: Callable[[], object], **kw) -> QAction:
        return self.win._act(name, text, icon, slot, **kw)

    def a(self, name: str) -> QAction:
        return self.win.actions_[name]

    @property
    def tab(self) -> "DocumentTab | None":
        return self.win._tab()

    @property
    def doc(self) -> "PdfDocument | None":
        return self.win._doc()

    @property
    def view(self) -> "PageView | None":
        return self.win._view()

    @property
    def author(self) -> str:
        return self.win.author

    def flash(self, text: str) -> None:
        self.win._flash(text)

    def error(self, title: str, err) -> None:
        self.win._error(title, err)
