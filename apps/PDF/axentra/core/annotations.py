"""Annotations and comments (Review tab). Every mutation is one undoable edit."""

from __future__ import annotations

import getpass
import html
import io
from dataclasses import dataclass
from datetime import datetime
from typing import Sequence

import pymupdf

from axentra.core.document import Operation, PdfDocument, decode_pdf_string

Color = tuple[float, float, float]

DEFAULT_COLORS: dict[str, Color] = {
    "highlight": (1.0, 0.89, 0.2),
    "underline": (0.13, 0.42, 0.85),
    "strikeout": (0.86, 0.15, 0.15),
    "squiggly": (0.1, 0.6, 0.3),
    "note": (1.0, 0.82, 0.25),
    "textbox": (0.12, 0.16, 0.2),
    "shape": (0.86, 0.15, 0.15),
    "pencil": (0.13, 0.42, 0.85),
}

STAMPS = [
    ("Approved", pymupdf.STAMP_Approved), ("As Is", pymupdf.STAMP_AsIs),
    ("Confidential", pymupdf.STAMP_Confidential), ("Departmental", pymupdf.STAMP_Departmental),
    ("Draft", pymupdf.STAMP_Draft), ("Experimental", pymupdf.STAMP_Experimental),
    ("Expired", pymupdf.STAMP_Expired), ("Final", pymupdf.STAMP_Final),
    ("For Comment", pymupdf.STAMP_ForComment), ("For Public Release", pymupdf.STAMP_ForPublicRelease),
    ("Not Approved", pymupdf.STAMP_NotApproved), ("Not For Public Release", pymupdf.STAMP_NotForPublicRelease),
    ("Sold", pymupdf.STAMP_Sold), ("Top Secret", pymupdf.STAMP_TopSecret),
]

# Annotation types that are not "comments" (structural or handled elsewhere).
NON_COMMENT_TYPES = {pymupdf.PDF_ANNOT_POPUP, pymupdf.PDF_ANNOT_WIDGET, pymupdf.PDF_ANNOT_LINK,
                     pymupdf.PDF_ANNOT_REDACT}
MOVABLE_BY_RECT = {pymupdf.PDF_ANNOT_TEXT, pymupdf.PDF_ANNOT_FREE_TEXT, pymupdf.PDF_ANNOT_SQUARE,
                   pymupdf.PDF_ANNOT_CIRCLE, pymupdf.PDF_ANNOT_STAMP, pymupdf.PDF_ANNOT_FILE_ATTACHMENT}
MOVABLE_BY_VERTICES = {pymupdf.PDF_ANNOT_LINE, pymupdf.PDF_ANNOT_INK, pymupdf.PDF_ANNOT_POLYGON,
                       pymupdf.PDF_ANNOT_POLY_LINE}


def default_author() -> str:
    try:
        return getpass.getuser()
    except Exception:  # noqa: BLE001
        return "Author"


def _pdf_now() -> str:
    return pymupdf.get_pdf_now()


def _finish(annot: pymupdf.Annot, author: str, contents: str | None = None,
            subject: str | None = None) -> pymupdf.Annot:
    info = {"title": author, "modDate": _pdf_now()}
    if contents is not None:
        info["content"] = contents
    if subject is not None:
        info["subject"] = subject
    annot.set_info(**info)
    annot.update()
    return annot


# ---------------------------------------------------------------------------- creation
def add_text_markup(doc: PdfDocument, page_no: int, kind: str, rects: Sequence[pymupdf.Rect],
                    color: Color | None = None, author: str | None = None, opacity: float = 1.0) -> int:
    """Highlight / underline / strikeout / squiggly over the given line rects."""
    makers = {
        "highlight": "add_highlight_annot", "underline": "add_underline_annot",
        "strikeout": "add_strikeout_annot", "squiggly": "add_squiggly_annot",
    }
    with doc.edit(kind.capitalize(), Operation.ANNOTATE) as d:
        page = d[page_no]
        quads = [pymupdf.Rect(r).quad for r in rects]
        annot = getattr(page, makers[kind])(quads)
        annot.set_colors(stroke=color or DEFAULT_COLORS[kind])
        if opacity < 1:
            annot.set_opacity(opacity)
        # The marked text becomes the comment's contents, which can be copied and summarized: only when
        # the document allows copying its content.
        text = " ".join(page.get_textbox(r).strip() for r in rects).strip() if doc.allows(Operation.COPY) else ""
        _finish(annot, author or default_author(), subject=kind.capitalize(), contents=text or None)
        return annot.xref


def add_note(doc: PdfDocument, page_no: int, point: pymupdf.Point, text: str,
             author: str | None = None, color: Color | None = None, icon: str = "Comment") -> int:
    with doc.edit("Add note", Operation.ANNOTATE) as d:
        page = d[page_no]
        annot = page.add_text_annot(point, text, icon=icon)
        annot.set_colors(stroke=color or DEFAULT_COLORS["note"])
        _finish(annot, author or default_author(), subject="Sticky Note")
        return annot.xref


def add_textbox(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, text: str, *, fontsize: float = 12,
                text_color: Color = (0, 0, 0), fill_color: Color | None = None,
                border_color: Color | None = None, border_width: float = 0,
                author: str | None = None, callout: tuple[pymupdf.Point, ...] | None = None) -> int:
    with doc.edit("Add text box", Operation.ANNOTATE) as d:
        kwargs = dict(fontsize=fontsize, text_color=text_color, fill_color=fill_color, border_width=border_width)
        body = text
        if border_color is not None and border_width:
            # MuPDF only supports a separate border colour on rich-text boxes
            r, g, b = (int(c * 255) for c in text_color)
            body = "".join(f"<p>{html.escape(line) or '&nbsp;'}</p>" for line in text.split("\n"))
            kwargs.update(border_color=border_color, richtext=True,
                          style=f"font-size:{fontsize}pt;font-family:sans-serif;color:#{r:02x}{g:02x}{b:02x}")
        else:
            kwargs["fontname"] = "Helv"
        if callout:
            kwargs["callout"] = callout
            kwargs["line_end"] = pymupdf.PDF_ANNOT_LE_OPEN_ARROW
        page = d[page_no]
        annot = page.add_freetext_annot(rect, body, **kwargs)
        _finish(annot, author or default_author(), subject="Text Box", contents=text)
        return annot.xref


def add_shape(doc: PdfDocument, page_no: int, kind: str, rect: pymupdf.Rect, *,
              stroke: Color | None = None, fill: Color | None = None, width: float = 1.5,
              opacity: float = 1.0, author: str | None = None) -> int:
    with doc.edit(f"Add {kind}", Operation.ANNOTATE) as d:
        page = d[page_no]
        annot = page.add_rect_annot(rect) if kind == "rectangle" else page.add_circle_annot(rect)
        annot.set_colors(stroke=stroke or DEFAULT_COLORS["shape"], fill=fill)
        annot.set_border(width=width)
        if opacity < 1:
            annot.set_opacity(opacity)
        _finish(annot, author or default_author(), subject=kind.capitalize())
        return annot.xref


def add_line(doc: PdfDocument, page_no: int, p1: pymupdf.Point, p2: pymupdf.Point, *, arrow: bool = False,
             stroke: Color | None = None, width: float = 1.5, author: str | None = None) -> int:
    with doc.edit("Add arrow" if arrow else "Add line", Operation.ANNOTATE) as d:
        page = d[page_no]
        annot = page.add_line_annot(p1, p2)
        annot.set_colors(stroke=stroke or DEFAULT_COLORS["shape"])
        annot.set_border(width=width)
        if arrow:
            annot.set_line_ends(pymupdf.PDF_ANNOT_LE_NONE, pymupdf.PDF_ANNOT_LE_OPEN_ARROW)
        _finish(annot, author or default_author(), subject="Arrow" if arrow else "Line")
        return annot.xref


def add_ink(doc: PdfDocument, page_no: int, strokes: Sequence[Sequence[pymupdf.Point]], *,
            color: Color | None = None, width: float = 2.0, author: str | None = None) -> int:
    with doc.edit("Pencil", Operation.ANNOTATE) as d:
        page = d[page_no]
        annot = page.add_ink_annot([[(p.x, p.y) for p in s] for s in strokes])
        annot.set_colors(stroke=color or DEFAULT_COLORS["pencil"])
        annot.set_border(width=width)
        _finish(annot, author or default_author(), subject="Pencil")
        return annot.xref


def add_stamp(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, stamp: int,
              author: str | None = None) -> int:
    with doc.edit("Add stamp", Operation.ANNOTATE) as d:
        page = d[page_no]
        annot = page.add_stamp_annot(rect, stamp=stamp)
        name = next((n for n, v in STAMPS if v == stamp), "Stamp")
        _finish(annot, author or default_author(), subject=name)
        return annot.xref


def add_reply(doc: PdfDocument, page_no: int, parent_xref: int, text: str, author: str | None = None) -> int:
    """A reply is a hidden Text annotation pointing at its parent via /IRT."""
    with doc.edit("Reply to comment", Operation.ANNOTATE) as d:
        page = d[page_no]
        parent = page.load_annot(parent_xref)
        annot = page.add_text_annot(parent.rect.tl, text)
        annot.set_irt_xref(parent_xref)
        annot.set_flags(pymupdf.PDF_ANNOT_IS_HIDDEN)
        _finish(annot, author or default_author(), subject="Reply")
        return annot.xref


# ---------------------------------------------------------------------------- modification
@dataclass
class AnnotProps:
    stroke: Color | None = None
    fill: Color | None = None
    opacity: float | None = None
    width: float | None = None
    author: str | None = None
    subject: str | None = None
    contents: str | None = None


def read_props(doc: PdfDocument, page_no: int, xref: int) -> AnnotProps:
    page = doc.fitz[page_no]
    a = page.load_annot(xref)
    colors = a.colors or {}
    info = a.info or {}
    border = a.border or {}
    return AnnotProps(
        stroke=tuple(colors["stroke"]) if colors.get("stroke") else None,
        fill=tuple(colors["fill"]) if colors.get("fill") else None,
        opacity=a.opacity if a.opacity is not None and a.opacity >= 0 else 1.0,
        width=border.get("width") if border.get("width", -1) >= 0 else 1.0,
        author=info.get("title", ""), subject=info.get("subject", ""), contents=info.get("content", ""),
    )


def update_annot(doc: PdfDocument, page_no: int, xref: int, props: AnnotProps) -> None:
    with doc.edit("Edit comment", Operation.ANNOTATE) as d:
        page = d[page_no]
        a = page.load_annot(xref)
        if props.stroke is not None or props.fill is not None:
            colors = {}
            if props.stroke is not None:
                colors["stroke"] = props.stroke
            if props.fill is not None and a.type[0] in (pymupdf.PDF_ANNOT_SQUARE, pymupdf.PDF_ANNOT_CIRCLE,
                                                        pymupdf.PDF_ANNOT_FREE_TEXT, pymupdf.PDF_ANNOT_POLYGON):
                colors["fill"] = props.fill
            a.set_colors(**colors)
        if props.width is not None and a.type[0] not in (pymupdf.PDF_ANNOT_HIGHLIGHT, pymupdf.PDF_ANNOT_TEXT):
            a.set_border(width=props.width)
        if props.opacity is not None:
            a.set_opacity(props.opacity)
        info = {"modDate": _pdf_now()}
        if props.author is not None:
            info["title"] = props.author
        if props.subject is not None:
            info["subject"] = props.subject
        if props.contents is not None:
            info["content"] = props.contents
        a.set_info(**info)
        a.update()


def set_contents(doc: PdfDocument, page_no: int, xref: int, text: str) -> None:
    update_annot(doc, page_no, xref, AnnotProps(contents=text))


def delete_annot(doc: PdfDocument, page_no: int, xref: int) -> None:
    with doc.edit("Delete comment", Operation.ANNOTATE) as d:
        page = d[page_no]
        # remove replies too
        for a in list(page.annots()):
            if a.irt_xref == xref:
                page.delete_annot(a)
        page.delete_annot(page.load_annot(xref))


def is_movable(doc: PdfDocument, page_no: int, xref: int) -> bool:
    page = doc.fitz[page_no]
    t = page.load_annot(xref).type[0]
    return t in MOVABLE_BY_RECT or t in MOVABLE_BY_VERTICES


def move_annot(doc: PdfDocument, page_no: int, xref: int, dx: float, dy: float) -> int:
    """Move an annotation; returns its (possibly new) xref."""
    with doc.edit("Move comment", Operation.ANNOTATE) as d:
        page = d[page_no]
        a = page.load_annot(xref)
        t = a.type[0]
        if t in MOVABLE_BY_RECT:
            a.set_rect(a.rect + (dx, dy, dx, dy))
            a.update()
            return a.xref
        if t not in MOVABLE_BY_VERTICES:
            raise ValueError("This kind of comment can't be moved")
        # Vertex-based annotations: recreate with shifted vertices.
        verts = a.vertices or []
        colors, border, info, opacity = a.colors, a.border, a.info, a.opacity
        ends = a.line_ends
        if t == pymupdf.PDF_ANNOT_INK:
            strokes = [[(x + dx, y + dy) for x, y in s] for s in verts]
            new = page.add_ink_annot(strokes)
        elif t == pymupdf.PDF_ANNOT_LINE:
            (x1, y1), (x2, y2) = verts[0], verts[1]
            new = page.add_line_annot((x1 + dx, y1 + dy), (x2 + dx, y2 + dy))
            if ends:
                new.set_line_ends(*ends)
        elif t == pymupdf.PDF_ANNOT_POLYGON:
            new = page.add_polygon_annot([(x + dx, y + dy) for x, y in verts])
        else:
            new = page.add_polyline_annot([(x + dx, y + dy) for x, y in verts])
        new.set_colors(stroke=colors.get("stroke"), fill=colors.get("fill"))
        if border.get("width", -1) >= 0:
            new.set_border(width=border["width"])
        if opacity is not None and 0 <= opacity < 1:
            new.set_opacity(opacity)
        new.set_info(info)
        new.update()
        page.delete_annot(a)
        return new.xref


def flatten_annotations(doc: PdfDocument) -> None:
    with doc.edit("Flatten comments") as d:
        d.bake(annots=True, widgets=False)


# ---------------------------------------------------------------------------- listing
@dataclass
class Comment:
    page: int
    xref: int
    type_name: str
    author: str
    subject: str
    contents: str
    modified: str
    rect: pymupdf.Rect
    color: Color | None
    irt: int  # parent xref for replies, 0 otherwise

    @property
    def date(self) -> datetime | None:
        return parse_pdf_date(self.modified)


def parse_pdf_date(s: str) -> datetime | None:
    if not s:
        return None
    s = s[2:] if s.startswith("D:") else s
    digits = "".join(ch for ch in s[:14] if ch.isdigit())
    for fmt, n in (("%Y%m%d%H%M%S", 14), ("%Y%m%d%H%M", 12), ("%Y%m%d", 8)):
        if len(digits) >= n:
            try:
                return datetime.strptime(digits[:n], fmt)
            except ValueError:
                continue
    return None


def list_comments(doc: PdfDocument) -> list[Comment]:
    out: list[Comment] = []
    for pno in range(doc.page_count):
        for a in doc.fitz[pno].annots():
            if a.type[0] in NON_COMMENT_TYPES:
                continue
            info = a.info or {}
            colors = a.colors or {}
            out.append(Comment(
                page=pno, xref=a.xref, type_name=a.type[1], author=decode_pdf_string(info.get("title", "")),
                subject=info.get("subject", ""), contents=info.get("content", ""),
                modified=info.get("modDate") or info.get("creationDate", ""), rect=pymupdf.Rect(a.rect),
                color=tuple(colors["stroke"]) if colors.get("stroke") else None, irt=a.irt_xref or 0,
            ))
    return out


def summarize_comments(doc: PdfDocument) -> bytes:
    """Build a new PDF listing every comment grouped by page. The new PDF is unprotected, so this counts
    as extracting content."""
    doc.require(Operation.COPY)
    comments = [c for c in list_comments(doc) if not c.irt]
    replies: dict[int, list[Comment]] = {}
    for c in list_comments(doc):
        if c.irt:
            replies.setdefault(c.irt, []).append(c)
    title = html.escape(doc.display_name)
    parts = [f"<h1>Comment summary</h1><p class='meta'>{title} — {len(comments)} comment(s)</p>"]
    by_page: dict[int, list[Comment]] = {}
    for c in comments:
        by_page.setdefault(c.page, []).append(c)
    if not comments:
        parts.append("<p>This document has no comments.</p>")
    for pno in sorted(by_page):
        parts.append(f"<h2>Page {html.escape(doc.page_label(pno))}</h2>")
        for c in by_page[pno]:
            d = c.date.strftime("%Y-%m-%d %H:%M") if c.date else ""
            body = html.escape(c.contents).replace("\n", "<br/>") or "<i>(no text)</i>"
            parts.append(
                f"<div class='c'><b>{html.escape(c.subject or c.type_name)}</b> "
                f"<span class='meta'>{html.escape(c.author)} {d}</span><br/>{body}</div>")
            for r in replies.get(c.xref, []):
                parts.append(f"<div class='r'><span class='meta'>Reply — {html.escape(r.author)}</span><br/>"
                             f"{html.escape(r.contents)}</div>")
    css = ("body{font-family:sans-serif;font-size:10pt;} h1{font-size:18pt;color:#1E6FB8;} "
           "h2{font-size:12pt;border-bottom:1px solid #ccc;margin-top:12pt;} .meta{color:#666;font-size:8pt;} "
           ".c{margin:4pt 0 6pt 0;} .r{margin:2pt 0 4pt 18pt;}")
    return html_to_pdf("".join(parts), css)


def html_to_pdf(content: str, css: str = "", paper: str = "a4", margin: float = 50) -> bytes:
    """Lay out simple HTML onto as many pages as needed (MuPDF Story)."""
    w, h = pymupdf.paper_size(paper)
    story = pymupdf.Story(content, user_css=css)
    buf = io.BytesIO()
    writer = pymupdf.DocumentWriter(buf)
    more = True
    while more:
        dev = writer.begin_page(pymupdf.Rect(0, 0, w, h))
        more, _ = story.place(pymupdf.Rect(margin, margin, w - margin, h - margin))
        story.draw(dev)
        writer.end_page()
    writer.close()
    return buf.getvalue()
