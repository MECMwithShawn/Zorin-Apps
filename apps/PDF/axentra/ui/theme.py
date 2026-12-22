"""Application palette and stylesheet, in light and dark variants.

Colours are named tokens; the stylesheet, the Qt palette and the icon tint are all built from the active
set, so switching theme is a single :func:`apply_theme` call.
"""

from __future__ import annotations

from PySide6.QtCore import Qt
from PySide6.QtGui import QColor, QGuiApplication, QPalette
from PySide6.QtWidgets import QApplication

from axentra.ui import icons

LIGHT = {
    "window": "#F3F4F6", "chrome": "#FFFFFF", "panel": "#F8F9FA", "surface": "#FFFFFF", "canvas": "#E8EAED",
    "input": "#FFFFFF", "border": "#D9DDE2", "divider": "#E5E7EB",
    "text": "#1F2328", "muted": "#6B7280", "ink": "#3F4752", "disabled": "#A9B0B9",
    "accent": "#1E6FB8", "accent_text": "#185C99", "accent_soft": "#DCEAF7", "on_accent": "#FFFFFF",
    "hover": "#ECEEF1", "pressed": "#E1E4E8", "checked": "#E5E8EC", "nav": "#1E6FB8", "nav_active": "#185C99",
    "find": "#FFFBEB", "find_border": "#EFE1A6", "danger_soft": "#F6D5D5", "scroll": "#C5CAD1",
}
DARK = {
    "window": "#1B1D21", "chrome": "#212328", "panel": "#282B31", "surface": "#24272C", "canvas": "#16181B",
    "input": "#1D1F23", "border": "#3B3F46", "divider": "#33363C",
    "text": "#E4E6EA", "muted": "#9AA1AB", "ink": "#C8CDD5", "disabled": "#5E646D",
    "accent": "#4AA8E0", "accent_text": "#7BC3EE", "accent_soft": "#1B3248", "on_accent": "#07121C",
    "hover": "#32363C", "pressed": "#3A3E45", "checked": "#373B42", "nav": "#16304A", "nav_active": "#1F4469",
    "find": "#2C2919", "find_border": "#544A26", "danger_soft": "#5A2E2E", "scroll": "#4A4F57",
}
MODES = ("system", "light", "dark")

_current: dict[str, str] = LIGHT
_mode = "system"
_watching = False
_applying = False


def color(name: str) -> str:
    """A token from the active theme, e.g. ``color("canvas")``."""
    return _current[name]


def is_dark() -> bool:
    return _current is DARK


def stylesheet(t: dict[str, str]) -> str:
    return f"""
QMainWindow, QDialog {{ background: {t['window']}; }}
QToolTip {{ background: {t['surface']}; color: {t['text']}; border: 1px solid {t['border']}; padding: 4px 6px; }}
QMenu {{ background: {t['surface']}; color: {t['text']}; border: 1px solid {t['border']}; padding: 4px; }}
QMenu::item {{ padding: 5px 22px 5px 24px; border-radius: 4px; }}
QMenu::item:selected {{ background: {t['hover']}; }}
QMenu::item:disabled {{ color: {t['disabled']}; }}
QMenu::separator {{ height: 1px; background: {t['divider']}; margin: 4px 8px; }}
QLineEdit {{
    background: {t['input']}; color: {t['text']}; border: 1px solid {t['border']}; border-radius: 4px;
    padding: 2px 5px; selection-background-color: {t['accent']}; selection-color: {t['on_accent']};
}}
QLineEdit:focus {{ border-color: {t['accent']}; }}
QScrollBar:vertical {{ background: transparent; width: 11px; margin: 0; }}
QScrollBar:horizontal {{ background: transparent; height: 11px; margin: 0; }}
QScrollBar::handle {{ background: {t['scroll']}; border-radius: 4px; margin: 2px; }}
QScrollBar::handle:vertical {{ min-height: 32px; }}
QScrollBar::handle:horizontal {{ min-width: 32px; }}
QScrollBar::handle:hover {{ background: {t['muted']}; }}
QScrollBar::add-line, QScrollBar::sub-line {{ width: 0; height: 0; }}
QScrollBar::add-page, QScrollBar::sub-page {{ background: none; }}
QMainWindow::separator {{ background: {t['divider']}; width: 1px; height: 1px; }}

#Ribbon, #RibbonBar {{ background: {t['chrome']}; }}
#RibbonFile {{ background: transparent; color: {t['text']}; border: none; padding: 6px 14px; margin-left: 4px; }}
#RibbonFile:hover {{ background: {t['hover']}; border-radius: 4px; }}
#RibbonTabs::tab {{
    background: transparent; color: {t['text']}; border: none; border-bottom: 2px solid transparent;
    padding: 6px 10px 4px 10px; margin: 0 1px;
}}
#RibbonTabs::tab:hover {{ color: {t['accent_text']}; }}
#RibbonTabs::tab:selected {{ color: {t['accent_text']}; border-bottom-color: {t['accent']}; }}
#RibbonBar QToolButton#QuickAccess {{ border: none; padding: 4px; border-radius: 4px; }}
#RibbonBar QToolButton#QuickAccess:hover {{ background: {t['hover']}; }}
#RibbonPanel {{
    background: {t['panel']}; border: 1px solid {t['divider']}; border-radius: 8px; margin: 2px 8px 6px 8px;
}}
#RibbonScroller, #RibbonScroller > QWidget {{ background: transparent; border: none; }}
QToolButton#RibbonScroll {{
    border: none; color: {t['muted']}; font-size: 16px; padding: 0 4px; border-radius: 6px;
}}
QToolButton#RibbonScroll:hover {{ background: {t['hover']}; color: {t['text']}; }}
#RibbonGroup {{ background: transparent; border: none; border-right: 1px solid {t['divider']}; }}
#RibbonGroupTitle {{ color: {t['muted']}; font-size: 11px; }}
QToolButton#RibbonLarge, QToolButton#RibbonSmall {{
    background: transparent; color: {t['text']}; border: none; border-left: 3px solid transparent;
    border-radius: 4px; padding: 2px 5px 2px 3px;
}}
QToolButton#RibbonLarge:hover, QToolButton#RibbonSmall:hover {{ background: {t['hover']}; }}
QToolButton#RibbonLarge:pressed, QToolButton#RibbonSmall:pressed {{ background: {t['pressed']}; }}
QToolButton#RibbonLarge:checked, QToolButton#RibbonSmall:checked {{
    background: {t['checked']}; border-left-color: {t['accent']};
}}
QToolButton#RibbonLarge:disabled, QToolButton#RibbonSmall:disabled {{ color: {t['disabled']}; }}

QTabWidget#Documents::pane {{ border: none; }}
QTabWidget#Documents > QTabBar {{ background: {t['window']}; }}
QTabWidget#Documents > QTabBar::tab {{
    background: transparent; color: {t['muted']}; padding: 6px 12px; border: none;
    border-top: 2px solid transparent; margin-right: 1px; min-width: 80px;
}}
QTabWidget#Documents > QTabBar::tab:hover {{ background: {t['hover']}; color: {t['text']}; }}
QTabWidget#Documents > QTabBar::tab:selected {{
    background: {t['surface']}; color: {t['text']}; border-top-color: {t['accent']};
}}
QToolButton#TabClose {{ border: none; padding: 1px; border-radius: 3px; }}
QToolButton#TabClose:hover {{ background: {t['danger_soft']}; }}

QDockWidget {{ color: {t['muted']}; }}
QDockWidget::title {{ background: {t['chrome']}; padding: 6px 8px; border-bottom: 1px solid {t['divider']}; }}
QMainWindow > QTabBar {{ background: {t['chrome']}; border-top: 1px solid {t['divider']}; }}
QMainWindow > QTabBar::tab {{
    background: transparent; color: {t['muted']}; border: none; border-top: 2px solid transparent;
    padding: 5px 12px;
}}
QMainWindow > QTabBar::tab:hover {{ color: {t['text']}; }}
QMainWindow > QTabBar::tab:selected {{ color: {t['text']}; border-top-color: {t['accent']}; }}
#PaneRail {{ background: {t['chrome']}; border: none; border-right: 1px solid {t['divider']}; padding: 4px 3px; spacing: 2px; }}
#PaneRail QToolButton {{
    border: none; border-left: 2px solid transparent; border-radius: 4px; padding: 5px 5px 5px 4px;
}}
#PaneRail QToolButton:hover {{ background: {t['hover']}; }}
#PaneRail QToolButton:checked {{ background: {t['checked']}; border-left-color: {t['accent']}; }}
#Thumbnails {{ background: {t['surface']}; border: none; }}

QStatusBar {{ background: {t['chrome']}; border-top: 1px solid {t['divider']}; color: {t['muted']}; }}
QStatusBar QLabel {{ color: {t['muted']}; }}
QStatusBar QToolButton {{ border: none; padding: 3px; border-radius: 3px; }}
QStatusBar QToolButton:hover {{ background: {t['hover']}; }}
QStatusBar QToolButton:checked {{ background: {t['checked']}; }}
#FindBar {{ background: {t['find']}; border-bottom: 1px solid {t['find_border']}; }}

#Backstage {{ background: {t['surface']}; }}
#BackstageNav {{ background: {t['nav']}; }}
#BackstageNav QToolButton {{
    color: white; border: none; padding: 10px 18px; text-align: left; font-size: 14px;
}}
#BackstageNav QToolButton:hover {{ background: rgba(255,255,255,0.12); }}
#BackstageNav QToolButton:checked {{ background: {t['nav_active']}; }}
#BackstageTitle {{ font-size: 24px; color: {t['text']}; font-weight: 300; }}
#RecentList {{ border: none; font-size: 13px; background: {t['surface']}; }}
#RecentList::item {{ padding: 8px; border-bottom: 1px solid {t['divider']}; }}
#RecentList::item:hover {{ background: {t['hover']}; }}
#StartPage {{ background: {t['canvas']}; }}
#StartCard {{ background: {t['surface']}; border-radius: 8px; border: 1px solid {t['border']}; }}
#StartCard QPushButton {{
    background: {t['surface']}; color: {t['text']}; border: 1px solid {t['border']}; border-radius: 4px;
    padding: 6px 14px;
}}
#StartCard QPushButton:hover {{ background: {t['hover']}; border-color: {t['accent']}; }}
#StartTitle {{ font-size: 28px; color: {t['text']}; font-weight: 300; }}
#StartHint {{ color: {t['muted']}; font-size: 13px; }}
"""


def palette(t: dict[str, str]) -> QPalette:
    pal = QPalette()
    roles = {
        QPalette.ColorRole.Window: t["window"], QPalette.ColorRole.WindowText: t["text"],
        QPalette.ColorRole.Base: t["surface"], QPalette.ColorRole.AlternateBase: t["panel"],
        QPalette.ColorRole.Text: t["text"], QPalette.ColorRole.Button: t["panel"],
        QPalette.ColorRole.ButtonText: t["text"], QPalette.ColorRole.BrightText: t["on_accent"],
        QPalette.ColorRole.Highlight: t["accent"], QPalette.ColorRole.HighlightedText: t["on_accent"],
        QPalette.ColorRole.ToolTipBase: t["surface"], QPalette.ColorRole.ToolTipText: t["text"],
        QPalette.ColorRole.PlaceholderText: t["muted"], QPalette.ColorRole.Link: t["accent_text"],
        QPalette.ColorRole.Light: t["surface"], QPalette.ColorRole.Midlight: t["divider"],
        QPalette.ColorRole.Mid: t["border"], QPalette.ColorRole.Dark: t["border"],
        QPalette.ColorRole.Shadow: "#000000",
    }
    for role, value in roles.items():
        pal.setColor(role, QColor(value))
    for role in (QPalette.ColorRole.WindowText, QPalette.ColorRole.Text, QPalette.ColorRole.ButtonText):
        pal.setColor(QPalette.ColorGroup.Disabled, role, QColor(t["disabled"]))
    return pal


def _system_is_dark() -> bool:
    return QGuiApplication.styleHints().colorScheme() == Qt.ColorScheme.Dark


def apply_theme(app: QApplication, mode: str = "system") -> None:
    """Apply ``"light"``, ``"dark"`` or ``"system"`` (follows the Windows setting, live)."""
    global _current, _mode, _watching, _applying
    if _applying:
        return
    _applying = True
    try:
        _mode = mode if mode in MODES else "system"
        hints = QGuiApplication.styleHints()
        # Tell Qt (and Windows, for the title bar) which scheme we use; Unknown = follow the OS.
        hints.setColorScheme({"light": Qt.ColorScheme.Light, "dark": Qt.ColorScheme.Dark}
                             .get(_mode, Qt.ColorScheme.Unknown))
        _current = DARK if _mode == "dark" or (_mode == "system" and _system_is_dark()) else LIGHT
        icons.set_tint(_current["ink"], _current["disabled"])
        app.setStyle("Fusion")
        app.setPalette(palette(_current))
        app.setStyleSheet(stylesheet(_current))
        if not _watching:
            _watching = True
            hints.colorSchemeChanged.connect(lambda _s: _mode == "system" and apply_theme(app, "system"))
        for w in app.topLevelWidgets():
            w.update()
    finally:
        _applying = False
