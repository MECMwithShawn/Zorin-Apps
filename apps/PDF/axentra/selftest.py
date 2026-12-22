"""Headless self-test of the core features. Used to verify packaged builds:

    axentra --self-test
"""

from __future__ import annotations

import sys
import tempfile
import traceback
from pathlib import Path


def run() -> int:
    import pymupdf

    from axentra.core import annotations as an
    from axentra.core import compare, convert, editing, forms, optimize, pages, redaction, signatures, stamping
    from axentra.core.document import PdfDocument

    results: list[tuple[str, bool, str]] = []

    def check(name, fn):
        try:
            fn()
            results.append((name, True, ""))
        except Exception as e:  # noqa: BLE001
            results.append((name, False, f"{e}\n{traceback.format_exc()}"))

    tmp = Path(tempfile.mkdtemp(prefix="axentra-selftest-"))
    src = pymupdf.open()
    for i in range(3):
        p = src.new_page()
        p.insert_text((72, 100), f"Self test page {i + 1} contact a@b.com", fontsize=12)
    src.save(tmp / "in.pdf")
    doc = PdfDocument(tmp / "in.pdf")

    check("render", lambda: doc.render(0, 1.0))
    check("organize", lambda: (pages.rotate_pages(doc, [0], 90), pages.duplicate_pages(doc, [1]), doc.undo()))
    check("annotate", lambda: an.add_text_markup(doc, 0, "highlight", doc.fitz[0].search_for("Self test")))
    check("edit text", lambda: editing.replace_text_block(doc, editing.text_blocks(doc, 1)[0], "Edited"))
    check("stamping", lambda: stamping.apply_header_footer(doc, stamping.HeaderFooter(texts={"bottom-center": "<<page>>"})))
    check("forms", lambda: forms.set_field_value(doc, 2, forms.create_field(doc, 2, pymupdf.Rect(72, 200, 200, 220), "text"), "x"))
    check("redaction", lambda: (redaction.mark(doc, [(m.page, r) for m in redaction.find_regex(doc, redaction.PATTERNS["Email addresses"]) for r in m.rects]), redaction.apply(doc)))
    check("save", lambda: doc.save(tmp / "out.pdf"))
    data = (tmp / "out.pdf").read_bytes() if (tmp / "out.pdf").exists() else doc.to_bytes()
    check("to docx", lambda: convert.to_docx(data, tmp / "o.docx"))
    check("to xlsx", lambda: convert.to_xlsx(data, tmp / "o.xlsx"))
    check("to pptx", lambda: convert.to_pptx(data, tmp / "o.pptx", dpi=40))
    check("to images", lambda: convert.to_images(data, tmp / "img", dpi=30))
    check("optimize", lambda: optimize.optimize(data, optimize.OptimizeOptions()))
    check("compare", lambda: compare.build_report(data, compare.compare_text(src.tobytes(), data), "a", "b"))

    def app_icon_files():  # the window icon's images travel with the package (and the PyInstaller build)
        from axentra.ui.icons import APP_ICON_SIZES, app_icon_file
        for size in APP_ICON_SIZES:
            assert app_icon_file(size).read_bytes()[1:4] == b"PNG", app_icon_file(size)
    check("app icon", app_icon_files)

    def sign():
        p12 = signatures.create_digital_id(tmp / "id.p12", name="Self Test", password="selftest")
        signed = signatures.sign_pdf(data, signatures.SignOptions(str(p12), "selftest", rect=pymupdf.Rect(72, 600, 272, 650)))
        st = signatures.validate_signatures(signed)
        assert st and st[0].intact and st[0].valid
    check("sign & validate", sign)

    from axentra.core import ocr
    from axentra.core.tools import find_tessdata
    if find_tessdata():
        def run_ocr():
            pg = pymupdf.open()
            p = pg.new_page()
            p.insert_text((72, 120), "Optical character recognition works", fontsize=22)
            scan = pymupdf.open()
            scan.new_page(width=p.rect.width, height=p.rect.height).insert_image(p.rect, pixmap=p.get_pixmap(dpi=200))
            out, n = ocr.ocr_pdf(scan.tobytes())
            text = pymupdf.open(stream=out, filetype="pdf")[0].get_text().lower()
            assert n == 1 and "recognition" in text, text
        check("ocr", run_ocr)
    else:
        print("(ocr skipped: no language data installed)")

    width = max(len(n) for n, _, _ in results)
    failed = 0
    for name, ok, err in results:
        print(f"{name:<{width}}  {'OK' if ok else 'FAILED'}")
        if not ok:
            failed += 1
            print("    " + err.replace("\n", "\n    "))
    print(f"\n{len(results) - failed}/{len(results)} checks passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(run())
