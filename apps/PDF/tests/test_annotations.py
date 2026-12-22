import pymupdf

from axentra.core import annotations as an
from axentra.core.document import PdfDocument


def test_create_list_edit_move_delete(sample_pdf):
    doc = PdfDocument(sample_pdf)
    words = doc.fitz[0].search_for("Hello World")
    x_hl = an.add_text_markup(doc, 0, "highlight", words, author="ann")
    x_note = an.add_note(doc, 0, pymupdf.Point(300, 300), "Check this", author="ann")
    x_box = an.add_textbox(doc, 1, pymupdf.Rect(50, 200, 250, 260), "Box text", fill_color=(1, 1, 0.8))
    x_rect = an.add_shape(doc, 1, "rectangle", pymupdf.Rect(50, 300, 150, 350))
    x_line = an.add_line(doc, 2, pymupdf.Point(50, 50), pymupdf.Point(200, 120), arrow=True)
    x_ink = an.add_ink(doc, 2, [[pymupdf.Point(10, 10), pymupdf.Point(40, 60), pymupdf.Point(80, 30)]])
    an.add_stamp(doc, 2, pymupdf.Rect(300, 400, 450, 450), pymupdf.STAMP_Approved)
    comments = an.list_comments(doc)
    assert len(comments) == 7
    hl = next(c for c in comments if c.xref == x_hl)
    assert hl.author == "ann" and "Hello World" in hl.contents and hl.type_name == "Highlight"
    an.set_contents(doc, 0, x_note, "Updated")
    assert next(c for c in an.list_comments(doc) if c.xref == x_note).contents == "Updated"
    props = an.read_props(doc, 1, x_rect)
    props.stroke, props.width, props.opacity = (0, 0, 1), 3, 0.5
    an.update_annot(doc, 1, x_rect, props)
    a = (pg := doc.fitz[1]).load_annot(x_rect)
    assert a.colors["stroke"] == [0.0, 0.0, 1.0] and abs(a.opacity - 0.5) < 0.01
    before = pymupdf.Rect((pg := doc.fitz[1]).load_annot(x_box).rect)
    an.move_annot(doc, 1, x_box, 10, 20)
    pg = doc.fitz[1]
    assert abs(pg.load_annot(x_box).rect.y0 - before.y0 - 20) < 0.5
    new_line = an.move_annot(doc, 2, x_line, 5, 5)
    pg = doc.fitz[2]
    assert pg.load_annot(new_line).vertices[0] == (55.0, 55.0)
    an.move_annot(doc, 2, x_ink, 1, 1)
    r = an.add_reply(doc, 0, x_note, "Agreed", author="bob")
    replies = [c for c in an.list_comments(doc) if c.irt == x_note]
    assert len(replies) == 1 and replies[0].xref == r
    an.delete_annot(doc, 0, x_note)  # also removes the reply
    assert not [c for c in an.list_comments(doc) if c.page == 0 and c.type_name == "Text"]
    summary = an.summarize_comments(doc)
    with pymupdf.open(stream=summary, filetype="pdf") as s:
        assert "Comment summary" in s[0].get_text()
    an.flatten_annotations(doc)
    assert an.list_comments(doc) == []
    doc.undo()
    assert len(an.list_comments(doc)) > 0
