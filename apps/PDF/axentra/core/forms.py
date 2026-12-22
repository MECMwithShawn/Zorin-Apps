"""Interactive forms (AcroForm): create fields, fill, import/export data, reset, flatten."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from xml.etree import ElementTree as ET

import pymupdf

from axentra.core.document import Operation, PdfDocument

FIELD_KINDS = {
    "text": pymupdf.PDF_WIDGET_TYPE_TEXT,
    "checkbox": pymupdf.PDF_WIDGET_TYPE_CHECKBOX,
    "radio": pymupdf.PDF_WIDGET_TYPE_RADIOBUTTON,
    "combo": pymupdf.PDF_WIDGET_TYPE_COMBOBOX,
    "list": pymupdf.PDF_WIDGET_TYPE_LISTBOX,
    "button": pymupdf.PDF_WIDGET_TYPE_BUTTON,
    "signature": pymupdf.PDF_WIDGET_TYPE_SIGNATURE,
}
KIND_NAMES = {v: k for k, v in FIELD_KINDS.items()}
RADIO_FLAGS = 32768 | 16384  # Radio | NoToggleToOff
GROUP_FLAGS = pymupdf.PDF_FIELD_IS_REQUIRED | pymupdf.PDF_FIELD_IS_READ_ONLY  # belong to a radio group's parent
NAME_PREFIX = {"text": "Text", "checkbox": "Check Box", "radio": "Radio", "combo": "Combo Box",
               "list": "List Box", "button": "Button", "signature": "Signature"}


@dataclass
class FieldInfo:
    page: int
    xref: int
    name: str
    kind: str
    value: object
    rect: pymupdf.Rect
    choices: list[str] = field(default_factory=list)
    tooltip: str = ""
    required: bool = False
    readonly: bool = False
    multiline: bool = False
    fontsize: float = 0
    on_state: str = ""
    is_signed: bool = False


def _info(page_no: int, w: pymupdf.Widget) -> FieldInfo:
    flags = w.field_flags or 0
    kind = KIND_NAMES.get(w.field_type, "text")
    if kind == "radio" and (parent := _radio_parent(w.parent.parent, w.xref)):
        flags = _ff(w.parent.parent, parent)   # a group's required/read-only flags live on its parent field
    on = ""
    if kind in ("checkbox", "radio"):
        try:
            on = w.on_state() or ""
        except Exception:  # noqa: BLE001
            on = ""
    return FieldInfo(
        page=page_no, xref=w.xref, name=w.field_name or "", kind=kind, value=w.field_value,
        rect=pymupdf.Rect(w.rect), choices=list(w.choice_values or []), tooltip=w.field_label or "",
        required=bool(flags & pymupdf.PDF_FIELD_IS_REQUIRED), readonly=bool(flags & pymupdf.PDF_FIELD_IS_READ_ONLY),
        multiline=bool(flags & pymupdf.PDF_TX_FIELD_IS_MULTILINE), fontsize=w.text_fontsize or 0, on_state=on,
        is_signed=bool(getattr(w, "is_signed", False)),
    )


def list_fields(doc: PdfDocument) -> list[FieldInfo]:
    out = []
    for pno in range(doc.page_count):
        for w in doc.fitz[pno].widgets() or []:
            out.append(_info(pno, w))
    return out


def field_at(doc: PdfDocument, page_no: int, xref: int) -> FieldInfo:
    page = doc.fitz[page_no]
    return _info(page_no, page.load_widget(xref))


def unique_name(doc: PdfDocument, kind: str) -> str:
    names = {f.name for f in list_fields(doc)}
    n = 1
    while f"{NAME_PREFIX[kind]}{n}" in names:
        n += 1
    return f"{NAME_PREFIX[kind]}{n}"


def create_field(doc: PdfDocument, page_no: int, rect: pymupdf.Rect, kind: str, *, name: str | None = None,
                 choices: list[str] | None = None, value: object = None, tooltip: str = "",
                 required: bool = False, readonly: bool = False, multiline: bool = False,
                 fontsize: float = 0, caption: str = "") -> int:
    name = name or unique_name(doc, kind)
    with doc.edit(f"Add {NAME_PREFIX[kind].lower()} field", Operation.EDIT_FORMS) as d:
        page = d[page_no]
        w = pymupdf.Widget()
        w.field_type = FIELD_KINDS[kind]
        w.field_name = name
        w.rect = pymupdf.Rect(rect)
        w.field_label = tooltip or None
        w.text_fontsize = fontsize
        w.border_color = (0.4, 0.45, 0.5)
        w.border_width = 1
        flags = 0
        if required:
            flags |= pymupdf.PDF_FIELD_IS_REQUIRED
        if readonly:
            flags |= pymupdf.PDF_FIELD_IS_READ_ONLY
        if multiline and kind == "text":
            flags |= pymupdf.PDF_TX_FIELD_IS_MULTILINE
        w.field_flags = flags
        if kind in ("combo", "list"):
            w.choice_values = choices or ["Option 1", "Option 2"]
            w.field_value = value if value is not None else w.choice_values[0]
        elif kind == "checkbox":
            w.field_value = bool(value)
        elif kind == "radio":
            w.field_value = False  # set after joining the group; PyMuPDF can't select an unattached radio
        elif kind == "button":
            w.button_caption = caption or name
        elif kind == "text":
            w.field_value = "" if value is None else str(value)
        annot = page.add_widget(w)
        if kind == "radio":
            _join_radio_group(d, annot.xref, name, flags & GROUP_FLAGS)
            if value:
                _set_radio(d, annot.xref, True)
        return annot.xref


def _ff(d: pymupdf.Document, xref: int) -> int:
    t, v = d.xref_get_key(xref, "Ff")
    return int(v) if t == "int" else 0


def _radio_parent(d: pymupdf.Document, xref: int) -> int:
    t, v = d.xref_get_key(xref, "Parent")
    return int(v.split()[0]) if t == "xref" else 0


def _kids(d: pymupdf.Document, parent: int) -> list[int]:
    t, v = d.xref_get_key(parent, "Kids")
    return [int(x) for x in v.strip("[]").split()[::3]] if t == "array" else []


def _set_fields(d: pymupdf.Document, drop: set[int], add: list[int]) -> None:
    cat = d.pdf_catalog()
    t, v = d.xref_get_key(cat, "AcroForm/Fields")
    fields = [int(x) for x in v.strip("[]").split()[::3]] if t == "array" else []
    fields = [f for f in fields if f not in drop] + [a for a in add if a not in fields]
    d.xref_set_key(cat, "AcroForm/Fields", "[" + " ".join(f"{f} 0 R" for f in fields) + "]")


def _join_radio_group(d: pymupdf.Document, xref: int, name: str, flags: int = 0) -> None:
    """PyMuPDF writes every radio button as its own field with on-state /Yes, so buttons sharing a name never
    act as a group. Rebuild them as one parent field whose kid widgets each have a distinct on-state. Required
    and read-only (``flags``, and those of joining standalone buttons) are properties of the group, so they
    go on the parent."""
    parent = 0
    loose: list[int] = []  # same-named standalone radios (e.g. made by older versions)
    for page in d:
        for w in page.widgets() or []:
            if w.xref == xref or w.field_type != FIELD_KINDS["radio"] or w.field_name != name:
                continue
            parent = parent or _radio_parent(d, w.xref)
            if not _radio_parent(d, w.xref):
                loose.append(w.xref)
    for k in loose:
        flags |= _ff(d, k) & GROUP_FLAGS
    new_parent = not parent
    if new_parent:
        parent = d.get_new_xref()
        d.update_object(parent, f"<</FT/Btn/Ff {RADIO_FLAGS}/T{pymupdf.get_pdf_str(name)}/V/Off/Kids[]>>")
    if flags:
        d.xref_set_key(parent, "Ff", str(_ff(d, parent) | flags))
    kids = _kids(d, parent)
    for k in loose + [xref]:
        on = next(n for n in (f"Choice{i}" for i in range(len(kids) + 1, 10_000))
                  if all(_on_state(d, x) != n for x in kids))
        if d.xref_get_key(k, "AS")[1] != "/Off" and d.xref_get_key(parent, "V")[1] == "/Off":
            d.xref_set_key(parent, "V", f"/{on}")
            d.xref_set_key(k, "AS", f"/{on}")
        else:
            d.xref_set_key(k, "AS", "/Off")
        for ap in ("AP/N", "AP/D"):
            t, v = d.xref_get_key(k, ap)
            if t == "dict":
                d.xref_set_key(k, ap, v.replace("/Yes ", f"/{on} ", 1))
        for key in ("T", "FT", "Ff", "V"):
            d.xref_set_key(k, key, "null")
        d.xref_set_key(k, "Parent", f"{parent} 0 R")
        kids.append(k)
    d.xref_set_key(parent, "Kids", "[" + " ".join(f"{k} 0 R" for k in kids) + "]")
    _set_fields(d, set(loose) | {xref}, [parent] if new_parent else [])


def _set_radio(d: pymupdf.Document, xref: int, selected: bool) -> None:
    """Select or clear one radio button by writing /AS and the group's /V directly (PyMuPDF's Widget.update
    writes /V as a string and can restore a sibling's stale /AS)."""
    state = _on_state(d, xref)
    parent = _radio_parent(d, xref)
    if not parent:  # standalone button
        d.xref_set_key(xref, "AS", f"/{state}" if selected else "/Off")
        d.xref_set_key(xref, "V", f"/{state}" if selected else "/Off")
        return
    if selected:
        for k in _kids(d, parent):
            d.xref_set_key(k, "AS", f"/{state}" if k == xref else "/Off")
        d.xref_set_key(parent, "V", f"/{state}")
    elif d.xref_get_key(xref, "AS")[1] != "/Off":
        d.xref_set_key(xref, "AS", "/Off")
        d.xref_set_key(parent, "V", "/Off")


def _on_state(d: pymupdf.Document, xref: int) -> str:
    t, v = d.xref_get_key(xref, "AP/N")
    names = [n.split()[0] for n in v.strip("<>").split("/")[1:] if n.strip()] if t == "dict" else []
    return next((n for n in names if n != "Off"), "")


def set_field_value(doc: PdfDocument, page_no: int, xref: int, value: object) -> None:
    with doc.edit("Fill form", Operation.FILL_FORMS) as d:
        page = d[page_no]
        w = page.load_widget(xref)
        _apply_value(page, w, value)


def _apply_value(page: pymupdf.Page, w: pymupdf.Widget, value: object) -> None:
    kind = KIND_NAMES.get(w.field_type)
    if kind == "checkbox":
        on = bool(value) if not isinstance(value, str) else value not in ("", "Off", "false", "False", "0")
        w.field_value = w.on_state() if on else "Off"
    elif kind == "radio":
        _set_radio(page.parent, w.xref, value is True or (isinstance(value, str) and value not in ("", "Off")
                                                          and value == _on_state(page.parent, w.xref)))
        return
    elif kind == "list" and isinstance(value, (list, tuple)):
        if not value:
            _clear_value(page, w)
            return
        w.field_value = list(value)
    else:
        text = "" if value is None else str(value)
        if not text:
            _clear_value(page, w)
            return
        w.field_value = text
    w.update()


def _clear_value(page: pymupdf.Page, w: pymupdf.Widget) -> None:
    """PyMuPDF ignores empty assignments, so blank the /V entry directly and refresh."""
    page.parent.xref_set_key(w.xref, "V", "()")
    page.load_widget(w.xref).update()


def update_field(doc: PdfDocument, page_no: int, xref: int, *, name: str | None = None,
                 tooltip: str | None = None, choices: list[str] | None = None, required: bool | None = None,
                 readonly: bool | None = None, multiline: bool | None = None, fontsize: float | None = None,
                 rect: pymupdf.Rect | None = None) -> None:
    with doc.edit("Edit field properties", Operation.EDIT_FORMS) as d:
        page = d[page_no]
        w = page.load_widget(xref)
        parent = _radio_parent(d, xref) if w.field_type == FIELD_KINDS["radio"] else 0
        if name and parent:  # renaming one button renames its whole group
            d.xref_set_key(parent, "T", pymupdf.get_pdf_str(name))
            w = page.load_widget(xref)
        elif name:
            w.field_name = name
        if tooltip is not None:
            w.field_label = tooltip
        if choices is not None and w.field_type in (FIELD_KINDS["combo"], FIELD_KINDS["list"]):
            w.choice_values = choices
        flags = _ff(d, parent) if parent else w.field_flags or 0
        for on, bit in ((required, pymupdf.PDF_FIELD_IS_REQUIRED), (readonly, pymupdf.PDF_FIELD_IS_READ_ONLY),
                        (multiline, pymupdf.PDF_TX_FIELD_IS_MULTILINE)):
            if on is not None:
                flags = flags | bit if on else flags & ~bit
        if parent:
            d.xref_set_key(parent, "Ff", str(flags))
        else:
            w.field_flags = flags
        if fontsize is not None:
            w.text_fontsize = fontsize
        if rect is not None:
            w.rect = pymupdf.Rect(rect)
        # Widget.update turns a radio button on (writing /V as a string): keep the group's selection as it was
        radios = _kids(d, parent) if parent else [xref] if w.field_type == FIELD_KINDS["radio"] else []
        states = {k: d.xref_get_key(k, "AS")[1] for k in radios}
        value = d.xref_get_key(parent or xref, "V")[1]
        w.update()
        for k, state in states.items():
            d.xref_set_key(k, "AS", state)
        if radios:
            d.xref_set_key(parent or xref, "V", value if value != "null" else "/Off")
        if parent:  # it also writes field keys onto the kid; they belong to the parent
            for key in ("Ff", "T", "FT", "V"):
                if d.xref_get_key(xref, key)[0] != "null":
                    d.xref_set_key(xref, key, "null")


def delete_field(doc: PdfDocument, page_no: int, xref: int) -> None:
    with doc.edit("Delete field", Operation.EDIT_FORMS) as d:
        page = d[page_no]
        page.delete_widget(page.load_widget(xref))


def reset_form(doc: PdfDocument) -> None:
    with doc.edit("Reset form", Operation.FILL_FORMS) as d:
        for page in d:
            for w in page.widgets() or []:
                kind = KIND_NAMES.get(w.field_type)
                if kind == "radio":
                    _set_radio(d, w.xref, False)
                elif kind == "checkbox":
                    w.field_value = "Off"
                    w.update()
                elif kind in ("combo", "list", "text"):
                    _clear_value(page, w)


def flatten_forms(doc: PdfDocument) -> None:
    with doc.edit("Flatten form fields") as d:
        d.bake(annots=False, widgets=True)


# ---------------------------------------------------------------------------- data exchange
def export_values(doc: PdfDocument) -> dict[str, object]:
    out: dict[str, object] = {}
    for f in list_fields(doc):
        if f.kind in ("button", "signature") or not f.name:
            continue
        if f.kind == "radio":
            if f.value not in (None, "", "Off", False):
                out[f.name] = f.on_state or f.value
            else:
                out.setdefault(f.name, "Off")
        elif f.kind == "checkbox":
            out[f.name] = f.value not in (None, "", "Off", False)
        else:
            out[f.name] = f.value
    return out


def to_json(doc: PdfDocument) -> str:
    return json.dumps(export_values(doc), indent=2, ensure_ascii=False)


def to_xfdf(doc: PdfDocument) -> str:
    root = ET.Element("xfdf", {"xmlns": "http://ns.adobe.com/xfdf/", "xml:space": "preserve"})
    fields_el = ET.SubElement(root, "fields")
    for name, value in export_values(doc).items():
        f = ET.SubElement(fields_el, "field", {"name": name})
        values = value if isinstance(value, list) else [value]
        for v in values:
            ET.SubElement(f, "value").text = ("Yes" if v is True else "Off" if v is False else str(v or ""))
    if doc.path:
        ET.SubElement(root, "f", {"href": doc.path.name})
    return '<?xml version="1.0" encoding="UTF-8"?>\n' + ET.tostring(root, encoding="unicode")


def parse_data(text: str) -> dict[str, object]:
    """Parse JSON, XFDF or (simple) FDF form data into name -> value."""
    t = text.lstrip()
    if t.startswith("{"):
        return json.loads(t)
    if t.startswith("<"):
        root = ET.fromstring(t)
        out: dict[str, object] = {}

        def walk(el, prefix=""):
            for f in el:
                if f.tag.split("}")[-1] != "field":
                    continue
                name = prefix + f.get("name", "")
                vals = [v.text or "" for v in f if v.tag.split("}")[-1] == "value"]
                if vals:
                    out[name] = vals[0] if len(vals) == 1 else vals
                walk(f, name + ".")
        for fields_el in root.iter():
            if fields_el.tag.split("}")[-1] == "fields":
                walk(fields_el)
        return out
    if t.startswith("%FDF"):
        out = {}
        for m in re.finditer(r"/T\s*\((.*?)(?<!\\)\)\s*/V\s*(?:\((.*?)(?<!\\)\)|/(\w+))", t, re.S):
            out[m.group(1)] = m.group(2) if m.group(2) is not None else m.group(3)
        return out
    raise ValueError("Unrecognised form data (expected JSON, XFDF or FDF)")


def import_values(doc: PdfDocument, values: dict[str, object]) -> int:
    """Fill fields by name; returns how many widgets were updated."""
    count = 0
    with doc.edit("Import form data", Operation.FILL_FORMS) as d:
        for page in d:
            for w in page.widgets() or []:
                if w.field_name not in values:
                    continue
                kind = KIND_NAMES.get(w.field_type)
                if kind in ("button", "signature"):
                    continue
                v = values[w.field_name]
                if kind == "checkbox" and isinstance(v, str):
                    v = v not in ("", "Off", "false", "False", "0")
                if kind == "radio":
                    v = (v == w.on_state()) or v is True
                _apply_value(page, w, v)
                count += 1
    return count


def validate_required(doc: PdfDocument) -> list[str]:
    """Names of required fields that are still empty. A field is judged as a whole: a radio group (or any
    field with several widgets) is filled when any of its widgets has a value."""
    required: dict[str, bool] = {}       # name -> filled
    for f in list_fields(doc):
        filled = f.value not in (None, "", "Off", False, [])
        if f.required or f.name in required:
            required[f.name] = required.get(f.name, False) or filled
    return [name for name, filled in required.items() if not filled]
