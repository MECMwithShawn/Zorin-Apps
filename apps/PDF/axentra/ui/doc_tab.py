"""One open document: the model plus its page view."""

from __future__ import annotations

import uuid

from PySide6.QtWidgets import QVBoxLayout, QWidget

from axentra.core.document import PdfDocument
from axentra.ui.page_view import PageView


class DocumentTab(QWidget):
    def __init__(self, doc: PdfDocument, parent: QWidget | None = None):
        super().__init__(parent)
        self.doc = doc
        doc.setParent(self)
        self.recovery_id = uuid.uuid4().hex
        self.view = PageView(doc, self)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.view)

    @property
    def title(self) -> str:
        return self.doc.display_name + (" *" if self.doc.modified else "")
