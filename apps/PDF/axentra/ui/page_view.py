"""The document canvas: lays out, renders, zooms and scrolls PDF pages, and routes mouse input
to the active tool (hand / select / a pluggable Interaction)."""

from __future__ import annotations

import bisect
from collections import OrderedDict
from dataclasses import dataclass, field
from enum import Enum

import pymupdf
from PySide6.QtCore import QPoint, QPointF, QRectF, QSizeF, Qt, QTimer, Signal
from PySide6.QtGui import (
    QColor, QContextMenuEvent, QCursor, QGuiApplication, QImage, QKeyEvent, QMouseEvent, QPainter,
    QPaintEvent, QPen, QResizeEvent, QWheelEvent,
)
from PySide6.QtWidgets import QAbstractScrollArea, QWidget

from axentra.core.document import Operation, PdfDocument
from axentra.core.text import SearchHit, TextSelection, nearest_word, page_words
from axentra.ui import theme

ZOOM_STEPS = [0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0,
              2.5, 3.0, 4.0, 6.0, 8.0]

SKIP_SELECT_TYPES = {pymupdf.PDF_ANNOT_POPUP, pymupdf.PDF_ANNOT_WIDGET, pymupdf.PDF_ANNOT_LINK}


class ViewMode(Enum):
    SINGLE = "single"
    CONTINUOUS = "continuous"
    FACING = "facing"
    CONTINUOUS_FACING = "continuous-facing"

    @property
    def continuous(self) -> bool:
        return self in (ViewMode.CONTINUOUS, ViewMode.CONTINUOUS_FACING)

    @property
    def facing(self) -> bool:
        return self in (ViewMode.FACING, ViewMode.CONTINUOUS_FACING)


class FitMode(Enum):
    NONE = "none"
    WIDTH = "width"
    PAGE = "page"
    HEIGHT = "height"


class Tool(Enum):
    HAND = "hand"
    SELECT = "select"


@dataclass
class PageHit:
    index: int
    rect: QRectF               # page rect in content coordinates
    point: pymupdf.Point       # unrotated PDF coordinates


@dataclass
class PageMeta:
    links: list[dict] = field(default_factory=list)
    widgets: list[tuple[int, pymupdf.Rect, int]] = field(default_factory=list)   # xref, rect, field type
    annots: list[tuple[int, pymupdf.Rect, int]] = field(default_factory=list)    # xref, rect, annot type


class PageView(QAbstractScrollArea):
    current_page_changed = Signal(int)
    zoom_changed = Signal(float)
    selection_changed = Signal(bool)
    view_state_changed = Signal()                 # mode / fit / rotation / tool
    link_clicked = Signal(int, object)            # page, link dict
    widget_clicked = Signal(int, int)             # page, widget xref
    annotation_selected = Signal(object)          # (page, xref) | None
    annotation_activated = Signal(int, int)       # double-click: page, xref
    annotation_moved = Signal(int, int, float, float)
    annotation_delete_requested = Signal(int, int)
    context_menu_requested = Signal(QPoint, object)  # global pos, PageHit | None
    interaction_finished = Signal()

    MARGIN = 16
    GAP = 12
    MIN_ZOOM, MAX_ZOOM = 0.05, 8.0
    CACHE_BYTES = 320 * 1024 * 1024

    def __init__(self, doc: PdfDocument, parent: QWidget | None = None):
        super().__init__(parent)
        self.doc = doc
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.viewport().setMouseTracking(True)
        self.verticalScrollBar().setSingleStep(40)
        self.horizontalScrollBar().setSingleStep(40)
        self.verticalScrollBar().valueChanged.connect(self._on_scrolled)

        self._zoom = 1.0
        self._fit = FitMode.WIDTH
        self._mode = ViewMode.CONTINUOUS
        self._rotation = 0
        self._tool = Tool.HAND
        self._current = 0
        self._sizes: list[tuple[float, float]] = []
        self._rects: list[tuple[int, QRectF]] = []
        self._content = QSizeF(0, 0)
        self._cache: OrderedDict[tuple, QImage] = OrderedDict()
        self._cache_bytes = 0
        self._meta: dict[tuple[int, int], PageMeta] = {}
        self._hits: list[SearchHit] = []
        self._active_hit = -1
        self._selection: TextSelection | None = None
        self._drag_origin: QPoint | None = None
        self._drag_scroll = (0, 0)
        self._dragged = False
        self._selecting = False
        self._pending_click: tuple[str, int, object] | None = None   # ("link"/"widget", page, payload)
        self._annot: tuple[int, int] | None = None                   # selected (page, xref)
        self._annot_drag: tuple[pymupdf.Point, pymupdf.Point] | None = None
        self.highlight_fields = False
        self.retain_tools = False
        self._interaction = None
        self.extra_painters: list = []   # callables(painter, view) for feature overlays

        doc.changed.connect(self._on_doc_changed)
        self._reload_sizes()
        self._update_cursor()
        QTimer.singleShot(0, self._relayout_keep_page)

    # ================================================================ properties
    @property
    def zoom(self) -> float:
        return self._zoom

    @property
    def fit_mode(self) -> FitMode:
        return self._fit

    @property
    def view_mode(self) -> ViewMode:
        return self._mode

    @property
    def rotation(self) -> int:
        return self._rotation

    @property
    def tool(self) -> Tool:
        return self._tool

    @property
    def interaction(self):
        return self._interaction

    @property
    def current_page(self) -> int:
        return self._current

    @property
    def has_selection(self) -> bool:
        return bool(self._selection and self._selection.selected)

    @property
    def selection(self) -> TextSelection | None:
        return self._selection if self.has_selection else None

    @property
    def selected_annotation(self) -> tuple[int, int] | None:
        return self._annot

    def _px_per_pt(self) -> float:
        return self._zoom * self.logicalDpiX() / 72.0

    # ================================================================ layout
    def _reload_sizes(self) -> None:
        self._sizes = [self.doc.page_size(i) for i in range(self.doc.page_count)]
        self._current = min(self._current, max(self.doc.page_count - 1, 0))

    def _display_size(self, index: int, px: float | None = None) -> tuple[float, float]:
        w, h = self._sizes[index]
        if self._rotation in (90, 270):
            w, h = h, w
        px = self._px_per_pt() if px is None else px
        return w * px, h * px

    def _rows(self) -> list[list[int]]:
        n = len(self._sizes)
        if n == 0:
            return []
        if self._mode.facing:
            rows = [list(range(i, min(i + 2, n))) for i in range(0, n, 2)]
        else:
            rows = [[i] for i in range(n)]
        if self._mode.continuous:
            return rows
        for row in rows:
            if self._current in row:
                return [row]
        return [rows[0]]

    def _relayout(self) -> None:
        if self._fit is not FitMode.NONE:
            self._apply_fit()
        rows = self._rows()
        vw = self.viewport().width()
        sizes = [[self._display_size(i) for i in row] for row in rows]
        row_w = [sum(w for w, _ in r) + self.GAP * (len(r) - 1) for r in sizes]
        width = max(row_w, default=0) + 2 * self.MARGIN
        full_w = max(width, vw)
        rects: list[tuple[int, QRectF]] = []
        y = self.MARGIN
        for row, rs, rw in zip(rows, sizes, row_w):
            x = (full_w - rw) / 2
            row_h = max(h for _, h in rs)
            for idx, (w, h) in zip(row, rs):
                rects.append((idx, QRectF(x, y + (row_h - h) / 2, w, h)))
                x += w + self.GAP
            y += row_h + self.GAP
        height = y - self.GAP + self.MARGIN if rows else 0
        self._rects = rects
        self._content = QSizeF(width, height)
        vs, hs = self.verticalScrollBar(), self.horizontalScrollBar()
        vs.setRange(0, max(0, int(height - self.viewport().height())))
        vs.setPageStep(self.viewport().height())
        hs.setRange(0, max(0, int(width - vw)))
        hs.setPageStep(vw)
        self.viewport().update()

    def _relayout_keep_page(self) -> None:
        page = self._current
        self._relayout()
        self.go_to_page(page)

    def _fit_zoom(self, mode: FitMode) -> float:
        dpi = self.logicalDpiX() / 72.0
        avail_w = max(self.viewport().width() - 2 * self.MARGIN - 2, 50)
        avail_h = max(self.viewport().height() - 2 * self.MARGIN - 2, 50)
        if not self._sizes:
            return 1.0
        rows = self._rows() if not self._mode.continuous else None
        indices = [i for r in rows for i in r] if rows else range(len(self._sizes))
        if self._mode.facing:
            n = len(self._sizes)
            pairs = [rows[0]] if rows else [range(i, min(i + 2, n)) for i in range(0, n, 2)]
            pts_w = max(sum(self._display_size(i, 1)[0] for i in pair) for pair in pairs)
            avail_w -= self.GAP
        else:
            pts_w = max(self._display_size(i, 1)[0] for i in indices)
        pts_h = self._display_size(self._current, 1)[1]
        zw = avail_w / (pts_w * dpi)
        zh = avail_h / (pts_h * dpi)
        if mode is FitMode.WIDTH:
            return zw
        if mode is FitMode.HEIGHT:
            return zh
        return min(zw, zh)

    def _apply_fit(self) -> None:
        z = max(self.MIN_ZOOM, min(self.MAX_ZOOM, self._fit_zoom(self._fit)))
        if abs(z - self._zoom) > 1e-4:
            self._zoom = z
            self.zoom_changed.emit(z)

    # ================================================================ navigation
    def _rect_of(self, index: int) -> QRectF | None:
        for idx, r in self._rects:
            if idx == index:
                return r
        return None

    def visible_pages(self) -> list[tuple[int, QRectF]]:
        hx, vy = self.horizontalScrollBar().value(), self.verticalScrollBar().value()
        visible = QRectF(hx, vy, self.viewport().width(), self.viewport().height())
        return [(i, r) for i, r in self._rects if r.intersects(visible)]

    def go_to_page(self, index: int, top_offset_pt: float | None = None) -> None:
        if not self._sizes:
            return
        index = max(0, min(index, len(self._sizes) - 1))
        if not self._mode.continuous:
            changed = index != self._current
            self._current = index
            self._relayout()
            self.verticalScrollBar().setValue(0)
            if changed:
                self.current_page_changed.emit(index)
            return
        r = self._rect_of(index)
        if r is None:
            return
        y = r.top() - self.MARGIN / 2
        if top_offset_pt is not None:
            y = r.top() + top_offset_pt * self._px_per_pt() - self.MARGIN
        self.verticalScrollBar().setValue(int(y))
        self._set_current(index)

    def next_page(self) -> None:
        if self._mode.facing:
            self.go_to_page(self._current - self._current % 2 + 2)
        else:
            self.go_to_page(self._current + 1)

    def prev_page(self) -> None:
        if self._mode.facing:
            self.go_to_page(self._current - self._current % 2 - 2)
        else:
            self.go_to_page(self._current - 1)

    def _set_current(self, index: int) -> None:
        if index != self._current:
            self._current = index
            self.current_page_changed.emit(index)

    def _on_scrolled(self, value: int) -> None:
        self.viewport().update()
        if not self._mode.continuous or not self._rects:
            return
        probe = value + self.viewport().height() * 0.35
        tops = [r.top() for _, r in self._rects]
        pos = bisect.bisect_right(tops, probe) - 1
        self._set_current(self._rects[max(pos, 0)][0])

    # ================================================================ zoom / modes
    def set_zoom(self, zoom: float, anchor: QPointF | None = None) -> None:
        zoom = max(self.MIN_ZOOM, min(self.MAX_ZOOM, zoom))
        if anchor is None:
            anchor = QPointF(self.viewport().width() / 2, self.viewport().height() / 3)
        hit = self._page_at(anchor, nearest=True)
        frac = None
        if hit:
            idx, r = hit
            c = self._to_content(anchor)
            frac = (idx, (c.x() - r.left()) / r.width(), (c.y() - r.top()) / r.height())
        self._fit = FitMode.NONE
        self._zoom = zoom
        self._relayout()
        if frac:
            r = self._rect_of(frac[0])
            if r is not None:
                self.horizontalScrollBar().setValue(int(r.left() + frac[1] * r.width() - anchor.x()))
                self.verticalScrollBar().setValue(int(r.top() + frac[2] * r.height() - anchor.y()))
        self.zoom_changed.emit(zoom)
        self.view_state_changed.emit()

    def zoom_in(self) -> None:
        i = bisect.bisect_right(ZOOM_STEPS, self._zoom + 1e-3)
        self.set_zoom(ZOOM_STEPS[min(i, len(ZOOM_STEPS) - 1)])

    def zoom_out(self) -> None:
        i = bisect.bisect_left(ZOOM_STEPS, self._zoom - 1e-3) - 1
        self.set_zoom(ZOOM_STEPS[max(i, 0)])

    def set_fit(self, mode: FitMode) -> None:
        page = self._current
        self._fit = mode
        self._relayout()
        self.go_to_page(page)
        self.zoom_changed.emit(self._zoom)
        self.view_state_changed.emit()

    def set_view_mode(self, mode: ViewMode) -> None:
        page = self._current
        self._mode = mode
        self._relayout()
        self.go_to_page(page)
        self.view_state_changed.emit()

    def rotate_view(self, degrees: int) -> None:
        page = self._current
        self._rotation = (self._rotation + degrees) % 360
        self._relayout()
        self.go_to_page(page)
        self.view_state_changed.emit()

    def set_tool(self, tool: Tool) -> None:
        self.set_interaction(None)
        self._tool = tool
        self._update_cursor()
        self.view_state_changed.emit()

    def set_interaction(self, interaction) -> None:
        if self._interaction is not None:
            self._interaction.cancel()
        self._interaction = interaction
        self.clear_selection()
        self._update_cursor()
        self.viewport().update()
        self.view_state_changed.emit()

    def finish_interaction(self) -> None:
        """Leave the current pluggable tool and return to hand/select."""
        if self._interaction is not None:
            self.set_interaction(None)
            self.interaction_finished.emit()

    def interaction_used(self) -> None:
        if not self.retain_tools:
            self.finish_interaction()

    def _update_cursor(self, shape: Qt.CursorShape | None = None) -> None:
        if shape is None:
            if self._interaction is not None:
                shape = self._interaction.cursor
            elif self._tool is Tool.HAND:
                shape = Qt.CursorShape.OpenHandCursor
            else:
                shape = Qt.CursorShape.IBeamCursor
        self.viewport().setCursor(QCursor(shape))

    # ================================================================ coordinates
    def _to_content(self, p: QPointF) -> QPointF:
        return QPointF(p.x() + self.horizontalScrollBar().value(), p.y() + self.verticalScrollBar().value())

    def _page_at(self, p: QPointF, nearest: bool = False) -> tuple[int, QRectF] | None:
        c = self._to_content(p)
        best, best_d = None, float("inf")
        for idx, r in self._rects:
            if r.contains(c):
                return idx, r
            if nearest:
                dy = max(r.top() - c.y(), 0, c.y() - r.bottom())
                dx = max(r.left() - c.x(), 0, c.x() - r.right())
                if dx + dy < best_d:
                    best, best_d = (idx, r), dx + dy
        return best

    def hit_test(self, pos: QPointF, nearest: bool = False) -> PageHit | None:
        hit = self._page_at(pos, nearest)
        if hit is None:
            return None
        idx, rect = hit
        return PageHit(idx, rect, self.viewport_to_pdf(idx, pos))

    def _page_matrix(self, index: int, rect: QRectF) -> pymupdf.Matrix:
        """Unrotated PDF page coords -> content (widget) coords."""
        page = self.doc.fitz[index]
        px = self._px_per_pt()
        m = page.rotation_matrix * pymupdf.Matrix(self._rotation) * pymupdf.Matrix(px, px)
        bbox = page.rect * pymupdf.Matrix(self._rotation) * pymupdf.Matrix(px, px)
        return m * pymupdf.Matrix(1, 0, 0, 1, rect.left() - bbox.x0, rect.top() - bbox.y0)

    def page_bounds(self, index: int) -> pymupdf.Rect:
        """The page area in unrotated PDF coordinates."""
        page = self.doc.fitz[index]
        return page.rect * page.derotation_matrix

    def viewport_to_pdf(self, index: int, pos: QPointF) -> pymupdf.Point:
        rect = self._rect_of(index)
        if rect is None:
            return pymupdf.Point(0, 0)
        c = self._to_content(pos)
        return pymupdf.Point(c.x(), c.y()) * ~self._page_matrix(index, rect)

    def pdf_to_viewport_rect(self, index: int, pdf_rect: pymupdf.Rect) -> QRectF:
        rect = self._rect_of(index)
        if rect is None:
            return QRectF()
        r = pymupdf.Rect(pdf_rect) * self._page_matrix(index, rect)
        return QRectF(r.x0 - self.horizontalScrollBar().value(), r.y0 - self.verticalScrollBar().value(),
                      r.width, r.height)

    def pdf_to_viewport_point(self, index: int, pt: pymupdf.Point) -> QPointF:
        rect = self._rect_of(index)
        if rect is None:
            return QPointF()
        p = pymupdf.Point(pt) * self._page_matrix(index, rect)
        return QPointF(p.x - self.horizontalScrollBar().value(), p.y - self.verticalScrollBar().value())

    # backwards-compatible private name used by older callers
    def _view_rect(self, index: int, rect: QRectF, pdf_rect: pymupdf.Rect) -> QRectF:
        r = pdf_rect * self._page_matrix(index, rect)
        return QRectF(r.x0, r.y0, r.width, r.height)

    # ================================================================ page metadata
    def page_meta(self, index: int) -> PageMeta:
        key = (index, self.doc.version)
        meta = self._meta.get(key)
        if meta is None:
            page = self.doc.fitz[index]
            meta = PageMeta()
            try:
                meta.links = page.get_links()
            except Exception:  # noqa: BLE001
                pass
            for w in page.widgets() or []:
                meta.widgets.append((w.xref, pymupdf.Rect(w.rect), w.field_type))
            for a in page.annots() or []:
                if a.type[0] in SKIP_SELECT_TYPES:
                    continue
                if a.flags & pymupdf.PDF_ANNOT_IS_HIDDEN:
                    continue
                meta.annots.append((a.xref, pymupdf.Rect(a.rect), a.type[0]))
            if len(self._meta) > 200:
                self._meta.clear()
            self._meta[key] = meta
        return meta

    def _link_at(self, hit: PageHit) -> dict | None:
        for link in self.page_meta(hit.index).links:
            if pymupdf.Rect(link["from"]).contains(hit.point):
                return link
        return None

    def _widget_at(self, hit: PageHit) -> int | None:
        for xref, rect, _ in reversed(self.page_meta(hit.index).widgets):
            if rect.contains(hit.point):
                return xref
        return None

    def _annot_at(self, hit: PageHit) -> int | None:
        for xref, rect, _ in reversed(self.page_meta(hit.index).annots):
            if (rect + (-2, -2, 2, 2)).contains(hit.point):
                return xref
        return None

    def select_annotation(self, page: int | None, xref: int | None = None) -> None:
        new = (page, xref) if page is not None and xref else None
        if new != self._annot:
            self._annot = new
            self.annotation_selected.emit(new)
            self.viewport().update()

    # ================================================================ rendering
    def _image(self, index: int) -> QImage:
        dpr = self.devicePixelRatioF()
        scale = round(self._px_per_pt() * dpr, 4)
        key = (index, scale, self._rotation, self.doc.version)
        img = self._cache.get(key)
        if img is not None:
            self._cache.move_to_end(key)
            return img
        img = self.doc.render(index, scale, self._rotation)
        img.setDevicePixelRatio(dpr)
        self._cache[key] = img
        self._cache_bytes += img.sizeInBytes()
        while self._cache_bytes > self.CACHE_BYTES and len(self._cache) > 1:
            _, old = self._cache.popitem(last=False)
            self._cache_bytes -= old.sizeInBytes()
        return img

    def paintEvent(self, event: QPaintEvent) -> None:
        p = QPainter(self.viewport())
        p.fillRect(self.viewport().rect(), QColor(theme.color("canvas")))
        hx, vy = self.horizontalScrollBar().value(), self.verticalScrollBar().value()
        p.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform)
        for idx, rect in self.visible_pages():
            r = rect.translated(-hx, -vy)
            p.fillRect(r.translated(3, 3), QColor(0, 0, 0, 38))
            p.drawImage(r, self._image(idx))
            p.setPen(QPen(QColor(0, 0, 0, 50), 1))
            p.drawRect(r)
            self._paint_overlays(p, idx)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        for painter in self.extra_painters:
            painter(p, self)
        if self._interaction is not None:
            self._interaction.paint(p)
        p.end()

    def _paint_overlays(self, p: QPainter, idx: int) -> None:
        p.setPen(Qt.PenStyle.NoPen)
        if self.highlight_fields:
            for _, rect, _ in self.page_meta(idx).widgets:
                p.fillRect(self.pdf_to_viewport_rect(idx, rect), QColor(80, 150, 255, 45))
        for n, hit in enumerate(self._hits):
            if hit.page != idx:
                continue
            color = QColor(255, 140, 0, 110) if n == self._active_hit else QColor(255, 220, 0, 90)
            for pr in hit.rects:
                p.fillRect(self.pdf_to_viewport_rect(idx, pr), color)
        if self._selection and self._selection.page == idx:
            for pr in self._selection.rects:
                p.fillRect(self.pdf_to_viewport_rect(idx, pr), QColor(15, 118, 110, 70))
        if self._annot and self._annot[0] == idx:
            rect = next((r for x, r, _ in self.page_meta(idx).annots if x == self._annot[1]), None)
            if rect is not None:
                if self._annot_drag:
                    a, b = self._annot_drag
                    rect = rect + (b.x - a.x, b.y - a.y, b.x - a.x, b.y - a.y)
                vr = self.pdf_to_viewport_rect(idx, rect).adjusted(-3, -3, 3, 3)
                p.setPen(QPen(QColor(15, 118, 110), 1.5, Qt.PenStyle.DashLine))
                p.setBrush(Qt.BrushStyle.NoBrush)
                p.drawRect(vr)
                p.setPen(Qt.PenStyle.NoPen)

    # ================================================================ search & selection
    def set_search_hits(self, hits: list[SearchHit], active: int = -1) -> None:
        self._hits = hits
        self._active_hit = active
        if 0 <= active < len(hits):
            self.reveal(hits[active].page, hits[active].rects[0])
        self.viewport().update()

    def reveal(self, index: int, pdf_rect: pymupdf.Rect) -> None:
        """Scroll so that a PDF rectangle on a page is visible."""
        if not self._mode.continuous and index not in [i for i, _ in self._rects]:
            self.go_to_page(index)
        rect = self._rect_of(index)
        if rect is None:
            return
        target = self._view_rect(index, rect, pdf_rect)
        vs, hs = self.verticalScrollBar(), self.horizontalScrollBar()
        vh, vw = self.viewport().height(), self.viewport().width()
        if target.top() < vs.value() or target.bottom() > vs.value() + vh:
            vs.setValue(int(target.center().y() - vh / 2))
        if target.left() < hs.value() or target.right() > hs.value() + vw:
            hs.setValue(int(target.center().x() - vw / 2))
        self._set_current(index)

    def clear_selection(self) -> None:
        if self._selection is not None:
            self._selection = None
            self.selection_changed.emit(False)
            self.viewport().update()

    def selected_text(self) -> str:
        return self._selection.text if self._selection else ""

    def copy_selection(self) -> bool:
        """Copy the selected text; raises EditNotPermitted when the document forbids copying."""
        if self.has_selection:
            self.doc.require(Operation.COPY)
        text = self.selected_text()
        if text:
            QGuiApplication.clipboard().setText(text)
        return bool(text)

    def select_all_on_page(self) -> None:
        words = page_words(self.doc.fitz[self._current])
        if words:
            self._selection = TextSelection(self._current, words, 0, len(words) - 1)
            self.selection_changed.emit(True)
            self.viewport().update()

    # ================================================================ events
    def resizeEvent(self, event: QResizeEvent) -> None:
        super().resizeEvent(event)
        page = self._current
        self._relayout()
        if self._fit is not FitMode.NONE:
            self.go_to_page(page)

    def wheelEvent(self, event: QWheelEvent) -> None:
        if event.modifiers() & Qt.KeyboardModifier.ControlModifier:
            delta = event.angleDelta().y()
            if delta:
                self.set_zoom(self._zoom * (1.0 + 0.1 * (delta / 120)), event.position())
            event.accept()
            return
        vs = self.verticalScrollBar()
        if not self._mode.continuous and event.angleDelta().y():
            down = event.angleDelta().y() < 0
            if down and vs.value() >= vs.maximum() and self._current < len(self._sizes) - 1 - (1 if self._mode.facing else 0):
                self.next_page()
                return
            if not down and vs.value() <= 0 and self._current > 0:
                self.prev_page()
                vs.setValue(vs.maximum())
                return
        super().wheelEvent(event)

    def keyPressEvent(self, event: QKeyEvent) -> None:
        if self._interaction is not None and self._interaction.key(event):
            return
        key = event.key()
        if key in (Qt.Key.Key_Delete, Qt.Key.Key_Backspace) and self._annot:
            self.annotation_delete_requested.emit(*self._annot)
            return
        if not self._mode.continuous and key in (Qt.Key.Key_PageDown, Qt.Key.Key_PageUp):
            (self.next_page if key == Qt.Key.Key_PageDown else self.prev_page)()
            return
        if key == Qt.Key.Key_Home and event.modifiers() & Qt.KeyboardModifier.ControlModifier:
            self.go_to_page(0)
            return
        if key == Qt.Key.Key_End and event.modifiers() & Qt.KeyboardModifier.ControlModifier:
            self.go_to_page(len(self._sizes) - 1)
            return
        if key == Qt.Key.Key_Escape:
            self.clear_selection()
            self.select_annotation(None)
            return
        super().keyPressEvent(event)

    def contextMenuEvent(self, event: QContextMenuEvent) -> None:
        hit = self.hit_test(QPointF(event.pos()))
        if hit is not None and self._interaction is None:
            xref = self._annot_at(hit)
            if xref:
                self.select_annotation(hit.index, xref)
        self.context_menu_requested.emit(event.globalPos(), hit)

    def mousePressEvent(self, event: QMouseEvent) -> None:
        self.setFocus()
        hit = self.hit_test(event.position())
        if self._interaction is not None:
            if self._interaction.press(event, hit):
                return
        if event.button() != Qt.MouseButton.LeftButton:
            return super().mousePressEvent(event)
        self._pending_click = None
        self._dragged = False
        if hit is not None:
            link = self._link_at(hit)
            widget = self._widget_at(hit)
            annot = self._annot_at(hit)
            if widget:
                self._pending_click = ("widget", hit.index, widget)
            elif annot:
                self.select_annotation(hit.index, annot)
                self.clear_selection()
                self._annot_drag = (hit.point, hit.point)
                return
            elif link and self._tool is Tool.HAND:
                self._pending_click = ("link", hit.index, link)
        self.select_annotation(None)
        if self._tool is Tool.HAND or self._pending_click:
            self._drag_origin = event.position().toPoint()
            self._drag_scroll = (self.horizontalScrollBar().value(), self.verticalScrollBar().value())
            if self._tool is Tool.HAND:
                self._update_cursor(Qt.CursorShape.ClosedHandCursor)
            return
        if hit is None:
            self.clear_selection()
            return
        words = page_words(self.doc.fitz[hit.index])
        start = nearest_word(words, hit.point)
        if start is None:
            self.clear_selection()
            return
        self._selection = TextSelection(hit.index, words, start, start)
        self._selecting = True
        self.selection_changed.emit(True)
        self.viewport().update()

    def mouseMoveEvent(self, event: QMouseEvent) -> None:
        if self._interaction is not None:
            hit = self.hit_test(event.position())
            if self._interaction.move(event, hit):
                return
            return
        if self._annot_drag is not None and self._annot:
            pt = self.viewport_to_pdf(self._annot[0], event.position())
            self._annot_drag = (self._annot_drag[0], pt)
            self.viewport().update()
            return
        if self._drag_origin is not None:
            d = event.position().toPoint() - self._drag_origin
            if d.manhattanLength() > 3:
                self._dragged = True
            if self._tool is Tool.HAND:
                self.horizontalScrollBar().setValue(self._drag_scroll[0] - d.x())
                self.verticalScrollBar().setValue(self._drag_scroll[1] - d.y())
            return
        if self._selecting and self._selection:
            pt = self.viewport_to_pdf(self._selection.page, event.position())
            end = nearest_word(self._selection.words, pt)
            if end is not None and end != self._selection.end:
                self._selection.end = end
                self.viewport().update()
            return
        self._hover(event.position())

    def _hover(self, pos: QPointF) -> None:
        hit = self.hit_test(pos)
        shape = None
        tip = ""
        if hit is not None:
            if self._widget_at(hit):
                shape = Qt.CursorShape.PointingHandCursor
            elif self._annot_at(hit):
                shape = Qt.CursorShape.SizeAllCursor if self._annot and self._annot[1] == self._annot_at(hit) \
                    else Qt.CursorShape.ArrowCursor
            elif self._tool is Tool.HAND:
                link = self._link_at(hit)
                if link:
                    shape = Qt.CursorShape.PointingHandCursor
                    tip = link.get("uri") or (f"Go to page {link['page'] + 1}" if link.get("page", -1) >= 0 else "")
        self._update_cursor(shape)
        self.viewport().setToolTip(tip)

    def mouseReleaseEvent(self, event: QMouseEvent) -> None:
        hit = self.hit_test(event.position())
        if self._interaction is not None:
            self._interaction.release(event, hit)
            return
        if self._annot_drag is not None:
            a, b = self._annot_drag
            self._annot_drag = None
            if self._annot and (abs(b.x - a.x) + abs(b.y - a.y)) > 1.5:
                self.annotation_moved.emit(self._annot[0], self._annot[1], b.x - a.x, b.y - a.y)
            self.viewport().update()
            return
        if self._drag_origin is not None:
            self._drag_origin = None
            self._update_cursor()
            if self._pending_click and not self._dragged:
                kind, page, payload = self._pending_click
                if kind == "link":
                    self.link_clicked.emit(page, payload)
                else:
                    self.widget_clicked.emit(page, payload)
            self._pending_click = None
        self._selecting = False

    def mouseDoubleClickEvent(self, event: QMouseEvent) -> None:
        hit = self.hit_test(event.position())
        if self._interaction is not None:
            self._interaction.double_click(event, hit)
            return
        if hit is not None:
            xref = self._annot_at(hit)
            if xref:
                self.annotation_activated.emit(hit.index, xref)
                return
        if self._tool is Tool.SELECT and self._selection:
            self._selection.end = self._selection.start
            self.viewport().update()

    # ================================================================ document changes
    def _on_doc_changed(self) -> None:
        page = self._current
        old_sizes = list(self._sizes)
        scroll = (self.horizontalScrollBar().value(), self.verticalScrollBar().value())
        self._reload_sizes()
        version = self.doc.version
        for key in [k for k in self._cache if k[3] != version]:
            self._cache_bytes -= self._cache.pop(key).sizeInBytes()
        self._meta.clear()
        self._hits = []
        self._active_hit = -1
        if self._annot and (self._annot[0] >= self.doc.page_count or
                            all(x != self._annot[1] for x, _, _ in self.page_meta(self._annot[0]).annots)):
            self.select_annotation(None)
        self.clear_selection()
        self._relayout()
        if list(self._sizes) == old_sizes:  # content edit: stay exactly where the user is
            self.horizontalScrollBar().setValue(scroll[0])
            self.verticalScrollBar().setValue(scroll[1])
        else:  # pages added, removed or resized
            self.go_to_page(min(page, max(len(self._sizes) - 1, 0)))
