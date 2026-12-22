"""Text set with typographic ligatures (ﬁ, ﬂ, ﬃ...) must read as plain letters everywhere."""

import pymupdf
import pytest

from axentra.core import convert
from axentra.core import editing as ed
from axentra.core import redaction as rd
from axentra.core.document import PdfDocument
from axentra.core.text import page_words, search_page

LIGATURES = "ﬀﬁﬂﬃﬄ"


@pytest.fixture
def ligature_pdf(tmp_path):
    d = pymupdf.open()
    page = d.new_page()
    page.insert_htmlbox(pymupdf.Rect(72, 72, 520, 200),
                        "<p style='font-family:serif'>The field office keeps confidential files.</p>")
    path = tmp_path / "ligatures.pdf"
    d.save(path)
    raw = pymupdf.open(path)[0].get_text()  # MuPDF's default keeps ligatures as single characters
    assert any(ch in raw for ch in LIGATURES), "fixture must actually contain ligatures"
    return path


def test_find_matches_words_set_with_ligatures(ligature_pdf):
    page = PdfDocument(ligature_pdf).fitz[0]
    assert search_page(page, "field")
    assert search_page(page, "confidential", whole_words=True)
    assert search_page(page, "Office", case_sensitive=False, whole_words=True)
    words = [w[4] for w in page_words(page)]
    assert "field" in words and not any(ch in "".join(words) for ch in LIGATURES)


def test_search_redaction_removes_words_with_ligatures(ligature_pdf):
    doc = PdfDocument(ligature_pdf)
    hits = rd.find_text(doc, "confidential") + rd.find_regex(doc, r"\bfiles?\b")
    assert len(hits) == 2
    rd.mark(doc, [(m.page, r) for m in hits for r in m.rects])
    rd.apply(doc)
    left = doc.fitz[0].get_text(flags=pymupdf.TEXTFLAGS_TEXT & ~pymupdf.TEXT_PRESERVE_LIGATURES)
    assert "confidential" not in left and "files" not in left and "field" in left


def test_edit_text_and_export_show_plain_letters(ligature_pdf, tmp_path):
    doc = PdfDocument(ligature_pdf)
    text = " ".join(b.text for b in ed.text_blocks(doc, 0))
    assert "field office" in text and not any(ch in text for ch in LIGATURES)
    out = convert.to_text(ligature_pdf.read_bytes(), tmp_path / "out.txt")
    exported = out.read_text(encoding="utf-8")
    assert "confidential" in exported and not any(ch in exported for ch in LIGATURES)


def test_search_terms_pasted_with_ligatures_still_match(ligature_pdf):
    """A term copied from a viewer that keeps ligatures ("conﬁdential") must match the expanded page text."""
    doc = PdfDocument(ligature_pdf)
    pasted = "con\ufb01dential"
    assert search_page(doc.fitz[0], pasted)
    assert search_page(doc.fitz[0], pasted, case_sensitive=True)
    assert rd.find_text(doc, pasted) and rd.find_regex(doc, pasted)


def test_redacting_a_match_that_starts_inside_a_ligature_removes_the_whole_glyph(tmp_path):
    d = pymupdf.open()
    page = d.new_page()
    page.insert_htmlbox(pymupdf.Rect(72, 72, 520, 200),
                        "<p style='font-family:serif'>Visit the office in Sheffield.</p>")
    d.save(tmp_path / "glyphs.pdf")
    raw = pymupdf.open(tmp_path / "glyphs.pdf")[0].get_text()
    assert "\ufb03" in raw  # "office" really is set with an ffi ligature
    doc = PdfDocument(tmp_path / "glyphs.pdf")
    # no zero-width hits for letters drawn by a ligature's tail
    assert all(not r.is_empty for hit in search_page(doc.fitz[0], "i") for r in hit)
    hits = rd.find_text(doc, "fice")  # starts on the second f of the ffi glyph
    assert len(hits) == 1
    rd.mark(doc, [(m.page, r) for m in hits for r in m.rects])
    rd.apply(doc)
    left = doc.fitz[0].get_text(flags=pymupdf.TEXTFLAGS_TEXT & ~pymupdf.TEXT_PRESERVE_LIGATURES)
    assert "offi" not in left and "fice" not in left and "Sheffield" in left


def test_edit_text_reuses_a_subset_font_that_only_has_the_ligature_glyph(tmp_path):
    from pathlib import Path

    fonttools = pytest.importorskip("fontTools.subset")
    georgia = Path(r"C:\Windows\Fonts\georgia.ttf")
    if not georgia.exists():
        pytest.skip("needs Georgia")
    # a subset like PDF producers make: "f" only ever appears inside the fi ligature, so there's no "f" glyph
    opts = fonttools.Options()
    opts.layout_features = []
    sub = fonttools.Subsetter(opts)
    sub.populate(unicodes=[ord(c) for c in "Scienticdgs Fn"] + [0xFB01])
    font = fonttools.load_font(str(georgia), opts)
    sub.subset(font)
    buf_path = tmp_path / "sub.ttf"
    fonttools.save_font(font, str(buf_path), opts)
    sub_font = pymupdf.Font(fontfile=str(buf_path))
    assert sub_font.has_glyph(0xFB01) and not sub_font.has_glyph(ord("f"))

    d = pymupdf.open()
    page = d.new_page()
    page.insert_font(fontname="GeoSub", fontfile=str(buf_path))
    page.insert_text((72, 100), "Scienti\ufb01c Findings", fontname="GeoSub", fontsize=14)
    d.save(tmp_path / "subset.pdf")
    doc = PdfDocument(tmp_path / "subset.pdf")
    block = ed.text_blocks(doc, 0)[0]
    assert block.text == "Scientific Findings"  # read with the ligature expanded
    before = {f[3] for f in doc.fitz[0].get_fonts(full=True)}
    ed.replace_text_block(doc, block, block.text)
    after = {f[3] for f in doc.fitz[0].get_fonts(full=True)}
    assert not any(n in name for name in after - before for n in ("Helvetica", "Times", "Courier"))
    assert "Scientific Findings" in doc.fitz[0].get_text(
        flags=pymupdf.TEXTFLAGS_TEXT & ~pymupdf.TEXT_PRESERVE_LIGATURES)
