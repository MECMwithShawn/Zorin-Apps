"""Regenerate the screenshots in docs/screenshots.

    python docs/make_screenshots.py            # writes docs/screenshots/*.png (1440x900), dark theme
    python docs/make_screenshots.py --light    # the same in the light theme

Renders the real main window at the screen's own scaling (then downsamples to 1440x900), with throwaway
settings and a generated sample document, so the result doesn't depend on (or touch) the user's own
settings, recent files or PDFs.
"""

from __future__ import annotations

import os
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

import pymupdf  # noqa: E402
from PySide6.QtCore import QSettings, Qt  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402

OUT = ROOT / "docs" / "screenshots"
SIZE = (1440, 900)
APPEARANCE = "light" if "--light" in sys.argv else "dark"  # the published screenshots are dark
TABS = ("Home", "Convert", "Review", "Page Layout", "Forms", "Share", "Erase", "Protect", "Accessibility", "View", "Help")

DEMO = ROOT / "docs" / "sample" / "Axentra PDF Suite Demo.pdf"   # designed demo; all content is synthetic
COVER, CAPABILITIES, REVIEW, FORM, PRIVACY = range(5)                  # its pages


def sample_pdf(path: Path) -> Path:
    """The demo document, dressed for screenshots: bookmarks, review comments, a part-filled form and
    pending redaction marks over its synthetic personal data."""
    doc = pymupdf.open(DEMO)
    doc.set_metadata({"title": "Axentra PDF Suite - Product Demo", "author": "Axentra"})
    doc.set_toc([[1, "Cover", COVER + 1], [1, "Capabilities", CAPABILITIES + 1],
                 [1, "Release readiness review", REVIEW + 1], [2, "Verification checklist", REVIEW + 1],
                 [1, "Document approval form", FORM + 1], [1, "Distribution & privacy exercise", PRIVACY + 1]])
    page = doc[REVIEW]
    for phrase, color, who, text in (
            ("ACCESSIBILITY should be considered during every document review", (1, 0.86, 0.2), "Jordan Lee",
             "Reword this before the release review."),
            ("Executive assessment", (0.55, 0.88, 0.62), "Sam Ortiz", "Summary approved.")):
        quads = page.search_for(phrase, quads=True)
        if quads:
            a = page.add_highlight_annot(quads)
            a.set_colors(stroke=color)
            a.set_info(title=who, content=text)
            a.update()
    note = page.add_text_annot((540, 300), "Add the build number to the document control box.")
    note.set_info(title="Sam Ortiz")
    note.update()
    for w in doc[FORM].widgets() or []:
        if w.field_name == "reviewer":
            w.field_value = "Alex Morgan"
        elif w.field_name == "review_date":
            w.field_value = "2026-10-13"
        elif w.field_name == "check_0":
            w.field_value = w.on_state()
        else:
            continue
        w.update()
    page = doc[PRIVACY]
    for phrase in ("alex.morgan@example.org", "DEMO-REF-7284"):
        for r in page.search_for(phrase):
            page.add_redact_annot(r + (-2, -2, 2, 2), fill=(0, 0, 0))
    doc.save(path)
    return path


def main() -> None:
    from axentra.ui.main_window import MainWindow

    OUT.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="axentra-shots-"))
    # the sample's path shows in Recent; keep the user's name out of published images
    public = Path(os.environ["PUBLIC"]) / "Documents" if os.environ.get("PUBLIC") else Path("/tmp")
    sample_dir = public / "Axentra Samples"
    sample_dir.mkdir(parents=True, exist_ok=True)
    app = QApplication([])
    pdf = sample_pdf(sample_dir / "Axentra PDF Suite Demo.pdf")

    def window(appearance: str) -> MainWindow:
        st = QSettings(str(tmp / f"{appearance}.ini"), QSettings.Format.IniFormat)
        st.setValue("appearance", appearance)
        st.setValue("author", "Jordan Lee")
        w = MainWindow(st, data_root=tmp / appearance)
        w.resize(*SIZE)
        w.show()
        return w

    def settle() -> None:
        for _ in range(40):
            app.processEvents()

    def shot(w: MainWindow, name: str) -> None:
        settle()
        img = w.grab()
        if img.width() != SIZE[0]:  # rendered on a scaled display: downsample to the published size
            img = img.scaled(*SIZE, Qt.AspectRatioMode.IgnoreAspectRatio,
                             Qt.TransformationMode.SmoothTransformation)
        img.save(str(OUT / f"{name}.png"))
        print(f"{name}.png  {img.width()}x{img.height()}")

    w = window(APPEARANCE)
    shot(w, "start")
    w.open_path(pdf)
    settle()
    view = w.tabs.currentWidget().view
    # (page, points scrolled down from its top): each tab's screenshot shows what that tab works on
    scene = {"Home": (REVIEW, 0), "Convert": (COVER, 0), "Review": (REVIEW, 30), "Page Layout": (CAPABILITIES, 0),
             "Forms": (FORM, 300), "Share": (CAPABILITIES, 0), "Erase": (PRIVACY, 60), "Protect": (FORM, 420),
             "Accessibility": (REVIEW, 0), "View": (COVER, 0), "Help": (CAPABILITIES, 0)}
    for tab in TABS:
        w.ribbon.select_tab(tab)
        settle()
        view.go_to_page(*scene[tab])
        if tab == "Review":
            w.actions_["toggle_comments_pane"].trigger()
        elif tab == "Forms":
            if not w.actions_["highlight_fields"].isChecked():
                w.actions_["highlight_fields"].trigger()
        elif tab == "Page Layout":
            w.actions_["toggle_pages_pane"].trigger()
            for row in (1, 2):
                w.thumbs.item(row).setSelected(True)
        elif tab == "View":
            w.actions_["toggle_bookmarks_pane"].trigger()
        shot(w, "tab_" + tab.lower().replace(" ", "_"))
        if tab == "Page Layout":
            shot(w, "page_layout")
    w.ribbon.select_tab("Home")
    w.actions_["toggle_pages_pane"].trigger()
    view.go_to_page(REVIEW, 330)
    w.find_bar.set_view(view)
    w.find_bar.show_bar("accessibility")
    w.find_bar.find_next()
    shot(w, "home")
    w.find_bar.hide()
    w.show_backstage()
    shot(w, "backstage")
    w.hide_backstage()
    w.close()

    shutil.rmtree(sample_dir, ignore_errors=True)
    shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
