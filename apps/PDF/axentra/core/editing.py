"""Content editing (Edit tab): text blocks, added text/images, image operations, links,
attachments and layers."""

from __future__ import annotations

import difflib
import math
import os
import re
import unicodedata
from dataclasses import dataclass
from pathlib import Path

import pymupdf
from pymupdf import mupdf

from axentra.core.document import Operation, PdfDocument
from axentra.core.text import TEXT_FLAGS

Color = tuple[float, float, float]

BASE14 = {
    # (serif, mono, bold, italic) -> base-14 short name
    (False, False, False, False): "helv", (False, False, True, False): "hebo",
    (False, False, False, True): "heit", (False, False, True, True): "hebi",
    (True, False, False, False): "tiro", (True, False, True, False): "tibo",
    (True, False, False, True): "tiit", (True, False, True, True): "tibi",
    (False, True, False, False): "cour", (False, True, True, False): "cobo",
    (False, True, False, True): "coit", (False, True, True, True): "cobi",
}
FONT_CHOICES = {
    "Helvetica": "helv", "Helvetica Bold": "hebo", "Helvetica Italic": "heit",
    "Times": "tiro", "Times Bold": "tibo", "Times Italic": "tiit",
    "Courier": "cour", "Courier Bold": "cobo",
}
ALIGN = {"left": 0, "center": 1, "right": 2, "justify": 3}
LINE_PITCH = 1.2  # line spacing (x font size) for new lines in text that had only one

# direction of text (unrotated space) -> rotate argument for insert_text/insert_textbox
_DIR_TO_ROTATE = {(1, 0): 0, (0, -1): 90, (-1, 0): 180, (0, 1): 270}


def _int_color(c: int) -> Color:
    return ((c >> 16) & 255) / 255, ((c >> 8) & 255) / 255, (c & 255) / 255


def _base14(font: str, flags: int) -> str:
    """The base-14 font closest to a span's font (by its flags and name)."""
    name = font.lower()
    bold = bool(flags & 16) or "bold" in name
    italic = bool(flags & 2) or "italic" in name or "oblique" in name
    serif, mono = bool(flags & 4), bool(flags & 8)
    # the name is more reliable than the flags (MuPDF reports some embedded sans fonts as serif)
    if any(k in name for k in ("courier", "mono", "consol")):
        serif, mono = False, True
    elif any(k in name for k in ("sans", "helvetica", "arial", "verdana", "calibri", "segoe")):
        serif, mono = False, False
    elif any(k in name for k in ("times", "roman", "georgia", "garamond", "serif")):
        serif, mono = True, False
    return BASE14[(serif and not mono, mono, bold, italic)]


@dataclass(frozen=True)
class RunStyle:
    """How one character of a text frame is drawn."""
    font: str
    size: float
    color: int   # 0xRRGGBB
    flags: int


def _span_style(span: dict) -> RunStyle:
    return RunStyle(span["font"], round(span["size"], 1), span["color"], span["flags"])


@dataclass
class TextBlock:
    page: int
    rect: pymupdf.Rect
    text: str
    font: str
    size: float
    color: Color
    flags: int
    rotate: int
    baseline: float | None = None  # y of the first line's baseline (horizontal text)
    ocr: bool = False  # text and position come from OCR (the PDF's own text can't be read back)
    erase: tuple = ()  # for OCR frames: boxes of exactly the original glyphs this frame replaces
    unmapped: bool = False  # drawn with a font that has no character map (see _unmapped_fonts)
    line_pitch: float | None = None  # baseline-to-baseline distance of a multi-line frame
    align: str = "left"  # inferred from the lines' edges (or, for one line, its place on the page)
    baselines: tuple = ()  # each line's baseline (horizontal text)
    styles: tuple | None = None  # one RunStyle per character of ``text`` when the frame mixes styles
    invisible: bool = False  # an invisible text layer (OCR of a scan): what shows is the image beneath

    @property
    def bold(self) -> bool:
        return bool(self.flags & 16) or "bold" in self.font.lower()

    @property
    def italic(self) -> bool:
        return bool(self.flags & 2) or any(k in self.font.lower() for k in ("italic", "oblique"))

    @property
    def serif(self) -> bool:
        return bool(self.flags & 4)

    @property
    def mono(self) -> bool:
        return bool(self.flags & 8)

    @property
    def base14(self) -> str:
        return _base14(self.font, self.flags)

    @property
    def readable(self) -> bool:
        """False when the PDF's font has no usable character map, so the text extracts as scrambled or
        control codes. Such text can't be shown for editing or rewritten faithfully."""
        if self.unmapped:
            return False
        chars = [ch for ch in self.text if ch not in "\n "]
        if not chars:
            return False
        bad = sum(1 for ch in chars if ch == "�" or unicodedata.category(ch) in ("Cc", "Co", "Cn", "Cs"))
        return bad / len(chars) <= 0.2


@dataclass
class _Row:
    """One visual line: MuPDF line fragments on the same baseline, close together."""
    rect: pymupdf.Rect
    text: str
    spans: list
    styles: list | None = None  # the span drawing each character of ``text``

    def __post_init__(self) -> None:
        if self.styles is None:
            self.styles = [sp for sp in self.spans for _ch in sp["text"]]


def _rows(lines: list[dict]) -> list[_Row]:
    """Rebuild visual lines. Some PDFs (Type3 fonts especially) come out of MuPDF as several "lines" per
    visual line; joining those with newlines would turn one row into a stack. Fragments far apart on the
    same baseline stay separate rows: they are table columns."""
    rows: list[_Row] = []
    for line in sorted(lines, key=lambda ln: (round((ln["bbox"][1] + ln["bbox"][3]) / 2), ln["bbox"][0])):
        rect = pymupdf.Rect(line["bbox"])
        text = "".join(s["text"] for s in line["spans"])
        size = max((s["size"] for s in line["spans"]), default=10)
        for row in rows:
            v_overlap = min(rect.y1, row.rect.y1) - max(rect.y0, row.rect.y0)
            gap = rect.x0 - row.rect.x1
            if v_overlap > 0.5 * min(rect.height, row.rect.height) and -1 <= gap <= 1.5 * size:
                sep = "" if row.text.endswith(" ") or text.startswith(" ") else " "
                row.text += sep + text
                row.styles += [row.styles[-1]] * len(sep) + [sp for sp in line["spans"] for _ch in sp["text"]]
                row.rect |= rect
                row.spans.extend(line["spans"])
                break
        else:
            rows.append(_Row(rect, text, list(line["spans"])))
    return rows


def _frames(rows: list[_Row]) -> list[list[_Row]]:
    """Group visual lines into text frames. MuPDF often merges the cells of a table row into a single
    block; editing that as one paragraph would restack the columns. A row joins a frame only if it sits
    below the frame's last row and overlaps it horizontally (so centred paragraphs stay whole)."""
    frames: list[list[_Row]] = []
    for row in sorted(rows, key=lambda r: (r.rect.y0, r.rect.x0)):
        for frame in frames:
            last = frame[-1].rect
            below = row.rect.y0 >= last.y0 + 0.5 * last.height
            overlaps = min(row.rect.x1, last.x1) - max(row.rect.x0, last.x0) > 0
            if below and overlaps:
                frame.append(row)
                break
        else:
            frames.append([row])
    return frames


def _unmapped_fonts(page: pymupdf.Page) -> set[str]:
    """Names (as MuPDF reports them on spans) of fonts with no character map: Type3 fonts and
    Identity-encoded CID fonts without /ToUnicode. Their text extracts as scrambled characters that
    often look plausible, so the text itself can't tell us it's wrong."""
    doc, out = page.parent, set()
    for xref, _ext, typ, basefont, _name, encoding, *_ in page.get_fonts(full=True):
        if doc.xref_get_key(xref, "ToUnicode")[0] != "null":
            continue
        if typ == "Type3":
            out.add(f"Type3 ({xref} 0 R)")
        elif typ == "Type0" and (encoding or "").startswith("Identity"):
            out.add(basefont.split("+", 1)[-1])
    return out


def _infer_align(frame: list[_Row], page_width: float | None) -> str:
    """Alignment from the lines' edges: shared left edges mean left, shared right edges right, shared
    centres centred. A single line is centred when it sits in the middle of the page, right-aligned when
    it hugs the right margin from the right half; otherwise (and for unknown pages) left."""
    tol = 1.5
    if len(frame) > 1:
        def spread(values: list[float]) -> float:
            return max(values) - min(values)
        lefts = [r.rect.x0 for r in frame]
        if spread(lefts) <= tol:
            return "left"
        if spread([r.rect.x1 for r in frame]) <= tol:
            return "right"
        if spread([(r.rect.x0 + r.rect.x1) / 2 for r in frame]) <= tol:
            return "center"
        return "left"
    if not page_width:
        return "left"
    r = frame[0].rect
    if abs((r.x0 + r.x1) / 2 - page_width / 2) <= max(3.0, 0.02 * page_width) and r.x0 > 0.15 * page_width:
        return "center"
    if r.x0 > 0.6 * page_width and r.x1 > 0.88 * page_width:
        return "right"
    return "left"


def _frame_block(page_no: int, frame: list[_Row], rotate: int, unmapped: set[str] = frozenset(),
                 page_width: float | None = None) -> TextBlock | None:
    spans = [s for row in frame for s in row.spans]
    joined = "\n".join(row.text for row in frame)
    text = joined.strip()
    if not text or not spans:
        return None
    main = max(spans, key=lambda s: len(s["text"].strip()))
    rect = pymupdf.Rect(frame[0].rect)
    for row in frame[1:]:
        rect |= row.rect
    baseline = frame[0].spans[0]["origin"][1] if rotate == 0 and "origin" in frame[0].spans[0] else None
    chars = sum(len(s["text"].strip()) for s in spans)
    bad = sum(len(s["text"].strip()) for s in spans if s["font"] in unmapped)
    pitch = None
    if rotate == 0 and len(frame) > 1:
        pitch = _pitch([row.spans[0]["origin"][1] for row in frame if "origin" in row.spans[0]])
    styles = None
    baselines: tuple = ()
    if rotate == 0:
        baselines = tuple(row.spans[0]["origin"][1] for row in frame if "origin" in row.spans[0])
        if len(baselines) != len(frame):
            baselines = ()
        per_char = []
        for row in frame:
            if per_char:
                per_char.append(per_char[-1])   # the newline
            per_char += row.styles
        start = len(joined) - len(joined.lstrip())
        keyed = [_span_style(sp) for sp in per_char[start:start + len(text)]]
        if len(keyed) == len(text) and len(set(keyed)) > 1:
            styles = tuple(keyed)
    invisible = all(sp.get("alpha", 255) == 0 for sp in spans if sp["text"].strip())
    return TextBlock(page_no, rect, text, main["font"], round(main["size"], 1), _int_color(main["color"]),
                     main["flags"], rotate, baseline, unmapped=bool(chars) and bad > chars / 2, line_pitch=pitch,
                     align=_infer_align(frame, page_width) if rotate == 0 else "left", baselines=baselines,
                     styles=None if invisible else styles, invisible=invisible)


def _pitch(baselines: list[float], tolerance: float = 2.0) -> float | None:
    """Typical baseline-to-baseline distance (median), merging baselines closer than ``tolerance``."""
    rows: list[float] = []
    for y in sorted(baselines):
        if not rows or y - rows[-1] > tolerance:
            rows.append(y)
    gaps = sorted(b - a for a, b in zip(rows, rows[1:]))
    return gaps[len(gaps) // 2] if gaps else None


def page_needs_ocr_for_editing(doc: PdfDocument, page_no: int) -> bool:
    """True when some of the page's text can only be edited through OCR."""
    return any(not b.readable for b in text_blocks(doc, page_no))


def _with_ocr_frames(page: pymupdf.Page, page_no: int, blocks: list[TextBlock], tessdata: str,
                     language: str = "eng") -> list[TextBlock]:
    """Replace unreadable frames with OCR'd ones. Fonts without a character map usually also have wrong
    metrics, so MuPDF places their text off from where it's drawn; OCR gives both the words and where
    they really are. Each OCR frame remembers which original glyphs it covers, so an edit removes
    exactly those."""
    bad = [b for b in blocks if not b.readable]
    if not bad:
        return blocks
    glyphs: list[tuple[pymupdf.Rect, dict]] = []  # original glyphs of unreadable text, with their span
    baselines: list[float] = []  # each glyph's origin: its true baseline, even when its box is off
    for blk in page.get_text("rawdict", flags=TEXT_FLAGS)["blocks"]:
        for line in blk.get("lines", []):
            for span in line["spans"]:
                for ch in span["chars"]:
                    r = pymupdf.Rect(ch["bbox"])
                    if any(b.rect.contains(r.tl + (r.br - r.tl) * 0.5) for b in bad):
                        glyphs.append((r, span))
                        baselines.append(ch["origin"][1])
    tp = page.get_textpage_ocr(language=language, dpi=300, full=True, tessdata=tessdata)
    ocr_frames = [f for b in page.get_text("dict", textpage=tp, flags=TEXT_FLAGS)["blocks"]
                  if b.get("type") == 0 for f in _frames(_rows(b["lines"]))]
    # How far MuPDF's idea of these glyphs is from where they're drawn (one offset per page).
    ocr_rows = [row for f in ocr_frames for row in f]
    shifts = []
    for b in bad:
        near = [r for r in ocr_rows
                if min(r.rect.x1, b.rect.x1) - max(r.rect.x0, b.rect.x0) > 0.5 * min(r.rect.width, b.rect.width)
                and abs(r.rect.y1 - b.rect.y1) < 2 * b.size]
        if near:
            best = min(near, key=lambda r: abs(r.rect.y0 - b.rect.y0))
            shifts.append((b.rect.x0 - best.rect.x0, b.rect.y0 - best.rect.y0))
    dx = sorted(s[0] for s in shifts)[len(shifts) // 2] if shifts else 0.0
    dy = sorted(s[1] for s in shifts)[len(shifts) // 2] if shifts else 0.0

    out = [b for b in blocks if b.readable]
    used: set[int] = set()
    for frame in ocr_frames:
        fb = _frame_block(page_no, frame, 0, page_width=page.rect.width)
        if fb is None:
            continue
        fb.styles = None
        pad = 0.25 * max(row.rect.height for row in frame)
        area = fb.rect + (-pad, -pad, pad, pad)
        mine = [i for i, (r, _s) in enumerate(glyphs)
                if i not in used and area.contains(pymupdf.Point((r.x0 + r.x1) / 2 - dx, (r.y0 + r.y1) / 2 - dy))]
        if not mine:
            continue  # OCR of text MuPDF can already read: keep MuPDF's frame
        used.update(mine)
        span = glyphs[mine[0]][1]
        sizes = sorted(glyphs[i][1]["size"] for i in mine)
        fb.font, fb.size = span["font"], round(sizes[len(sizes) // 2], 1)
        fb.color, fb.flags = _int_color(span["color"]), span["flags"]
        fb.ocr, fb.erase = True, tuple(glyphs[i][0] for i in mine)
        fb.baseline = min(baselines[i] for i in mine)  # first line's baseline, exact (OCR's is only near)
        fb.line_pitch = _pitch([baselines[i] for i in mine], tolerance=0.4 * fb.size) if len(frame) > 1 else None
        out.append(fb)
    # unreadable frames OCR found nothing for stay (still unreadable)
    out += [b for b in bad if not any(b.rect.contains(glyphs[i][0].tl + (glyphs[i][0].br - glyphs[i][0].tl) * 0.5)
                                      for i in used)]
    return out


def text_blocks(doc: PdfDocument, page_no: int, tessdata: str | None = None) -> list[TextBlock]:
    """Editable text frames (paragraphs, or single table cells) with their dominant font, in unrotated
    coordinates. With ``tessdata`` (a folder holding eng.traineddata), text whose font can't be read back
    is recovered by OCR, with its true position."""
    page = doc.fitz[page_no]
    unmapped = _unmapped_fonts(page)
    out = []
    for b in page.get_text("dict", flags=TEXT_FLAGS)["blocks"]:
        if b.get("type") != 0 or not b.get("lines"):
            continue
        d = b["lines"][0]["dir"]
        rotate = _DIR_TO_ROTATE.get((round(d[0]), round(d[1])), 0)
        if rotate == 0:
            frames = _frames(_rows(b["lines"]))
        else:  # row/column reconstruction reasons about horizontal text only; rotated text stays one block
            frames = [[_Row(pymupdf.Rect(ln["bbox"]), "".join(s["text"] for s in ln["spans"]), ln["spans"])
                       for ln in b["lines"]]]
        for frame in frames:
            fb = _frame_block(page_no, frame, rotate, unmapped, page.rect.width if page.rotation == 0 else None)
            if fb is not None:
                out.append(fb)
    if tessdata and any(not b.readable for b in out):
        out = _with_ocr_frames(page, page_no, out, tessdata)
    return out


_LIGATE = [("ffi", "ﬃ"), ("ffl", "ﬄ"), ("ff", "ﬀ"), ("fi", "ﬁ"), ("fl", "ﬂ")]


def _ligate(text: str) -> str:
    for seq, lig in _LIGATE:
        text = text.replace(seq, lig)
    return text


def _original_font(page: pymupdf.Page, fontname: str, text: str) -> tuple[bytes | None, str]:
    """The embedded font program, if it can render ``text``, and the text to draw with it.

    Text is read with ligatures expanded ("fi"), but a subset font may hold only the ligature glyph and
    no standalone "f"; then the f-sequences are drawn as ligatures again so the original font still works."""
    found = _embedded_font(page, fontname)
    if found is None:
        return None, text
    buf, font = found
    for candidate in (text, _ligate(text)):
        if all(font.has_glyph(ord(ch)) for ch in candidate if not ch.isspace()):
            return buf, candidate
    return None, text


def _font_key(name: str) -> str:
    """Comparable font name: spans and font dictionaries can name the same font differently
    ("ABCDEF+Georgia" / "Georgia Regular" / "Georgia")."""
    key = re.sub(r"[^a-z0-9]", "", name.split("+", 1)[-1].lower())
    return key[:-len("regular")] if key.endswith("regular") and len(key) > len("regular") else key


def _embedded_font(page: pymupdf.Page, fontname: str) -> tuple[bytes, pymupdf.Font] | None:
    wanted = _font_key(fontname)
    doc = page.parent
    for xref, ext, _type, basefont, *_ in page.get_fonts(full=True):
        if _font_key(basefont) != wanted or ext in ("n/a", ""):
            continue
        try:
            _name, fext, _t, buf = doc.extract_font(xref)
        except Exception:  # noqa: BLE001
            return None
        if not buf or fext not in ("ttf", "otf", "cff", "pfa", "pfb"):
            return None
        try:
            return buf, pymupdf.Font(fontbuffer=buf)
        except Exception:  # noqa: BLE001
            return None
    return None


class TextDoesNotFit(ValueError):
    """The text can't be laid out in the space available, even at the smallest allowed size. Raised
    before anything on the page is removed, and inside ``doc.edit`` so the page is restored."""

    def __init__(self, message: str = "The text doesn't fit in the space available on the page. "
                                      "Shorten it or choose a smaller font size."):
        super().__init__(message)


@dataclass
class _Layout:
    """Where and how big text will be set: the outcome of a successful dry run."""
    rect: pymupdf.Rect
    size: float
    lineheight: float | None


def _plan_textbox(page: pymupdf.Page, rect: pymupdf.Rect, text: str, *, fontname: str, fontsize: float,
                  align: int, rotate: int, fontfile_buffer: bytes | None = None, grow: bool = True,
                  min_scale: float = 1.0, baseline: float | None = None, keep_lines: bool = False,
                  line_pitch: float | None = None, line_spacing: float | None = None) -> _Layout:
    """Find a box and font size that fit, growing the box (then shrinking the font) as needed. Only dry
    runs on a scratch page: ``page`` is left untouched. With ``min_scale`` < 1 the font first shrinks to
    that fraction of ``fontsize`` before the box grows over what lies below it. With ``baseline``
    (horizontal text), the first line stays on that baseline whatever size is chosen. With ``keep_lines``,
    each line of ``text`` stays one line (as in a text editor): the box widens, up to the page edge,
    before anything wraps. With ``line_pitch``, lines are exactly that far apart (baseline to baseline),
    whatever font size is chosen; with ``line_spacing`` instead, they are that many times the chosen size
    apart (a single line's own spacing shrinks with it). Raises TextDoesNotFit when nothing fits."""
    bounds = page.rect * page.derotation_matrix
    metrics = pymupdf.Font(fontbuffer=fontfile_buffer) if fontfile_buffer is not None else pymupdf.Font(fontname)

    def pitch(size: float) -> float | None:
        return line_pitch or (size * line_spacing if line_spacing else None)

    def lineheight_for(size: float, r: pymupdf.Rect) -> float | None:
        # A line's spacing only sets where the lines after it go: text that stays on one line sits on the
        # same baseline either way, and needs only its own height, not a full pitch, inside the box.
        if not pitch(size):
            return None
        width = r.width if rotate in (0, 180) else r.height
        if "\n" not in text and metrics.text_length(text, fontsize=size) <= width - 1:
            return None
        # PyMuPDF spaces textbox lines by size * ascender * lineheight (and starts at top + size * ascender)
        return pitch(size) / (size * metrics.ascender)

    # The box's width is settled once, at the starting size (smaller sizes need no more): with
    # ``keep_lines``, widen it only towards room the alignment actually grows into: left (and justified)
    # text rightwards, right-aligned text leftwards, centred text equally both ways (so by twice the
    # smaller margin). Counting room on the other side pushed the text off the page.
    base = pymupdf.Rect(rect)
    if keep_lines and rotate == 0:
        need = max(metrics.text_length(line, fontsize=fontsize) for line in text.split("\n")) + 1.5
        if need > base.width:
            right, left = max(0.0, bounds.x1 - 4 - base.x1), max(0.0, base.x0 - bounds.x0 - 4)
            if align == 1:
                extra = min(need - base.width, 2 * min(left, right))
                base.x0, base.x1 = base.x0 - extra / 2, base.x1 + extra / 2
            elif align == 2:
                base.x0 -= min(need - base.width, left)
            else:
                base.x1 += min(need - base.width, right)
    lines = text.count("\n") + 1

    def box(size: float, grown: float = 0.0) -> pymupdf.Rect:
        """The box for ``size``, grown ``grown`` points over what lies below it (or to its right)."""
        r = pymupdf.Rect(base)
        if baseline is not None and rotate == 0:  # textboxes put the first baseline at top + ascender
            r.y0 = baseline - metrics.ascender * size
            r.y1 = max(r.y1, r.y0 + size * 1.2)
        if keep_lines and rotate == 0:
            # Lines kept whole and pinned to their baseline only need vertical room: take it before
            # shrinking the font (textboxes want ~1.7x the size per line; the rest below is empty space).
            room = (lines * pitch(size) / metrics.ascender - metrics.descender * size + 0.5
                    if lineheight_for(size, r) else lines * size * 1.8)
            r.y1 = max(r.y1, min(bounds.y1, r.y0 + room))
        if rotate in (90, 270):
            r.x1 = min(max(r.x1, bounds.x1), r.x1 + grown)
        else:
            r.y1 = min(max(r.y1, bounds.y1), r.y1 + grown)
        return r

    def fits(size: float, grown: float = 0.0) -> _Layout | None:
        r = box(size, grown)
        lineheight = lineheight_for(size, r)
        # A dry run on a scratch page tells us whether the text fits.
        if _probe_fit(r, text, fontname, size, align, rotate, fontfile_buffer, lineheight) >= 0:
            return _Layout(r, size, lineheight)
        return None

    def first(count: int, attempt) -> _Layout | None:
        """The first of ``attempt(0..count-1)`` that fits, by bisection: each attempt has more room
        than the one before (smaller text, or a bigger box), so the ones that fit form a tail."""
        best = attempt(count - 1) if count > 0 else None
        if best is None:
            return None
        lo, hi = -1, count - 1  # attempt(lo) fails (or is before the first), attempt(hi) fits
        while hi - lo > 1:
            mid = (lo + hi) // 2
            got = attempt(mid)
            if got is not None:
                hi, best = mid, got
            else:
                lo = mid
        return best

    # In order of preference, each tried only when the one before can't fit (searched by bisection, so
    # a long text or a large starting size costs a few dozen dry runs, not hundreds):
    #   1. the font, from ``fontsize`` down to ``min_scale`` of it in 0.25pt steps, box as given;
    layout = fits(fontsize)
    if layout is not None:
        return layout
    steps = int((fontsize - fontsize * min_scale) / 0.25 + 1e-6)
    layout = first(steps, lambda i: fits(fontsize - 0.25 * (i + 1)))
    if layout is not None:
        return layout
    size = fontsize - 0.25 * steps
    #   2. at that size, the box grown over what lies below it (or to its right) up to the page edge,
    #      no further than needed (to within half a point);
    full = 0.0
    if grow:
        r = box(size)
        full = max(0.0, (bounds.x1 - r.x1) if rotate in (90, 270) else (bounds.y1 - r.y1))
    if full > 0:
        layout = first(int(full / 0.5) + 1, lambda i: fits(size, min(full, 0.5 * (i + 1))))
        if layout is not None:
            return layout
    #   3. in the box grown to the page edge, the font down to 4pt in 0.5pt steps.
    edge = float("inf") if grow else 0.0
    smaller = [max(4.0, size - 0.5 * (i + 1)) for i in range(math.ceil(max(0.0, size - 4) / 0.5))]
    layout = first(len(smaller), lambda i: fits(smaller[i], edge))
    if layout is None:
        raise TextDoesNotFit()
    return layout


def _insert_layout(page: pymupdf.Page, layout: _Layout, text: str, *, fontname: str, color: Color,
                   align: int, rotate: int, fontfile_buffer: bytes | None = None, opacity: float = 1.0) -> None:
    """Set text as planned. insert_textbox() writes nothing when text overflows, so a negative result
    means the text would be lost: raise (rolling the edit back) rather than carry on."""
    if fontfile_buffer is not None:
        page.insert_font(fontname=fontname, fontbuffer=fontfile_buffer)
    rc = page.insert_textbox(layout.rect, text, fontname=fontname, fontsize=layout.size, color=color,
                             align=align, rotate=rotate, fill_opacity=opacity, lineheight=layout.lineheight)
    if rc < 0:
        raise TextDoesNotFit()


def _probe_fit(rect: pymupdf.Rect, text: str, fontname: str, size: float, align: int, rotate: int,
               buf: bytes | None, lineheight: float | None = None) -> float:
    with pymupdf.open() as scratch:
        p = scratch.new_page(width=max(rect.x1 + 10, 50), height=max(rect.y1 + 10, 50))
        if buf is not None:
            p.insert_font(fontname=fontname, fontbuffer=buf)
        return p.insert_textbox(rect, text, fontname=fontname, fontsize=size, align=align, rotate=rotate,
                                lineheight=lineheight)


_LIFTED_SUBTYPE = "AxentraPendingRedact"


def _scan_colors(page: pymupdf.Page, rect: pymupdf.Rect) -> tuple[Color, Color]:
    """The paper and ink colours of a scanned area: the commonest light colour and the median of the
    clearly darker pixels (black when there are none)."""
    pix = page.get_pixmap(clip=rect, dpi=150, annots=False, colorspace=pymupdf.csRGB, alpha=False)
    data, n = pix.samples, pix.n
    pixels = [tuple(data[i:i + 3]) for i in range(0, len(data) - n + 1, n)]
    if not pixels:
        return (1.0, 1.0, 1.0), (0.0, 0.0, 0.0)
    def lum(c):
        return 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
    by_lum = sorted(pixels, key=lum)
    paper = by_lum[int(len(by_lum) * 0.8)]               # most of the area is paper
    dark = [c for c in by_lum if lum(c) < lum(paper) - 80]
    ink = dark[len(dark) // 2] if dark else (0, 0, 0)
    return tuple(v / 255 for v in paper), tuple(v / 255 for v in ink)


def _remove_text(page: pymupdf.Page, rects: list[pymupdf.Rect], fill: Color | None = None,
                 image_pixels: bool = False) -> None:
    """Remove the text under ``rects`` (images and graphics stay). With ``image_pixels``, the image pixels
    under ``rects`` are erased too and the area is painted ``fill`` (used for scanned words).

    apply_redactions() applies every redaction annotation on the page, which would also apply (with
    these settings, not the Apply command's) marks the user placed with Protect > Redact but hasn't
    applied yet. While ours are applied, those marks carry a subtype MuPDF doesn't know, which hides
    them from it; then their own /Subtype is put back, so each mark is exactly as it was (same object,
    same place in the page's /Annots) and still pending.

    The marks are found in MuPDF's own list of the loaded page's annotations, and the subtype is changed
    on each annotation's dictionary in place: that covers marks stored inline in /Annots (which have no
    xref, so page.annots() skips them), and MuPDF reads an annotation's type from its dictionary each
    time, so no page reload is needed (which fails while anything else holds the page)."""
    subtype = mupdf.PDF_ENUM_NAME_Subtype
    lifted = []  # (annotation dictionary, its original /Subtype value)
    annot = mupdf.pdf_first_annot(mupdf.pdf_page_from_fz_page(page.this))
    while annot.m_internal:
        if mupdf.pdf_annot_type(annot) == mupdf.PDF_ANNOT_REDACT:
            obj = mupdf.pdf_annot_obj(annot)
            lifted.append((obj, mupdf.pdf_dict_get(obj, subtype)))
        annot = mupdf.pdf_next_annot(annot)
    try:
        for obj, _old in lifted:
            mupdf.pdf_dict_put(obj, subtype, mupdf.pdf_new_name(_LIFTED_SUBTYPE))
        for r in rects:
            page.add_redact_annot(r, fill=fill if image_pixels else None)
        page.apply_redactions(images=pymupdf.PDF_REDACT_IMAGE_PIXELS if image_pixels else pymupdf.PDF_REDACT_IMAGE_NONE,
                              graphics=pymupdf.PDF_REDACT_LINE_ART_NONE,
                              text=pymupdf.PDF_REDACT_TEXT_REMOVE)
    finally:
        for obj, old in lifted:
            mupdf.pdf_dict_put(obj, subtype, old)


def _map_styles(old: str, styles: tuple, new: str) -> list:
    """A style for each character of ``new``: kept characters keep theirs, replacements take the style
    of the character they replace, insertions that of the character before them (or after, at the start)."""
    out: list = []
    for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, old, new, autojunk=False).get_opcodes():
        if op == "equal":
            out += styles[i1:i2]
        elif op == "replace":
            out += [styles[min(i1 + k, i2 - 1)] for k in range(j2 - j1)]
        elif op == "insert":
            out += [out[-1] if out else styles[min(i1, len(styles) - 1)]] * (j2 - j1)
    return out


@dataclass
class _Run:
    x: float
    y: float
    text: str
    font: pymupdf.Font
    size: float
    color: Color


def _plan_runs(page: pymupdf.Page, block: TextBlock, new_text: str, align: str) -> list[_Run] | None:
    """Lay out a mixed-style frame run by run, each line on its original baseline (new lines continue
    at the frame's line pitch) and aligned as ``align``. Each run keeps its own font (the embedded one
    when it has the glyphs), size and colour. None when this can't be done faithfully: a line would run
    off the page (it would need wrapping) or past the bottom; the caller then sets one style."""
    if not block.styles or block.rotate != 0 or page.rotation != 0 or not block.baselines:
        return None
    styles = _map_styles(block.text, block.styles, new_text)
    if len(styles) != len(new_text):
        return None
    fonts: dict[tuple, tuple[pymupdf.Font, str]] = {}

    def font_for(st: RunStyle, text: str) -> tuple[pymupdf.Font, str]:
        key = (st.font, st.flags, text)
        if key not in fonts:
            buf, drawn = _original_font(page, st.font, text)
            fonts[key] = ((pymupdf.Font(fontbuffer=buf), drawn) if buf is not None
                          else (pymupdf.Font(_base14(st.font, st.flags)), text))
        return fonts[key]

    bounds = page.rect
    anchor = {"center": (block.rect.x0 + block.rect.x1) / 2, "right": block.rect.x1}.get(align, block.rect.x0)
    pitch = block.line_pitch or max(st.size for st in block.styles) * LINE_PITCH
    runs: list[_Run] = []
    pos = 0
    for n, line in enumerate(new_text.split("\n")):
        line_styles = styles[pos:pos + len(line)]
        pos += len(line) + 1
        y = block.baselines[n] if n < len(block.baselines) else block.baselines[-1] + pitch * (n - len(block.baselines) + 1)
        pieces = []   # (text, style) runs of one style
        for ch, st in zip(line, line_styles):
            if pieces and pieces[-1][1] == st:
                pieces[-1][0].append(ch)
            else:
                pieces.append(([ch], st))
        laid = []
        width = 0.0
        for chars, st in pieces:
            font, drawn = font_for(st, "".join(chars))
            laid.append((drawn, font, st))
            width += font.text_length(drawn, fontsize=st.size)
        x = anchor - width / 2 if align == "center" else anchor - width if align == "right" else anchor
        if x < bounds.x0 + 2 or x + width > bounds.x1 - 2:
            return None
        size = max((st.size for _d, _f, st in laid), default=block.size)
        if y + 0.3 * size > bounds.y1:
            return None
        for drawn, font, st in laid:
            if drawn.strip():
                runs.append(_Run(x, y, drawn, font, st.size, _int_color(st.color)))
            x += font.text_length(drawn, fontsize=st.size)
    return runs


def _insert_runs(page: pymupdf.Page, runs: list[_Run]) -> None:
    writers: dict[Color, pymupdf.TextWriter] = {}
    for r in runs:
        tw = writers.setdefault(r.color, pymupdf.TextWriter(page.rect, color=r.color))
        tw.append((r.x, r.y), r.text, font=r.font, fontsize=r.size)
    for tw in writers.values():
        tw.write_text(page)


def replace_text_block(doc: PdfDocument, block: TextBlock, new_text: str, *, fontsize: float | None = None,
                       color: Color | None = None, font: str | None = None, align: str | None = None) -> None:
    """Replace a paragraph: remove the original glyphs (keeping images/graphics) and set new text.

    ``font`` is a base-14 short name, or None to reuse the embedded font when possible. ``align`` defaults
    to the frame's own (inferred) alignment. A frame that mixes fonts, sizes or colours keeps them, run
    by run, unless a font, size or colour is chosen for the whole text. Raises TextDoesNotFit, with the
    page unchanged, when the new text can't be fitted on the page.
    """
    # Lay out first, before doc.edit snapshots the document: nothing is removed unless the new text will
    # fit, and text that doesn't fit is refused without a whole-document snapshot and rollback.
    doc.require(Operation.MODIFY)  # a restricted document says so, not "doesn't fit"
    align = align or block.align
    page = doc.fitz[block.page]
    scan = None   # an OCR layer over a scan: the words to replace are pixels in the image beneath it
    if block.invisible and block.rotate == 0 and page.get_images():
        # OCR word boxes are approximate: pad so the edges of the first and last letters go too
        px, py = 0.35 * block.size, 0.12 * block.size
        area = (block.rect + (-px, -py, px, py)) & page.rect
        paper, ink = _scan_colors(page, area)
        scan = (area, paper)
        color = color or ink
    runs = None
    if font is None and fontsize is None and color is None and new_text.strip():
        runs = _plan_runs(page, block, new_text, align)
    buf = None
    fontname = font or block.base14
    if font is None:
        buf, new_text = _original_font(page, block.font, new_text)
        if buf is not None:
            fontname = "AxOrig" + re.sub(r"[^A-Za-z0-9]", "", block.font.split("+", 1)[-1])[:20]
    size, align_no = fontsize or block.size, ALIGN.get(align, 0)
    layout = None
    if new_text.strip() and runs is None:
        # a substitute font often runs a little wider: shrink slightly before spilling onto content below
        layout = _plan_textbox(page, block.rect + (0, 0, 2, 0), new_text, fontname=fontname, fontsize=size,
                               align=align_no, rotate=block.rotate, fontfile_buffer=buf, min_scale=0.85,
                               baseline=block.baseline, keep_lines=True,
                               line_pitch=block.line_pitch, line_spacing=LINE_PITCH)
    del page  # doc.edit may swap in a new document on failure; use the page it hands out
    with doc.edit("Edit text") as d:
        page = d[block.page]
        if block.erase:  # OCR frame: remove exactly its own glyphs (a small box at each glyph's centre)
            boxes = []
            for g in block.erase:
                c, hw, hh = (g.tl + g.br) * 0.5, g.width * 0.15, g.height * 0.15
                boxes.append(pymupdf.Rect(c.x - hw, c.y - hh, c.x + hw, c.y + hh))
        else:
            boxes = [block.rect + (0.5, 0.5, -0.5, -0.5)]
        if scan is not None:   # erase the scanned words themselves, then draw the new text visibly
            _remove_text(page, [scan[0]], fill=scan[1], image_pixels=True)
        else:
            _remove_text(page, boxes)
        if runs is not None:
            _insert_runs(page, runs)
        elif layout is not None:
            _insert_layout(page, layout, new_text, fontname=fontname, color=color or block.color,
                           align=align_no, rotate=block.rotate, fontfile_buffer=buf)


def add_text(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, text: str, *, font: str = "helv",
             fontsize: float = 12, color: Color = (0, 0, 0), align: str = "left") -> None:
    """Add text as page content (not an annotation). Raises TextDoesNotFit when it can't fit."""
    doc.require(Operation.MODIFY)
    page = doc.fitz[page_no]
    rotate = page.rotation
    layout = _plan_textbox(page, rect, text, fontname=font, fontsize=fontsize, align=ALIGN.get(align, 0),
                           rotate=rotate)  # before the snapshot: text that can't fit costs no rollback
    del page
    with doc.edit("Add text") as d:
        _insert_layout(d[page_no], layout, text, fontname=font, color=color, align=ALIGN.get(align, 0),
                       rotate=rotate)


def add_image(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, path: str | os.PathLike,
              keep_proportion: bool = True, overlay: bool = True) -> None:
    with doc.edit("Add image") as d:
        page = d[page_no]
        page.insert_image(rect, filename=str(path), keep_proportion=keep_proportion, overlay=overlay,
                          rotate=page.rotation)


@dataclass
class PageImage:
    xref: int
    rect: pymupdf.Rect
    width: int
    height: int


def page_images(doc: PdfDocument, page_no: int) -> list[PageImage]:
    out = []
    for info in doc.fitz[page_no].get_image_info(xrefs=True):
        if info.get("xref"):
            out.append(PageImage(info["xref"], pymupdf.Rect(info["bbox"]), info["width"], info["height"]))
    return out


def replace_image(doc: PdfDocument, page_no: int, xref: int, path: str | os.PathLike) -> None:
    with doc.edit("Replace image") as d:
        d[page_no].replace_image(xref, filename=str(path))


def delete_image(doc: PdfDocument, page_no: int, xref: int) -> None:
    with doc.edit("Delete image") as d:
        d[page_no].delete_image(xref)


def extract_image(doc: PdfDocument, xref: int) -> tuple[bytes, str]:
    doc.require(Operation.COPY)
    info = doc.fitz.extract_image(xref)
    return info["image"], info["ext"]


# ---------------------------------------------------------------------------- links
def add_link(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, *, target_page: int | None = None,
             uri: str | None = None, file: str | None = None) -> None:
    link: dict = {"from": rect}
    if uri:
        link.update(kind=pymupdf.LINK_URI, uri=uri)
    elif file:
        link.update(kind=pymupdf.LINK_LAUNCH, file=file)
    else:
        link.update(kind=pymupdf.LINK_GOTO, page=target_page or 0, to=pymupdf.Point(0, 0), zoom=0)
    with doc.edit("Add link") as d:
        d[page_no].insert_link(link)


def _find_link(page: pymupdf.Page, rect: pymupdf.Rect) -> dict | None:
    for lnk in page.get_links():
        if pymupdf.Rect(lnk["from"]).intersects(rect) and abs(pymupdf.Rect(lnk["from"]).x0 - rect.x0) < 1 \
                and abs(pymupdf.Rect(lnk["from"]).y0 - rect.y0) < 1:
            return lnk
    return None


def update_link(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, *, target_page: int | None = None,
                uri: str | None = None) -> None:
    with doc.edit("Edit link") as d:
        page = d[page_no]
        lnk = _find_link(page, rect)
        if lnk is None:
            raise ValueError("Link not found")
        page.delete_link(lnk)
        new: dict = {"from": pymupdf.Rect(lnk["from"])}
        if uri:
            new.update(kind=pymupdf.LINK_URI, uri=uri)
        else:
            new.update(kind=pymupdf.LINK_GOTO, page=target_page or 0, to=pymupdf.Point(0, 0), zoom=0)
        page.insert_link(new)


def delete_link(doc: PdfDocument, page_no: int, rect: pymupdf.Rect) -> None:
    with doc.edit("Delete link") as d:
        page = d[page_no]
        lnk = _find_link(page, rect)
        if lnk is not None:
            page.delete_link(lnk)


# ---------------------------------------------------------------------------- attachments
@dataclass
class Attachment:
    name: str
    filename: str
    description: str
    size: int


def list_attachments(doc: PdfDocument) -> list[Attachment]:
    out = []
    for name in doc.fitz.embfile_names():
        info = doc.fitz.embfile_info(name)
        out.append(Attachment(name, info.get("filename") or name, info.get("description") or "",
                              info.get("size") or info.get("length") or 0))
    return out


def add_attachment(doc: PdfDocument, path: str | os.PathLike, description: str = "") -> str:
    path = Path(path)
    existing = set(doc.fitz.embfile_names())
    name, n = path.name, 1
    while name in existing:
        n += 1
        name = f"{path.stem} ({n}){path.suffix}"
    with doc.edit("Add attachment") as d:
        d.embfile_add(name, path.read_bytes(), filename=path.name, desc=description or path.name)
    return name


def get_attachment(doc: PdfDocument, name: str) -> bytes:
    return doc.fitz.embfile_get(name)


def delete_attachment(doc: PdfDocument, name: str) -> None:
    with doc.edit("Delete attachment") as d:
        d.embfile_del(name)


# ---------------------------------------------------------------------------- layers
@dataclass
class Layer:
    number: int
    name: str
    on: bool
    locked: bool
    depth: int


def list_layers(doc: PdfDocument) -> list[Layer]:
    try:
        configs = doc.fitz.layer_ui_configs()
    except Exception:  # noqa: BLE001
        return []
    return [Layer(c["number"], c["text"], bool(c["on"]), bool(c.get("locked")), c.get("depth", 0))
            for c in configs]


def set_layer_visible(doc: PdfDocument, number: int, visible: bool) -> None:
    doc.fitz.set_layer_ui_config(number, 0 if visible else 2)
    doc.notify_view_changed()
