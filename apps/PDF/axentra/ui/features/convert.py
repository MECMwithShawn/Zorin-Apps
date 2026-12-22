"""Convert tab: create PDFs from files/clipboard, export to Office/images/text/HTML/PDF-A, OCR."""

from __future__ import annotations

from pathlib import Path

from PySide6.QtCore import QBuffer, QByteArray, QIODevice, QUrl
from PySide6.QtGui import QDesktopServices, QGuiApplication
from PySide6.QtWidgets import (
    QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout, QHBoxLayout, QLabel,
    QLineEdit, QMessageBox, QPushButton, QSpinBox, QWidget,
)

from axentra.core import convert as cv
from axentra.core import ocr
from axentra.core.document import CONVERTIBLE_SUFFIXES, Operation, PdfDocument
from axentra.core.tools import INSTALL_HINTS, ToolMissing, app_tessdata_dir, find_tessdata, ocr_languages
from axentra.ui.features import Feature
from axentra.ui.tasks import TaskCancelled, run_task
from axentra.ui.widgets import PageRangeEdit

FORMATS = {
    "word": ("Microsoft Word", ".docx", "Word documents (*.docx)"),
    "excel": ("Microsoft Excel", ".xlsx", "Excel workbooks (*.xlsx)"),
    "powerpoint": ("Microsoft PowerPoint", ".pptx", "PowerPoint presentations (*.pptx)"),
    "image": ("Images", "", ""),
    "text": ("Plain text", ".txt", "Text files (*.txt)"),
    "html": ("Web page", ".html", "HTML files (*.html)"),
}
CREATE_FILTER = ("All supported (*.doc *.docx *.odt *.rtf *.xls *.xlsx *.ods *.csv *.ppt *.pptx *.odp *.html *.htm "
                 + " ".join(f"*{s}" for s in sorted(CONVERTIBLE_SUFFIXES)) + ");;"
                 "Office documents (*.doc *.docx *.odt *.rtf *.xls *.xlsx *.ods *.ppt *.pptx *.odp);;"
                 "Images (*.png *.jpg *.jpeg *.tif *.tiff *.bmp *.gif);;All files (*)")


class ConvertDialog(QDialog):
    def __init__(self, kind: str, doc: PdfDocument, out_dir: Path, parent: QWidget | None = None):
        super().__init__(parent)
        label, ext, _ = FORMATS[kind]
        self.kind = kind
        self.setWindowTitle(f"Convert to {label}")
        f = QFormLayout(self)
        self.pages = PageRangeEdit(doc.page_count)
        f.addRow("Pages:", self.pages)
        stem = doc.path.stem if doc.path else Path(doc.display_name).stem
        self.out = QLineEdit(str(out_dir / f"{stem}{ext}") if ext else str(out_dir / f"{stem}_images"))
        row = QHBoxLayout()
        row.addWidget(self.out, 1)
        b = QPushButton("…")
        b.clicked.connect(self._browse)
        row.addWidget(b)
        f.addRow("Folder:" if kind == "image" else "Save as:", row)
        self.fmt = QComboBox()
        self.fmt.addItems(["PNG", "JPEG", "TIFF"])
        self.dpi = QSpinBox()
        self.dpi.setRange(36, 1200)
        self.dpi.setValue(150)
        self.dpi.setSuffix(" dpi")
        self.single_tiff = QCheckBox("Multi-page TIFF (one file)")
        self.one_sheet = QCheckBox("Put all tables on one worksheet")
        self.layout = QCheckBox("Keep page layout (spacing)")
        if kind == "image":
            f.addRow("Format:", self.fmt)
            f.addRow("Resolution:", self.dpi)
            f.addRow(self.single_tiff)
        elif kind == "powerpoint":
            f.addRow("Slide image quality:", self.dpi)
        elif kind == "excel":
            f.addRow(self.one_sheet)
        elif kind == "text":
            f.addRow(self.layout)
        self.open_after = QCheckBox("Open the result when done")
        self.open_after.setChecked(True)
        f.addRow(self.open_after)
        bb = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        bb.button(QDialogButtonBox.StandardButton.Ok).setText("Convert")
        bb.accepted.connect(self._ok)
        bb.rejected.connect(self.reject)
        f.addRow(bb)
        self.resize(520, 0)

    def _browse(self) -> None:
        if self.kind == "image":
            d = QFileDialog.getExistingDirectory(self, "Output Folder", self.out.text())
            if d:
                self.out.setText(d)
            return
        _, ext, flt = FORMATS[self.kind]
        p, _ = QFileDialog.getSaveFileName(self, "Save As", self.out.text(), flt)
        if p:
            self.out.setText(p if p.lower().endswith(ext) else p + ext)

    def _ok(self) -> None:
        try:
            self.selected = self.pages.pages()
        except ValueError as e:
            QMessageBox.warning(self, "Pages", str(e))
            return
        self.accept()


class OcrDialog(QDialog):
    def __init__(self, page_count: int, languages: list[str], parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("OCR - Make Searchable")
        f = QFormLayout(self)
        self.lang = QComboBox()
        for code in languages:
            self.lang.addItem(f"{ocr.COMMON_LANGUAGES.get(code, code)} ({code})", code)
        i = self.lang.findData("eng")
        if i >= 0:
            self.lang.setCurrentIndex(i)
        self.second = QComboBox()
        self.second.addItem("(none)", "")
        for code in languages:
            self.second.addItem(f"{ocr.COMMON_LANGUAGES.get(code, code)} ({code})", code)
        self.pages = PageRangeEdit(page_count)
        self.dpi = QSpinBox()
        self.dpi.setRange(150, 600)
        self.dpi.setValue(300)
        self.dpi.setSuffix(" dpi")
        self.skip = QCheckBox("Skip pages that already contain text")
        self.skip.setChecked(True)
        f.addRow("Language:", self.lang)
        f.addRow("Second language:", self.second)
        f.addRow("Pages:", self.pages)
        f.addRow("Resolution:", self.dpi)
        f.addRow(self.skip)
        f.addRow(QLabel("The page images are kept; an invisible, searchable text layer is added."))
        bb = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        bb.button(QDialogButtonBox.StandardButton.Ok).setText("Run OCR")
        bb.accepted.connect(self.accept)
        bb.rejected.connect(self.reject)
        f.addRow(bb)

    @property
    def language(self) -> str:
        return "+".join(x for x in (self.lang.currentData(), self.second.currentData()) if x)


class LanguageDownloadDialog(QDialog):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Download OCR Language Data")
        f = QFormLayout(self)
        f.addRow(QLabel("OCR needs a language data file (about 2–10 MB) from the Tesseract project\n"
                        f"(github.com/tesseract-ocr/tessdata_fast). It is saved to:\n{app_tessdata_dir()}"))
        self.lang = QComboBox()
        for code, name in ocr.COMMON_LANGUAGES.items():
            self.lang.addItem(f"{name} ({code})", code)
        f.addRow("Language:", self.lang)
        bb = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        bb.button(QDialogButtonBox.StandardButton.Ok).setText("Download")
        bb.accepted.connect(self.accept)
        bb.rejected.connect(self.reject)
        f.addRow(bb)


class PdfaDialog(QDialog):
    def __init__(self, default_out: Path, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Save as PDF/A")
        f = QFormLayout(self)
        self.level = QComboBox()
        self.level.addItem("PDF/A-2b (recommended)", 2)
        self.level.addItem("PDF/A-1b", 1)
        self.level.addItem("PDF/A-3b", 3)
        self.out = QLineEdit(str(default_out))
        f.addRow("Conformance:", self.level)
        f.addRow("Save as:", self.out)
        f.addRow(QLabel("Converted with Ghostscript. For guaranteed compliance, validate with veraPDF."))
        bb = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        bb.accepted.connect(self.accept)
        bb.rejected.connect(self.reject)
        f.addRow(bb)


class ConvertFeature(Feature):
    name = "Convert"
    doc_actions = ("to_word", "to_excel", "to_powerpoint", "to_image", "to_text", "to_html", "to_pdfa", "ocr")

    def create_actions(self) -> None:
        A = self.act
        A("create_from_file", "From File", "file-create", self.create_from_file,
          tip="Create a PDF from Office documents, images and more")
        A("create_from_clipboard", "From Clipboard", "clipboard", self.create_from_clipboard,
          tip="Create a PDF from the image or text on the clipboard")
        A("to_word", "To Word", "word", lambda: self.export("word"), tip="Convert to an editable Word document")
        A("to_excel", "To Excel", "excel", lambda: self.export("excel"), tip="Extract tables to Excel")
        A("to_powerpoint", "To PowerPoint", "powerpoint", lambda: self.export("powerpoint"))
        A("to_image", "To Image", "image", lambda: self.export("image"), tip="Save pages as PNG, JPEG or TIFF")
        A("to_text", "To Text", "text-file", lambda: self.export("text"))
        A("to_html", "To HTML", "html", lambda: self.export("html"))
        A("to_pdfa", "PDF/A", "pdfa", self.to_pdfa, tip="Save an archival PDF/A copy")
        A("ocr", "OCR", "ocr", self.run_ocr, tip="Recognise text in scanned pages")
        A("ocr_languages", "OCR Languages…", "language", self.download_language)

    # ------------------------------------------------------------------ create
    def create_from_file(self) -> None:
        paths, _ = QFileDialog.getOpenFileNames(self.win, "Create PDF From", str(self.win.last_dir()), CREATE_FILTER)
        for p in paths:
            if self.create_from_file_path(Path(p)) is None:
                break

    def create_from_file_path(self, path: Path):
        """Office documents go through LibreOffice; everything else opens directly."""
        if path.suffix.lower() not in cv.OFFICE_SUFFIXES:
            return self.win.open_path(path)
        try:
            data = run_task(self.win, f"Converting {path.name}", cv.office_to_pdf, path=path,
                            soffice=self.win.settings.value("tools/soffice", "") or None)
        except ToolMissing:
            QMessageBox.warning(self.win, "LibreOffice needed", INSTALL_HINTS["soffice"])
            return None
        except TaskCancelled:
            return None
        except Exception as e:  # noqa: BLE001
            self.error("Create PDF", e)
            return None
        doc = PdfDocument(data=data)
        doc.mark_modified()
        self.win.settings.setValue("last_dir", str(path.parent))
        return self.win.add_document(doc, title=path.stem + ".pdf")

    def create_from_clipboard(self) -> None:
        cb = QGuiApplication.clipboard()
        md = cb.mimeData()
        if md.hasImage():
            img = cb.image()
            buf = QByteArray()
            dev = QBuffer(buf)
            dev.open(QIODevice.OpenModeFlag.WriteOnly)
            img.save(dev, "PNG")
            import pymupdf
            with pymupdf.open(stream=bytes(buf), filetype="png") as src:
                data = src.convert_to_pdf()
        elif md.hasText() and md.text().strip():
            data = cv.text_to_pdf(md.text())
        else:
            QMessageBox.information(self.win, "From Clipboard", "The clipboard has no image or text.")
            return
        doc = PdfDocument(data=data)
        doc.untitled_name = "Clipboard.pdf"
        doc.mark_modified()
        self.win.add_document(doc)

    # ------------------------------------------------------------------ export
    def _source_bytes(self) -> bytes:
        """The PDF to export from. Every export converts content into an unprotected format."""
        doc = self.doc
        doc.require(Operation.COPY)
        if doc.path and not doc.modified and doc.path.suffix.lower() == ".pdf" and not doc.is_encrypted:
            return doc.path.read_bytes()
        return doc.to_bytes(1)

    def export(self, kind: str) -> None:
        doc = self.doc
        if not self.win.permitted(Operation.COPY, doc):
            return
        out_dir = doc.path.parent if doc.path else self.win.last_dir()
        dlg = ConvertDialog(kind, doc, out_dir, self.win)
        if not dlg.exec():
            return
        data = self._source_bytes()
        out = Path(dlg.out.text())
        pages = dlg.selected
        try:
            if kind == "word":
                result = run_task(self.win, "Converting to Word", cv.to_docx, data=data, out=out, pages=pages)
            elif kind == "excel":
                result = run_task(self.win, "Converting to Excel", cv.to_xlsx, data=data, out=out, pages=pages,
                                  one_sheet=dlg.one_sheet.isChecked())
            elif kind == "powerpoint":
                result = run_task(self.win, "Converting to PowerPoint", cv.to_pptx, data=data, out=out, pages=pages,
                                  dpi=dlg.dpi.value())
            elif kind == "image":
                files = run_task(self.win, "Exporting images", cv.to_images, data=data, out_dir=out,
                                 fmt=dlg.fmt.currentText().lower(), dpi=dlg.dpi.value(), pages=pages,
                                 stem=Path(doc.display_name).stem, single_tiff=dlg.single_tiff.isChecked())
                result = out
                self.flash(f"Saved {len(files)} image file(s) to {out}")
            elif kind == "text":
                result = cv.to_text(data, out, pages=pages, layout=dlg.layout.isChecked())
            else:
                result = cv.to_html(data, out, pages=pages, title=doc.display_name)
        except TaskCancelled:
            return
        if kind != "image":
            self.flash(f"Saved {Path(result).name}")
        if dlg.open_after.isChecked():
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(result)))

    def to_pdfa(self) -> None:
        doc = self.doc
        if not self.win.permitted(Operation.COPY, doc):
            return
        base = doc.path.with_name(f"{doc.path.stem}_PDFA.pdf") if doc.path else \
            self.win.last_dir() / f"{Path(doc.display_name).stem}_PDFA.pdf"
        dlg = PdfaDialog(base, self.win)
        if not dlg.exec():
            return
        try:
            out = run_task(self.win, "Creating PDF/A", cv.to_pdfa, data=self._source_bytes(), out=Path(dlg.out.text()),
                           gs=self.win.settings.value("tools/gs", "") or None, level=dlg.level.currentData())
        except ToolMissing:
            QMessageBox.warning(self.win, "Ghostscript needed", INSTALL_HINTS["gs"])
            return
        except TaskCancelled:
            return
        self.win.open_path(out)

    # ------------------------------------------------------------------ OCR
    def _tessdata(self) -> str | None:
        return find_tessdata(self.win.settings.value("tools/tessdata", "") or None)

    def download_language(self) -> bool:
        dlg = LanguageDownloadDialog(self.win)
        if not dlg.exec():
            return False
        code = dlg.lang.currentData()
        try:
            run_task(self.win, f"Downloading {code} language data", ocr.download_language, lang=code)
        except TaskCancelled:
            return False
        except Exception as e:  # noqa: BLE001
            self.error("Download failed", e)
            return False
        self.flash(f"Installed OCR language: {ocr.COMMON_LANGUAGES.get(code, code)}")
        return True

    def run_ocr(self) -> None:
        # Refuse before downloading language data or recognising pages: the result replaces the content.
        if not self.win.permitted(Operation.MODIFY, self.doc):
            return
        tess = self._tessdata()
        if not ocr_languages(tess):
            r = QMessageBox.question(self.win, "OCR",
                                     "OCR needs language data, which is not installed yet.\n\nDownload it now?")
            if r != QMessageBox.StandardButton.Yes or not self.download_language():
                return
            tess = self._tessdata()
        doc = self.doc
        dlg = OcrDialog(doc.page_count, ocr_languages(tess), self.win)
        if not dlg.exec():
            return
        try:
            data, n = run_task(self.win, "Recognising text", ocr.ocr_pdf, data=doc.to_bytes(0),
                               language=dlg.language, dpi=dlg.dpi.value(), tessdata=tess,
                               pages=dlg.pages.pages(), skip_text_pages=dlg.skip.isChecked())
        except (TaskCancelled, ocr.OcrCancelled):
            return
        except ToolMissing as e:
            QMessageBox.warning(self.win, "OCR", f"{INSTALL_HINTS['tessdata']}\n\n({e})")
            return
        if n == 0:
            QMessageBox.information(self.win, "OCR", "No pages needed OCR (they already contain text).")
            return
        doc.replace_content("OCR", data)
        self.flash(f"OCR added searchable text to {n} page(s)")
