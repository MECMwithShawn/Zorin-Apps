"""Left-side navigation panes: page thumbnails and bookmarks."""

from __future__ import annotations

from PySide6.QtCore import QRect, QSize, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QDropEvent, QIcon, QPainter, QPen, QPixmap, QResizeEvent
from PySide6.QtWidgets import (
    QAbstractItemView, QListView, QListWidget, QListWidgetItem, QStyle, QStyledItemDelegate,
    QStyleOptionViewItem, QToolBar, QTreeWidget, QTreeWidgetItem, QVBoxLayout, QWidget,
)

import pymupdf

from axentra.core.document import Operation, PdfDocument
from axentra.ui import theme

THUMB_WIDTH = 120
LABEL_HEIGHT = 20


class _ThumbDelegate(QStyledItemDelegate):
    """Page image with its number underneath; selection is an accent outline, not a tint over the page."""

    def sizeHint(self, option: QStyleOptionViewItem, index) -> QSize:
        icon_size = option.decorationSize
        grid = self.parent().gridSize() if self.parent() is not None else QSize()
        width = grid.width() if grid.isValid() else icon_size.width() + 16  # fill the cell so pages centre
        return QSize(width, icon_size.height() + LABEL_HEIGHT + 12)

    def paint(self, p: QPainter, option: QStyleOptionViewItem, index) -> None:
        selected = bool(option.state & QStyle.StateFlag.State_Selected)
        hover = bool(option.state & QStyle.StateFlag.State_MouseOver)
        icon: QIcon = index.data(Qt.ItemDataRole.DecorationRole)
        pm = icon.pixmap(option.decorationSize) if icon else QPixmap()
        dpr = pm.devicePixelRatio() or 1.0
        w, h = int(pm.width() / dpr), int(pm.height() / dpr)
        r = option.rect
        page = QRect(r.x() + (r.width() - w) // 2, r.y() + 6, w, h)
        p.save()
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        if selected or hover:
            pen = QPen(QColor(theme.color("accent" if selected else "border")), 2.5 if selected else 1.5)
            p.setPen(pen)
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.drawRoundedRect(page.adjusted(-4, -4, 4, 4), 4, 4)
        p.drawPixmap(page, pm)
        label = QRect(r.x(), page.bottom() + 4, r.width(), LABEL_HEIGHT)
        font = p.font()
        font.setBold(selected)
        p.setFont(font)
        p.setPen(QColor(theme.color("accent_text" if selected else "muted")))
        p.drawText(label, Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignVCenter, index.data() or "")
        p.restore()


class ThumbnailPane(QListWidget):
    """Page thumbnails. Click to navigate, multi-select for page commands, drag to reorder."""

    page_activated = Signal(int)
    pages_moved = Signal(list, int)   # (indices, destination)

    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setObjectName("Thumbnails")
        self.setItemDelegate(_ThumbDelegate(self))
        self.setMouseTracking(True)
        self.setViewMode(QListView.ViewMode.IconMode)
        self.setFlow(QListView.Flow.TopToBottom)
        self.setWrapping(False)
        self.setResizeMode(QListView.ResizeMode.Adjust)
        self.setMovement(QListView.Movement.Snap)
        self.setIconSize(QSize(THUMB_WIDTH, int(THUMB_WIDTH * 1.42)))
        self.setSpacing(2)
        self.setUniformItemSizes(False)
        self.setSelectionMode(QAbstractItemView.SelectionMode.ExtendedSelection)
        self.setDragDropMode(QAbstractItemView.DragDropMode.InternalMove)
        self.setDefaultDropAction(Qt.DropAction.MoveAction)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setMinimumWidth(THUMB_WIDTH + 40)
        self.doc: PdfDocument | None = None
        self._pending: list[int] = []
        self._timer = QTimer(self)
        self._timer.setInterval(0)
        self._timer.timeout.connect(self._render_next)
        self.itemClicked.connect(lambda item: self.page_activated.emit(self.row(item)))
        self.verticalScrollBar().valueChanged.connect(lambda _: self._prioritize_visible())

    def resizeEvent(self, event: QResizeEvent) -> None:
        # one centred column (more if the pane is wide enough), like Nitro's page panel
        super().resizeEvent(event)
        cell = THUMB_WIDTH + 24
        cols = max(1, self.viewport().width() // cell)
        self.setGridSize(QSize(self.viewport().width() // cols - 2, int(THUMB_WIDTH * 1.42) + LABEL_HEIGHT + 20))
        self.setFlow(QListView.Flow.LeftToRight if cols > 1 else QListView.Flow.TopToBottom)
        self.setWrapping(cols > 1)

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

    def rebuild(self) -> None:
        current = self.currentRow()
        self.clear()
        self._pending = []
        if self.doc is None:
            self._timer.stop()
            return
        blank = self._placeholder()
        for i in range(self.doc.page_count):
            item = QListWidgetItem(blank, self.doc.page_label(i))
            item.setTextAlignment(Qt.AlignmentFlag.AlignHCenter)
            item.setFlags(item.flags() | Qt.ItemFlag.ItemIsDragEnabled)
            self.addItem(item)
        self._pending = list(range(self.doc.page_count))
        if 0 <= current < self.count():
            self.setCurrentRow(current)
        self._prioritize_visible()
        self._timer.start()

    def _placeholder(self) -> QIcon:
        pm = QPixmap(THUMB_WIDTH, int(THUMB_WIDTH * 1.3))
        pm.fill(QColor("#FFFFFF"))  # pages are paper-white in both themes
        p = QPainter(pm)
        p.setPen(QColor("#D5DAE1"))
        p.drawRect(pm.rect().adjusted(0, 0, -1, -1))
        p.end()
        return QIcon(pm)

    def _prioritize_visible(self) -> None:
        if not self._pending:
            return
        first = self.indexAt(self.viewport().rect().topLeft()).row()
        if first < 0:
            return
        visible = [i for i in range(first, first + 12) if i in self._pending]
        self._pending = visible + [i for i in self._pending if i not in visible]

    def _render_next(self) -> None:
        if not self._pending or self.doc is None:
            self._timer.stop()
            return
        i = self._pending.pop(0)
        if i >= self.count() or i >= self.doc.page_count:
            return
        w, h = self.doc.page_size(i)
        dpr = self.devicePixelRatioF()
        scale = THUMB_WIDTH * dpr / max(w, 1)
        img = self.doc.render(i, scale)
        img.setDevicePixelRatio(dpr)
        pm = QPixmap.fromImage(img)
        p = QPainter(pm)
        p.setPen(QColor("#B8C0CA"))
        p.drawRect(0, 0, int(pm.width() / dpr) - 1, int(pm.height() / dpr) - 1)
        p.end()
        self.item(i).setIcon(QIcon(pm))

    def select_page(self, index: int) -> None:
        if 0 <= index < self.count() and self.currentRow() != index:
            self.blockSignals(True)
            self.setCurrentRow(index)
            self.blockSignals(False)
            self.scrollToItem(self.item(index))

    def selected_pages(self) -> list[int]:
        return sorted(self.row(it) for it in self.selectedItems())

    def dropEvent(self, event: QDropEvent) -> None:
        # Translate the drop into a document page move instead of letting Qt reorder items.
        moving = self.selected_pages()
        target = self.indexAt(event.position().toPoint())
        dest = target.row() if target.isValid() else self.count()
        if target.isValid():
            rect = self.visualRect(target)
            if event.position().y() > rect.center().y():
                dest += 1
        event.setDropAction(Qt.DropAction.IgnoreAction)
        event.accept()
        if moving:
            self.pages_moved.emit(moving, dest)


class BookmarkPane(QWidget):
    """Bookmark (outline) tree with editing: add, rename, delete, reorder, indent/outdent."""

    page_activated = Signal(int, object)  # page index, optional target point (PDF coords)

    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        from axentra.ui.icons import icon
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        v.setSpacing(0)
        bar = QToolBar(self)
        bar.setIconSize(QSize(16, 16))
        self.add_act = bar.addAction(icon("bookmark"), "Add bookmark for the current page", self.add_bookmark)
        bar.addAction(icon("textbox"), "Rename", self.rename)
        bar.addAction(icon("trash"), "Delete", self.delete)
        bar.addSeparator()
        bar.addAction(icon("prev"), "Outdent", lambda: self._shift(-1))
        bar.addAction(icon("next"), "Indent", lambda: self._shift(1))
        bar.addAction(icon("chevron-down"), "Move down", lambda: self._move(1))
        up = bar.addAction(icon("chevron-down"), "Move up", lambda: self._move(-1))
        up.setIcon(icon("export"))
        v.addWidget(bar)
        self.tree = QTreeWidget(self)
        self.tree.setHeaderHidden(True)
        self.tree.setColumnCount(1)
        self.tree.setEditTriggers(QAbstractItemView.EditTrigger.EditKeyPressed)
        self.tree.itemActivated.connect(self._activate)
        self.tree.itemClicked.connect(self._activate)
        self.tree.itemChanged.connect(lambda *_: self._commit())
        v.addWidget(self.tree)
        self.doc: PdfDocument | None = None
        self.view = None
        self._building = False

    def set_document(self, doc: PdfDocument | None, view=None) -> None:
        if self.doc is not None:
            try:
                self.doc.changed.disconnect(self.rebuild)
            except (RuntimeError, TypeError):
                pass
        self.doc = doc
        self.view = view
        if doc is not None:
            doc.changed.connect(self.rebuild)
        self.rebuild()

    def rebuild(self) -> None:
        self._building = True
        self.tree.clear()
        if self.doc is not None:
            stack: list[QTreeWidgetItem | None] = [None]
            for entry in self.doc.fitz.get_toc(simple=False):
                level, title, page = entry[0], entry[1], entry[2]
                dest = entry[3] if len(entry) > 3 else {}
                while len(stack) > level:
                    stack.pop()
                while len(stack) < level:
                    stack.append(stack[-1])
                parent = stack[-1]
                point = dest.get("to") if isinstance(dest, dict) else None
                item = self._make_item(title, page - 1, point)
                if parent is None:
                    self.tree.addTopLevelItem(item)
                else:
                    parent.addChild(item)
                stack.append(item)
            self.tree.expandToDepth(0)
        self._building = False

    def _make_item(self, title: str, page: int, point) -> QTreeWidgetItem:
        item = QTreeWidgetItem([title])
        item.setFlags(item.flags() | Qt.ItemFlag.ItemIsEditable)
        item.setData(0, Qt.ItemDataRole.UserRole, (page, point))
        return item

    def _activate(self, item: QTreeWidgetItem) -> None:
        data = item.data(0, Qt.ItemDataRole.UserRole)
        if data and data[0] >= 0:
            self.page_activated.emit(data[0], data[1])

    # ------------------------------------------------------------------ editing
    def _toc(self) -> list:
        out = []

        def walk(item: QTreeWidgetItem, level: int) -> None:
            page, point = item.data(0, Qt.ItemDataRole.UserRole)
            entry = [level, item.text(0), page + 1]
            if point is not None:
                entry.append({"kind": pymupdf.LINK_GOTO, "page": page, "to": pymupdf.Point(point), "zoom": 0})
            out.append(entry)
            for i in range(item.childCount()):
                walk(item.child(i), level + 1)
        for i in range(self.tree.topLevelItemCount()):
            walk(self.tree.topLevelItem(i), 1)
        return out

    def _path(self, item: QTreeWidgetItem | None) -> list[int]:
        path = []
        while item is not None:
            parent = item.parent()
            path.insert(0, (parent or self.tree.invisibleRootItem()).indexOfChild(item))
            item = parent
        return path

    def _commit(self, select: QTreeWidgetItem | None = None) -> None:
        if self._building or self.doc is None:
            return
        path = self._path(select or self.tree.currentItem())
        toc = self._toc()
        with self.doc.edit("Edit bookmarks", Operation.ASSEMBLE) as d:
            d.set_toc(toc)
        item = self.tree.invisibleRootItem()
        for i in path:
            if i >= item.childCount():
                break
            item = item.child(i)
        if item is not self.tree.invisibleRootItem():
            self.tree.setCurrentItem(item)

    def add_bookmark(self) -> None:
        if self.doc is None or self.view is None:
            return
        page = self.view.current_page
        title = self.view.selected_text().split("\n")[0].strip()[:120] or f"Page {self.doc.page_label(page)}"
        item = self._make_item(title, page, None)
        cur = self.tree.currentItem()
        self._building = True
        if cur is not None and cur.parent() is not None:
            cur.parent().insertChild(cur.parent().indexOfChild(cur) + 1, item)
        elif cur is not None:
            self.tree.insertTopLevelItem(self.tree.indexOfTopLevelItem(cur) + 1, item)
        else:
            self.tree.addTopLevelItem(item)
        self._building = False
        self._commit(select=item)

    def rename(self) -> None:
        item = self.tree.currentItem()
        if item is not None:
            self.tree.editItem(item)

    def delete(self) -> None:
        item = self.tree.currentItem()
        if item is None:
            return
        self._building = True
        (item.parent() or self.tree.invisibleRootItem()).removeChild(item)
        self._building = False
        self._commit()

    def _move(self, delta: int) -> None:
        item = self.tree.currentItem()
        if item is None:
            return
        parent = item.parent() or self.tree.invisibleRootItem()
        i = parent.indexOfChild(item)
        j = i + delta
        if not 0 <= j < parent.childCount():
            return
        self._building = True
        parent.takeChild(i)
        parent.insertChild(j, item)
        self._building = False
        self._commit(select=item)

    def _shift(self, delta: int) -> None:
        item = self.tree.currentItem()
        if item is None:
            return
        parent = item.parent() or self.tree.invisibleRootItem()
        i = parent.indexOfChild(item)
        self._building = True
        if delta > 0 and i > 0:          # indent: become last child of previous sibling
            prev = parent.child(i - 1)
            parent.takeChild(i)
            prev.addChild(item)
            prev.setExpanded(True)
        elif delta < 0 and item.parent() is not None:   # outdent: move after parent
            grand = item.parent().parent() or self.tree.invisibleRootItem()
            pi = grand.indexOfChild(item.parent())
            parent.takeChild(i)
            grand.insertChild(pi + 1, item)
        else:
            self._building = False
            return
        self._building = False
        self._commit(select=item)
