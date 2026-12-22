"""Accessibility checker and quick fixes (Accessibility tab)."""

from __future__ import annotations

from dataclasses import dataclass

import pymupdf

from axentra.core.document import Operation, PdfDocument
from axentra.core.text import TEXT_FLAGS


@dataclass
class Check:
    name: str
    status: str          # pass | fail | warn
    detail: str
    fix: str | None = None   # id of an automatic fix


def _catalog_key(doc: pymupdf.Document, key: str) -> tuple[str, str]:
    return doc.xref_get_key(doc.pdf_catalog(), key)


def _is_tagged(d: pymupdf.Document) -> bool:
    mark = _catalog_key(d, "MarkInfo")
    struct = _catalog_key(d, "StructTreeRoot")
    return struct[0] != "null" and ("true" in mark[1] if mark[0] != "null" else False)


def _has_annots(d: pymupdf.Document, page: pymupdf.Page) -> bool:
    """Whether the page has any annotation, form widgets included (``page.first_annot`` skips widgets)."""
    t, v = d.xref_get_key(page.xref, "Annots")
    if t == "xref":
        t, v = "array", d.xref_object(int(v.split()[0]), compressed=True)
    return t == "array" and " R" in v


def _tab_order_for(tagged: bool) -> str:
    """/S (structure order) only means something in a tagged PDF; without tags, row order (/R) is the
    closest reading order a viewer can follow."""
    return "/S" if tagged else "/R"


def check(doc: PdfDocument) -> list[Check]:
    d = doc.fitz
    out: list[Check] = []

    tagged = _is_tagged(d)
    out.append(Check("Tagged PDF", "pass" if tagged else "fail",
                     "Document has a structure tree." if tagged else
                     "No tag structure — screen readers cannot determine reading order. Re-create the PDF "
                     "from a tagged source (e.g. Word with 'document structure tags' enabled)."))

    title = (d.metadata or {}).get("title", "").strip()
    out.append(Check("Document title", "pass" if title else "fail",
                     f"Title: {title}" if title else "The document has no title.", None if title else "title"))
    vp = _catalog_key(d, "ViewerPreferences")
    display_title = False
    if vp[0] == "xref":
        display_title = "true" in d.xref_get_key(int(vp[1].split()[0]), "DisplayDocTitle")[1]
    elif vp[0] == "dict":
        display_title = "/DisplayDocTitle true" in vp[1]
    out.append(Check("Title shown in window", "pass" if display_title else "warn",
                     "Viewers display the title." if display_title else
                     "Viewers will show the file name instead of the title.", None if display_title else "display_title"))

    lang = _catalog_key(d, "Lang")
    out.append(Check("Document language", "pass" if lang[0] != "null" else "fail",
                     f"Language: {lang[1].strip('()')}" if lang[0] != "null" else
                     "No primary language set — screen readers may mispronounce text.",
                     None if lang[0] != "null" else "language"))

    image_only = [i + 1 for i in range(d.page_count)
                  if not d[i].get_text(flags=TEXT_FLAGS).strip() and d[i].get_images()]
    out.append(Check("Text content", "fail" if image_only else "pass",
                     f"Image-only pages (need OCR): {_short(image_only)}" if image_only else
                     "All pages contain real text.", "ocr" if image_only else None))

    not_embedded = set()
    for i in range(min(d.page_count, 300)):
        for f in d.get_page_fonts(i):
            if f[1] in ("n/a", ""):
                not_embedded.add(f[3].split("+")[-1])
    out.append(Check("Fonts embedded", "warn" if not_embedded else "pass",
                     "Not embedded: " + ", ".join(sorted(not_embedded)[:8]) if not_embedded else
                     "All fonts are embedded."))

    acc = bool(doc.file_permissions & pymupdf.PDF_PERM_ACCESSIBILITY)   # the file's bits, not the live copy's
    out.append(Check("Security allows assistive technology", "pass" if acc else "fail",
                     "Content may be extracted for accessibility." if acc else
                     "Security settings block screen readers."))

    if d.page_count > 20:
        has_toc = bool(d.get_toc())
        out.append(Check("Bookmarks", "pass" if has_toc else "warn",
                         "Document has bookmarks." if has_toc else
                         "Long documents should have bookmarks for navigation."))

    no_tip = []
    for i in range(d.page_count):
        for w in d[i].widgets() or []:
            if not (w.field_label or "").strip():
                no_tip.append(w.field_name)
    if d.is_form_pdf:
        out.append(Check("Form field descriptions", "fail" if no_tip else "pass",
                         f"{len(no_tip)} field(s) have no tooltip: {', '.join(no_tip[:6])}" if no_tip else
                         "All form fields have descriptions."))

    missing_tabs = []
    wanted = _tab_order_for(tagged)
    for i in range(d.page_count):
        page = d[i]
        tabs = d.xref_get_key(page.xref, "Tabs")[1]
        if _has_annots(d, page) and tabs != wanted and not (tabs == "/S" and not tagged):
            missing_tabs.append(i + 1)
    if missing_tabs:
        order = "structure" if tagged else "row (left to right, top to bottom)"
        out.append(Check("Tab order", "warn", f"Pages without {order} tab order: {_short(missing_tabs)}",
                         "tab_order"))

    figures, no_alt = 0, 0
    if tagged:
        for x in range(1, d.xref_length()):
            try:
                if d.xref_get_key(x, "S") == ("name", "/Figure"):
                    figures += 1
                    if d.xref_get_key(x, "Alt")[0] == "null":
                        no_alt += 1
            except Exception:  # noqa: BLE001
                continue
        out.append(Check("Figures have alternate text", "fail" if no_alt else "pass",
                         f"{no_alt} of {figures} figure(s) lack alternate text." if no_alt else
                         f"{figures} figure(s), all with alternate text." if figures else "No tagged figures."))
    return out


def _short(pages: list[int]) -> str:
    s = ", ".join(map(str, pages[:12]))
    return s + (f" … (+{len(pages) - 12})" if len(pages) > 12 else "")


def set_title(doc: PdfDocument, title: str) -> None:
    doc.set_metadata({"title": title})


def set_language(doc: PdfDocument, lang: str) -> None:
    with doc.edit("Set document language") as d:
        d.xref_set_key(d.pdf_catalog(), "Lang", pymupdf.get_pdf_str(lang))


def set_display_title(doc: PdfDocument) -> None:
    with doc.edit("Show title in window") as d:
        cat = d.pdf_catalog()
        vp = d.xref_get_key(cat, "ViewerPreferences")
        if vp[0] == "xref":
            d.xref_set_key(int(vp[1].split()[0]), "DisplayDocTitle", "true")
        else:
            d.xref_set_key(cat, "ViewerPreferences/DisplayDocTitle", "true")


def set_tab_order(doc: PdfDocument) -> int:
    """Give every page with fields, links or comments a tab order: the document structure in a tagged PDF,
    else row order. Returns the number of pages changed (0: nothing to order, no undo step is added)."""
    d = doc.fitz
    wanted = _tab_order_for(_is_tagged(d))
    todo = [p.number for p in d if _has_annots(d, p) and d.xref_get_key(p.xref, "Tabs")[1] != wanted]
    if not todo:
        return 0
    with doc.edit("Set tab order", Operation.EDIT_FORMS) as d:
        for n in todo:
            d.xref_set_key(d[n].xref, "Tabs", wanted)
    return len(todo)
