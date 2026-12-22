import pymupdf

from axentra.core import redaction as rd
from axentra.core.document import PdfDocument


def test_find_mark_apply(tmp_path):
    d = pymupdf.open()
    p = d.new_page()
    p.insert_text((72, 100), "Contact jane.doe@example.com or 555-123-4567", fontsize=11)
    p.insert_text((72, 130), "SSN 123-45-6789 secret project Falcon", fontsize=11)
    d.set_metadata({"author": "Jane"})
    d.save(tmp_path / "r.pdf")
    doc = PdfDocument(tmp_path / "r.pdf")
    emails = rd.find_regex(doc, rd.PATTERNS["Email addresses"])
    assert [m.text for m in emails] == ["jane.doe@example.com"]
    ssn = rd.find_regex(doc, rd.PATTERNS["US Social Security numbers"])
    assert ssn and ssn[0].text == "123-45-6789"
    words = rd.find_text(doc, "falcon")
    n = rd.mark(doc, [(m.page, r) for m in emails + ssn + words for r in m.rects])
    assert n == 3 and len(rd.pending(doc)) == 3
    assert rd.apply(doc) == 1
    text = doc.fitz[0].get_text()
    assert "jane.doe" not in text and "123-45-6789" not in text and "Falcon" not in text
    assert "Contact" in text and rd.pending(doc) == []
    rd.sanitize(doc, {"metadata": True})
    assert not (doc.fitz.metadata or {}).get("author")
