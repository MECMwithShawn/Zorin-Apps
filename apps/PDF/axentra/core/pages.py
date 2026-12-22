"""Page-level operations (Page Layout tab). All mutations are undoable via PdfDocument.edit."""

from __future__ import annotations

import os
from pathlib import Path
from typing import Iterable, Sequence

import pymupdf

from axentra.core.document import CONVERTIBLE_SUFFIXES, Operation, PdfDocument, source_bytes

Source = str | os.PathLike | bytes   # a file, or PDF bytes already read with read_source


def parse_page_range(text: str, page_count: int) -> list[int]:
    """Parse a 1-based range like ``"1-3, 5, 8-"`` into sorted 0-based indices.

    Accepts ``all``/empty for every page, ``odd``/``even``, open ranges (``-4``, ``7-``)
    and ``last``. Raises ValueError on anything out of bounds or malformed.
    """
    text = text.strip().lower()
    if text in ("", "all"):
        return list(range(page_count))
    if text == "odd":
        return list(range(0, page_count, 2))
    if text == "even":
        return list(range(1, page_count, 2))

    def num(token: str, default: int) -> int:
        token = token.strip()
        if not token:
            return default
        if token == "last":
            return page_count
        if not token.isdigit():
            raise ValueError(f"Not a page number: {token!r}")
        return int(token)

    result: set[int] = set()
    for part in text.split(","):
        part = part.strip()
        if not part:
            continue
        if "-" in part:
            a, b = part.split("-", 1)
            start, end = num(a, 1), num(b, page_count)
        else:
            start = end = num(part, 0)
        if start > end:
            start, end = end, start
        if start < 1 or end > page_count:
            raise ValueError(f"Page range {part!r} is outside 1-{page_count}")
        result.update(range(start - 1, end))
    if not result:
        raise ValueError("No pages selected")
    return sorted(result)


def format_page_range(indices: Iterable[int]) -> str:
    """Inverse of parse_page_range for display: [0,1,2,4] -> '1-3, 5'."""
    pages = sorted(set(i + 1 for i in indices))
    parts: list[str] = []
    i = 0
    while i < len(pages):
        j = i
        while j + 1 < len(pages) and pages[j + 1] == pages[j] + 1:
            j += 1
        parts.append(str(pages[i]) if i == j else f"{pages[i]}-{pages[j]}")
        i = j + 1
    return ", ".join(parts)


def read_source(source: Source, password: str | None = None) -> bytes:
    """PDF bytes of a file whose content goes into another document (images etc. are converted). Protected
    PDFs come back decrypted only after the checks of :func:`source_bytes`, which raises
    PasswordRequired or SourceNotPermitted."""
    if isinstance(source, bytes):
        return source_bytes(source, password)
    path = Path(source)
    if path.suffix.lower() in CONVERTIBLE_SUFFIXES:
        with pymupdf.open(path) as src:
            return src.convert_to_pdf()
    return source_bytes(path.read_bytes(), password, path.name)


def open_as_pdf(source: Source, password: str | None = None) -> pymupdf.Document:
    """Open any supported file as a PDF document, checked like :func:`read_source`."""
    return pymupdf.open(stream=read_source(source, password), filetype="pdf")


def rotate_pages(doc: PdfDocument, indices: Sequence[int], degrees: int) -> None:
    with doc.edit("Rotate pages", Operation.ASSEMBLE) as d:
        for i in indices:
            page = d[i]
            page.set_rotation((page.rotation + degrees) % 360)


def delete_pages(doc: PdfDocument, indices: Sequence[int]) -> None:
    if len(set(indices)) >= doc.page_count:
        raise ValueError("A document must keep at least one page")
    with doc.edit("Delete pages", Operation.ASSEMBLE) as d:
        d.delete_pages(sorted(set(indices)))


def insert_blank_pages(doc: PdfDocument, at: int, count: int = 1,
                       size: tuple[float, float] | None = None) -> None:
    """Insert ``count`` blank pages before index ``at`` (``at == page_count`` appends)."""
    if size is None:
        ref = min(max(at - 1, 0), doc.page_count - 1) if doc.page_count else None
        size = doc.page_size(ref) if ref is not None else pymupdf.paper_size("a4")
    w, h = size
    with doc.edit("Insert blank page" if count == 1 else "Insert blank pages", Operation.ASSEMBLE) as d:
        for n in range(count):
            d.new_page(pno=at + n, width=w, height=h)


def insert_from_file(doc: PdfDocument, source: Source, at: int,
                     indices: Sequence[int] | None = None, password: str | None = None) -> int:
    """Insert pages from another file before index ``at``. Returns pages inserted."""
    doc.require(Operation.ASSEMBLE)
    with open_as_pdf(source, password) as src:
        wanted = list(indices) if indices is not None else list(range(src.page_count))
        with doc.edit("Insert pages", Operation.ASSEMBLE) as d:
            for offset, i in enumerate(wanted):
                d.insert_pdf(src, from_page=i, to_page=i, start_at=at + offset)
        return len(wanted)


def move_pages(doc: PdfDocument, indices: Sequence[int], to: int) -> list[int]:
    """Move the given pages so they start at final position ``to`` (in the pre-move numbering
    of the remaining pages). Returns the new indices of the moved pages."""
    moving = sorted(set(indices))
    order = [i for i in range(doc.page_count) if i not in moving]
    to = max(0, min(to - sum(1 for i in moving if i < to), len(order)))
    new_order = order[:to] + moving + order[to:]
    if new_order == list(range(doc.page_count)):
        return moving
    with doc.edit("Move pages", Operation.ASSEMBLE) as d:
        d.select(new_order)
    return list(range(to, to + len(moving)))


def duplicate_pages(doc: PdfDocument, indices: Sequence[int]) -> None:
    with doc.edit("Duplicate pages", Operation.ASSEMBLE) as d:
        for offset, i in enumerate(sorted(set(indices))):
            src = i + offset
            d.fullcopy_page(src, src + 1 if src + 1 < d.page_count else -1)


def extract_pages(doc: PdfDocument, indices: Sequence[int], out: str | os.PathLike) -> Path:
    """Write the selected pages to a new PDF (source document unchanged). The new file is unprotected,
    so this counts as extracting content."""
    doc.require(Operation.COPY)
    out = Path(out)
    with pymupdf.open() as new:
        for i in indices:
            new.insert_pdf(doc.fitz, from_page=i, to_page=i)
        new.save(out, garbage=3, deflate=True)
    return out


def split_document(doc: PdfDocument, every: int, out_dir: str | os.PathLike,
                   stem: str | None = None) -> list[Path]:
    """Split into files of ``every`` pages each. Returns the files written."""
    doc.require(Operation.COPY)
    if every < 1:
        raise ValueError("Pages per file must be at least 1")
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    stem = stem or (doc.path.stem if doc.path else "document")
    written = []
    for part, start in enumerate(range(0, doc.page_count, every), 1):
        end = min(start + every, doc.page_count)
        written.append(extract_pages(doc, range(start, end), out_dir / f"{stem}_part{part:03d}.pdf"))
    return written


def merge_files(sources: Sequence[Source]) -> bytes:
    """Combine several files (PDFs, images, …) into one PDF; returns its bytes. Protected PDFs must be
    passed as bytes from :func:`read_source` (which asks nothing of them when they are unprotected)."""
    with pymupdf.open() as out:
        for p in sources:
            with open_as_pdf(p) as src:
                out.insert_pdf(src)
        return out.tobytes(garbage=3, deflate=True)
