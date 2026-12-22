"""Axentra's own line-icon set (24x24 stroke SVGs), tinted at runtime."""

from __future__ import annotations

from functools import lru_cache
from pathlib import Path

from PySide6.QtCore import QByteArray, QRectF, QSize, Qt
from PySide6.QtGui import QIcon, QIconEngine, QPainter, QPixmap
from PySide6.QtSvg import QSvgRenderer

_PAGE = "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z M14 3v6h6"

PATHS: dict[str, str] = {
    "new": _PAGE + " M12 12v6 M9 15h6",
    "open": "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    "save": "M5 3h11l3 3v13a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z M7 3v5h8V3 M7 21v-7h10v7",
    "save-as": "M5 3h11l3 3v6 M7 3v5h8V3 M11 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2 M14 21l1-3 5-5 2 2-5 5z",
    "print": "M6 9V3h12v6 M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2 M6 14h12v7H6z",
    "undo": "M9 14L4 9l5-5 M4 9h11a5 5 0 0 1 0 10h-3",
    "redo": "M15 14l5-5-5-5 M20 9H9a5 5 0 0 0 0 10h3",
    "hand": ("M8 13V5a1.5 1.5 0 0 1 3 0v6 M11 11V4a1.5 1.5 0 0 1 3 0v7 M14 11V5.5a1.5 1.5 0 0 1 3 0V13 "
             "M17 9.5a1.5 1.5 0 0 1 3 0V15a6 6 0 0 1-6 6h-2a6 6 0 0 1-5-2.7L4.3 14a1.5 1.5 0 0 1 2.5-1.7L8 14"),
    "select-text": "M9 4h6 M9 20h6 M12 4v16",
    "zoom-in": "M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14z M20 20l-4-4 M11 8v6 M8 11h6",
    "zoom-out": "M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14z M20 20l-4-4 M8 11h6",
    "fit-width": "M3 4v16 M21 4v16 M7 12h10 M10 9l-3 3 3 3 M14 9l3 3-3 3",
    "fit-page": ("M8 3H5a2 2 0 0 0-2 2v3 M16 3h3a2 2 0 0 1 2 2v3 M21 16v3a2 2 0 0 1-2 2h-3 "
                 "M3 16v3a2 2 0 0 0 2 2h3 M8 8h8v8H8z"),
    "actual-size": "M4 4h16v16H4z M8 9l1.5-1V16 M15 9l1.5-1V16 M12 11v.5 M12 14v.5",
    "rotate-cw": "M21 12a9 9 0 1 1-2.6-6.4L21 8 M21 3v5h-5",
    "rotate-ccw": "M3 12a9 9 0 1 0 2.6-6.4L3 8 M3 3v5h5",
    "view-single": "M7 3h10v18H7z",
    "view-continuous": "M7 2h10v9H7z M7 13h10v9H7z",
    "view-facing": "M2 5h9v14H2z M13 5h9v14h-9z",
    "view-continuous-facing": "M2 2h9v9H2z M13 2h9v9h-9z M2 13h9v9H2z M13 13h9v9h-9z",
    "search": "M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14z M20 20l-4-4",
    "trash": "M3 6h18 M8 6V4h8v2 M6 6l1 15h10l1-15 M10 11v6 M14 11v6",
    "insert-page": _PAGE + " M12 12v6 M9 15h6",
    "insert-blank": _PAGE,
    "extract": _PAGE + " M12 11v7 M9 15l3 3 3-3",
    "merge": "M4 3h7v8H4z M13 3h7v8h-7z M7.5 11v3h9v-3 M12 14v7 M9 18l3 3 3-3",
    "split": "M4 3h16v7H4z M4 14h16v7H4z M2 12h3 M8 12h3 M13 12h3 M19 12h3",
    "duplicate": "M8 8h12v13H8z M4 16V4a1 1 0 0 1 1-1h11",
    "info": "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M12 11v6 M12 7.5v.5",
    "close": "M6 6l12 12 M18 6L6 18",
    "first": "M7 5v14 M18 6l-6 6 6 6",
    "prev": "M15 6l-6 6 6 6",
    "next": "M9 6l6 6-6 6",
    "last": "M17 5v14 M6 6l6 6-6 6",
    "bookmark": "M6 3h12v18l-6-4-6 4z",
    "pages": "M4 4h7v7H4z M13 4h7v7h-7z M4 13h7v7H4z M13 13h7v7h-7z",
    "fullscreen": "M3 8V3h5 M21 8V3h-5 M3 16v5h5 M21 16v5h-5",
    "settings": ("M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z M12 2v3 M12 19v3 M2 12h3 M19 12h3 "
                 "M4.9 4.9l2.1 2.1 M17 17l2.1 2.1 M4.9 19.1L7 17 M17 7l2.1-2.1"),
    "ribbon": "M3 5h18v14H3z M6 9h2 M10 9h5 M6 14h2 M10 14h5 M18 9v.5 M18 14v.5",
    "theme": "M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z",
    "exit": "M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4 M10 17l5-5-5-5 M15 12H3",
    "recent": "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M12 7v5l3 2",
    "copy": "M8 8h12v13H8z M4 16V4a1 1 0 0 1 1-1h11",
    "rotate-page-cw": _PAGE + " M15 15a3 3 0 1 1-1-2.2 M15 11v2h-2",
    "rotate-page-ccw": _PAGE + " M9 15a3 3 0 1 0 1-2.2 M9 11v2h2",
    "document": _PAGE + " M8 13h8 M8 17h5",
    "chevron-down": "M6 9l6 6 6-6",

    # --- Review
    "highlight": "M4 20h16 M7 16l2-6 7-7 3 3-7 7-6 2z M12 6l3 3",
    "underline": "M7 4v6a5 5 0 0 0 10 0V4 M5 20h14",
    "strikeout": "M4 12h16 M16 7a4 3 0 0 0-8 0c0 4 8 2 8 6a4 3 0 0 1-8 0",
    "squiggly": "M7 4v6a5 5 0 0 0 10 0V4 M3 20l2-2 2 2 2-2 2 2 2-2 2 2 2-2 2 2 2-2",
    "note": "M4 4h16v12l-4 4H4z M16 20v-4h4 M8 9h8 M8 13h5",
    "textbox": "M3 5h18v14H3z M8 9h8 M12 9v7",
    "rectangle": "M4 6h16v12H4z",
    "ellipse": "M12 5c5 0 9 3 9 7s-4 7-9 7-9-3-9-7 4-7 9-7z",
    "line": "M5 19L19 5",
    "arrow": "M5 19L19 5 M10 5h9v9",
    "pencil": "M4 20l1-4L16 5l3 3L8 19z M14 7l3 3",
    "stamp": "M9 3h6v5l-2 2v3h6v4H5v-4h6v-3L9 8z M5 21h14",
    "eraser": "M8 20h12 M4 15l9-9 6 6-7 7H8z M9 10l6 6",
    "comments": "M4 4h16v11H9l-5 4z M8 8h8 M8 11h5",
    "summarize": _PAGE + " M8 12h8 M8 15h8 M8 18h4",
    "flatten": "M4 8l8-4 8 4-8 4z M4 12l8 4 8-4 M4 16l8 4 8-4",
    "compare": "M4 4h7v16H4z M13 4h7v16h-7z M6 8h3 M6 11h3 M15 8h3 M15 11h3 M15 14h3",
    # --- Edit
    "edit-text": "M4 7V5h12v2 M10 5v14 M8 19h4 M15 19l2-6 4-4-2-2-4 4z",
    "add-text": "M4 7V4h16v3 M12 4v16 M9 20h6",
    "add-image": "M3 5h18v14H3z M3 16l5-5 4 4 3-3 6 6 M15 9a1.5 1.5 0 1 0 0-.1",
    "edit-image": "M3 5h12v10H3z M3 13l3-3 3 3 2-2 4 4 M14 21l1-3 5-5 2 2-5 5z",
    "header-footer": "M5 3h14v18H5z M5 7h14 M5 17h14 M9 5h6 M9 19h6",
    "watermark": "M5 3h14v18H5z M8 16l8-8 M9 9h1 M14 15h1",
    "bates": "M5 3h14v18H5z M12 17h5 M8 7h8 M8 10h8",
    "background": "M5 3h14v18H5z M5 9l6-6 M5 15L17 3 M5 21L19 7 M11 21l8-8 M17 21l2-2",
    "link": "M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1 M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1",
    "attach": "M20 11l-8 8a5 5 0 0 1-7-7l9-9a3 3 0 0 1 5 5l-9 9a1.5 1.5 0 0 1-2-2l8-8",
    "layers": "M12 3l9 5-9 5-9-5z M3 13l9 5 9-5",
    # --- Forms
    "form-text": "M3 7h18v10H3z M7 10v4 M6 10h2 M6 14h2",
    "form-check": "M4 4h16v16H4z M8 12l3 3 5-6",
    "form-radio": "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z",
    "form-combo": "M3 7h18v10H3z M15 7v10 M17 11l1.5 2 1.5-2",
    "form-list": "M4 4h16v16H4z M7 8h10 M7 12h10 M7 16h6",
    "form-button": "M3 8h18v8H3z M8 12h8",
    "form-signature": "M3 17h18 M5 14c2-6 4-6 4-3s-2 4 0 3 3-6 5-4 1 4 3 3",
    "fields": "M3 5h8v5H3z M13 5h8v5h-8z M3 14h18v5H3z",
    "reset": "M4 12a8 8 0 1 0 2.3-5.6L4 9 M4 4v5h5",
    "import": "M12 3v12 M7 10l5 5 5-5 M4 17v3h16v-3",
    "export": "M12 15V3 M7 8l5-5 5 5 M4 17v3h16v-3",
    # --- Protect
    "lock": "M6 11h12v10H6z M8 11V7a4 4 0 0 1 8 0v4",
    "unlock": "M6 11h12v10H6z M8 11V7a4 4 0 0 1 7.5-2",
    "shield": "M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z",
    "redact-area": "M4 6h16v12H4z M6 9h12v6H6z",
    "redact-text": "M4 9h16v6H4z M4 5h6 M14 19h6",
    "redact-search": "M10 3a7 7 0 1 0 0 14a7 7 0 1 0 0-14z M21 21l-6-6 M7 9h6v3H7z",
    "redact-apply": "M4 4h16v6H4z M6 6h12v2H6z M8 16l3 3 6-6",
    "sanitize": "M5 6h14 M9 6V4h6v2 M7 6l1 14h8l1-14 M10 10l4 6 M14 10l-4 6",
    "quicksign": "M3 19h18 M5 15c2-7 4-7 4-4s-2 5 0 4 3-7 5-5 1 5 3 4 M17 4l3 3-6 6-3 0 0-3z",
    "certificate": "M4 4h16v12H4z M8 8h8 M8 11h5 M15 14a3 3 0 1 0 0 .1 M13 16l-1 5 3-2 3 2-1-5",
    "id-card": "M3 5h18v14H3z M9 10a2 2 0 1 0 0 .1 M6 16c0-2 6-2 6 0 M14 10h4 M14 13h4",
    # --- Convert / Share / Accessibility
    "word": "M4 4h16v16H4z M7 8l2 8 3-6 3 6 2-8",
    "excel": "M4 4h16v16H4z M8 8l8 8 M16 8l-8 8",
    "powerpoint": "M4 4h16v16H4z M9 17V8h4a2.5 2.5 0 0 1 0 5H9",
    "image": "M3 5h18v14H3z M3 16l5-5 4 4 3-3 6 6 M16 9a1 1 0 1 0 0 .1",
    "text-file": _PAGE + " M8 12h8 M8 15h8 M8 18h6",
    "html": "M8 8l-4 4 4 4 M16 8l4 4-4 4 M14 5l-4 14",
    "pdfa": _PAGE + " M8 18l2-6 2 6 M8.7 16h2.6",
    "ocr": "M3 8V4h4 M17 4h4v4 M21 16v4h-4 M7 20H3v-4 M8 15l2.5-7 2.5 7 M9 12.5h3 M15 8h2v7",
    "clipboard": "M9 4h6v3H9z M7 5H5v16h14V5h-2 M8 12h8 M8 16h5",
    "file-create": _PAGE + " M9 15l3-3 3 3 M12 12v6",
    "email": "M3 5h18v14H3z M3 6l9 7 9-7",
    "optimize": "M4 20l7-7 M14 4h6v6 M20 4l-7 7 M4 14v6h6",
    "folder-open": "M3 7a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v2 M3 7v10a2 2 0 0 0 2 2h12l4-8H7l-4 8",
    "accessibility": "M12 3a2 2 0 1 0 0 4a2 2 0 1 0 0-4z M5 9l7 2 7-2 M12 11v4 M9 21l3-6 3 6",
    "check": "M4 12l5 5L20 6",
    "read-aloud": "M4 9v6h4l5 4V5L8 9z M16 9a4 4 0 0 1 0 6 M18.5 6.5a8 8 0 0 1 0 11",
    "stop": "M6 6h12v12H6z",
    "language": "M3 5h12 M9 3v2 M5 9c2 4 5 6 8 7 M13 5c-1 5-4 9-8 11 M13 21l4-9 4 9 M14.5 18h5",
    "title": "M4 7V5h16v2 M12 5v14 M9 19h6",
    "preferences": "M4 6h10 M18 6h2 M4 12h4 M12 12h8 M4 18h12 M20 18h0 M14 4v4 M8 10v4 M16 16v4",
    "sign-digital": "M4 4h16v12H4z M7 13c1.5-4 3-4 3-2s-1.5 3 0 2 2-4 3.5-3 M14 18l2 3 4-6",
}

ACCENT = "#0F766E"   # Axentra teal
INK = "#334155"      # default icon colour


@lru_cache(maxsize=None)
def _svg(name: str, color: str) -> bytes:
    d = PATHS[name]
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" '
        f'stroke="{color}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">'
        f'<path d="{d}"/></svg>'
    ).encode()


@lru_cache(maxsize=4096)
def _pixmap(name: str, color: str, size: int) -> QPixmap:
    renderer = QSvgRenderer(QByteArray(_svg(name, color)))
    pm = QPixmap(size, size)
    pm.fill(Qt.GlobalColor.transparent)
    p = QPainter(pm)
    renderer.render(p, QRectF(0, 0, size, size))
    p.end()
    return pm


_tint = {"ink": INK, "disabled": "#A0AEC0"}


def set_tint(ink: str, disabled: str) -> None:
    """Colours for theme-following icons; called by :func:`axentra.ui.theme.apply_theme`."""
    _tint["ink"], _tint["disabled"] = ink, disabled


class _TintEngine(QIconEngine):
    """Renders a line icon at paint time, so icons without a fixed colour follow the active theme."""

    def __init__(self, name: str, color: str | None):
        super().__init__()
        self.name, self.color = name, color

    def _color(self, mode: QIcon.Mode) -> str:
        if mode == QIcon.Mode.Disabled:
            return _tint["disabled"]
        return self.color or _tint["ink"]

    def scaledPixmap(self, size: QSize, mode: QIcon.Mode, state: QIcon.State, scale: float) -> QPixmap:
        px = max(1, round(min(size.width(), size.height()) * scale))
        pm = QPixmap(_pixmap(self.name, self._color(mode), px))
        pm.setDevicePixelRatio(scale)
        return pm

    def pixmap(self, size: QSize, mode: QIcon.Mode, state: QIcon.State) -> QPixmap:
        return self.scaledPixmap(size, mode, state, 1.0)

    def paint(self, painter: QPainter, rect, mode: QIcon.Mode, state: QIcon.State) -> None:
        dpr = painter.device().devicePixelRatioF() if painter.device() else 1.0
        painter.drawPixmap(rect, self.scaledPixmap(rect.size(), mode, state, dpr))

    def clone(self) -> QIconEngine:
        return _TintEngine(self.name, self.color)


_engines: list[_TintEngine] = []  # QIcon doesn't keep the Python wrapper alive


@lru_cache(maxsize=None)
def icon(name: str, color: str | None = None) -> QIcon:
    """A line icon; with no ``color`` it uses the theme's ink and re-tints when the theme changes."""
    engine = _TintEngine(name, color)
    _engines.append(engine)
    return QIcon(engine)


# The app icon: the Axentra suite icon set's "pdf" glyph, the same images as packaging/icons/axentra.ico
# (copied by packaging/make_icons.py, kept identical by a test). Bundled with the package, and with the
# PyInstaller build by packaging/axentra.spec.
APP_ICON_DIR = Path(__file__).with_name("brand")
APP_ICON_SIZES = (16, 24, 32, 48, 64, 128, 256)


def app_icon_file(size: int) -> Path:
    return APP_ICON_DIR / f"axentra-{size}.png"


def app_icon() -> QIcon:
    """The Axentra app icon (window, taskbar, Preferences)."""
    ic = QIcon()
    for size in APP_ICON_SIZES:
        pm = QPixmap(str(app_icon_file(size)))
        if not pm.isNull():
            ic.addPixmap(pm)
    return ic
