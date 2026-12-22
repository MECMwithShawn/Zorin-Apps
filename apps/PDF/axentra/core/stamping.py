"""Page stamping: headers & footers, watermarks, Bates numbering and backgrounds."""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path
from typing import Sequence

import pymupdf

from axentra.core.document import PdfDocument

Color = tuple[float, float, float]
POSITIONS = ("top-left", "top-center", "top-right", "bottom-left", "bottom-center", "bottom-right")


def expand_tokens(text: str, *, page: int, pages: int, filename: str, title: str = "",
                  bates: str = "", now: datetime | None = None) -> str:
    """Replace <<page>>, <<pages>>, <<date>>, <<time>>, <<filename>>, <<title>>, <<bates>>."""
    now = now or datetime.now()
    return (text.replace("<<page>>", str(page)).replace("<<pages>>", str(pages))
            .replace("<<date>>", now.strftime("%Y-%m-%d")).replace("<<time>>", now.strftime("%H:%M"))
            .replace("<<filename>>", filename).replace("<<title>>", title).replace("<<bates>>", bates))


def _place_text(page: pymupdf.Page, text: str, position: str, *, font: str, size: float, color: Color,
                margin_x: float, margin_y: float, opacity: float = 1.0) -> None:
    """Draw one line of text at a display-space anchor (respects page /Rotate)."""
    disp = page.rect  # displayed (rotated) page rect
    width = pymupdf.get_text_length(text, fontname=font, fontsize=size)
    vert, horiz = position.split("-")
    x = {"left": margin_x, "center": (disp.width - width) / 2, "right": disp.width - margin_x - width}[horiz]
    y = margin_y + size * 0.8 if vert == "top" else disp.height - margin_y
    pt = pymupdf.Point(x, y) * page.derotation_matrix
    page.insert_text(pt, text, fontname=font, fontsize=size, color=color, rotate=page.rotation,
                     fill_opacity=opacity)


@dataclass
class HeaderFooter:
    texts: dict[str, str] = field(default_factory=dict)   # position -> template text
    font: str = "helv"
    size: float = 10
    color: Color = (0, 0, 0)
    margin_x: float = 36   # 0.5 in
    margin_y: float = 24
    start_number: int = 1
    pages: Sequence[int] | None = None


def apply_header_footer(doc: PdfDocument, hf: HeaderFooter) -> None:
    texts = {k: v for k, v in hf.texts.items() if v.strip()}
    if not texts:
        return
    pages = list(hf.pages) if hf.pages is not None else list(range(doc.page_count))
    total = doc.page_count
    name = doc.display_name
    title = (doc.fitz.metadata or {}).get("title", "")
    with doc.edit("Add header & footer") as d:
        for n, pno in enumerate(pages):
            page = d[pno]
            for pos, template in texts.items():
                text = expand_tokens(template, page=hf.start_number + pno, pages=total + hf.start_number - 1,
                                     filename=name, title=title)
                _place_text(page, text, pos, font=hf.font, size=hf.size, color=hf.color,
                            margin_x=hf.margin_x, margin_y=hf.margin_y)


@dataclass
class Watermark:
    text: str = "CONFIDENTIAL"
    image: str | None = None       # path; used instead of text when set
    font: str = "hebo"
    size: float = 60
    color: Color = (0.75, 0.1, 0.1)
    opacity: float = 0.25
    angle: float = 45              # degrees counter-clockwise, display space
    position: str = "center"       # center | top | bottom
    behind: bool = False           # draw underneath page content
    scale: float = 0.5             # image width relative to page width
    pages: Sequence[int] | None = None


def apply_watermark(doc: PdfDocument, wm: Watermark) -> None:
    pages = list(wm.pages) if wm.pages is not None else list(range(doc.page_count))
    with doc.edit("Add watermark") as d:
        for pno in pages:
            page = d[pno]
            disp = page.rect
            cy = {"center": disp.height / 2, "top": disp.height * 0.18, "bottom": disp.height * 0.82}[wm.position]
            center = pymupdf.Point(disp.width / 2, cy)
            if wm.image:
                w = disp.width * wm.scale
                pix = pymupdf.Pixmap(wm.image)
                h = w * pix.height / max(pix.width, 1)
                r = pymupdf.Rect(center.x - w / 2, center.y - h / 2, center.x + w / 2, center.y + h / 2)
                if wm.opacity < 1:
                    if not pix.alpha:
                        pix = pymupdf.Pixmap(pix, 1)
                    pix.set_alpha(bytes([int(255 * wm.opacity)]) * (pix.width * pix.height))
                page.insert_image(r * page.derotation_matrix, pixmap=pix, overlay=not wm.behind,
                                  rotate=page.rotation)
                continue
            width = pymupdf.get_text_length(wm.text, fontname=wm.font, fontsize=wm.size)
            # baseline start so that the text is centred on `center` before rotation
            start = pymupdf.Point(center.x - width / 2, center.y + wm.size * 0.35)
            pivot = center * page.derotation_matrix
            page.insert_text(start * page.derotation_matrix, wm.text, fontname=wm.font, fontsize=wm.size,
                             color=wm.color, fill_opacity=wm.opacity, overlay=not wm.behind,
                             rotate=page.rotation, morph=(pivot, pymupdf.Matrix(wm.angle)))


@dataclass
class Bates:
    prefix: str = ""
    suffix: str = ""
    start: int = 1
    digits: int = 6
    position: str = "bottom-right"
    font: str = "helv"
    size: float = 10
    color: Color = (0, 0, 0)
    margin_x: float = 36
    margin_y: float = 24
    pages: Sequence[int] | None = None


def bates_label(b: Bates, n: int) -> str:
    return f"{b.prefix}{n:0{b.digits}d}{b.suffix}"


def apply_bates(doc: PdfDocument, b: Bates) -> tuple[str, str]:
    """Number pages; returns (first, last) labels."""
    pages = list(b.pages) if b.pages is not None else list(range(doc.page_count))
    labels = []
    with doc.edit("Bates numbering") as d:
        for n, pno in enumerate(pages):
            label = bates_label(b, b.start + n)
            labels.append(label)
            _place_text(d[pno], label, b.position, font=b.font, size=b.size, color=b.color,
                        margin_x=b.margin_x, margin_y=b.margin_y)
    return (labels[0], labels[-1]) if labels else ("", "")


@dataclass
class Background:
    color: Color = (1.0, 0.98, 0.9)
    image: str | os.PathLike | None = None
    opacity: float = 1.0
    pages: Sequence[int] | None = None


def apply_background(doc: PdfDocument, bg: Background) -> None:
    pages = list(bg.pages) if bg.pages is not None else list(range(doc.page_count))
    with doc.edit("Add background") as d:
        for pno in pages:
            page = d[pno]
            full = page.rect * page.derotation_matrix
            if bg.image:
                page.insert_image(full, filename=str(Path(bg.image)), overlay=False, keep_proportion=False)
            else:
                page.draw_rect(full, color=None, fill=bg.color, overlay=False, fill_opacity=bg.opacity)
