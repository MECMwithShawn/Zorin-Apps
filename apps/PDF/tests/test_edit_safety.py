"""Text edits must not touch the user's pending redaction marks (B04), and text that can't fit must be
rejected with the page left as it was (B05)."""

import pymupdf
import pytest

from axentra.core import editing as ed
from axentra.core import redaction as rd
from axentra.core.document import PdfDocument

IMAGE_RECT = pymupdf.Rect(300, 300, 400, 380)
GRAPHIC_RECT = pymupdf.Rect(72, 400, 200, 450)


def _marked_pdf(tmp_path) -> PdfDocument:
    """Two pages of text, an image and a filled rectangle, with pending (unapplied) redaction marks of
    every kind on both pages: text (with overlay text, fill and author), quads, image and graphics."""
    d = pymupdf.open()
    p = d.new_page()
    p.insert_text((72, 90), "AUDIT SECRET", fontsize=12)
    p.insert_text((72, 180), "Edit this text", fontsize=12)
    p.insert_text((72, 240), "Quad secret here", fontsize=12)
    pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 40, 30), False)
    pix.clear_with(200)
    p.insert_image(IMAGE_RECT, pixmap=pix)
    p.draw_rect(GRAPHIC_RECT, color=(0, 0, 1), fill=(0, 0, 1))
    q = d.new_page()
    q.insert_text((72, 90), "Second page secret", fontsize=12)
    q.insert_text((72, 180), "Second page edit", fontsize=12)
    d.save(tmp_path / "marked.pdf")
    d.close()

    doc = PdfDocument(tmp_path / "marked.pdf")
    with doc.edit("Mark for redaction") as d:
        p, q = d[0], d[1]
        a = p.add_redact_annot(p.search_for("AUDIT SECRET")[0], text="HIDDEN", fill=(1, 0, 0),
                               text_color=(1, 1, 1), fontsize=9, align=pymupdf.TEXT_ALIGN_CENTER)
        a.set_info(title="Reviewer", content="privileged")
        a.set_colors(stroke=(0.85, 0.1, 0.1))
        a.update()
        p.add_redact_annot(p.search_for("Quad secret", quads=True)[0], fill=(0, 1, 0))
        p.add_redact_annot(IMAGE_RECT + (-2, -2, 2, 2))
        p.add_redact_annot(GRAPHIC_RECT + (-2, -2, 2, 2), fill=(0, 0, 0))
        q.add_redact_annot(q.search_for("Second page secret")[0], text="P2")
    return doc


def _marks(doc: PdfDocument) -> list[tuple[int, str]]:
    """Every pending mark, as (page, full annotation dictionary), in page and /Annots order."""
    return [(pno, doc.fitz.xref_object(xref)) for pno, xref, _r in rd.pending(doc)]


def _block(doc: PdfDocument, page: int, text: str) -> ed.TextBlock:
    return next(b for b in ed.text_blocks(doc, page) if text in b.text)


@pytest.mark.parametrize("page", [0, 1])
def test_text_edit_leaves_pending_redactions_alone(tmp_path, page):
    doc = _marked_pdf(tmp_path)
    marks = _marks(doc)
    assert len(marks) == 5
    target = "Edit this text" if page == 0 else "Second page edit"
    ed.replace_text_block(doc, _block(doc, page, target), "Edited normally")

    assert _marks(doc) == marks  # same marks, same pages, same properties, still pending
    assert "Edited normally" in doc.fitz[page].get_text()
    assert "AUDIT SECRET" in doc.fitz[0].get_text() and "Quad secret" in doc.fitz[0].get_text()
    assert "Second page secret" in doc.fitz[1].get_text()
    assert doc.fitz[0].get_images() and doc.fitz[0].get_drawings()

    # undo and redo keep them pending too
    doc.undo()
    assert _marks(doc) == marks and target in doc.fitz[page].get_text()
    doc.redo()
    assert _marks(doc) == marks and "Edited normally" in doc.fitz[page].get_text()

    # and the explicit Apply command still applies them, with its own settings
    image_before = doc.fitz.extract_image(doc.fitz[0].get_images()[0][0])["image"]
    assert rd.apply(doc) == 2 and rd.pending(doc) == []
    p0, p1 = doc.fitz[0].get_text(), doc.fitz[1].get_text()
    assert "AUDIT SECRET" not in p0 and "Quad secret" not in p0 and "HIDDEN" in p0
    assert "Second page secret" not in p1 and "P2" in p1
    assert "Edited normally" in (p0 if page == 0 else p1)
    blue = [dr for dr in doc.fitz[0].get_drawings() if dr.get("fill") == (0.0, 0.0, 1.0)]
    assert not blue  # graphics under the mark removed
    images = doc.fitz[0].get_images()
    assert not images or doc.fitz.extract_image(images[0][0])["image"] != image_before  # pixels blanked


def test_ocr_style_edit_leaves_pending_redactions_alone(tmp_path):
    """OCR frames remove their glyphs through small boxes at each glyph's centre: same guarantee."""
    doc = _marked_pdf(tmp_path)
    marks = _marks(doc)
    block = _block(doc, 0, "Edit this text")
    glyphs = tuple(pymupdf.Rect(ch["bbox"])
                   for b in doc.fitz[0].get_text("rawdict")["blocks"] for ln in b.get("lines", [])
                   for s in ln["spans"] for ch in s["chars"] if block.rect.contains(pymupdf.Rect(ch["bbox"])))
    block.ocr, block.erase = True, glyphs
    ed.replace_text_block(doc, block, "Edited by OCR")
    text = doc.fitz[0].get_text()
    assert "Edited by OCR" in text and "Edit this text" not in text and "AUDIT SECRET" in text
    assert _marks(doc) == marks


def test_mark_over_the_edited_text_stays_pending(tmp_path):
    """A mark on the very text being edited is the user's: it stays, over the new text."""
    doc = _marked_pdf(tmp_path)
    block = _block(doc, 0, "Edit this text")
    rd.mark(doc, [(0, block.rect)])
    marks = _marks(doc)
    ed.replace_text_block(doc, _block(doc, 0, "Edit this text"), "Edited normally")
    assert _marks(doc) == marks and "Edited normally" in doc.fitz[0].get_text()
    rd.apply(doc)
    assert "Edited normally" not in doc.fitz[0].get_text()


def _tiny(tmp_path) -> PdfDocument:
    d = pymupdf.open()
    d.new_page(width=160, height=120).insert_text((110, 110), "OLD", fontsize=12)
    d.save(tmp_path / "tiny.pdf")
    d.close()
    return PdfDocument(tmp_path / "tiny.pdf")


def test_text_that_cannot_fit_is_rejected_and_original_kept(tmp_path):
    doc = _tiny(tmp_path)
    before = doc.fitz[0].read_contents()
    with pytest.raises(ed.TextDoesNotFit):
        ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], "too much text " * 30)
    assert doc.fitz[0].get_text().strip() == "OLD"
    assert doc.fitz[0].read_contents() == before and doc.undo_label is None and not doc.modified


def test_failed_insertion_rolls_back_the_removal(tmp_path, monkeypatch):
    """If the real insertion overflows despite the dry run, the edit raises and the page is restored."""
    doc = _tiny(tmp_path)
    monkeypatch.setattr(ed, "_plan_textbox", lambda *a, **k: ed._Layout(pymupdf.Rect(110, 100, 112, 102), 12, None))
    with pytest.raises(ed.TextDoesNotFit):
        ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], "NEW")
    assert doc.fitz[0].get_text().strip() == "OLD" and doc.undo_label is None


def test_add_text_that_cannot_fit_is_rejected(tmp_path):
    doc = _tiny(tmp_path)
    with pytest.raises(ed.TextDoesNotFit):
        ed.add_text(doc, 0, pymupdf.Rect(10, 10, 150, 40), "overflowing words " * 400)
    assert doc.fitz[0].get_text().strip() == "OLD" and doc.undo_label is None
    ed.add_text(doc, 0, pymupdf.Rect(10, 10, 150, 40), "Fits fine")  # ordinary text still goes in
    assert "Fits fine" in doc.fitz[0].get_text()


def _first_annot_type(doc: PdfDocument) -> str:
    page = doc.fitz[0]  # held: an annotation is only usable while its page is
    return page.first_annot.type[1]


def test_inline_pending_mark_survives_a_text_edit(tmp_path):
    """A mark written straight into /Annots (no object number, so page.annots() can't see it) is still
    the user's pending mark: a text edit must not apply it."""
    d = pymupdf.open()
    p = d.new_page()
    p.insert_text((72, 90), "AUDIT SECRET", fontsize=12)
    p.insert_text((72, 180), "Edit this text", fontsize=12)
    a = p.add_redact_annot(p.search_for("AUDIT SECRET")[0], fill=(1, 0, 0))
    inline = d.xref_object(a.xref, compressed=True)
    d.xref_set_key(p.xref, "Annots", f"[{inline}]")
    d.save(tmp_path / "inline.pdf")
    d.close()

    doc = PdfDocument(tmp_path / "inline.pdf")
    page_xref = doc.fitz[0].xref
    annots = doc.fitz.xref_get_key(page_xref, "Annots")
    assert annots[0] == "array" and "/Redact" in annots[1] and _first_annot_type(doc) == "Redact"
    ed.replace_text_block(doc, _block(doc, 0, "Edit this text"), "Changed")
    text = doc.fitz[0].get_text()
    assert "AUDIT SECRET" in text and "Changed" in text
    assert doc.fitz.xref_get_key(page_xref, "Annots") == annots  # the mark, byte for byte, still pending
    assert _first_annot_type(doc) == "Redact"


def test_text_edit_with_marks_while_the_page_is_held(tmp_path):
    """Other references to the page (or to a mark on it) don't stop an edit."""
    doc = _marked_pdf(tmp_path)
    marks = _marks(doc)
    held_page = doc.fitz[0]
    held_annot = held_page.first_annot
    ed.replace_text_block(doc, _block(doc, 0, "Edit this text"), "Edited normally")
    assert _marks(doc) == marks and "Edited normally" in doc.fitz[0].get_text()
    assert held_page.parent is not None and held_annot is not None


@pytest.mark.parametrize("x, y, words", [(72, 100, 20), (200, 60, 40), (250, 300, 80)])
def test_long_line_on_a_roomy_page_is_wrapped_not_refused(tmp_path, x, y, words):
    """One line wider than the space to the right margin wraps (or shrinks) into the room below."""
    d = pymupdf.open()
    d.new_page().insert_text((x, y), "Original words", fontsize=12)
    d.save(tmp_path / "roomy.pdf")
    d.close()
    doc = PdfDocument(tmp_path / "roomy.pdf")
    ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], " ".join(["lorem"] * words))
    text = doc.fitz[0].get_text()
    assert text.split().count("lorem") == words and "Original" not in text


def test_text_that_cannot_fit_takes_no_snapshot(tmp_path, monkeypatch):
    """Refusing overflowing text needs no whole-document snapshot and rollback."""
    doc = _tiny(tmp_path)
    snapshots = []
    real = PdfDocument._snapshot
    monkeypatch.setattr(PdfDocument, "_snapshot", lambda self: snapshots.append(1) or real(self))
    with pytest.raises(ed.TextDoesNotFit):
        ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], "too much text " * 30)
    with pytest.raises(ed.TextDoesNotFit):
        ed.add_text(doc, 0, pymupdf.Rect(10, 10, 150, 40), "overflowing words " * 400)
    assert snapshots == []


def _one_line(tmp_path, width, height, x, y, text, size) -> PdfDocument:
    d = pymupdf.open()
    d.new_page(width=width, height=height).insert_text((x, y), text, fontsize=size)
    d.save(tmp_path / "line.pdf")
    d.close()
    return PdfDocument(tmp_path / "line.pdf")


def _spans(doc: PdfDocument, page: int = 0) -> list[dict]:
    return [s for b in doc.fitz[page].get_text("dict")["blocks"] for ln in b.get("lines", []) for s in ln["spans"]]


@pytest.mark.parametrize("new", ["Bigger text", "Bigger text here now"])
def test_large_text_that_fits_smaller_is_not_refused(tmp_path, new):
    """Starting from 72pt, the search must reach the (much smaller) size that fits."""
    doc = _one_line(tmp_path, 300, 200, 20, 100, "Big", 72)
    ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], new)
    assert " ".join(s["text"] for s in _spans(doc)).split() == new.split()


@pytest.mark.parametrize("size", [72, 96])
def test_large_added_text_that_fits_smaller_is_not_refused(tmp_path, size):
    doc = _one_line(tmp_path, 300, 200, 20, 30, "x", 8)
    words = "Some words here that go on " * 3
    ed.add_text(doc, 0, pymupdf.Rect(10, 100, 290, 150), words, fontsize=size)
    assert doc.fitz[0].get_text().split()[1:] == words.split()


@pytest.mark.parametrize("align", ["left", "center", "right", "justify"])
@pytest.mark.parametrize("x", [20, 150])
def test_widened_text_stays_on_the_page(tmp_path, align, x):
    """Keeping a line whole widens its box only towards room its alignment grows into."""
    doc = _one_line(tmp_path, 300, 200, x, 100, "Original text", 12)
    new = "Original text and a lot more words and more and more"
    ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], new, align=align)
    assert doc.fitz[0].get_text().split() == new.split()
    for s in _spans(doc):
        assert 0 <= s["bbox"][0] and s["bbox"][2] <= 300


def test_single_line_near_the_bottom_needs_no_line_pitch(tmp_path):
    """A one-line result needs only its own height; the original pitch is for the lines after it."""
    doc = _one_line(tmp_path, 612, 792, 72, 760, "Short Title", 48)
    new = "Annual Report for the Fiscal Year 2026 and Outlook"
    ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], new)
    (span,) = _spans(doc)
    assert span["text"] == new and abs(span["origin"][1] - 760) < 0.5 and span["bbox"][3] <= 792


def test_search_for_a_size_takes_few_dry_runs(tmp_path, monkeypatch):
    """Long text from a large size is searched by bisection: refusing (or fitting) it stays quick."""
    doc = _one_line(tmp_path, 612, 792, 72, 100, "Hello there", 144)
    calls = []
    real = ed._probe_fit
    monkeypatch.setattr(ed, "_probe_fit", lambda *a, **k: calls.append(1) or real(*a, **k))
    with pytest.raises(ed.TextDoesNotFit):
        ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], "word " * 30000)
    assert len(calls) < 40
    calls.clear()
    ed.add_text(doc, 0, pymupdf.Rect(10, 200, 600, 300), "word " * 3000, fontsize=144)
    assert len(calls) < 40 and doc.fitz[0].get_text().split().count("word") == 3000
