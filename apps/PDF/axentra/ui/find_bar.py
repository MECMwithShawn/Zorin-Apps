"""Find bar: incremental document search with case / whole-word options."""

from __future__ import annotations

from PySide6.QtCore import Qt, QTimer, Signal
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QHBoxLayout, QLabel, QLineEdit, QToolButton, QWidget,
)

from axentra.core.text import SearchHit, search_page
from axentra.ui.icons import icon
from axentra.ui.page_view import PageView


class FindBar(QWidget):
    closed = Signal()

    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("FindBar")
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        h = QHBoxLayout(self)
        h.setContentsMargins(8, 4, 8, 4)
        self.edit = QLineEdit(self)
        self.edit.setPlaceholderText("Find in document…")
        self.edit.setClearButtonEnabled(True)
        self.edit.setMinimumWidth(260)
        self.prev_btn = QToolButton(self)
        self.prev_btn.setIcon(icon("prev"))
        self.prev_btn.setToolTip("Previous result (Shift+Enter)")
        self.next_btn = QToolButton(self)
        self.next_btn.setIcon(icon("next"))
        self.next_btn.setToolTip("Next result (Enter)")
        self.case = QCheckBox("Match case", self)
        self.whole = QCheckBox("Whole words", self)
        self.status = QLabel("", self)
        close = QToolButton(self)
        close.setIcon(icon("close"))
        close.setAutoRaise(True)
        for w in (QLabel("Find:"), self.edit, self.prev_btn, self.next_btn, self.case, self.whole,
                  self.status):
            h.addWidget(w)
        h.addStretch(1)
        h.addWidget(close)

        self.view: PageView | None = None
        self._hits: list[SearchHit] = []
        self._active = -1
        self._dirty = True
        self._debounce = QTimer(self)
        self._debounce.setSingleShot(True)
        self._debounce.setInterval(300)
        self._debounce.timeout.connect(self.run_search)

        self.edit.textChanged.connect(self._invalidate)
        self.case.toggled.connect(self._invalidate)
        self.whole.toggled.connect(self._invalidate)
        self.edit.returnPressed.connect(self.find_next)
        self.next_btn.clicked.connect(self.find_next)
        self.prev_btn.clicked.connect(self.find_prev)
        close.clicked.connect(self.hide_bar)

    def keyPressEvent(self, event) -> None:
        if event.key() == Qt.Key.Key_Escape:
            self.hide_bar()
        elif event.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter) and \
                event.modifiers() & Qt.KeyboardModifier.ShiftModifier:
            self.find_prev()
        else:
            super().keyPressEvent(event)

    def set_view(self, view: PageView | None) -> None:
        if self.view is not None and self.view is not view:
            self.view.set_search_hits([])
        self.view = view
        self._invalidate()

    def show_bar(self, text: str | None = None) -> None:
        self.show()
        if text:
            self.edit.setText(text)
        self.edit.setFocus()
        self.edit.selectAll()

    def hide_bar(self) -> None:
        self.hide()
        if self.view is not None:
            self.view.set_search_hits([])
            self.view.setFocus()
        self.closed.emit()

    def _invalidate(self) -> None:
        self._dirty = True
        if self.isVisible():
            self._debounce.start()

    def run_search(self) -> None:
        self._dirty = False
        self._hits, self._active = [], -1
        view = self.view
        query = self.edit.text()
        if view is None or not query.strip():
            self.status.setText("")
            if view:
                view.set_search_hits([])
            return
        doc = view.doc
        start = view.current_page
        for n in range(doc.page_count):
            for rects in search_page(doc.fitz[n], query, case_sensitive=self.case.isChecked(),
                                     whole_words=self.whole.isChecked()):
                self._hits.append(SearchHit(n, rects))
            if n % 25 == 24:
                self.status.setText(f"Searching… page {n + 1}/{doc.page_count}")
                QApplication.processEvents()
        if self._hits:
            # start at the first hit at/after the current page
            self._active = next((i for i, h in enumerate(self._hits) if h.page >= start), 0)
        self._update()

    def _update(self) -> None:
        if self.view is None:
            return
        self.view.set_search_hits(self._hits, self._active)
        if not self._hits:
            self.status.setText("No results")
        else:
            self.status.setText(f"{self._active + 1} of {len(self._hits)}")

    def find_next(self) -> None:
        if self._dirty:
            self.run_search()
            return
        if self._hits:
            self._active = (self._active + 1) % len(self._hits)
            self._update()

    def find_prev(self) -> None:
        if self._dirty:
            self.run_search()
            return
        if self._hits:
            self._active = (self._active - 1) % len(self._hits)
            self._update()
