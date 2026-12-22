import shutil

import pymupdf
import pytest

from axentra.core import accessibility as acc
from axentra.core import compare as cmp
from axentra.core import convert as cv
from axentra.core import ocr
from axentra.core import optimize as opt
from axentra.core.document import PdfDocument
from axentra.core.tools import find_ghostscript, find_soffice, find_tessdata


def table_pdf(tmp_path):
    d = pymupdf.open()
    p = d.new_page()
    p.insert_text((72, 60), "Quarterly report", fontsize=16)
    x0, y0, cw, rh = 72, 100, 120, 24
    data = [["Region", "Q1", "Q2"], ["North", "1,200", "1,350"], ["South", "980", "1,010"]]
    for r, row in enumerate(data):
        for c, val in enumerate(row):
            rect = pymupdf.Rect(x0 + c * cw, y0 + r * rh, x0 + (c + 1) * cw, y0 + (r + 1) * rh)
            p.draw_rect(rect, color=(0, 0, 0), width=0.8)
            p.insert_text((rect.x0 + 4, rect.y1 - 7), val, fontsize=11)
    d.new_page().insert_text((72, 100), "Second page body", fontsize=12)
    path = tmp_path / "table.pdf"
    d.save(path)
    return path


def test_to_formats(tmp_path):
    data = table_pdf(tmp_path).read_bytes()
    docx = cv.to_docx(data, tmp_path / "o.docx")
    import docx as pydocx
    text = "\n".join(p.text for p in pydocx.Document(str(docx)).paragraphs)
    tables = pydocx.Document(str(docx)).tables
    assert "Quarterly report" in text or tables
    xlsx = cv.to_xlsx(data, tmp_path / "o.xlsx")
    from openpyxl import load_workbook
    wb = load_workbook(xlsx)
    values = [c.value for row in wb.worksheets[0].iter_rows() for c in row]
    assert "North" in values and 1350 in values
    pptx = cv.to_pptx(data, tmp_path / "o.pptx", dpi=50)
    from pptx import Presentation
    assert len(Presentation(str(pptx)).slides) == 2
    imgs = cv.to_images(data, tmp_path / "img", fmt="jpg", dpi=50)
    assert len(imgs) == 2 and imgs[0].stat().st_size > 0
    tif = cv.to_images(data, tmp_path / "tif", fmt="tiff", dpi=40, single_tiff=True)
    assert tif[0].suffix == ".tiff"
    assert "Second page" in cv.to_text(data, tmp_path / "o.txt").read_text()
    assert "<section" in cv.to_html(data, tmp_path / "o.html").read_text()


@pytest.mark.skipif(not find_soffice(), reason="LibreOffice not installed")
def test_office_to_pdf(tmp_path):
    import docx as pydocx
    d = pydocx.Document()
    d.add_heading("Hello from Word", 1)
    d.add_paragraph("Converted by LibreOffice.")
    src = tmp_path / "in.docx"
    d.save(src)
    pdf = cv.office_to_pdf(src)
    with pymupdf.open(stream=pdf, filetype="pdf") as p:
        assert "Hello from Word" in p[0].get_text()


@pytest.mark.skipif(not find_ghostscript(), reason="Ghostscript not installed")
def test_pdfa(tmp_path):
    out = cv.to_pdfa(table_pdf(tmp_path).read_bytes(), tmp_path / "a.pdf")
    with pymupdf.open(out) as d:
        assert "Quarterly" in d[0].get_text()
        assert "pdfaid" in (d.get_xml_metadata() or "")


def test_optimize(tmp_path):
    import os
    d = pymupdf.open()
    noise = os.urandom(600 * 600 * 3)
    pix = pymupdf.Pixmap(pymupdf.csRGB, 600, 600, noise, False)
    for _ in range(2):
        d.new_page().insert_image(pymupdf.Rect(50, 50, 250, 250), pixmap=pix)
    data = d.tobytes()
    out = opt.optimize(data, opt.OptimizeOptions(image_dpi=72, jpeg_quality=50))
    assert len(out) < len(data) * 0.6
    with pymupdf.open(stream=out, filetype="pdf") as o:
        assert o.page_count == 2


def _photo_pdf(dpi: int = 300) -> bytes:
    """A page-sized photo-like scan (smooth gradients with noise), like a scanned certificate."""
    import random
    w, h = int(8.5 * dpi / 4), int(11 * dpi / 4)
    rnd = random.Random(7)
    samples = bytearray()
    for y in range(h):
        for x in range(w):
            n = rnd.randint(-10, 10)
            samples += bytes((max(0, min(255, 200 + x * 50 // w + n)), max(0, min(255, 180 + y * 60 // h + n)),
                              max(0, min(255, 150 + n))))
    pix = pymupdf.Pixmap(pymupdf.csRGB, w, h, bytes(samples), False)
    d = pymupdf.open()
    page = d.new_page(width=612 / 4, height=792 / 4)
    page.insert_image(page.rect, pixmap=pix)
    return d.tobytes(deflate=True)


def test_compress_levels_get_smaller_in_order():
    data = _photo_pdf()
    sizes = {name: len(out) for name, out in opt.compress_levels(data).items()}
    assert list(sizes) == ["Extreme", "Recommended", "Less"]
    assert sizes["Extreme"] < sizes["Recommended"] < sizes["Less"] < len(data)


def test_compress_files_writes_copies_and_skips_protected(tmp_path):
    a = tmp_path / "cert.pdf"
    a.write_bytes(_photo_pdf())
    locked = tmp_path / "locked.pdf"
    with pymupdf.open(stream=_photo_pdf(), filetype="pdf") as d:
        locked.write_bytes(d.tobytes(encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="u", owner_pw="o"))
    (tmp_path / "cert_compressed.pdf").write_bytes(b"existing")         # never overwritten
    results = opt.compress_files([a, locked], opt.OptimizeOptions.for_level(opt.LEVELS[1]))
    done, skipped = results
    assert done.target == tmp_path / "cert_compressed (2).pdf" and done.after < done.before
    assert (tmp_path / "cert_compressed.pdf").read_bytes() == b"existing"
    assert a.stat().st_size == done.before                               # original untouched
    assert skipped.target is None and "password" in skipped.note
    with pymupdf.open(done.target) as out:
        assert out.page_count == 1


def test_compare(tmp_path):
    def mk(lines):
        d = pymupdf.open()
        p = d.new_page()
        for i, line in enumerate(lines):
            p.insert_text((72, 80 + 20 * i), line, fontsize=11)
        return d.tobytes()
    old = mk(["The quick brown fox", "jumps over the lazy dog", "Final line here"])
    new = mk(["The quick red fox", "jumps over the lazy dog today", "Final line here"])
    res = cmp.compare_text(old, new)
    kinds = sorted(c.kind for c in res.changes)
    assert kinds == ["changed", "inserted"]
    report = cmp.build_report(new, res, "old.pdf", "new.pdf")
    with pymupdf.open(stream=report, filetype="pdf") as r:
        assert "Comparison report" in r[0].get_text() and r.page_count == 2
        assert len(list(r[1].annots())) == 2
    deleted = cmp.compare_text(new, mk(["The quick red fox", "Final line here"]))
    assert any(c.kind == "deleted" and "lazy" in c.old_text for c in deleted.changes)
    pdf, fr = cmp.visual_compare(old, new, dpi=40)
    assert fr[0] > 0


def test_accessibility(sample_pdf):
    doc = PdfDocument(sample_pdf)
    results = {c.name: c for c in acc.check(doc)}
    assert results["Document title"].status == "fail"
    assert results["Document language"].status == "fail"
    acc.set_title(doc, "My Doc")
    acc.set_language(doc, "en-US")
    acc.set_display_title(doc)
    results = {c.name: c for c in acc.check(doc)}
    assert results["Document title"].status == "pass"
    assert results["Document language"].status == "pass"
    assert results["Title shown in window"].status == "pass"


def test_tab_order_covers_pages_with_only_form_fields(sample_pdf):
    """B10: a page whose only annotations are form widgets still gets (and is checked for) a tab order."""
    from axentra.core import forms as fm
    doc = PdfDocument(sample_pdf)
    fm.create_field(doc, 0, pymupdf.Rect(72, 200, 300, 222), "text", tooltip="Name")
    assert doc.fitz[0].first_annot is None                     # widgets only
    results = {c.name: c for c in acc.check(doc)}
    assert results["Tab order"].status == "warn" and "1" in results["Tab order"].detail
    assert acc.set_tab_order(doc) == 1
    assert doc.fitz.xref_get_key(doc.fitz[0].xref, "Tabs")[1] == "/R"   # untagged: row order
    assert "Tab order" not in {c.name for c in acc.check(doc)}
    assert acc.set_tab_order(doc) == 0                         # nothing left to do, no extra undo step
    assert doc.undo_label == "Set tab order"


@pytest.mark.skipif(not find_tessdata(), reason="no OCR language data")
def test_ocr(tmp_path):
    d = pymupdf.open()
    p = d.new_page()
    p.insert_text((72, 120), "Scanned invoice number 4711", fontsize=28)
    pix = p.get_pixmap(dpi=200)
    scan = pymupdf.open()
    scan.new_page(width=p.rect.width, height=p.rect.height).insert_image(p.rect, pixmap=pix)
    out, n = ocr.ocr_pdf(scan.tobytes())
    assert n == 1
    with pymupdf.open(stream=out, filetype="pdf") as o:
        assert "invoice" in o[0].get_text().lower()
