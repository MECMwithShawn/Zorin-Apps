"""Compare two PDFs: a text comparison report and a visual (pixel) overlay."""

from __future__ import annotations

import difflib
import html
import threading
from dataclasses import dataclass, field
from typing import Callable

import pymupdf

from axentra.core.annotations import html_to_pdf
from axentra.core.document import source_bytes
from axentra.core.text import WORDS_FLAGS

Progress = Callable[[int, int], None]
INSERT = (0.2, 0.75, 0.3)
CHANGE = (1.0, 0.8, 0.1)
DELETE = (0.85, 0.15, 0.15)


@dataclass
class Change:
    kind: str                     # inserted | deleted | changed
    page: int                     # page in the NEW document where it shows
    rects: list[pymupdf.Rect]
    new_text: str = ""
    old_text: str = ""


@dataclass
class CompareResult:
    changes: list[Change] = field(default_factory=list)
    old_pages: int = 0
    new_pages: int = 0

    def count(self, kind: str) -> int:
        return sum(1 for c in self.changes if c.kind == kind)


def _words(doc: pymupdf.Document) -> list[tuple[int, pymupdf.Rect, str]]:
    out = []
    for pno, page in enumerate(doc):
        for w in page.get_text("words", sort=True, flags=WORDS_FLAGS):
            out.append((pno, pymupdf.Rect(w[:4]), w[4]))
    return out


def compare_text(old: bytes, new: bytes) -> CompareResult:
    """Word-level differences. Both inputs are checked with source_bytes: a protected PDF must arrive
    decrypted (after its own checks), never be read here past its copy restriction."""
    old, new = source_bytes(old, name="the old document"), source_bytes(new, name="the new document")
    with pymupdf.open(stream=old, filetype="pdf") as a, pymupdf.open(stream=new, filetype="pdf") as b:
        wa, wb = _words(a), _words(b)
        result = CompareResult(old_pages=a.page_count, new_pages=b.page_count)
    sm = difflib.SequenceMatcher(None, [w[2] for w in wa], [w[2] for w in wb], autojunk=False)
    for tag, i1, i2, j1, j2 in sm.get_opcodes():
        if tag == "equal":
            continue
        old_text = " ".join(w[2] for w in wa[i1:i2])
        new_words = wb[j1:j2]
        if tag in ("insert", "replace") and new_words:
            # split by page so rects belong to one page each
            by_page: dict[int, list] = {}
            for pno, r, t in new_words:
                by_page.setdefault(pno, []).append((r, t))
            for pno, items in by_page.items():
                result.changes.append(Change("inserted" if tag == "insert" else "changed", pno,
                                             [r for r, _ in items], " ".join(t for _, t in items),
                                             old_text if tag == "replace" else ""))
        elif tag == "delete":
            anchor = wb[j1] if j1 < len(wb) else (wb[-1] if wb else None)
            pno = anchor[0] if anchor else 0
            rect = anchor[1] if anchor else pymupdf.Rect(20, 20, 30, 30)
            result.changes.append(Change("deleted", pno, [rect], "", old_text))
    return result


def build_report(new: bytes, result: CompareResult, old_name: str, new_name: str) -> bytes:
    """The new document with changes marked, preceded by a summary page (unprotected, so ``new`` is checked
    with source_bytes like in compare_text)."""
    new = source_bytes(new, name=new_name)
    with pymupdf.open(stream=new, filetype="pdf") as doc:
        for ch in result.changes:
            if ch.page >= doc.page_count:
                continue
            page = doc[ch.page]
            if ch.kind == "deleted":
                r = ch.rects[0]
                a = page.add_text_annot(pymupdf.Point(max(r.x0 - 14, 0), r.y0), f"Deleted: {ch.old_text}",
                                        icon="Note")
                a.set_colors(stroke=DELETE)
                a.set_info(title="Compare", subject="Deleted text")
                a.update()
                continue
            annot = page.add_highlight_annot([r.quad for r in ch.rects])
            annot.set_colors(stroke=INSERT if ch.kind == "inserted" else CHANGE)
            info = f"Inserted: {ch.new_text}" if ch.kind == "inserted" else \
                f"Changed from: {ch.old_text}\nto: {ch.new_text}"
            annot.set_info(title="Compare", subject=ch.kind.capitalize(), content=info)
            annot.update()
        rows = []
        per_page: dict[int, dict[str, int]] = {}
        for ch in result.changes:
            per_page.setdefault(ch.page, {"inserted": 0, "deleted": 0, "changed": 0})[ch.kind] += 1
        for pno in sorted(per_page):
            c = per_page[pno]
            rows.append(f"<tr><td>{pno + 1}</td><td>{c['inserted']}</td><td>{c['deleted']}</td>"
                        f"<td>{c['changed']}</td></tr>")
        summary = (
            "<h1>Comparison report</h1>"
            f"<p><b>Old:</b> {html.escape(old_name)} ({result.old_pages} pages)<br/>"
            f"<b>New:</b> {html.escape(new_name)} ({result.new_pages} pages)</p>"
            f"<p><span style='background:#7c7'>&nbsp;Inserted&nbsp;</span> {result.count('inserted')} &nbsp; "
            f"<span style='background:#fd5'>&nbsp;Changed&nbsp;</span> {result.count('changed')} &nbsp; "
            f"<span style='background:#e66;color:white'>&nbsp;Deleted&nbsp;</span> {result.count('deleted')}</p>"
            + ("<table border='1' cellpadding='4' style='border-collapse:collapse'><tr><th>Page</th>"
               "<th>Inserted</th><th>Deleted</th><th>Changed</th></tr>" + "".join(rows) + "</table>"
               if rows else "<p>No text differences found.</p>")
            + "<p style='color:#666;font-size:8pt'>Marked pages follow. Deleted text is shown in red notes.</p>")
        css = "body{font-family:sans-serif;font-size:10pt} h1{color:#1E6FB8;font-size:18pt} td,th{text-align:center}"
        with pymupdf.open(stream=html_to_pdf(summary, css), filetype="pdf") as cover:
            doc.insert_pdf(cover, start_at=0)
        return doc.tobytes(garbage=3, deflate=True)


def visual_compare(old: bytes, new: bytes, *, dpi: int = 100, progress: Progress | None = None,
                   cancel: threading.Event | None = None) -> tuple[bytes, list[float]]:
    """Overlay PDF: unchanged pixels faded, differences in red. Returns (pdf, changed-fraction per page)."""
    import numpy as np

    old, new = source_bytes(old, name="the old document"), source_bytes(new, name="the new document")

    fractions = []
    with pymupdf.open(stream=old, filetype="pdf") as a, pymupdf.open(stream=new, filetype="pdf") as b, \
            pymupdf.open() as out:
        n = max(a.page_count, b.page_count)
        for i in range(n):
            if cancel is not None and cancel.is_set():
                raise RuntimeError("Cancelled")
            if progress:
                progress(i, n)
            pa = a[i].get_pixmap(dpi=dpi, alpha=False) if i < a.page_count else None
            pb = b[i].get_pixmap(dpi=dpi, alpha=False) if i < b.page_count else None
            ref = pb or pa
            w, h = ref.width, ref.height

            def arr(p):
                if p is None:
                    return np.full((h, w, 3), 255, np.uint8)
                x = np.frombuffer(p.samples, np.uint8).reshape(p.height, p.width, 3)
                canvas = np.full((h, w, 3), 255, np.uint8)
                hh, ww = min(h, p.height), min(w, p.width)
                canvas[:hh, :ww] = x[:hh, :ww]
                return canvas
            xa, xb = arr(pa), arr(pb)
            diff = np.abs(xa.astype(np.int16) - xb.astype(np.int16)).sum(axis=2) > 60
            fractions.append(float(diff.mean()))
            base = (255 - (255 - xb.astype(np.int16)) * 0.35).astype(np.uint8)
            base[diff] = (220, 30, 30)
            pix = pymupdf.Pixmap(pymupdf.csRGB, w, h, base.tobytes(), False)
            page = out.new_page(width=w * 72 / dpi, height=h * 72 / dpi)
            page.insert_image(page.rect, pixmap=pix)
            if progress:
                progress(i + 1, n)
        return out.tobytes(garbage=3, deflate=True), fractions
