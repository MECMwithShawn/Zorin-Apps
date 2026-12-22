"""Small reusable widgets."""

from __future__ import annotations

from PySide6.QtCore import Qt, Signal
from PySide6.QtGui import QColor, QIcon, QPixmap
from PySide6.QtWidgets import (
    QCheckBox, QColorDialog, QHBoxLayout, QLineEdit, QSlider, QSpinBox, QToolButton, QWidget,
)

from axentra.core.pages import parse_page_range

RGB = tuple[float, float, float]


def to_qcolor(c: RGB | None) -> QColor:
    if c is None:
        return QColor(0, 0, 0, 0)
    return QColor.fromRgbF(*c)


def from_qcolor(q: QColor) -> RGB:
    return (round(q.redF(), 4), round(q.greenF(), 4), round(q.blueF(), 4))


class ColorButton(QToolButton):
    """Colour swatch; ``allow_none`` adds a 'No colour' state."""

    changed = Signal()

    def __init__(self, color: RGB | None = (0, 0, 0), allow_none: bool = False, parent: QWidget | None = None):
        super().__init__(parent)
        self._color = color
        self.allow_none = allow_none
        self.setMinimumWidth(48)
        self.clicked.connect(self._pick)
        self._refresh()

    @property
    def color(self) -> RGB | None:
        return self._color

    def set_color(self, c: RGB | None) -> None:
        self._color = c
        self._refresh()
        self.changed.emit()

    def _refresh(self) -> None:
        pm = QPixmap(30, 16)
        if self._color is None:
            pm.fill(Qt.GlobalColor.white)
            from PySide6.QtGui import QPainter, QPen
            p = QPainter(pm)
            p.setPen(QPen(QColor("#C00"), 2))
            p.drawLine(0, 16, 30, 0)
            p.end()
        else:
            pm.fill(to_qcolor(self._color))
        self.setIcon(QIcon(pm))
        self.setToolTip("No colour" if self._color is None else to_qcolor(self._color).name())

    def _pick(self) -> None:
        opts = QColorDialog.ColorDialogOption(0)
        q = QColorDialog.getColor(to_qcolor(self._color or (0, 0, 0)), self, "Choose colour", opts)
        if q.isValid():
            self.set_color(from_qcolor(q))


class NoneableColor(QWidget):
    """Colour button plus a 'none' checkbox (e.g. fill colour)."""

    def __init__(self, color: RGB | None, label: str = "None", parent: QWidget | None = None):
        super().__init__(parent)
        h = QHBoxLayout(self)
        h.setContentsMargins(0, 0, 0, 0)
        self.button = ColorButton(color or (1, 1, 1))
        self.none = QCheckBox(label)
        self.none.setChecked(color is None)
        self.button.setEnabled(color is not None)
        self.none.toggled.connect(lambda on: self.button.setEnabled(not on))
        h.addWidget(self.button)
        h.addWidget(self.none)
        h.addStretch(1)

    @property
    def color(self) -> RGB | None:
        return None if self.none.isChecked() else self.button.color


class OpacitySlider(QWidget):
    def __init__(self, value: float = 1.0, parent: QWidget | None = None):
        super().__init__(parent)
        h = QHBoxLayout(self)
        h.setContentsMargins(0, 0, 0, 0)
        self.slider = QSlider(Qt.Orientation.Horizontal)
        self.slider.setRange(5, 100)
        self.spin = QSpinBox()
        self.spin.setRange(5, 100)
        self.spin.setSuffix(" %")
        self.slider.valueChanged.connect(self.spin.setValue)
        self.spin.valueChanged.connect(self.slider.setValue)
        self.slider.setValue(int(round(value * 100)))
        h.addWidget(self.slider, 1)
        h.addWidget(self.spin)

    @property
    def value(self) -> float:
        return self.slider.value() / 100


class PageRangeEdit(QLineEdit):
    def __init__(self, page_count: int, text: str = "all", parent: QWidget | None = None):
        super().__init__(text, parent)
        self.page_count = page_count
        self.setPlaceholderText("all, 1-3, 5, odd, even")
        self.setToolTip(f"Pages 1-{page_count}, e.g. 1-3, 5, 8-  ·  all  ·  odd  ·  even")

    def pages(self) -> list[int]:
        return parse_page_range(self.text(), self.page_count)
