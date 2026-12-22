"""Conversions to and from PDF (Convert tab).

Functions take PDF *bytes* (not live documents) so they can run on a worker thread.
``progress(done, total)`` is called as pages complete; ``cancel`` is a threading.Event.
"""

from __future__ import annotations

import io
import logging
import os
import shutil
import tempfile
import threading
from pathlib import Path
from typing import Callable, Iterable, Sequence

import pymupdf

from axentra.core.text import HTML_FLAGS, TEXT_FLAGS, WORDS_FLAGS
from axentra.core.tools import ToolMissing, find_soffice, run

Progress = Callable[[int, int], None]
OFFICE_SUFFIXES = {".doc", ".docx", ".odt", ".rtf", ".xls", ".xlsx", ".ods", ".csv", ".ppt", ".pptx",
                   ".odp", ".html", ".htm", ".wpd", ".pages", ".vsd", ".vsdx", ".odg", ".pub"}


class Cancelled(Exception):
    pass


def _tick(progress: Progress | None, cancel: threading.Event | None, done: int, total: int) -> None:
    if cancel is not None and cancel.is_set():
        raise Cancelled()
    if progress:
        progress(done, total)


def _pages(doc: pymupdf.Document, pages: Iterable[int] | None) -> list[int]:
    return list(pages) if pages is not None else list(range(doc.page_count))


# ---------------------------------------------------------------------------- to PDF
def office_to_pdf(path: str | os.PathLike, *, soffice: str | None = None, timeout: int = 600) -> bytes:
    """Convert an Office/HTML/RTF document with LibreOffice (headless)."""
    exe = find_soffice(soffice)
    if not exe:
        raise ToolMissing("soffice")
    src = Path(path)
    with tempfile.TemporaryDirectory(prefix="axentra-lo-") as tmp:
        profile = Path(tmp, "profile").as_uri()
        cmd = [exe, f"-env:UserInstallation={profile}", "--headless", "--norestore", "--nolockcheck",
               "--convert-to", "pdf", "--outdir", tmp, str(src)]
        res = run(cmd, timeout=timeout)
        out = Path(tmp, src.stem + ".pdf")
        if not out.exists():
            raise RuntimeError(f"LibreOffice could not convert {src.name}:\n{res.stderr or res.stdout}".strip())
        return out.read_bytes()


def images_to_pdf(paths: Sequence[str | os.PathLike]) -> bytes:
    with pymupdf.open() as out:
        for p in paths:
            with pymupdf.open(p) as img:
                with pymupdf.open("pdf", img.convert_to_pdf()) as pdf:
                    out.insert_pdf(pdf)
        return out.tobytes(garbage=3, deflate=True)


def text_to_pdf(text: str, *, fontsize: float = 11, paper: str = "a4") -> bytes:
    from axentra.core.annotations import html_to_pdf
    import html as _html
    body = "<pre style='font-family:monospace;font-size:%spt;white-space:pre-wrap'>%s</pre>" % (
        fontsize, _html.escape(text))
    return html_to_pdf(body, paper=paper)


# ---------------------------------------------------------------------------- from PDF
def to_docx(data: bytes, out: str | os.PathLike, *, pages: Iterable[int] | None = None,
            progress: Progress | None = None, cancel: threading.Event | None = None) -> Path:
    from pdf2docx import Converter

    logging.getLogger("pdf2docx").setLevel(logging.WARNING)
    logging.getLogger().setLevel(logging.WARNING)
    out = Path(out)
    with tempfile.TemporaryDirectory(prefix="axentra-docx-") as tmp:
        src = Path(tmp, "in.pdf")
        src.write_bytes(data)
        with pymupdf.open(src) as d:
            sel = _pages(d, pages)
        _tick(progress, cancel, 0, len(sel))
        cv = Converter(str(src))
        try:
            cv.convert(str(out), pages=sel)
        finally:
            cv.close()
        _tick(progress, cancel, len(sel), len(sel))
    return out


def _lines_as_rows(page: pymupdf.Page) -> list[list[str]]:
    """Fallback for pages without detectable tables: split lines on wide gaps."""
    rows: dict[tuple[int, int], list] = {}
    for w in page.get_text("words", sort=True, flags=WORDS_FLAGS):
        rows.setdefault((w[5], w[6]), []).append(w)
    out = []
    for words in rows.values():
        cells, current, last_x1 = [], [], None
        avg = sum((w[2] - w[0]) / max(len(w[4]), 1) for w in words) / len(words)
        for w in words:
            if last_x1 is not None and w[0] - last_x1 > avg * 2.5:
                cells.append(" ".join(current))
                current = []
            current.append(w[4])
            last_x1 = w[2]
        cells.append(" ".join(current))
        out.append(cells)
    return out


def _cell(v: str | None):
    if v is None:
        return None
    s = v.strip()
    try:
        if s.replace(",", "").replace(".", "", 1).lstrip("-").isdigit():
            return float(s.replace(",", "")) if "." in s else int(s.replace(",", ""))
    except ValueError:
        pass
    return s


def to_xlsx(data: bytes, out: str | os.PathLike, *, pages: Iterable[int] | None = None,
            one_sheet: bool = False, progress: Progress | None = None,
            cancel: threading.Event | None = None) -> Path:
    from openpyxl import Workbook
    from openpyxl.styles import Font

    wb = Workbook()
    wb.remove(wb.active)
    single = wb.create_sheet("Tables") if one_sheet else None
    found_any = False
    with pymupdf.open(stream=data, filetype="pdf") as d:
        sel = _pages(d, pages)
        for n, pno in enumerate(sel):
            _tick(progress, cancel, n, len(sel))
            page = d[pno]
            try:
                tables = page.find_tables().tables
            except Exception:  # noqa: BLE001
                tables = []
            blocks = [t.extract() for t in tables] or [_lines_as_rows(page)]
            found_any |= bool(tables)
            for k, rows in enumerate(blocks, 1):
                if not rows:
                    continue
                ws = single or wb.create_sheet(f"Page {pno + 1}" + (f" T{k}" if len(blocks) > 1 else ""))
                if single and single.max_row > 1:
                    single.append([])
                start = ws.max_row + (1 if ws.max_row > 1 else 0)
                for row in rows:
                    ws.append([_cell(c) for c in row])
                if tables:
                    for c in ws[start if start > 1 else 1]:
                        c.font = Font(bold=True)
        _tick(progress, cancel, len(sel), len(sel))
    if not wb.sheetnames:
        wb.create_sheet("Empty")
    for ws in wb.worksheets:
        for col in ws.columns:
            width = max((len(str(c.value)) for c in col if c.value is not None), default=8)
            ws.column_dimensions[col[0].column_letter].width = min(max(width + 2, 8), 60)
    out = Path(out)
    wb.save(out)
    return out


def to_pptx(data: bytes, out: str | os.PathLike, *, dpi: int = 150, pages: Iterable[int] | None = None,
            progress: Progress | None = None, cancel: threading.Event | None = None) -> Path:
    from pptx import Presentation
    from pptx.util import Emu

    prs = Presentation()
    blank = prs.slide_layouts[6]
    with pymupdf.open(stream=data, filetype="pdf") as d:
        sel = _pages(d, pages)
        if sel:
            w, h = d[sel[0]].rect.width, d[sel[0]].rect.height
            prs.slide_width, prs.slide_height = Emu(int(w * 12700)), Emu(int(h * 12700))
        for n, pno in enumerate(sel):
            _tick(progress, cancel, n, len(sel))
            page = d[pno]
            png = page.get_pixmap(dpi=dpi).tobytes("png")
            slide = prs.slides.add_slide(blank)
            slide.shapes.add_picture(io.BytesIO(png), 0, 0, prs.slide_width, prs.slide_height)
            text = page.get_text(flags=TEXT_FLAGS).strip()
            if text:
                slide.notes_slide.notes_text_frame.text = text
        _tick(progress, cancel, len(sel), len(sel))
    out = Path(out)
    prs.save(out)
    return out


def to_images(data: bytes, out_dir: str | os.PathLike, *, fmt: str = "png", dpi: int = 150,
              pages: Iterable[int] | None = None, stem: str = "page", single_tiff: bool = False,
              progress: Progress | None = None, cancel: threading.Event | None = None) -> list[Path]:
    fmt = fmt.lower().replace("jpeg", "jpg")
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    frames = []
    with pymupdf.open(stream=data, filetype="pdf") as d:
        sel = _pages(d, pages)
        for n, pno in enumerate(sel):
            _tick(progress, cancel, n, len(sel))
            pix = d[pno].get_pixmap(dpi=dpi, alpha=False)
            if fmt in ("tif", "tiff"):
                from PIL import Image
                img = Image.frombytes("RGB", (pix.width, pix.height), pix.samples)
                if single_tiff:
                    frames.append(img)
                    continue
                p = out_dir / f"{stem}_{pno + 1:03d}.tiff"
                img.save(p, compression="tiff_lzw", dpi=(dpi, dpi))
            else:
                p = out_dir / f"{stem}_{pno + 1:03d}.{fmt}"
                if fmt == "jpg":
                    pix.save(p, jpg_quality=90)
                else:
                    pix.save(p)
            written.append(p)
        _tick(progress, cancel, len(sel), len(sel))
    if frames:
        p = out_dir / f"{stem}.tiff"
        frames[0].save(p, save_all=True, append_images=frames[1:], compression="tiff_lzw", dpi=(dpi, dpi))
        written.append(p)
    return written


def to_text(data: bytes, out: str | os.PathLike, *, pages: Iterable[int] | None = None,
            layout: bool = False) -> Path:
    with pymupdf.open(stream=data, filetype="pdf") as d:
        sel = _pages(d, pages)
        flags = (pymupdf.TEXT_PRESERVE_WHITESPACE | TEXT_FLAGS) if layout else TEXT_FLAGS
        text = "\f".join(d[p].get_text("text", flags=flags, sort=True) for p in sel)
    out = Path(out)
    out.write_text(text, encoding="utf-8")
    return out


def to_html(data: bytes, out: str | os.PathLike, *, pages: Iterable[int] | None = None,
            title: str = "Document") -> Path:
    import html as _html
    with pymupdf.open(stream=data, filetype="pdf") as d:
        sel = _pages(d, pages)
        body = "\n".join(f"<section class='page' id='page-{p + 1}'>{d[p].get_text('html', flags=HTML_FLAGS)}</section>"
                         for p in sel)
    doc = (f"<!DOCTYPE html><html><head><meta charset='utf-8'><title>{_html.escape(title)}</title>"
           "<style>body{background:#eee;margin:0;padding:16px} .page{background:#fff;margin:0 auto 16px;"
           "box-shadow:0 1px 4px rgba(0,0,0,.2);width:fit-content}</style></head><body>"
           f"{body}</body></html>")
    out = Path(out)
    out.write_text(doc, encoding="utf-8")
    return out


def to_pdfa(data: bytes, out: str | os.PathLike, *, gs: str | None = None, level: int = 2) -> Path:
    """Best-effort PDF/A-1b/2b/3b via Ghostscript (validate with veraPDF for compliance)."""
    from axentra.core.tools import find_ghostscript
    exe = find_ghostscript(gs)
    if not exe:
        raise ToolMissing("gs")
    out = Path(out)
    with tempfile.TemporaryDirectory(prefix="axentra-pdfa-") as tmp:
        src = Path(tmp, "in.pdf")
        src.write_bytes(data)
        dst = Path(tmp, "out.pdf")
        cmd = [exe, f"-dPDFA={level}", "-dBATCH", "-dNOPAUSE", "-dNOOUTERSAVE", "-dQUIET",
               "-sColorConversionStrategy=RGB", "-dPDFACompatibilityPolicy=1", "-sDEVICE=pdfwrite",
               f"-sOutputFile={dst}", str(src)]
        res = run(cmd, timeout=900)
        if not dst.exists() or dst.stat().st_size == 0:
            raise RuntimeError(f"Ghostscript failed:\n{res.stderr or res.stdout}".strip())
        shutil.move(str(dst), out)
    return out
