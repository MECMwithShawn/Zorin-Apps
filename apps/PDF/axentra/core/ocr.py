"""OCR: add an invisible, searchable text layer to scanned pages.

MuPDF ships the Tesseract engine; only language data (``*.traineddata``) is needed.
"""

from __future__ import annotations

import threading
import urllib.request
from pathlib import Path
from typing import Callable, Iterable

import pymupdf

from axentra.core.tools import TESSDATA_URL, ToolMissing, app_tessdata_dir, find_tessdata

Progress = Callable[[int, int], None]


class OcrCancelled(Exception):
    pass


def page_needs_ocr(page: pymupdf.Page) -> bool:
    """True when a page has images but (almost) no extractable text."""
    if len(page.get_text().strip()) > 20:
        return False
    return bool(page.get_images()) or bool(page.get_drawings())


def ocr_pdf(data: bytes, *, language: str = "eng", dpi: int = 300, tessdata: str | None = None,
            pages: Iterable[int] | None = None, skip_text_pages: bool = True,
            progress: Progress | None = None, cancel: threading.Event | None = None) -> tuple[bytes, int]:
    """Return (new_pdf_bytes, pages_processed). The original page content is kept unchanged."""
    tessdata = find_tessdata(tessdata)
    if not tessdata:
        raise ToolMissing("tessdata")
    missing = [lang for lang in language.split("+") if not Path(tessdata, f"{lang}.traineddata").exists()]
    if missing:
        raise ToolMissing(f"tessdata:{','.join(missing)}")
    font = pymupdf.Font("helv")
    fallback = None
    done = 0
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        sel = list(pages) if pages is not None else list(range(doc.page_count))
        for n, pno in enumerate(sel):
            if cancel is not None and cancel.is_set():
                raise OcrCancelled()
            if progress:
                progress(n, len(sel))
            page = doc[pno]
            if skip_text_pages and not page_needs_ocr(page):
                continue
            tp = page.get_textpage_ocr(language=language, dpi=dpi, full=True, tessdata=tessdata)
            words = page.get_text("words", textpage=tp)
            if not words:
                continue
            tw = pymupdf.TextWriter(page.rect * page.derotation_matrix)
            for x0, y0, x1, y1, text, *_ in words:
                f = font
                if any(not font.has_glyph(ord(ch)) for ch in text):
                    fallback = fallback or pymupdf.Font("cjk")
                    f = fallback
                width = f.text_length(text, fontsize=1)
                if width <= 0:
                    continue
                size = min((x1 - x0) / width, (y1 - y0) * 1.1)
                if size <= 0.5:
                    continue
                tw.append(pymupdf.Point(x0, y1 - (y1 - y0) * 0.2), text, font=f, fontsize=size)
            tw.write_text(page, render_mode=3)  # 3 = invisible
            done += 1
        if progress:
            progress(len(sel), len(sel))
        return doc.tobytes(garbage=3, deflate=True), done


def download_language(lang: str, *, dest: Path | None = None,
                      progress: Callable[[int, int], None] | None = None) -> Path:
    """Fetch ``<lang>.traineddata`` (tessdata_fast) into Axentra's data folder."""
    dest = dest or app_tessdata_dir()
    dest.mkdir(parents=True, exist_ok=True)
    target = dest / f"{lang}.traineddata"
    tmp = target.with_suffix(".part")
    req = urllib.request.Request(TESSDATA_URL.format(lang=lang), headers={"User-Agent": "Axentra PDF"})
    with urllib.request.urlopen(req, timeout=60) as resp, open(tmp, "wb") as fh:
        total = int(resp.headers.get("Content-Length") or 0)
        got = 0
        while chunk := resp.read(1 << 16):
            fh.write(chunk)
            got += len(chunk)
            if progress:
                progress(got, total)
    tmp.replace(target)
    return target


COMMON_LANGUAGES = {
    "eng": "English", "deu": "German", "fra": "French", "spa": "Spanish", "ita": "Italian",
    "por": "Portuguese", "nld": "Dutch", "pol": "Polish", "rus": "Russian", "ukr": "Ukrainian",
    "tur": "Turkish", "swe": "Swedish", "dan": "Danish", "nor": "Norwegian", "fin": "Finnish",
    "ces": "Czech", "ell": "Greek", "ara": "Arabic", "heb": "Hebrew", "hin": "Hindi",
    "jpn": "Japanese", "kor": "Korean", "chi_sim": "Chinese (Simplified)", "chi_tra": "Chinese (Traditional)",
    "vie": "Vietnamese", "tha": "Thai", "ind": "Indonesian",
}
