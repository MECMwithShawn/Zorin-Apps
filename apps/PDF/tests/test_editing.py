from pathlib import Path

import pymupdf
import pytest

from axentra.core import editing as ed
from axentra.core import stamping as st
from axentra.core.document import PdfDocument


def _img(tmp_path, name="img.png", color=120):
    pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 60, 40), False)
    pix.clear_with(color)
    p = tmp_path / name
    pix.save(p)
    return p


def test_edit_text_block(sample_pdf):
    doc = PdfDocument(sample_pdf)
    blocks = ed.text_blocks(doc, 0)
    blk = next(b for b in blocks if "Hello World" in b.text)
    assert blk.size == 14 and blk.rotate == 0
    ed.replace_text_block(doc, blk, "Goodbye Moon, this is a much longer replacement sentence that wraps")
    text = doc.fitz[0].get_text()
    assert "Hello World" not in text and "Goodbye Moon" in text
    assert "quick brown fox" in text  # neighbouring block untouched
    ed.replace_text_block(doc, ed.text_blocks(doc, 1)[0], "")
    assert "Page 2" not in doc.fitz[1].get_text()


def test_edit_text_on_rotated_page(sample_pdf):
    doc = PdfDocument(sample_pdf)
    with doc.edit("rot") as d:
        d[0].set_rotation(90)
    blk = next(b for b in ed.text_blocks(doc, 0) if "Hello" in b.text)
    ed.replace_text_block(doc, blk, "Rotated edit")
    assert "Rotated edit" in doc.fitz[0].get_text()


def test_add_text_image_and_image_ops(sample_pdf, tmp_path):
    doc = PdfDocument(sample_pdf)
    ed.add_text(doc, 0, pymupdf.Rect(72, 300, 300, 330), "Added text " * 12, fontsize=11)
    assert "Added text" in doc.fitz[0].get_text()
    ed.add_image(doc, 1, pymupdf.Rect(100, 400, 220, 480), _img(tmp_path))
    imgs = ed.page_images(doc, 1)
    assert len(imgs) == 1
    data, ext = ed.extract_image(doc, imgs[0].xref)
    assert data and ext in ("png", "jpeg", "jpx", "jpg")
    ed.replace_image(doc, 1, imgs[0].xref, _img(tmp_path, "b.png", 20))
    ed.delete_image(doc, 1, ed.page_images(doc, 1)[0].xref)


def test_links_attachments_layers(sample_pdf, tmp_path):
    doc = PdfDocument(sample_pdf)
    r = pymupdf.Rect(72, 90, 200, 105)
    ed.add_link(doc, 0, r, target_page=2)
    links = doc.fitz[0].get_links()
    assert links and links[0]["page"] == 2
    ed.update_link(doc, 0, pymupdf.Rect(links[0]["from"]), uri="https://example.org")
    assert doc.fitz[0].get_links()[0]["uri"] == "https://example.org"
    ed.delete_link(doc, 0, pymupdf.Rect(doc.fitz[0].get_links()[0]["from"]))
    assert doc.fitz[0].get_links() == []
    f = tmp_path / "notes.txt"
    f.write_text("hello")
    name = ed.add_attachment(doc, f)
    ed.add_attachment(doc, f)
    atts = ed.list_attachments(doc)
    assert len(atts) == 2 and ed.get_attachment(doc, name) == b"hello"
    ed.delete_attachment(doc, name)
    assert len(ed.list_attachments(doc)) == 1
    assert ed.list_layers(doc) == []


def test_header_footer_bates_watermark_background(sample_pdf, tmp_path):
    doc = PdfDocument(sample_pdf)
    with doc.edit("rot") as d:
        d[1].set_rotation(90)
    st.apply_header_footer(doc, st.HeaderFooter(texts={
        "top-center": "<<filename>>", "bottom-right": "Page <<page>> of <<pages>>"}))
    for i in range(3):
        assert f"Page {i + 1} of 3" in doc.fitz[i].get_text()
    first, last = st.apply_bates(doc, st.Bates(prefix="ABC", start=7, digits=4))
    assert (first, last) == ("ABC0007", "ABC0009")
    assert "ABC0008" in doc.fitz[1].get_text()
    st.apply_watermark(doc, st.Watermark(text="DRAFT", pages=[0]))
    assert "DRAFT" in doc.fitz[0].get_text()
    st.apply_watermark(doc, st.Watermark(image=str(_img(tmp_path)), pages=[2], behind=True))
    st.apply_background(doc, st.Background(color=(0.9, 0.95, 1.0), pages=[2]))
    pix = doc.fitz[2].get_pixmap(dpi=20)
    assert pix.pixel(1, 1) != (255, 255, 255)
    # footer on rotated page must read upright in display space
    page = doc.fitz[1]
    for b in page.get_text("dict")["blocks"]:
        for line in b.get("lines", []):
            if "of 3" in "".join(s["text"] for s in line["spans"]):
                m = page.rotation_matrix
                dx = line["dir"][0] * m.a + line["dir"][1] * m.c
                assert dx == pytest.approx(1, abs=1e-3)


def test_tokens():
    assert st.expand_tokens("<<page>>/<<pages>> <<filename>>", page=2, pages=9, filename="a.pdf") == "2/9 a.pdf"


def _table_row_pdf(path):
    """A table row whose cells MuPDF merges into one block (as in many generated reports)."""
    d = pymupdf.open()
    pg = d.new_page()
    pg.insert_text((65, 460), "Azure Administrator", fontsize=9)
    pg.insert_text((65, 474), "Associate", fontsize=9)
    pg.insert_text((317, 467), "AZ-104", fontsize=9)
    pg.insert_text((430, 460), "Active", fontsize=9)
    pg.insert_text((430, 474), "2026", fontsize=9)
    pg.insert_text((65, 520), "Next row", fontsize=9)
    d.save(path)
    return path


def test_table_cells_edit_independently(tmp_path):
    doc = PdfDocument(_table_row_pdf(tmp_path / "table.pdf"))
    blocks = {b.text: b for b in ed.text_blocks(doc, 0)}
    assert {"AZ-104", "Active", "Associate", "Next row"} <= set(blocks)  # merged block split into its cells
    assert all("AZ-104" not in t or t == "AZ-104" for t in blocks)
    before = {t: tuple(round(v) for v in b.rect) for t, b in blocks.items() if t != "AZ-104"}
    ed.replace_text_block(doc, blocks["AZ-104"], "AZ-305")
    after = {b.text: tuple(round(v) for v in b.rect) for b in ed.text_blocks(doc, 0)}
    assert "AZ-305" in after and "AZ-104" not in after
    assert {t: after.get(t) for t in before} == before  # neighbouring cells and the next row didn't move


def test_fragments_on_one_baseline_form_one_line(tmp_path):
    d = pymupdf.open()
    pg = d.new_page()
    pg.insert_text((72, 100), "Quarterly", fontsize=12)
    pg.insert_text((72 + pymupdf.get_text_length("Quarterly ", fontsize=12), 100), "report", fontsize=12)
    d.save(tmp_path / "frag.pdf")
    texts = [b.text for b in ed.text_blocks(PdfDocument(tmp_path / "frag.pdf"), 0)]
    assert texts == ["Quarterly report"]


def test_unreadable_text_is_flagged():
    ok = ed.TextBlock(0, pymupdf.Rect(0, 0, 10, 10), "Certified", "Helv", 10, (0, 0, 0), 0, 0)
    garbled = ed.TextBlock(0, pymupdf.Rect(0, 0, 10, 10), "\x03\x11\x07AZ\x12\x05\x0e", "T3", 10, (0, 0, 0), 0, 0)
    assert ok.readable and not garbled.readable


def test_identical_edit_keeps_position(sample_pdf):
    doc = PdfDocument(sample_pdf)
    b = ed.text_blocks(doc, 0)[0]
    ed.replace_text_block(doc, b, b.text)
    again = min(ed.text_blocks(doc, 0), key=lambda x: abs(x.rect.y0 - b.rect.y0))
    assert again.text == b.text and abs(again.rect.y0 - b.rect.y0) < 2 and again.rect.y1 <= b.rect.y1 + 2


def _unreadable_pdf(path):
    """Text whose font has no character map: it extracts as control codes, like many Type3 fonts."""
    d = pymupdf.open()
    pg = d.new_page()
    pg.insert_font(fontname="ar", fontfile=r"C:\Windows\Fonts\arial.ttf")
    pg.insert_text((72, 100), "Invoice number 12345", fontname="ar", fontsize=14)
    pg.insert_text((72, 140), "Readable line", fontsize=14)
    for xref, _ext, typ, *_ in pg.get_fonts(full=True):
        if typ == "Type0":
            d.xref_set_key(xref, "ToUnicode", "null")
    d.save(path)
    return path


def _eng_tessdata():
    from pathlib import Path

    from axentra.core.tools import app_tessdata_dir, find_tessdata
    return next((str(f) for f in (find_tessdata(), app_tessdata_dir()) if f and Path(f, "eng.traineddata").exists()),
                None)


@pytest.mark.skipif(not Path(r"C:\Windows\Fonts\arial.ttf").exists(), reason="needs Arial")
def test_unreadable_text_becomes_editable_with_ocr(tmp_path):
    tess = _eng_tessdata()
    if tess is None:
        pytest.skip("English OCR data not installed")
    doc = PdfDocument(_unreadable_pdf(tmp_path / "t3.pdf"))
    assert [b.readable for b in ed.text_blocks(doc, 0)].count(False) == 1
    frames = ed.text_blocks(doc, 0, tessdata=tess)
    ocr = [b for b in frames if b.ocr]
    assert len(ocr) == 1 and "Invoice" in ocr[0].text and "12345" in ocr[0].text
    assert len(ocr[0].erase) >= 15 and abs(ocr[0].rect.y1 - 100) < 6  # glyphs found, true position
    ed.replace_text_block(doc, ocr[0], "Invoice number 99999")
    text = doc.fitz[0].get_text()
    assert "Invoice number 99999" in text and "Readable line" in text
    assert not any(ch in text for ch in "\x03\x14\x15")  # every unreadable glyph of that line is gone


def test_multiline_edit_keeps_line_spacing(tmp_path):
    d = pymupdf.open()
    d.new_page()
    d.save(tmp_path / "blank.pdf")
    doc = PdfDocument(tmp_path / "blank.pdf")
    # a two-line frame whose lines are 18pt apart at 10pt (web pages printed to PDF space lines widely)
    block = ed.TextBlock(0, pymupdf.Rect(72, 92, 300, 120), "old", "Helvetica", 10, (0, 0, 0), 0, 0,
                         baseline=100, line_pitch=18)
    ed.replace_text_block(doc, block, "First line edited\nSecond line edited")
    origins = sorted({round(s["origin"][1], 1) for b in doc.fitz[0].get_text("dict")["blocks"] if b["type"] == 0
                      for line in b["lines"] for s in line["spans"]})
    assert origins == [100.0, 118.0]


def test_replacing_centered_text_keeps_it_centered():
    """B12: alignment is inferred and kept, so a shorter replacement stays centred."""
    raw = pymupdf.open()
    raw.new_page().insert_textbox((100, 100, 500, 180), "Centered heading", fontsize=20, align=1)
    doc = PdfDocument(data=raw.tobytes())
    block = ed.text_blocks(doc, 0)[0]
    assert block.align == "center"
    center = (block.rect.x0 + block.rect.x1) / 2
    ed.replace_text_block(doc, block, "Short")
    new = ed.text_blocks(doc, 0)[0]
    assert new.text == "Short" and abs((new.rect.x0 + new.rect.x1) / 2 - center) < 2


def test_multi_line_alignment_is_inferred():
    def frame(*boxes):
        return [ed._Row(pymupdf.Rect(b), "x", []) for b in boxes]
    assert ed._infer_align(frame((100, 0, 300, 10), (100, 12, 200, 22)), 600) == "left"
    assert ed._infer_align(frame((100, 0, 300, 10), (200, 12, 300, 22)), 600) == "right"
    assert ed._infer_align(frame((100, 0, 300, 10), (150, 12, 250, 22)), 600) == "center"
    assert ed._infer_align(frame((250, 0, 350, 10)), 600) == "center"       # one line mid-page
    assert ed._infer_align(frame((72, 0, 200, 10)), 600) == "left"


def test_editing_a_mixed_style_line_keeps_each_runs_style():
    """B13: unchanged runs keep their font and colour; inserted text takes its neighbour's style."""
    raw = pymupdf.open()
    page = raw.new_page()
    page.insert_text((72, 100), "Red bold", fontname="hebo", fontsize=14, color=(1, 0, 0))
    x = 72 + pymupdf.Font("hebo").text_length("Red bold ", fontsize=14)
    page.insert_text((x, 100), "and a longer blue phrase", fontname="helv", fontsize=14, color=(0, 0, 1))
    doc = PdfDocument(data=raw.tobytes())
    block = ed.text_blocks(doc, 0)[0]
    assert block.styles is not None
    ed.replace_text_block(doc, block, block.text + "!")
    spans = [s for b in doc.fitz[0].get_text("dict")["blocks"] for ln in b["lines"] for s in ln["spans"]]
    by_text = {s["text"].strip(): s for s in spans}
    red, blue = by_text["Red bold"], by_text["and a longer blue phrase!"]
    assert red["color"] == 0xFF0000 and "bold" in red["font"].lower()
    assert blue["color"] == 0x0000FF and "bold" not in blue["font"].lower()
    assert abs(red["origin"][1] - 100) < 0.5 and abs(blue["origin"][1] - 100) < 0.5
    # choosing a font for the whole text still sets one style
    ed.replace_text_block(doc, ed.text_blocks(doc, 0)[0], "All one style", font="helv")
    assert {s["font"] for b in doc.fitz[0].get_text("dict")["blocks"] for ln in b["lines"] for s in ln["spans"]
            if s["text"].strip()} == {"Helvetica"}


def test_editing_ocr_text_replaces_the_scanned_words():
    """B07: editing an OCR layer erases the scanned words from the image and draws the new text."""
    from axentra.core import ocr
    from axentra.core.tools import find_tessdata
    if not find_tessdata():
        pytest.skip("no OCR language data")
    src = pymupdf.open()
    page = src.new_page()
    page.insert_text((72, 90), "AUDIT SECRET", fontsize=16)
    page.insert_text((72, 180), "Edit this text", fontsize=16)
    scan = pymupdf.open()
    scan.new_page(width=page.rect.width, height=page.rect.height).insert_image(
        page.rect, pixmap=page.get_pixmap(dpi=200))
    doc = PdfDocument(data=ocr.ocr_pdf(scan.tobytes())[0])
    block = next(b for b in ed.text_blocks(doc, 0) if "AUDIT" in b.text)
    assert block.invisible
    ed.replace_text_block(doc, block, "Replacement visible")
    assert "Replacement visible" in doc.fitz[0].get_text()
    image = doc.fitz.extract_image(doc.fitz[0].get_images()[0][0])
    with pymupdf.open(stream=image["image"], filetype=image["ext"]) as img:
        text = pymupdf.open(stream=ocr.ocr_pdf(img.convert_to_pdf())[0], filetype="pdf")[0].get_text()
    assert "AUDIT" not in text and "SECRET" not in text and "Edit this text" in text
