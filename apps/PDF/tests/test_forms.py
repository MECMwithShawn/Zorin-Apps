import pymupdf

from axentra.core import forms as fm
from axentra.core.document import PdfDocument


def test_create_fill_export_import_flatten(sample_pdf, tmp_path):
    doc = PdfDocument(sample_pdf)
    t = fm.create_field(doc, 0, pymupdf.Rect(72, 200, 300, 222), "text", tooltip="Your name", required=True)
    c = fm.create_field(doc, 0, pymupdf.Rect(72, 240, 90, 258), "checkbox")
    cb = fm.create_field(doc, 0, pymupdf.Rect(72, 270, 250, 290), "combo", choices=["Red", "Green", "Blue"])
    lb = fm.create_field(doc, 1, pymupdf.Rect(72, 300, 250, 360), "list", choices=["A", "B", "C"])
    sig = fm.create_field(doc, 1, pymupdf.Rect(72, 400, 250, 450), "signature")
    names = {f.name for f in fm.list_fields(doc)}
    assert {"Text1", "Check Box1", "Combo Box1", "List Box1", "Signature1"} <= names
    assert fm.validate_required(doc) == ["Text1"]
    fm.set_field_value(doc, 0, t, "Alice")
    fm.set_field_value(doc, 0, c, True)
    fm.set_field_value(doc, 0, cb, "Blue")
    vals = fm.export_values(doc)
    assert vals["Text1"] == "Alice" and vals["Check Box1"] is True and vals["Combo Box1"] == "Blue"
    assert fm.validate_required(doc) == []
    xfdf = fm.to_xfdf(doc)
    assert fm.parse_data(xfdf)["Text1"] == "Alice"
    js = fm.to_json(doc)
    fm.reset_form(doc)
    assert fm.export_values(doc)["Text1"] == "" and fm.export_values(doc)["Check Box1"] is False
    n = fm.import_values(doc, fm.parse_data(js))
    assert n >= 3 and fm.export_values(doc)["Text1"] == "Alice"
    fdf = "%FDF-1.2\n1 0 obj << /FDF << /Fields [ << /T (Text1) /V (Bob) >> ] >> >> endobj"
    fm.import_values(doc, fm.parse_data(fdf))
    assert fm.export_values(doc)["Text1"] == "Bob"
    fm.update_field(doc, 0, t, name="FullName", readonly=True, tooltip="Name")
    info = fm.field_at(doc, 0, t)
    assert info.name == "FullName" and info.readonly and info.tooltip == "Name"
    fm.delete_field(doc, 1, lb)
    assert "List Box1" not in {f.name for f in fm.list_fields(doc)}
    doc.save(tmp_path / "f.pdf")
    with pymupdf.open(tmp_path / "f.pdf") as check:
        assert check.is_form_pdf
    fm.flatten_forms(doc)
    assert fm.list_fields(doc) == []
    assert "Bob" in doc.fitz[0].get_text()


def test_radio_group(sample_pdf, tmp_path):
    doc = PdfDocument(sample_pdf)
    a = fm.create_field(doc, 0, pymupdf.Rect(72, 500, 90, 518), "radio", name="Choice", value=True)
    b = fm.create_field(doc, 0, pymupdf.Rect(110, 500, 128, 518), "radio", name="Choice")
    c = fm.create_field(doc, 0, pymupdf.Rect(150, 500, 168, 518), "radio", name="Other")

    def on_state(d, x):
        page = d.fitz[0]
        return page.load_widget(x).on_state()

    def on_xrefs(d):
        return {f.xref for f in fm.list_fields(d) if f.kind == "radio" and f.value not in ("Off", False, None, "")}

    assert on_xrefs(doc) == {a}
    fm.set_field_value(doc, 0, b, True)
    assert on_xrefs(doc) == {b}  # selecting one button clears the rest of its group
    fm.set_field_value(doc, 0, c, True)
    assert on_xrefs(doc) == {b, c}  # separate groups are independent

    radios = {f.xref: f for f in fm.list_fields(doc) if f.kind == "radio"}
    assert radios[a].name == radios[b].name == "Choice"
    states = {fm.field_at(doc, 0, x).value for x in (a, b)}
    assert fm.export_values(doc)["Choice"] in states
    assert len({on_state(doc, x) for x in (a, b)}) == 2

    # one AcroForm field per group, and it survives save/reload
    out = doc.save(tmp_path / "radio.pdf")
    re = PdfDocument(out)
    by_x = {round(f.rect.x0): f.xref for f in fm.list_fields(re) if f.kind == "radio"}  # save renumbers xrefs
    a, b, c = by_x[72], by_x[110], by_x[150]
    assert on_xrefs(re) == {b, c}
    assert sorted(fm.export_values(re)) == ["Choice", "Other"]
    assert fm.import_values(re, {"Choice": on_state(re, a)}) == 2
    assert on_xrefs(re) == {a, c}

    fm.update_field(re, 0, b, name="Renamed")  # renaming a button renames its group
    assert {f.name for f in fm.list_fields(re) if f.xref in (a, b)} == {"Renamed"}


def test_radio_group_flags_and_required_belong_to_the_group(sample_pdf, tmp_path):
    """B09: required/read-only are properties of the radio group; any selected button satisfies it."""
    doc = PdfDocument(sample_pdf)
    a = fm.create_field(doc, 0, pymupdf.Rect(72, 500, 90, 518), "radio", name="R", required=True, readonly=True)
    b = fm.create_field(doc, 0, pymupdf.Rect(110, 500, 128, 518), "radio", name="R")
    assert all(fm.field_at(doc, 0, x).required and fm.field_at(doc, 0, x).readonly for x in (a, b))
    fm.update_field(doc, 0, b, readonly=False)
    assert not fm.field_at(doc, 0, a).readonly and fm.field_at(doc, 0, a).required
    assert doc.fitz.xref_get_key(a, "Ff")[0] == "null" and doc.fitz.xref_get_key(b, "Ff")[0] == "null"
    assert fm.validate_required(doc) == ["R"]
    fm.set_field_value(doc, 0, b, True)
    assert fm.validate_required(doc) == []
    re = PdfDocument(doc.save(tmp_path / "r.pdf"))
    radios = [f for f in fm.list_fields(re) if f.kind == "radio"]
    assert len(radios) == 2 and all(f.required and not f.readonly for f in radios)
    assert fm.validate_required(re) == []
