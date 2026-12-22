"""A Office/Nitro-style ribbon: file button, tabs, groups of large and small commands."""

from __future__ import annotations

from typing import Sequence

from PySide6.QtCore import QSize, Qt, Signal
from PySide6.QtGui import QAction
from PySide6.QtWidgets import (
    QFrame, QHBoxLayout, QLabel, QMenu, QScrollArea, QSizePolicy, QStackedWidget, QTabBar, QToolButton,
    QVBoxLayout, QWidget,
)


class _RibbonButton(QToolButton):
    """Keeps a fixed label even when its action's text changes (an action has one text everywhere)."""

    def __init__(self, parent: QWidget, action: QAction, text: str | None):
        super().__init__(parent)
        self.setDefaultAction(action)
        self._fixed = text
        if text:
            self.setText(text)
            action.changed.connect(self._restore)  # bound slot: disconnected when the button is deleted

    def _restore(self) -> None:
        self.setText(self._fixed)


class RibbonGroup(QFrame):
    """A titled group of commands. Remembers what was added so it can be laid out again in either style:
    classic (large icon-over-label buttons and three-row columns) or compact (Nitro-style two rows of
    icon-beside-label buttons)."""

    ROWS_COMPACT = 2

    def __init__(self, title: str, parent: QWidget | None = None, compact: bool = False):
        super().__init__(parent)
        self.setObjectName("RibbonGroup")
        self.compact = compact
        self._entries: list[tuple] = []
        outer = QVBoxLayout(self)
        outer.setContentsMargins(8, 3, 8, 4)
        outer.setSpacing(2)
        label = QLabel(title)  # titles sit above their commands, as in Nitro
        label.setObjectName("RibbonGroupTitle")
        label.setAlignment(Qt.AlignmentFlag.AlignHCenter)
        outer.addWidget(label)
        self._row = QHBoxLayout()
        self._row.setSpacing(2)
        self._row.setContentsMargins(0, 0, 0, 0)
        outer.addLayout(self._row, 1)
        self._open_column: QVBoxLayout | None = None  # compact mode: the column still taking buttons

    # -- public API (callers don't keep the buttons; they're rebuilt when the style changes)
    def add_large(self, action: QAction, label: str | None = None,
                  menu: QMenu | None = None) -> QToolButton:
        self._entries.append(("large", action, label, menu))
        return self._place_large(action, label, menu)

    def add_small_column(self, actions: Sequence[QAction | None]) -> list[QToolButton]:
        self._entries.append(("small", list(actions)))
        return self._place_small(list(actions))

    def add_widget(self, widget: QWidget) -> None:
        self._entries.append(("widget", widget))
        self._close_column()
        self._row.addWidget(widget)

    def set_compact(self, compact: bool) -> None:
        if compact == self.compact:
            return
        self.compact = compact
        self._clear()
        for entry in self._entries:
            if entry[0] == "large":
                self._place_large(*entry[1:])
            elif entry[0] == "small":
                self._place_small(entry[1])
            else:
                self._close_column()
                self._row.addWidget(entry[1])
        self._close_column()

    # -- layout
    def _clear(self) -> None:
        keep = {id(e[1]) for e in self._entries if e[0] == "widget"}

        def drain(layout) -> None:
            while layout.count():
                item = layout.takeAt(0)
                w = item.widget()
                if w is not None and id(w) not in keep:
                    w.hide()
                    w.deleteLater()
                elif item.layout() is not None:
                    drain(item.layout())
        drain(self._row)
        self._open_column = None

    def _close_column(self) -> None:
        self._open_column = None

    def _button(self, action: QAction, label: str | None, menu: QMenu | None, large: bool) -> QToolButton:
        text = label or None
        if not large and "\n" in (label or action.text()):
            text = (label or action.text()).replace("\n", " ")
        btn = _RibbonButton(self, action, text)
        btn.setAutoRaise(True)
        if menu is not None:
            btn.setMenu(menu)
            btn.setPopupMode(QToolButton.ToolButtonPopupMode.MenuButtonPopup)
        if large:
            btn.setObjectName("RibbonLarge")
            btn.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextUnderIcon)
            btn.setIconSize(QSize(26, 26))
            btn.setSizePolicy(QSizePolicy.Policy.Preferred, QSizePolicy.Policy.Expanding)
            # never elide labels: size the button to its longest text line
            fm = btn.fontMetrics()
            shown = btn.text().replace("&&", "&")
            widest = max((fm.horizontalAdvance(line) for line in shown.split("\n")), default=0)
            btn.setMinimumWidth(max(54, widest + 14 + (14 if menu is not None else 0)))
        else:
            size = 18 if self.compact else 16
            btn.setObjectName("RibbonSmall")
            btn.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
            btn.setIconSize(QSize(size, size))
            btn.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        return btn

    def _compact_slot(self) -> QVBoxLayout:
        col = self._open_column
        if col is None or col.count() - 1 >= self.ROWS_COMPACT:  # minus the trailing stretch
            col = QVBoxLayout()
            col.setSpacing(2)
            col.setContentsMargins(0, 0, 0, 0)
            col.addStretch(1)  # keeps a lone button at the top
            self._row.addLayout(col)
            self._open_column = col
        return col

    def _place_large(self, action: QAction, label: str | None, menu: QMenu | None) -> QToolButton:
        btn = self._button(action, label, menu, large=not self.compact)
        if self.compact:
            col = self._compact_slot()
            col.insertWidget(col.count() - 1, btn)
        else:
            self._row.addWidget(btn)
        return btn

    def _place_small(self, actions: list[QAction | None]) -> list[QToolButton]:
        buttons = []
        if self.compact:
            for action in actions:
                if action is not None:
                    btn = self._button(action, None, None, large=False)
                    col = self._compact_slot()
                    col.insertWidget(col.count() - 1, btn)
                    buttons.append(btn)
            return buttons
        self._close_column()
        col = QVBoxLayout()
        col.setSpacing(0)
        col.setContentsMargins(0, 0, 0, 0)
        for action in actions:
            if action is None:
                col.addStretch(1)
                continue
            btn = self._button(action, None, None, large=False)
            col.addWidget(btn)
            buttons.append(btn)
        col.addStretch(1)
        self._row.addLayout(col)
        return buttons


class RibbonTab(QWidget):
    def __init__(self, parent: QWidget | None = None, compact: bool = False):
        super().__init__(parent)
        self.compact = compact
        self._layout = QHBoxLayout(self)
        self._layout.setContentsMargins(4, 2, 4, 2)
        self._layout.setSpacing(0)
        self._layout.addStretch(1)

    def add_group(self, title: str) -> RibbonGroup:
        group = RibbonGroup(title, self, compact=self.compact)
        self._layout.insertWidget(self._layout.count() - 1, group)
        return group


class _TabScroller(QScrollArea):
    """Holds one ribbon tab. Never forces the window wider: when the tab doesn't fit it scrolls sideways
    (arrow buttons or the mouse wheel) instead."""

    def __init__(self, tab: RibbonTab, parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("RibbonScroller")
        self.setFrameShape(QFrame.Shape.NoFrame)
        self.setWidgetResizable(True)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setAutoFillBackground(False)
        self.viewport().setAutoFillBackground(False)
        self.setWidget(tab)

    def minimumSizeHint(self) -> QSize:
        return QSize(0, self.widget().minimumSizeHint().height())

    def sizeHint(self) -> QSize:
        return QSize(0, self.widget().sizeHint().height())

    def wheelEvent(self, event) -> None:
        bar = self.horizontalScrollBar()
        if bar.maximum() > 0:
            delta = event.angleDelta()
            bar.setValue(bar.value() - (delta.y() or delta.x()))
            event.accept()
        else:
            super().wheelEvent(event)


class Ribbon(QWidget):
    file_requested = Signal()
    MIN_HEIGHTS = {False: 108, True: 86}  # panel height floor: classic, compact
    PANEL_CHROME = 12  # the panel's stylesheet margins and border
    SCROLL_STEP = 240

    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("Ribbon")
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        v.setSpacing(0)

        bar = QWidget(self)
        bar.setObjectName("RibbonBar")
        h = QHBoxLayout(bar)
        h.setContentsMargins(0, 2, 8, 2)
        h.setSpacing(0)
        self.file_button = QToolButton(bar)
        self.file_button.setObjectName("RibbonFile")
        self.file_button.setText("File")
        self.file_button.clicked.connect(self.file_requested)
        h.addWidget(self.file_button)
        self.tabs = QTabBar(bar)
        self.tabs.setObjectName("RibbonTabs")
        self.tabs.setDrawBase(False)
        self.tabs.setExpanding(False)
        self.tabs.setUsesScrollButtons(True)
        self.tabs.setElideMode(Qt.TextElideMode.ElideNone)
        h.addWidget(self.tabs, 0)
        h.addStretch(1)
        self.quick_access = QHBoxLayout()
        self.quick_access.setSpacing(0)
        h.addLayout(self.quick_access)
        v.addWidget(bar)

        self.panel = QFrame(self)
        self.panel.setObjectName("RibbonPanel")
        p = QHBoxLayout(self.panel)
        p.setContentsMargins(0, 0, 0, 0)
        p.setSpacing(0)
        self.scroll_left = self._arrow("‹", -1)
        self.stack = QStackedWidget(self.panel)
        self.stack.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Preferred)
        self.scroll_right = self._arrow("›", 1)
        p.addWidget(self.scroll_left)
        p.addWidget(self.stack, 1)
        p.addWidget(self.scroll_right)
        self.compact = False
        self.panel.setFixedHeight(self.MIN_HEIGHTS[False])
        v.addWidget(self.panel)

        self.tabs.currentChanged.connect(self._on_tab)
        self.tabs.tabBarDoubleClicked.connect(self.toggle_collapsed)

    def _arrow(self, text: str, direction: int) -> QToolButton:
        b = QToolButton(self.panel)
        b.setObjectName("RibbonScroll")
        b.setText(text)
        b.setAutoRaise(True)
        b.setAutoRepeat(True)
        b.setSizePolicy(QSizePolicy.Policy.Fixed, QSizePolicy.Policy.Expanding)
        b.clicked.connect(lambda: self._scroll(direction))
        b.hide()
        return b

    def _current_scroller(self) -> _TabScroller | None:
        return self.stack.currentWidget()

    def _scroll(self, direction: int) -> None:
        sc = self._current_scroller()
        if sc is not None:
            bar = sc.horizontalScrollBar()
            bar.setValue(bar.value() + direction * self.SCROLL_STEP)

    def _update_arrows(self) -> None:
        sc = self._current_scroller()
        bar = sc.horizontalScrollBar() if sc is not None else None
        self.scroll_left.setVisible(bool(bar) and bar.value() > bar.minimum())
        self.scroll_right.setVisible(bool(bar) and bar.value() < bar.maximum())

    def set_compact(self, compact: bool) -> None:
        """Switch every group between classic and compact (two-row) layout."""
        self.compact = compact
        self._fit_height()
        for i in range(self.stack.count()):
            tab = self.stack.widget(i).widget()
            tab.compact = compact
            for group in tab.findChildren(RibbonGroup):
                group.set_compact(compact)

    def _fit_height(self) -> None:
        """Size the panel to its tallest tab, so larger text never clips the bottom row."""
        tallest = max((self.stack.widget(i).widget().sizeHint().height() for i in range(self.stack.count())),
                      default=0)
        self.panel.setFixedHeight(max(self.MIN_HEIGHTS[self.compact], tallest + self.PANEL_CHROME))

    def showEvent(self, event) -> None:
        self._fit_height()
        super().showEvent(event)

    def add_tab(self, title: str) -> RibbonTab:
        tab = RibbonTab(None, compact=self.compact)
        scroller = _TabScroller(tab, self.stack)
        bar = scroller.horizontalScrollBar()
        bar.rangeChanged.connect(lambda *_: self._update_arrows())
        bar.valueChanged.connect(lambda *_: self._update_arrows())
        self.stack.addWidget(scroller)
        self.tabs.addTab(title)
        return tab

    def tab_widget(self, title: str) -> RibbonTab | None:
        for i in range(self.tabs.count()):
            if self.tabs.tabText(i) == title:
                return self.stack.widget(i).widget()
        return None

    def add_quick_access(self, action: QAction) -> None:
        from axentra.ui.icons import icon
        btn = QToolButton(self)
        btn.setObjectName("QuickAccess")
        btn.setIcon(icon(action.property("icon_name")))
        btn.setAutoRaise(True)
        btn.setIconSize(QSize(18, 18))
        btn.clicked.connect(action.trigger)

        def sync() -> None:
            btn.setEnabled(action.isEnabled())
            btn.setToolTip(action.toolTip())
        action.changed.connect(sync)
        sync()
        self.quick_access.addWidget(btn)

    def _on_tab(self, index: int) -> None:
        self.stack.setCurrentIndex(index)
        if not self.panel.isVisible():
            self.panel.setVisible(True)
        self._update_arrows()

    def toggle_collapsed(self) -> None:
        self.panel.setVisible(not self.panel.isVisible())

    def select_tab(self, title: str) -> None:
        for i in range(self.tabs.count()):
            if self.tabs.tabText(i) == title:
                self.tabs.setCurrentIndex(i)
                return
