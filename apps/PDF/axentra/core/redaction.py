"""Redaction (Protect tab): find sensitive content, mark it, apply, and sanitize documents."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Iterable, Sequence

import pymupdf

from axentra.core.document import Operation, PdfDocument
from axentra.core.text import WORDS_FLAGS, expand_ligatures, search_page

PATTERNS: dict[str, str] = {
    "Email addresses": r"[\w.+-]+@[\w-]+\.[\w.-]+",
    "Phone numbers": r"(?:\+?\d{1,3}[\s.-]?)?(?:\(\d{2,4}\)|\d{2,4})[\s.-]?\d{3,4}[\s.-]?\d{3,4}",
    "US Social Security numbers": r"\b\d{3}-\d{2}-\d{4}\b",
    "Credit card numbers": r"\b(?:\d[ -]?){13,16}\b",
    "IP addresses": r"\b(?:\d{1,3}\.){3}\d{1,3}\b",
    "Dates": r"\b(?:\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4}|\d{4}-\d{2}-\d{2})\b",
    "Web addresses": r"\bhttps?://\S+|\bwww\.\S+",
}


@dataclass
class Match:
    page: int
    rects: tuple[pymupdf.Rect, ...]
    text: str


def _line_index(page: pymupdf.Page):
    """Yield (line_text, [(start, end, rect)]) for each text line."""
    lines: dict[tuple[int, int], list] = {}
    for w in page.get_text("words", sort=True, flags=WORDS_FLAGS):
        lines.setdefault((w[5], w[6]), []).append(w)
    for words in lines.values():
        text, spans = "", []
        for w in words:
            if text:
                text += " "
            spans.append((len(text), len(text) + len(w[4]), pymupdf.Rect(w[:4])))
            text += w[4]
        yield text, spans


def find_regex(doc: PdfDocument, pattern: str, pages: Iterable[int] | None = None,
               flags: int = re.IGNORECASE) -> list[Match]:
    rx = re.compile(expand_ligatures(pattern), flags)  # page text has ligatures expanded; so must a pasted term
    out = []
    for pno in pages if pages is not None else range(doc.page_count):
        page = doc.fitz[pno]
        for text, spans in _line_index(page):
            for m in rx.finditer(text):
                if not m.group(0).strip():
                    continue
                hit = [r for s, e, r in spans if s < m.end() and e > m.start()]
                if hit:
                    rect = hit[0]
                    for r in hit[1:]:
                        rect = rect | r
                    out.append(Match(pno, (rect,), m.group(0)))
    return out


def find_text(doc: PdfDocument, query: str, *, case_sensitive: bool = False, whole_words: bool = False,
              pages: Iterable[int] | None = None) -> list[Match]:
    out = []
    for pno in pages if pages is not None else range(doc.page_count):
        for rects in search_page(doc.fitz[pno], query, case_sensitive=case_sensitive, whole_words=whole_words):
            out.append(Match(pno, tuple(rects), query))
    return out


def mark(doc: PdfDocument, areas: Sequence[tuple[int, pymupdf.Rect]], *, fill=(0, 0, 0),
         overlay_text: str = "") -> int:
    """Add redaction marks (not yet applied)."""
    if not areas:
        return 0
    with doc.edit("Mark for redaction", Operation.ANNOTATE) as d:
        for pno, rect in areas:
            annot = d[pno].add_redact_annot(rect, text=overlay_text or None, fill=fill,
                                            text_color=(1, 1, 1) if overlay_text else None)
            annot.set_colors(stroke=(0.85, 0.1, 0.1))
            annot.update()
    return len(areas)


def pending(doc: PdfDocument) -> list[tuple[int, int, pymupdf.Rect]]:
    """(page, xref, rect) of redaction marks waiting to be applied."""
    out = []
    for pno in range(doc.page_count):
        for a in doc.fitz[pno].annots(types=[pymupdf.PDF_ANNOT_REDACT]):
            out.append((pno, a.xref, pymupdf.Rect(a.rect)))
    return out


def clear_marks(doc: PdfDocument) -> None:
    with doc.edit("Remove redaction marks", Operation.ANNOTATE) as d:
        for page in d:
            for a in list(page.annots(types=[pymupdf.PDF_ANNOT_REDACT])):
                page.delete_annot(a)


def apply(doc: PdfDocument, *, remove_images: bool = True, remove_graphics: bool = True) -> int:
    """Permanently remove marked content. Returns the number of pages changed."""
    changed = 0
    with doc.edit("Apply redactions") as d:
        for page in d:
            if not list(page.annots(types=[pymupdf.PDF_ANNOT_REDACT])):
                continue
            page.apply_redactions(
                images=pymupdf.PDF_REDACT_IMAGE_PIXELS if remove_images else pymupdf.PDF_REDACT_IMAGE_NONE,
                graphics=pymupdf.PDF_REDACT_LINE_ART_REMOVE_IF_COVERED if remove_graphics
                else pymupdf.PDF_REDACT_LINE_ART_NONE,
                text=pymupdf.PDF_REDACT_TEXT_REMOVE,
            )
            changed += 1
    return changed


SANITIZE_OPTIONS = {
    "metadata": "Document metadata (author, title, …)",
    "xml_metadata": "XMP metadata",
    "attached_files": "File attachment annotations",
    "embedded_files": "Embedded files",
    "javascript": "JavaScript",
    "remove_links": "Links",
    "hidden_text": "Hidden text",
    "thumbnails": "Embedded page thumbnails",
    "reset_responses": "Comment replies",
    "reset_fields": "Reset form fields to defaults",
    "clean_pages": "Clean up page content streams",
}


def sanitize(doc: PdfDocument, options: dict[str, bool]) -> None:
    kwargs = {k: bool(options.get(k, False)) for k in SANITIZE_OPTIONS}
    with doc.edit("Remove hidden information") as d:
        d.scrub(redactions=False, **kwargs)
        if kwargs["metadata"]:
            d.set_metadata({})
