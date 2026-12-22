"""File 'backstage' view and the start page shown when no document is open."""

from __future__ import annotations

from pathlib import Path

from PySide6.QtCore import QSize, Qt, Signal
from PySide6.QtGui import QAction
from PySide6.QtWidgets import (
    QButtonGroup, QHBoxLayout, QLabel, QListWidget, QListWidgetItem, QPushButton, QSizePolicy,
    QToolButton,
    QVBoxLayout, QWidget,
)

from axentra.ui.icons import icon


class RecentList(QListWidget):
    open_requested = Signal(str)

    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("RecentList")
        self.setIconSize(QSize(28, 28))
        self.itemActivated.connect(lambda it: self.open_requested.emit(it.data(Qt.ItemDataRole.UserRole)))
        self.itemClicked.connect(lambda it: self.open_requested.emit(it.data(Qt.ItemDataRole.UserRole)))

    def set_files(self, files: list[str]) -> None:
        self.clear()
        for f in files:
            p = Path(f)
            item = QListWidgetItem(icon("document"), f"{p.name}\n{p.parent}")
            item.setData(Qt.ItemDataRole.UserRole, f)
            item.setToolTip(f)
            if not p.exists():
                item.setForeground(Qt.GlobalColor.gray)
            self.addItem(item)
        if not files:
            item = QListWidgetItem("No recent documents")
            item.setFlags(Qt.ItemFlag.NoItemFlags)
            self.addItem(item)


class Backstage(QWidget):
    back_requested = Signal()

    def __init__(self, actions: dict[str, QAction], parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("Backstage")
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        h = QHBoxLayout(self)
        h.setContentsMargins(0, 0, 0, 0)
        h.setSpacing(0)

        nav = QWidget(self)
        nav.setObjectName("BackstageNav")
        nav.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        nav.setFixedWidth(200)
        nv = QVBoxLayout(nav)
        nv.setContentsMargins(0, 8, 0, 8)
        nv.setSpacing(0)
        back = QToolButton(nav)
        back.setIcon(icon("prev", "#FFFFFF"))
        back.setText("  Back")
        back.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        back.clicked.connect(self.back_requested)
        nv.addWidget(back)
        nv.addSpacing(12)

        self._group = QButtonGroup(self)
        recent_btn = self._nav_button(nav, "Recent", "recent")
        recent_btn.setCheckable(True)
        recent_btn.setChecked(True)
        nv.addWidget(recent_btn)
        for name in ("new", "open", "save", "save_as", "print", "properties", "close"):
            nv.addWidget(self._action_button(nav, actions[name]))
        nv.addStretch(1)
        for name in ("about", "exit"):
            nv.addWidget(self._action_button(nav, actions[name]))
        h.addWidget(nav)

        body = QWidget(self)
        bv = QVBoxLayout(body)
        bv.setContentsMargins(40, 30, 40, 30)
        title = QLabel("Recent Documents")
        title.setObjectName("BackstageTitle")
        bv.addWidget(title)
        self.recent = RecentList(body)
        bv.addWidget(self.recent, 1)
        browse = QPushButton(icon("open"), "  Browse…")
        browse.clicked.connect(actions["open"].trigger)
        row = QHBoxLayout()
        row.addWidget(browse)
        row.addStretch(1)
        bv.addLayout(row)
        h.addWidget(body, 1)

    def _nav_button(self, parent: QWidget, text: str, icon_name: str) -> QToolButton:
        b = QToolButton(parent)
        b.setText("  " + text)
        b.setIcon(icon(icon_name, "#FFFFFF"))
        b.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        b.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        self._group.addButton(b)
        return b

    def _action_button(self, parent: QWidget, action: QAction) -> QToolButton:
        b = QToolButton(parent)
        b.setText("  " + action.text().replace("&", "").replace("…", ""))
        b.setIcon(icon(action.property("icon_name") or "document", "#FFFFFF"))
        b.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        b.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        b.setEnabled(action.isEnabled())
        action.changed.connect(lambda: b.setEnabled(action.isEnabled()))

        def run():
            self.back_requested.emit()
            action.trigger()
        b.clicked.connect(run)
        return b


class StartPage(QWidget):
    def __init__(self, actions: dict[str, QAction], parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("StartPage")
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        outer = QVBoxLayout(self)
        outer.addStretch(1)
        card = QWidget(self)
        card.setMaximumWidth(720)
        card.setObjectName("StartCard")
        card.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        cv = QVBoxLayout(card)
        cv.setContentsMargins(32, 28, 32, 28)
        title = QLabel("Welcome to Axentra PDF")
        title.setObjectName("StartTitle")
        cv.addWidget(title)
        hint = QLabel("Open a document, drop files here, or pick one you worked on recently.")
        hint.setObjectName("StartHint")
        cv.addWidget(hint)
        row = QHBoxLayout()
        for name in ("open", "new", "merge"):
            a = actions[name]
            b = QPushButton(icon(a.property("icon_name")), "  " + a.text().replace("&", "").replace("…", ""))
            b.setMinimumHeight(36)
            b.clicked.connect(a.trigger)
            row.addWidget(b)
        row.addStretch(1)
        cv.addLayout(row)
        cv.addSpacing(10)
        lab = QLabel("Recent")
        lab.setStyleSheet("font-weight: 600; color: #475569;")
        cv.addWidget(lab)
        self.recent = RecentList(card)
        self.recent.setMinimumHeight(260)
        cv.addWidget(self.recent)
        h = QHBoxLayout()
        h.addStretch(1)
        h.addWidget(card, 4)
        h.addStretch(1)
        outer.addLayout(h)
        outer.addStretch(2)
