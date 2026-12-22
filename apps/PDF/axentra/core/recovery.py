"""Auto-recovery: periodically park unsaved documents so a crash doesn't lose work."""

from __future__ import annotations

import json
import os
import time
import uuid
from dataclasses import dataclass
from pathlib import Path


@dataclass
class RecoveredDocument:
    id: str
    original_path: str | None
    name: str
    saved_at: float
    data_path: Path
    protected: bool = False   # data is encrypted: restoring needs the password, and keeps the security


class RecoveryStore:
    def __init__(self, folder: str | os.PathLike):
        self.folder = Path(folder)
        self.folder.mkdir(parents=True, exist_ok=True)

    @staticmethod
    def new_id() -> str:
        return uuid.uuid4().hex

    def save(self, doc_id: str, data: bytes, *, original_path: str | None, name: str,
             protected: bool = False) -> None:
        """Park ``data``. For a protected document pass the document's encrypted bytes
        (PdfDocument.protected_bytes) so nothing is stored decrypted."""
        pdf = self.folder / f"{doc_id}.pdf"
        tmp = pdf.with_suffix(".tmp")
        tmp.write_bytes(data)
        tmp.replace(pdf)
        meta = {"original_path": original_path, "name": name, "saved_at": time.time(), "pid": os.getpid(),
                "protected": protected}
        (self.folder / f"{doc_id}.json").write_text(json.dumps(meta), encoding="utf-8")

    def discard(self, doc_id: str) -> None:
        for suffix in (".pdf", ".json", ".tmp"):
            (self.folder / f"{doc_id}{suffix}").unlink(missing_ok=True)

    def pending(self, exclude_pid: int | None = None) -> list[RecoveredDocument]:
        out = []
        for meta_file in sorted(self.folder.glob("*.json")):
            try:
                meta = json.loads(meta_file.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                continue
            pdf = meta_file.with_suffix(".pdf")
            if not pdf.exists() or (exclude_pid is not None and meta.get("pid") == exclude_pid):
                continue
            out.append(RecoveredDocument(meta_file.stem, meta.get("original_path"), meta.get("name", "Recovered.pdf"),
                                         meta.get("saved_at", 0), pdf, bool(meta.get("protected", False))))
        return out

    def clear(self) -> None:
        for f in self.folder.iterdir():
            if f.suffix in (".pdf", ".json", ".tmp"):
                f.unlink(missing_ok=True)
