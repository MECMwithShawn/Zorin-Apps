"""Protect tab: password security, redaction, sanitize, QuickSign and digital signatures."""

from __future__ import annotations

from pathlib import Path

import pymupdf
from PySide6.QtCore import QPointF, QRectF, QSize, Qt
from PySide6.QtGui import QColor, QFont, QFontDatabase, QIcon, QImage, QPainter, QPainterPath, QPen, QPixmap
from PySide6.QtWidgets import (
    QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout, QHBoxLayout, QLabel,
    QLineEdit, QListWidget, QListWidgetItem, QMessageBox, QPushButton, QTabWidget, QToolBar, QTreeWidget,
    QTreeWidgetItem, QVBoxLayout, QWidget,
)

from axentra.core import redaction as rd
from axentra.core import signatures as sg
from axentra.core.document import ALL_PERMISSIONS, Operation, SecuritySettings
from axentra.ui.features import Feature
from axentra.ui.icons import icon
from axentra.ui.interactions import RectInteraction, TextMarkupInteraction
from axentra.ui.tasks import TaskCancelled, run_task

PERMISSIONS = [
    ("Printing", pymupdf.PDF_PERM_PRINT), ("High-quality printing", pymupdf.PDF_PERM_PRINT_HQ),
    ("Changing the document", pymupdf.PDF_PERM_MODIFY), ("Copying text and images", pymupdf.PDF_PERM_COPY),
    ("Commenting", pymupdf.PDF_PERM_ANNOTATE), ("Filling in forms", pymupdf.PDF_PERM_FORM),
    ("Accessibility (screen readers)", pymupdf.PDF_PERM_ACCESSIBILITY),
    ("Inserting, deleting and rotating pages", pymupdf.PDF_PERM_ASSEMBLE),
]
METHODS = [("AES 256-bit (recommended)", pymupdf.PDF_ENCRYPT_AES_256),
           ("AES 128-bit", pymupdf.PDF_ENCRYPT_AES_128), ("RC4 128-bit (legacy)", pymupdf.PDF_ENCRYPT_RC4_128)]
TIMESTAMP_SERVERS = ["", "http://timestamp.digicert.com", "http://timestamp.sectigo.com", "https://freetsa.org/tsr"]


def _ok_cancel(dlg: QDialog, ok_text: str = "OK") -> QDialogButtonBox:
    b = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
    b.button(QDialogButtonBox.StandardButton.Ok).setText(ok_text)
    b.accepted.connect(dlg.accept)
    b.rejected.connect(dlg.reject)
    return b


# ============================================================================ security
class SecurityDialog(QDialog):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Password Security")
        f = QFormLayout(self)
        self.require_open = QCheckBox("Require a password to open the document")
        self.open_pw = QLineEdit()
        self.open_pw2 = QLineEdit()
        for e in (self.open_pw, self.open_pw2):
            e.setEchoMode(QLineEdit.EchoMode.Password)
            e.setEnabled(False)
        self.require_open.toggled.connect(lambda on: (self.open_pw.setEnabled(on), self.open_pw2.setEnabled(on)))
        f.addRow(self.require_open)
        f.addRow("Open password:", self.open_pw)
        f.addRow("Confirm:", self.open_pw2)
        self.restrict = QCheckBox("Restrict editing and printing")
        self.perm_pw = QLineEdit()
        self.perm_pw.setEchoMode(QLineEdit.EchoMode.Password)
        self.perm_pw.setEnabled(False)
        self.perm_boxes = []
        f.addRow(self.restrict)
        f.addRow("Permissions password:", self.perm_pw)
        for label, bit in PERMISSIONS:
            cb = QCheckBox(label)
            cb.setChecked(bit in (pymupdf.PDF_PERM_PRINT, pymupdf.PDF_PERM_PRINT_HQ, pymupdf.PDF_PERM_ACCESSIBILITY))
            cb.setEnabled(False)
            cb.setProperty("bit", bit)
            self.perm_boxes.append(cb)
            f.addRow("", cb)

        def toggle(on: bool) -> None:
            self.perm_pw.setEnabled(on)
            for cb in self.perm_boxes:
                cb.setEnabled(on)
        self.restrict.toggled.connect(toggle)
        self.method = QComboBox()
        for label, m in METHODS:
            self.method.addItem(label, m)
        f.addRow("Encryption:", self.method)
        note = QLabel("Security is applied when you save the document.")
        note.setStyleSheet("color:#64748B")
        f.addRow(note)
        self.error = QLabel("")
        self.error.setStyleSheet("color:#B91C1C")
        f.addRow(self.error)
        b = _ok_cancel(self, "Apply")
        b.accepted.disconnect()
        b.accepted.connect(self._validate)
        f.addRow(b)

    def _validate(self) -> None:
        if not self.require_open.isChecked() and not self.restrict.isChecked():
            self.error.setText("Choose an open password and/or editing restrictions.")
            return
        if self.require_open.isChecked():
            if not self.open_pw.text():
                self.error.setText("Enter an open password.")
                return
            if self.open_pw.text() != self.open_pw2.text():
                self.error.setText("The open passwords do not match.")
                return
        if self.restrict.isChecked() and not self.perm_pw.text():
            self.error.setText("Enter a permissions password.")
            return
        if self.restrict.isChecked() and self.perm_pw.text() == self.open_pw.text():
            self.error.setText("The permissions password must differ from the open password.")
            return
        self.accept()

    def settings(self) -> SecuritySettings:
        perms = ALL_PERMISSIONS
        if self.restrict.isChecked():
            perms = 0
            for cb in self.perm_boxes:
                if cb.isChecked():
                    perms |= cb.property("bit")
        return SecuritySettings(method=self.method.currentData(),
                                user_password=self.open_pw.text() if self.require_open.isChecked() else "",
                                owner_password=self.perm_pw.text() if self.restrict.isChecked() else "",
                                permissions=perms)


# ============================================================================ redaction dialogs
class SearchRedactDialog(QDialog):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Search & Redact")
        f = QFormLayout(self)
        self.text = QLineEdit()
        self.text.setPlaceholderText("Words or phrases, separated by ;")
        f.addRow("Find:", self.text)
        self.case = QCheckBox("Match case")
        self.whole = QCheckBox("Whole words")
        self.regex = QCheckBox("Treat as regular expression")
        f.addRow(self.case)
        f.addRow(self.whole)
        f.addRow(self.regex)
        f.addRow(QLabel("<b>Also find patterns:</b>"))
        self.patterns = {}
        for name in rd.PATTERNS:
            cb = QCheckBox(name)
            self.patterns[name] = cb
            f.addRow(cb)
        self.overlay = QLineEdit()
        self.overlay.setPlaceholderText("optional, e.g. REDACTED")
        f.addRow("Overlay text:", self.overlay)
        f.addRow(_ok_cancel(self, "Find && Mark"))


class SanitizeDialog(QDialog):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Remove Hidden Information")
        f = QFormLayout(self)
        f.addRow(QLabel("Remove the selected items from the document:"))
        self.boxes = {}
        for key, label in rd.SANITIZE_OPTIONS.items():
            cb = QCheckBox(label)
            cb.setChecked(key not in ("reset_fields", "remove_links"))
            self.boxes[key] = cb
            f.addRow(cb)
        f.addRow(_ok_cancel(self, "Remove"))

    def options(self) -> dict[str, bool]:
        return {k: cb.isChecked() for k, cb in self.boxes.items()}


# ============================================================================ QuickSign
class DrawCanvas(QWidget):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setMinimumSize(480, 170)
        self.strokes: list[list[QPointF]] = []
        self.setAttribute(Qt.WidgetAttribute.WA_StyledBackground, True)
        self.setStyleSheet("background: white; border: 1px solid #CBD5E1;")
        self.setCursor(Qt.CursorShape.CrossCursor)

    def mousePressEvent(self, e):
        self.strokes.append([e.position()])
        self.update()

    def mouseMoveEvent(self, e):
        if self.strokes:
            self.strokes[-1].append(e.position())
            self.update()

    def clear(self):
        self.strokes = []
        self.update()

    def _paint(self, p: QPainter, scale: float = 1.0) -> None:
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setPen(QPen(QColor(15, 30, 80), 2.6 * scale, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap,
                      Qt.PenJoinStyle.RoundJoin))
        for s in self.strokes:
            if len(s) == 1:
                p.drawPoint(s[0] * scale)
                continue
            path = QPainterPath(s[0] * scale)
            for pt in s[1:]:
                path.lineTo(pt * scale)
            p.drawPath(path)

    def paintEvent(self, e):
        super().paintEvent(e)
        p = QPainter(self)
        p.setPen(QPen(QColor("#CBD5E1"), 1, Qt.PenStyle.DashLine))
        p.drawLine(20, self.height() - 40, self.width() - 20, self.height() - 40)
        self._paint(p)
        p.end()

    def image(self) -> QImage | None:
        if not self.strokes:
            return None
        img = QImage(self.width() * 3, self.height() * 3, QImage.Format.Format_ARGB32)
        img.fill(Qt.GlobalColor.transparent)
        p = QPainter(img)
        self._paint(p, 3.0)
        p.end()
        return _trim(img)


def _trim(img: QImage) -> QImage:
    """Crop transparent margins."""
    w, h = img.width(), img.height()
    xs, ys = [], []
    for y in range(0, h, 2):
        for x in range(0, w, 2):
            if img.pixelColor(x, y).alpha() > 10:
                xs.append(x)
                ys.append(y)
    if not xs:
        return img
    pad = 8
    return img.copy(max(min(xs) - pad, 0), max(min(ys) - pad, 0),
                    min(max(xs) - min(xs) + 2 * pad, w), min(max(ys) - min(ys) + 2 * pad, h))


class CreateSignatureDialog(QDialog):
    SCRIPT_FONTS = ["Brush Script MT", "Segoe Script", "Lucida Handwriting", "URW Chancery L", "Z003",
                    "Comic Sans MS", "DejaVu Serif"]

    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Create Signature")
        v = QVBoxLayout(self)
        self.tabs = QTabWidget()
        # draw
        draw = QWidget()
        dv = QVBoxLayout(draw)
        self.canvas = DrawCanvas()
        dv.addWidget(self.canvas)
        clear = QPushButton("Clear")
        clear.clicked.connect(self.canvas.clear)
        dv.addWidget(clear, 0, Qt.AlignmentFlag.AlignRight)
        self.tabs.addTab(draw, "Draw")
        # type
        typ = QWidget()
        tf = QFormLayout(typ)
        self.name = QLineEdit()
        self.font = QComboBox()
        families = set(QFontDatabase.families())
        for fam in self.SCRIPT_FONTS:
            if fam in families:
                self.font.addItem(fam)
        if self.font.count() == 0:
            self.font.addItem(QFont().family())
        self.preview = QLabel()
        self.preview.setMinimumHeight(80)
        self.name.textChanged.connect(self._preview)
        self.font.currentIndexChanged.connect(self._preview)
        tf.addRow("Name:", self.name)
        tf.addRow("Style:", self.font)
        tf.addRow(self.preview)
        self.tabs.addTab(typ, "Type")
        # image
        imgw = QWidget()
        iv = QFormLayout(imgw)
        row = QHBoxLayout()
        self.image_path = QLineEdit()
        browse = QPushButton("Browse…")
        browse.clicked.connect(self._browse)
        row.addWidget(self.image_path, 1)
        row.addWidget(browse)
        iv.addRow("Image:", row)
        self.knockout = QCheckBox("Make white background transparent")
        self.knockout.setChecked(True)
        iv.addRow(self.knockout)
        self.tabs.addTab(imgw, "Image")
        v.addWidget(self.tabs)
        v.addWidget(_ok_cancel(self, "Save Signature"))

    def _browse(self):
        p, _ = QFileDialog.getOpenFileName(self, "Signature Image", str(Path.home()),
                                           "Images (*.png *.jpg *.jpeg *.bmp)")
        if p:
            self.image_path.setText(p)

    def _typed(self) -> QImage | None:
        text = self.name.text().strip()
        if not text:
            return None
        f = QFont(self.font.currentText(), 64)
        f.setItalic(self.font.currentText() in ("DejaVu Serif",))
        from PySide6.QtGui import QFontMetrics
        fm_ = QFontMetrics(f)
        w, h = fm_.horizontalAdvance(text) + 40, fm_.height() + 30
        img = QImage(w, h, QImage.Format.Format_ARGB32)
        img.fill(Qt.GlobalColor.transparent)
        p = QPainter(img)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setFont(f)
        p.setPen(QColor(15, 30, 80))
        p.drawText(QRectF(0, 0, w, h), Qt.AlignmentFlag.AlignCenter, text)
        p.end()
        return _trim(img)

    def _preview(self):
        img = self._typed()
        self.preview.setPixmap(QPixmap.fromImage(img).scaledToHeight(70, Qt.TransformationMode.SmoothTransformation)
                               if img else QPixmap())

    def image(self) -> QImage | None:
        i = self.tabs.currentIndex()
        if i == 0:
            return self.canvas.image()
        if i == 1:
            return self._typed()
        path = self.image_path.text()
        if not path or not Path(path).is_file():
            return None
        img = QImage(path).convertToFormat(QImage.Format.Format_ARGB32)
        if self.knockout.isChecked():
            for y in range(img.height()):
                for x in range(img.width()):
                    c = img.pixelColor(x, y)
                    if c.red() > 235 and c.green() > 235 and c.blue() > 235:
                        img.setPixelColor(x, y, QColor(0, 0, 0, 0))
        return _trim(img)


class SignaturePicker(QDialog):
    def __init__(self, folder: Path, parent: QWidget | None = None):
        super().__init__(parent)
        self.folder = folder
        self.setWindowTitle("QuickSign")
        v = QVBoxLayout(self)
        v.addWidget(QLabel("Choose a signature, then click on the page to place it."))
        self.list = QListWidget()
        self.list.setIconSize(QSize(220, 70))
        self.list.itemDoubleClicked.connect(lambda _: self.accept())
        v.addWidget(self.list)
        row = QHBoxLayout()
        new = QPushButton(icon("quicksign"), "New Signature…")
        new.clicked.connect(self._new)
        delete = QPushButton(icon("trash"), "Delete")
        delete.clicked.connect(self._delete)
        row.addWidget(new)
        row.addWidget(delete)
        row.addStretch(1)
        v.addLayout(row)
        v.addWidget(_ok_cancel(self, "Place"))
        self._reload()
        if self.list.count() == 0:
            self._new()

    def _reload(self):
        self.list.clear()
        for p in sorted(self.folder.glob("*.png")):
            it = QListWidgetItem(QIcon(str(p)), "")
            it.setData(Qt.ItemDataRole.UserRole, str(p))
            it.setSizeHint(QSize(240, 80))
            self.list.addItem(it)
        if self.list.count():
            self.list.setCurrentRow(0)

    def _new(self):
        dlg = CreateSignatureDialog(self)
        if dlg.exec():
            img = dlg.image()
            if img is None:
                QMessageBox.warning(self, "QuickSign", "The signature is empty.")
                return
            self.folder.mkdir(parents=True, exist_ok=True)
            n = len(list(self.folder.glob("*.png"))) + 1
            path = self.folder / f"signature_{n:02d}.png"
            while path.exists():
                n += 1
                path = self.folder / f"signature_{n:02d}.png"
            img.save(str(path), "PNG")
            self._reload()
            self.list.setCurrentRow(self.list.count() - 1)

    def _delete(self):
        it = self.list.currentItem()
        if it:
            Path(it.data(Qt.ItemDataRole.UserRole)).unlink(missing_ok=True)
            self._reload()

    def selected(self) -> str | None:
        it = self.list.currentItem()
        return it.data(Qt.ItemDataRole.UserRole) if it else None


# ============================================================================ digital signatures
class CreateIdDialog(QDialog):
    def __init__(self, author: str, parent: QWidget | None = None):
        super().__init__(parent)
        self.setWindowTitle("Create Digital ID")
        f = QFormLayout(self)
        f.addRow(QLabel("Creates a self-signed digital ID for signing. Recipients must trust it\n"
                        "explicitly; for legally recognised signatures use an ID from a certificate authority."))
        self.name = QLineEdit(author)
        self.org = QLineEdit()
        self.email = QLineEdit()
        self.country = QLineEdit()
        self.country.setMaxLength(2)
        self.pw = QLineEdit()
        self.pw.setEchoMode(QLineEdit.EchoMode.Password)
        self.pw2 = QLineEdit()
        self.pw2.setEchoMode(QLineEdit.EchoMode.Password)
        f.addRow("Name:", self.name)
        f.addRow("Organization:", self.org)
        f.addRow("Email:", self.email)
        f.addRow("Country (2 letters):", self.country)
        f.addRow("Password:", self.pw)
        f.addRow("Confirm password:", self.pw2)
        self.err = QLabel()
        self.err.setStyleSheet("color:#B91C1C")
        f.addRow(self.err)
        b = _ok_cancel(self, "Create")
        b.accepted.disconnect()
        b.accepted.connect(self._ok)
        f.addRow(b)

    def _ok(self):
        if not self.name.text().strip():
            self.err.setText("Enter a name.")
        elif len(self.pw.text()) < 6:
            self.err.setText("Use a password of at least 6 characters.")
        elif self.pw.text() != self.pw2.text():
            self.err.setText("The passwords do not match.")
        else:
            self.accept()


class SignDialog(QDialog):
    def __init__(self, ids_dir: Path, default_out: Path, field_name: str | None, visible: bool,
                 parent: QWidget | None = None, certify: bool = False):
        super().__init__(parent)
        self.ids_dir = ids_dir
        self.setWindowTitle("Certify Document" if certify else "Sign Document")
        f = QFormLayout(self)
        row = QHBoxLayout()
        self.id_combo = QComboBox()
        self._load_ids()
        browse = QPushButton("Browse…")
        browse.clicked.connect(self._browse)
        create = QPushButton("New ID…")
        create.clicked.connect(self._create)
        row.addWidget(self.id_combo, 1)
        row.addWidget(browse)
        row.addWidget(create)
        f.addRow("Digital ID:", row)
        self.pw = QLineEdit()
        self.pw.setEchoMode(QLineEdit.EchoMode.Password)
        f.addRow("Password:", self.pw)
        if field_name:
            f.addRow("Signature field:", QLabel(field_name))
        elif not visible:
            f.addRow("Appearance:", QLabel("Invisible signature"))
        self.reason = QComboBox()
        self.reason.setEditable(True)
        self.reason.addItems(["", "I approve this document", "I am the author of this document",
                              "I have reviewed this document", "I agree to the terms"])
        self.location = QLineEdit()
        self.contact = QLineEdit()
        f.addRow("Reason:", self.reason)
        f.addRow("Location:", self.location)
        f.addRow("Contact:", self.contact)
        self.certify = QCheckBox("Certify (lock the document against further changes)")
        self.certify.setChecked(certify)
        self.perm = QComboBox()
        self.perm.addItem("Allow form filling and signing", "FILL_FORMS")
        self.perm.addItem("Allow comments, form filling and signing", "ANNOTATE")
        self.perm.addItem("No changes allowed", "NO_CHANGES")
        self.perm.setEnabled(certify)
        self.certify.toggled.connect(self.perm.setEnabled)
        f.addRow(self.certify)
        f.addRow("After certifying:", self.perm)
        self.tsa = QComboBox()
        self.tsa.setEditable(True)
        self.tsa.addItems(TIMESTAMP_SERVERS)
        self.tsa.setToolTip("Optional trusted timestamp server (requires internet access)")
        f.addRow("Timestamp server:", self.tsa)
        out_row = QHBoxLayout()
        self.out = QLineEdit(str(default_out))
        ob = QPushButton("…")
        ob.clicked.connect(self._choose_out)
        out_row.addWidget(self.out, 1)
        out_row.addWidget(ob)
        f.addRow("Save signed copy as:", out_row)
        self.err = QLabel()
        self.err.setStyleSheet("color:#B91C1C")
        f.addRow(self.err)
        b = _ok_cancel(self, "Sign")
        b.accepted.disconnect()
        b.accepted.connect(self._ok)
        f.addRow(b)
        self.resize(560, 0)

    def _load_ids(self, select: str | None = None):
        self.id_combo.clear()
        if self.ids_dir.is_dir():
            for p in sorted(self.ids_dir.glob("*.p12")) + sorted(self.ids_dir.glob("*.pfx")):
                self.id_combo.addItem(p.stem, str(p))
        if select:
            i = self.id_combo.findData(select)
            if i < 0:
                self.id_combo.addItem(Path(select).name, select)
                i = self.id_combo.count() - 1
            self.id_combo.setCurrentIndex(i)

    def _browse(self):
        p, _ = QFileDialog.getOpenFileName(self, "Digital ID", str(Path.home()), "Digital IDs (*.p12 *.pfx)")
        if p:
            self._load_ids(p)

    def _create(self):
        dlg = CreateIdDialog("", self)
        if dlg.exec():
            path = self.ids_dir / f"{dlg.name.text().strip().replace(' ', '_')}.p12"
            sg.create_digital_id(path, name=dlg.name.text().strip(), password=dlg.pw.text(),
                                 organization=dlg.org.text(), email=dlg.email.text(), country=dlg.country.text())
            self._load_ids(str(path))
            self.pw.setText(dlg.pw.text())

    def _choose_out(self):
        p, _ = QFileDialog.getSaveFileName(self, "Save Signed Copy", self.out.text(), "PDF files (*.pdf)")
        if p:
            self.out.setText(p if p.lower().endswith(".pdf") else p + ".pdf")

    def _ok(self):
        if not self.id_combo.currentData():
            self.err.setText("Choose or create a digital ID.")
            return
        try:
            sg.read_digital_id(self.id_combo.currentData(), self.pw.text())
        except Exception:  # noqa: BLE001
            self.err.setText("Wrong password, or not a valid digital ID file.")
            return
        self.accept()


class SignaturesPane(QWidget):
    LEVEL_ICONS = {sg.VALID: ("check", "#15803D"), sg.WARNING: ("shield", "#B45309"),
                   sg.INVALID: ("close", "#B91C1C")}  # by SignatureStatus.overall / check level

    def __init__(self, feature: "ProtectFeature"):
        super().__init__()
        self.feature = feature
        self.doc = None
        v = QVBoxLayout(self)
        v.setContentsMargins(0, 0, 0, 0)
        bar = QToolBar()
        bar.addAction(icon("reset"), "Validate", self.validate)
        bar.addAction(icon("certificate"), "Trust Certificate…", feature.trust_certificate)
        v.addWidget(bar)
        self.tree = QTreeWidget()
        self.tree.setHeaderHidden(True)
        self.tree.setWordWrap(True)
        v.addWidget(self.tree)

    def set_document(self, doc) -> None:
        self.doc = doc
        self.tree.clear()
        if doc is not None and doc.has_signatures:
            self.validate()
        elif doc is not None:
            QTreeWidgetItem(self.tree, ["No digital signatures in this document."])

    def validate(self) -> None:
        self.tree.clear()
        if self.doc is None:
            return
        try:
            data = self.doc.path.read_bytes() if self.doc.path and not self.doc.modified else self.doc.to_bytes(0)
            results = run_task(self.feature.win, "Validating signatures", sg.validate_signatures,
                               data=data, trust_roots=self.feature.trusted_roots(), password=self.doc.password)
        except TaskCancelled:
            return
        if not results:
            QTreeWidgetItem(self.tree, ["No digital signatures in this document."])
        for s in results:
            what = "timestamped by" if s.doc_timestamp else "certified by" if s.certified else "signed by"
            top = QTreeWidgetItem(self.tree, [f"{s.field}: {what} {s.signer or 'unknown'}"])
            top.setIcon(0, icon(*self.LEVEL_ICONS[s.overall]))
            top.setToolTip(0, s.summary)
            QTreeWidgetItem(top, [s.summary])
            # one row per aspect, so a certification violation or an untrusted timestamp is never hidden
            # behind a valid digest
            for level, text in s.checks:
                QTreeWidgetItem(top, [text]).setIcon(0, icon(*self.LEVEL_ICONS[level]))
            for line in (f"{'Time' if s.doc_timestamp else 'Signed'}: {s.signing_time:%Y-%m-%d %H:%M %Z}"
                         if s.signing_time else "",
                         f"Reason: {s.reason}" if s.reason else "", f"Location: {s.location}" if s.location else ""):
                if line:
                    QTreeWidgetItem(top, [line])
            top.setExpanded(True)


# ============================================================================ feature
class ProtectFeature(Feature):
    name = "Protect"
    doc_actions = ("password_security", "remove_security", "mark_redact_area", "mark_redact_text",
                   "search_redact", "apply_redactions", "clear_redactions", "sanitize", "quicksign",
                   "digital_sign", "certify")

    def create_actions(self) -> None:
        A = self.act
        A("password_security", "Password Security", "lock", self.password_security,
          tip="Require a password to open, or restrict printing and editing")
        A("remove_security", "Remove Security", "unlock", self.remove_security)
        A("unlock_document", "Unlock", "unlock", self.unlock, tip="Enter the permissions password to allow editing")
        A("mark_redact_area", "Mark Area", "redact-area", lambda: self.win.activate_tool(
            "mark_redact_area", lambda v: RectInteraction(v, lambda p, r: rd.mark(self.doc, [(p, r)]),
                                                          color=QColor(200, 30, 30))),
          checkable=True, tip="Mark an area for redaction")
        A("mark_redact_text", "Mark Text", "redact-text", lambda: self.win.activate_tool(
            "mark_redact_text", lambda v: TextMarkupInteraction(
                v, lambda p, rects: rd.mark(self.doc, [(p, r) for r in rects]), QColor(200, 30, 30))),
          checkable=True, tip="Mark text for redaction")
        A("search_redact", "Search & Redact", "redact-search", self.search_redact)
        A("apply_redactions", "Apply Redactions", "redact-apply", self.apply_redactions,
          tip="Permanently remove all marked content")
        A("clear_redactions", "Remove Marks", "close", lambda: rd.clear_marks(self.doc))
        A("sanitize", "Remove Hidden Info", "sanitize", self.sanitize,
          tip="Remove metadata, scripts, attachments and other hidden content")
        A("quicksign", "QuickSign", "quicksign", self.quicksign, tip="Add your handwritten signature")
        A("digital_sign", "Digital Signature", "sign-digital", lambda: self.digital_sign(),
          tip="Sign with a digital ID (certificate)")
        A("certify", "Certify", "certificate", lambda: self.digital_sign(certify=True),
          tip="Certify the document and control what changes are allowed")
        A("create_id", "Create Digital ID", "id-card", self.create_id)
        A("toggle_signatures_pane", "Signatures", "shield", lambda: self.win._toggle_dock(self.dock),
          checkable=True, tip="Show and validate digital signatures")

    def create_panes(self) -> None:
        self.pane = SignaturesPane(self)
        self.dock = self.win.add_pane("Signatures", self.pane, "toggle_signatures_pane", visible=False)
        self.dock.visibilityChanged.connect(self._dock_shown)

    def tab_changed(self, tab) -> None:
        if self.dock.isVisible():
            self.pane.set_document(tab.doc if tab else None)
        else:
            self.pane.doc = tab.doc if tab else None
            self.pane.tree.clear()

    def _dock_shown(self, visible: bool) -> None:
        if visible and self.pane.tree.topLevelItemCount() == 0 and self.doc is not None:
            self.pane.set_document(self.doc)

    def update_actions(self, tab) -> None:
        self.a("unlock_document").setEnabled(bool(tab and tab.doc.restricted))

    def tab_added(self, tab) -> None:
        if tab.doc.restricted:
            self.flash("This document is restricted — use Protect → Unlock to edit it")
        if tab.doc.has_signatures:
            self.dock.show()
            self.dock.raise_()
            self.pane.set_document(tab.doc)

    # ------------------------------------------------------------------ paths
    def ids_dir(self) -> Path:
        return self.win.data_dir("ids")

    def signatures_dir(self) -> Path:
        return self.win.data_dir("signatures")

    def trusted_dir(self) -> Path:
        return self.win.data_dir("trusted")

    def trusted_roots(self) -> list[bytes]:
        from cryptography import x509
        from cryptography.hazmat.primitives.serialization import Encoding, pkcs12
        roots = []
        d = self.trusted_dir()
        for p in d.glob("*"):
            data = p.read_bytes()
            try:
                if b"-----BEGIN" in data:
                    roots.append(x509.load_pem_x509_certificate(data).public_bytes(Encoding.DER))
                else:
                    roots.append(x509.load_der_x509_certificate(data).public_bytes(Encoding.DER))
            except ValueError:
                continue
        return roots

    def trust_certificate(self) -> None:
        p, _ = QFileDialog.getOpenFileName(self.win, "Trust Certificate", str(Path.home()),
                                           "Certificates (*.cer *.crt *.pem *.der)")
        if not p:
            return
        target = self.trusted_dir() / Path(p).name
        target.write_bytes(Path(p).read_bytes())
        self.flash(f"Trusted {Path(p).name}")
        self.pane.validate()

    # ------------------------------------------------------------------ security
    def password_security(self) -> None:
        if not self.win.permitted(Operation.CHANGE_SECURITY, self.doc):
            return
        dlg = SecurityDialog(self.win)
        if dlg.exec():
            self.doc.set_security(dlg.settings())
            self.flash("Password security will be applied when you save")

    def remove_security(self) -> None:
        doc = self.doc
        if not doc.is_encrypted and doc.security is None:
            self.flash("This document has no security")
            return
        if not self.win.permitted(Operation.CHANGE_SECURITY, doc):
            return
        doc.set_security(SecuritySettings(method=pymupdf.PDF_ENCRYPT_NONE))
        self.flash("Security will be removed when you save")

    def unlock(self) -> None:
        from PySide6.QtWidgets import QInputDialog
        pw, ok = QInputDialog.getText(self.win, "Unlock Document", "Permissions password:",
                                      QLineEdit.EchoMode.Password)
        if ok:
            if self.doc.unlock(pw):
                self.flash("Document unlocked for editing")
                self.win._update_actions()
            else:
                QMessageBox.warning(self.win, "Unlock Document", "That is not the permissions password.")

    # ------------------------------------------------------------------ redaction
    def search_redact(self) -> None:
        dlg = SearchRedactDialog(self.win)
        if not dlg.exec():
            return
        doc = self.doc
        matches: list[rd.Match] = []
        for term in [t.strip() for t in dlg.text.text().split(";") if t.strip()]:
            if dlg.regex.isChecked():
                import re
                flags = 0 if dlg.case.isChecked() else re.IGNORECASE
                matches += rd.find_regex(doc, term, flags=flags)
            else:
                matches += rd.find_text(doc, term, case_sensitive=dlg.case.isChecked(),
                                        whole_words=dlg.whole.isChecked())
        for name, cb in dlg.patterns.items():
            if cb.isChecked():
                matches += rd.find_regex(doc, rd.PATTERNS[name])
        if not matches:
            QMessageBox.information(self.win, "Search & Redact", "Nothing found.")
            return
        n = rd.mark(doc, [(m.page, r) for m in matches for r in m.rects], overlay_text=dlg.overlay.text())
        pages = len({m.page for m in matches})
        QMessageBox.information(self.win, "Search & Redact",
                                f"Marked {n} area(s) on {pages} page(s).\nReview them, then choose "
                                "Apply Redactions to remove the content permanently.")

    def apply_redactions(self) -> None:
        marks = rd.pending(self.doc)
        if not marks:
            QMessageBox.information(self.win, "Apply Redactions", "There are no redaction marks to apply.")
            return
        if QMessageBox.warning(self.win, "Apply Redactions",
                               f"Permanently remove the content under {len(marks)} redaction mark(s)?\n\n"
                               "Text, images and graphics in those areas are deleted from the file when you save.",
                               QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No) == \
                QMessageBox.StandardButton.Yes:
            pages = rd.apply(self.doc)
            self.flash(f"Redactions applied on {pages} page(s)")

    def sanitize(self) -> None:
        dlg = SanitizeDialog(self.win)
        if dlg.exec():
            rd.sanitize(self.doc, dlg.options())
            self.flash("Hidden information removed")

    # ------------------------------------------------------------------ QuickSign
    def quicksign(self) -> None:
        dlg = SignaturePicker(self.signatures_dir(), self.win)
        if not dlg.exec() or not dlg.selected():
            return
        path = dlg.selected()
        img = QImage(path)
        w = 170.0
        h = w * img.height() / max(img.width(), 1)
        from axentra.core import editing as ed
        self.win.activate_tool("quicksign", lambda v: RectInteraction(
            v, lambda pg, r: ed.add_image(self.doc, pg, r, path), default_size=(w, h)))
        self.flash("Click (or drag) where the signature should go")

    # ------------------------------------------------------------------ digital signatures
    def create_id(self) -> None:
        dlg = CreateIdDialog(self.author, self.win)
        if dlg.exec():
            path = self.ids_dir() / f"{dlg.name.text().strip().replace(' ', '_')}.p12"
            sg.create_digital_id(path, name=dlg.name.text().strip(), password=dlg.pw.text(),
                                 organization=dlg.org.text(), email=dlg.email.text(), country=dlg.country.text())
            QMessageBox.information(self.win, "Digital ID", f"Created digital ID:\n{path}")

    def digital_sign(self, field_name: str | None = None, certify: bool = False) -> None:
        doc = self.doc
        if doc is None:
            return
        # ISO 32000-1 table 22: signing an existing signature field is form filling; adding one edits the form
        if not self.win.permitted(Operation.FILL_FORMS if field_name else Operation.EDIT_FORMS, doc):
            return
        if doc.modified or doc.path is None:
            r = QMessageBox.question(self.win, "Sign Document",
                                     "The document must be saved before signing. Save it now?")
            if r != QMessageBox.StandardButton.Yes or not self.win.save():
                return
        if field_name:
            self._sign(field_name=field_name, certify=certify)
            return
        choice = QMessageBox(self.win)
        choice.setWindowTitle("Signature Appearance")
        choice.setText("Draw a box on the page for a visible signature, or sign invisibly?")
        draw = choice.addButton("Draw Signature Box", QMessageBox.ButtonRole.AcceptRole)
        invisible = choice.addButton("Invisible Signature", QMessageBox.ButtonRole.ActionRole)
        choice.addButton(QMessageBox.StandardButton.Cancel)
        choice.exec()
        if choice.clickedButton() is draw:
            self.win.activate_tool("digital_sign", lambda v: RectInteraction(
                v, lambda pg, r: self._sign(page=pg, rect=r, certify=certify), default_size=(200, 55),
                color=QColor(33, 107, 217)))
            self.flash("Drag a box where the signature should appear")
        elif choice.clickedButton() is invisible:
            self._sign(certify=certify)

    def _sign(self, *, field_name: str | None = None, page: int = 0, rect: pymupdf.Rect | None = None,
              certify: bool = False) -> None:
        doc = self.doc
        default_out = doc.path.with_name(f"{doc.path.stem}_signed.pdf")
        dlg = SignDialog(self.ids_dir(), default_out, field_name, rect is not None, self.win, certify)
        if not dlg.exec():
            return
        opts = sg.SignOptions(
            pkcs12_path=dlg.id_combo.currentData(), password=dlg.pw.text(), field_name=field_name, page=page,
            rect=rect, reason=dlg.reason.currentText(), location=dlg.location.text(), contact=dlg.contact.text(),
            certify=dlg.certify.isChecked(), certify_permission=dlg.perm.currentData(),
            timestamp_url=dlg.tsa.currentText().strip(), document_password=doc.password or "")
        try:
            signed = run_task(self.win, "Signing", sg.sign_pdf, data=doc.path.read_bytes(), opts=opts)
        except TaskCancelled:
            return
        out = Path(dlg.out.text())
        out.write_bytes(signed)
        tab = self.win.open_path(out)
        if tab is not None:
            self.dock.show()
            self.dock.raise_()
            self.pane.set_document(tab.doc)
        self.flash(f"Signed and saved as {out.name}")
