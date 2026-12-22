from pathlib import Path

import pymupdf
import pytest

from axentra.core import pages
from axentra.core.document import PasswordRequired, PdfDocument
from axentra.core.text import TextSelection, nearest_word, page_words, search_page


def test_parse_page_range():
    assert pages.parse_page_range("1-3, 5", 10) == [0, 1, 2, 4]
    assert pages.parse_page_range("8-", 10) == [7, 8, 9]
    assert pages.parse_page_range("-2", 10) == [0, 1]
    assert pages.parse_page_range("odd", 5) == [0, 2, 4]
    assert pages.parse_page_range("last", 4) == [3]
    assert pages.parse_page_range("", 3) == [0, 1, 2]
    with pytest.raises(ValueError):
        pages.parse_page_range("0", 3)
    with pytest.raises(ValueError):
        pages.parse_page_range("2-9", 3)
    assert pages.format_page_range([0, 1, 2, 4, 6, 7]) == "1-3, 5, 7-8"


def test_rotate_undo_redo_save(sample_pdf, tmp_path):
    doc = PdfDocument(sample_pdf)
    assert doc.page_count == 3 and not doc.modified
    pages.rotate_pages(doc, [0, 2], 90)
    assert doc.fitz[0].rotation == 90 and doc.fitz[1].rotation == 0
    assert doc.modified and doc.undo_label == "Rotate pages"
    doc.undo()
    assert doc.fitz[0].rotation == 0 and doc.redo_label == "Rotate pages"
    doc.redo()
    assert doc.fitz[2].rotation == 90
    doc.save()  # overwrite in place
    assert not doc.modified
    with pymupdf.open(sample_pdf) as check:
        assert check[0].rotation == 90


def test_delete_insert_move_duplicate(sample_pdf, make_sample):
    doc = PdfDocument(sample_pdf)
    pages.delete_pages(doc, [1])
    assert doc.page_count == 2
    with pytest.raises(ValueError):
        pages.delete_pages(doc, [0, 1])
    n = pages.insert_from_file(doc, make_sample(), at=1)
    assert n == 2 and doc.page_count == 4
    assert "Other 1" in doc.fitz[1].get_text()
    pages.insert_blank_pages(doc, at=4)
    assert doc.page_count == 5 and doc.fitz[4].get_text().strip() == ""
    new = pages.move_pages(doc, [0], 3)
    assert new == [2]
    assert "Page 1" in doc.fitz[2].get_text()
    pages.duplicate_pages(doc, [2])
    assert doc.page_count == 6 and "Page 1" in doc.fitz[3].get_text()
    pages.duplicate_pages(doc, [5])  # last page appends
    assert doc.page_count == 7


def test_extract_split_merge(sample_pdf, make_sample, tmp_path):
    doc = PdfDocument(sample_pdf)
    out = pages.extract_pages(doc, [0, 2], tmp_path / "ex.pdf")
    with pymupdf.open(out) as ex:
        assert ex.page_count == 2 and "Page 3" in ex[1].get_text()
    files = pages.split_document(doc, 2, tmp_path / "split")
    assert len(files) == 2
    merged = pages.merge_files([sample_pdf, make_sample()])
    with pymupdf.open(stream=merged, filetype="pdf") as m:
        assert m.page_count == 5


def test_image_opens_as_pdf(tmp_path):
    pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 40, 30), False)
    pix.clear_with(200)
    img = tmp_path / "pic.png"
    pix.save(img)
    doc = PdfDocument(img)
    assert doc.page_count == 1 and doc.modified and doc.source_was_converted


def test_password(tmp_path, sample_pdf):
    src = pymupdf.open(sample_pdf)
    locked = tmp_path / "locked.pdf"
    src.save(locked, encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="pw", owner_pw="own")
    with pytest.raises(PasswordRequired):
        PdfDocument(locked)
    doc = PdfDocument(locked, password="pw")
    pages.rotate_pages(doc, [0], 90)
    doc.undo()  # reload from snapshot must re-authenticate
    assert doc.page_count == 3


def test_search_and_selection(sample_pdf):
    doc = PdfDocument(sample_pdf)
    page = doc.fitz[0]
    assert len(search_page(page, "hello world")) == 1
    assert search_page(page, "HELLO", case_sensitive=True) == []
    assert len(search_page(page, "quick brown", whole_words=True)) == 1
    assert search_page(page, "quic", whole_words=True) == []
    words = page_words(page)
    a = nearest_word(words, pymupdf.Point(75, 95))
    b = nearest_word(words, pymupdf.Point(200, 127))
    sel = TextSelection(0, words, a, b)
    assert sel.text.startswith("Page 1 Hello World")
    assert "quick" in sel.text


def test_decode_pdf_string():
    from axentra.core.document import decode_pdf_string
    assert decode_pdf_string("<FEFF0031>") == "1"
    assert decode_pdf_string("<FEFF00690076>") == "iv"
    assert decode_pdf_string("12") == "12"


def test_save_retries_while_target_is_briefly_locked(sample_pdf, tmp_path, monkeypatch):
    import os

    from axentra.core import document
    real, calls = os.replace, []

    def flaky(src, dst):
        calls.append(dst)
        if len(calls) < 3:
            raise PermissionError("locked by another process")
        real(src, dst)

    monkeypatch.setattr(document.os, "replace", flaky)
    monkeypatch.setattr(document.time, "sleep", lambda _s: None)
    out = PdfDocument(sample_pdf).save(tmp_path / "out.pdf")
    assert len(calls) == 3 and PdfDocument(out).page_count > 0
    assert not list(tmp_path.glob(".axentra-*"))


def test_ghostscript_prefers_newest_version(tmp_path, monkeypatch):
    from axentra.core import tools
    for ver, exe in (("gs9.56.1", "gswin64c.exe"), ("gs10.03.1", "gswin64c.exe"), ("gs10.04.0", "gswin32c.exe")):
        (tmp_path / "gs" / ver / "bin").mkdir(parents=True)
        (tmp_path / "gs" / ver / "bin" / exe).touch()
    monkeypatch.setattr(tools.sys, "platform", "win32")
    monkeypatch.setattr(tools.shutil, "which", lambda _n: None)
    monkeypatch.setattr(tools, "_program_files", lambda: [tmp_path])
    assert tools.find_ghostscript().endswith(str(Path("gs10.04.0") / "bin" / "gswin32c.exe"))
    (tmp_path / "gs" / "gs10.04.0" / "bin" / "gswin64c.exe").touch()
    assert tools.find_ghostscript().endswith(str(Path("gs10.04.0") / "bin" / "gswin64c.exe"))
