"""Pluggable mouse tools for the page view (drawing comments, placing fields, etc.)."""

from __future__ import annotations

from typing import TYPE_CHECKING, Callable

import pymupdf
from PySide6.QtCore import QPointF, QRectF, Qt
from PySide6.QtGui import QColor, QKeyEvent, QMouseEvent, QPainter, QPainterPath, QPen

from axentra.core.text import TextSelection, nearest_word, page_words

if TYPE_CHECKING:
    from axentra.ui.page_view import PageHit, PageView

ACCENT = QColor(30, 111, 184)   # Axentra suite blue


class Interaction:
    """Base class. Return True from an event handler to consume the event."""

    cursor = Qt.CursorShape.CrossCursor
    name = "tool"

    def __init__(self, view: "PageView"):
        self.view = view

    def press(self, event: QMouseEvent, hit: "PageHit | None") -> bool:
        return False

    def move(self, event: QMouseEvent, hit: "PageHit | None") -> bool:
        return False

    def release(self, event: QMouseEvent, hit: "PageHit | None") -> bool:
        return False

    def double_click(self, event: QMouseEvent, hit: "PageHit | None") -> bool:
        return False

    def key(self, event: QKeyEvent) -> bool:
        if event.key() == Qt.Key.Key_Escape:
            self.view.finish_interaction()
            return True
        return False

    def paint(self, p: QPainter) -> None:
        pass

    def cancel(self) -> None:
        pass

    def done(self) -> None:
        """Called after the tool produced its result."""
        self.view.interaction_used()


def _clamp(pt: pymupdf.Point, bounds: pymupdf.Rect) -> pymupdf.Point:
    return pymupdf.Point(min(max(pt.x, bounds.x0), bounds.x1), min(max(pt.y, bounds.y0), bounds.y1))


class RectInteraction(Interaction):
    """Drag a rectangle on one page. A plain click uses ``default_size`` (if given)."""

    name = "rect"

    def __init__(self, view: "PageView", callback: Callable[[int, pymupdf.Rect], None], *,
                 default_size: tuple[float, float] | None = None, ellipse: bool = False,
                 min_size: float = 4.0, color: QColor | None = None):
        super().__init__(view)
        self.callback = callback
        self.default_size = default_size
        self.ellipse = ellipse
        self.min_size = min_size
        self.color = color or ACCENT
        self._page: int | None = None
        self._a: pymupdf.Point | None = None
        self._b: pymupdf.Point | None = None

    def press(self, event, hit):
        if event.button() != Qt.MouseButton.LeftButton or hit is None:
            return hit is None
        self._page, self._a, self._b = hit.index, hit.point, hit.point
        return True

    def move(self, event, hit):
        if self._page is None:
            return False
        bounds = self.view.page_bounds(self._page)
        self._b = _clamp(self.view.viewport_to_pdf(self._page, event.position()), bounds)
        self.view.viewport().update()
        return True

    def release(self, event, hit):
        if self._page is None:
            return False
        page, a, b = self._page, self._a, self._b
        self._page = None
        self.view.viewport().update()
        rect = pymupdf.Rect(a, b).normalize()
        if rect.width < self.min_size or rect.height < self.min_size:
            if not self.default_size:
                return True
            w, h = self.default_size
            bounds = self.view.page_bounds(page)
            x0 = min(max(a.x, bounds.x0), bounds.x1 - w)
            y0 = min(max(a.y, bounds.y0), bounds.y1 - h)
            rect = pymupdf.Rect(x0, y0, x0 + w, y0 + h)
        self.callback(page, rect)
        self.done()
        return True

    def paint(self, p):
        if self._page is None or self._a is None:
            return
        r = self.view.pdf_to_viewport_rect(self._page, pymupdf.Rect(self._a, self._b).normalize())
        p.setPen(QPen(self.color, 1.5, Qt.PenStyle.DashLine))
        fill = QColor(self.color)
        fill.setAlpha(30)
        p.setBrush(fill)
        if self.ellipse:
            p.drawEllipse(r)
        else:
            p.drawRect(r)

    def cancel(self):
        self._page = None


class PointInteraction(Interaction):
    """Click to place something at a point."""

    name = "point"

    def __init__(self, view: "PageView", callback: Callable[[int, pymupdf.Point], None]):
        super().__init__(view)
        self.callback = callback

    def press(self, event, hit):
        return True

    def release(self, event, hit):
        if event.button() == Qt.MouseButton.LeftButton and hit is not None:
            self.callback(hit.index, hit.point)
            self.done()
        return True


class LineInteraction(Interaction):
    name = "line"

    def __init__(self, view: "PageView", callback: Callable[[int, pymupdf.Point, pymupdf.Point], None]):
        super().__init__(view)
        self.callback = callback
        self._page: int | None = None
        self._a = self._b = None

    def press(self, event, hit):
        if hit is None or event.button() != Qt.MouseButton.LeftButton:
            return True
        self._page, self._a, self._b = hit.index, hit.point, hit.point
        return True

    def move(self, event, hit):
        if self._page is None:
            return False
        pt = self.view.viewport_to_pdf(self._page, event.position())
        if event.modifiers() & Qt.KeyboardModifier.ShiftModifier:  # snap to 45°
            dx, dy = pt.x - self._a.x, pt.y - self._a.y
            if abs(dx) > 2 * abs(dy):
                dy = 0
            elif abs(dy) > 2 * abs(dx):
                dx = 0
            else:
                m = max(abs(dx), abs(dy))
                dx, dy = m * (1 if dx >= 0 else -1), m * (1 if dy >= 0 else -1)
            pt = pymupdf.Point(self._a.x + dx, self._a.y + dy)
        self._b = _clamp(pt, self.view.page_bounds(self._page))
        self.view.viewport().update()
        return True

    def release(self, event, hit):
        if self._page is None:
            return True
        page, a, b = self._page, self._a, self._b
        self._page = None
        self.view.viewport().update()
        if abs(a.x - b.x) + abs(a.y - b.y) > 3:
            self.callback(page, a, b)
            self.done()
        return True

    def paint(self, p):
        if self._page is None:
            return
        p.setPen(QPen(ACCENT, 2))
        p.drawLine(self.view.pdf_to_viewport_point(self._page, self._a),
                   self.view.pdf_to_viewport_point(self._page, self._b))


class InkInteraction(Interaction):
    name = "ink"

    def __init__(self, view: "PageView", callback: Callable[[int, list[list[pymupdf.Point]]], None]):
        super().__init__(view)
        self.callback = callback
        self._page: int | None = None
        self._points: list[pymupdf.Point] = []

    def press(self, event, hit):
        if hit is None or event.button() != Qt.MouseButton.LeftButton:
            return True
        self._page, self._points = hit.index, [hit.point]
        return True

    def move(self, event, hit):
        if self._page is None:
            return False
        pt = _clamp(self.view.viewport_to_pdf(self._page, event.position()), self.view.page_bounds(self._page))
        last = self._points[-1]
        if abs(pt.x - last.x) + abs(pt.y - last.y) > 0.8:
            self._points.append(pt)
            self.view.viewport().update()
        return True

    def release(self, event, hit):
        if self._page is None:
            return True
        page, pts = self._page, self._points
        self._page, self._points = None, []
        self.view.viewport().update()
        if len(pts) > 1:
            self.callback(page, [pts])
            self.done()
        return True

    def paint(self, p):
        if self._page is None or len(self._points) < 2:
            return
        path = QPainterPath(self.view.pdf_to_viewport_point(self._page, self._points[0]))
        for pt in self._points[1:]:
            path.lineTo(self.view.pdf_to_viewport_point(self._page, pt))
        p.setPen(QPen(QColor(33, 107, 217), 2, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap,
                      Qt.PenJoinStyle.RoundJoin))
        p.setBrush(Qt.BrushStyle.NoBrush)
        p.drawPath(path)


class TextMarkupInteraction(Interaction):
    """Drag across text to mark it (highlight etc.). Starting off-text drags an area instead."""

    name = "markup"
    cursor = Qt.CursorShape.IBeamCursor

    def __init__(self, view: "PageView", callback: Callable[[int, list[pymupdf.Rect]], None],
                 color: QColor | None = None):
        super().__init__(view)
        self.callback = callback
        self.color = color or QColor(255, 220, 0)
        self._sel: TextSelection | None = None
        self._area: RectInteraction | None = None

    def press(self, event, hit):
        if hit is None or event.button() != Qt.MouseButton.LeftButton:
            return True
        words = page_words(self.view.doc.fitz[hit.index])
        idx = nearest_word(words, hit.point) if words else None
        on_text = idx is not None and (pymupdf.Rect(words[idx][:4]) + (-3, -3, 3, 3)).contains(hit.point)
        if on_text:
            self._sel = TextSelection(hit.index, words, idx, idx)
        else:
            self._area = RectInteraction(self.view, lambda pg, r: self.callback(pg, [r]), color=self.color)
            self._area.done = lambda: None  # we call done ourselves
            self._area.press(event, hit)
        return True

    def move(self, event, hit):
        if self._area:
            return self._area.move(event, hit)
        if not self._sel:
            return False
        pt = self.view.viewport_to_pdf(self._sel.page, event.position())
        end = nearest_word(self._sel.words, pt)
        if end is not None:
            self._sel.end = end
            self.view.viewport().update()
        return True

    def release(self, event, hit):
        if self._area:
            area, self._area = self._area, None
            area.release(event, hit)
            self.done()
            return True
        if not self._sel:
            return True
        sel, self._sel = self._sel, None
        self.view.viewport().update()
        rects = list(sel.rects)
        if rects:
            self.callback(sel.page, rects)
            self.done()
        return True

    def paint(self, p):
        if self._area:
            self._area.paint(p)
            return
        if not self._sel:
            return
        c = QColor(self.color)
        c.setAlpha(110)
        for r in self._sel.rects:
            p.fillRect(self.view.pdf_to_viewport_rect(self._sel.page, r), c)

    def cancel(self):
        self._sel = None
        self._area = None


class HoverPickInteraction(Interaction):
    """Highlight candidate regions under the mouse; click picks one.

    ``candidates(page)`` returns ``[(key, pdf_rect), ...]``; ``callback(page, key, rect)``.
    """

    name = "pick"
    cursor = Qt.CursorShape.PointingHandCursor

    def __init__(self, view: "PageView", candidates: Callable[[int], list[tuple[object, pymupdf.Rect]]],
                 callback: Callable[[int, object, pymupdf.Rect], None], color: QColor | None = None,
                 show_all: bool = False, on_empty: Callable[[int], None] | None = None,
                 keep_active: bool = False, soft_hover: bool = False,
                 cursor: Qt.CursorShape | None = None, on_cancel: Callable[[], None] | None = None):
        super().__init__(view)
        self.candidates = candidates
        self.callback = callback
        self.color = color or ACCENT
        self.show_all = show_all
        self.on_empty = on_empty  # called on a click on a page that has no candidates at all
        self.keep_active = keep_active  # stay in this tool after a pick (an editing mode)
        self.soft_hover = soft_hover  # faint fill only, no outline
        if cursor is not None:
            self.cursor = cursor
        self.last_point: pymupdf.Point | None = None  # where the last pick was clicked, in PDF space
        self.on_cancel = on_cancel  # the tool is being left (another tool chosen, document closed…)
        self._hover: tuple[int, object, pymupdf.Rect] | None = None
        self._cache: dict[tuple[int, int], list] = {}

    def cancel(self) -> None:
        if self.on_cancel is not None:
            self.on_cancel()

    def invalidate(self) -> None:
        self._cache.clear()
        self._hover = None
        self.view.viewport().update()

    def _items(self, page: int):
        key = (page, self.view.doc.version)
        if key not in self._cache:
            self._cache = {k: v for k, v in self._cache.items() if k[1] == self.view.doc.version}
            self._cache[key] = self.candidates(page)
        return self._cache[key]

    def move(self, event, hit):
        new = None
        if hit is not None:
            for key, rect in reversed(self._items(hit.index)):
                if rect.contains(hit.point):
                    new = (hit.index, key, rect)
                    break
        if (new and self._hover and new[:2] == self._hover[:2]) or (new is None and self._hover is None):
            return False
        self._hover = new
        self.view.viewport().update()
        return False

    def press(self, event, hit):
        return True

    def release(self, event, hit):
        if event.button() != Qt.MouseButton.LeftButton:
            return True
        self.move(event, hit)
        if self._hover:
            page, key, rect = self._hover
            self._hover = None
            self.last_point = hit.point if hit is not None else None
            self.callback(page, key, rect)
            if not self.keep_active:
                self.done()
        elif hit is not None and self.on_empty is not None and not self._items(hit.index):
            self.on_empty(hit.index)
        return True

    def paint(self, p):
        if self.show_all:
            p.setPen(QPen(self.color, 1, Qt.PenStyle.DotLine))
            p.setBrush(Qt.BrushStyle.NoBrush)
            for idx, _ in self.view.visible_pages():
                for _, rect in self._items(idx):
                    p.drawRect(self.view.pdf_to_viewport_rect(idx, rect))
        if self._hover:
            page, _, rect = self._hover
            r = self.view.pdf_to_viewport_rect(page, rect)
            fill = QColor(self.color)
            fill.setAlpha(22 if self.soft_hover else 35)
            p.setPen(Qt.PenStyle.NoPen if self.soft_hover else QPen(self.color, 1.5))
            p.setBrush(fill)
            p.drawRoundedRect(r.adjusted(-2, -1, 2, 1), 2, 2) if self.soft_hover else p.drawRect(r.adjusted(-1, -1, 1, 1))


def rect_from_qrect(r: QRectF) -> pymupdf.Rect:
    return pymupdf.Rect(r.left(), r.top(), r.right(), r.bottom())


def qpoint(p: pymupdf.Point) -> QPointF:
    return QPointF(p.x, p.y)
