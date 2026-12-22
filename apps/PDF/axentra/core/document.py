"""Document model: wraps a PyMuPDF document with undo/redo, dirty tracking and safe saving."""

from __future__ import annotations

import enum
import io
import os
import re
import tempfile
import time
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Iterator, NamedTuple

import pymupdf
from PySide6.QtCore import QObject, Signal
from PySide6.QtGui import QImage

# Formats MuPDF can open and convert to PDF on load.
CONVERTIBLE_SUFFIXES = {
    ".xps", ".oxps", ".epub", ".mobi", ".fb2", ".cbz", ".svg", ".txt",
    ".png", ".jpg", ".jpeg", ".bmp", ".gif", ".tif", ".tiff", ".pnm", ".pgm", ".pbm", ".ppm",
    ".jxr", ".jpx", ".psd",
}

ALL_PERMISSIONS = (
    pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_COPY
    | pymupdf.PDF_PERM_ANNOTATE | pymupdf.PDF_PERM_FORM | pymupdf.PDF_PERM_ACCESSIBILITY
    | pymupdf.PDF_PERM_ASSEMBLE | pymupdf.PDF_PERM_PRINT_HQ
)

_HEX_STRING = re.compile(r"^<([0-9A-Fa-f\s]*)>$")


def decode_pdf_string(value: str) -> str:
    """Decode PDF hex strings such as ``<FEFF0031>`` (UTF-16BE with BOM) that some
    producers use for page labels and which MuPDF returns verbatim."""
    m = _HEX_STRING.match(value.strip())
    if not m:
        return value
    try:
        raw = bytes.fromhex("".join(m.group(1).split()))
    except ValueError:
        return value
    if raw.startswith(b"\xfe\xff"):
        return raw[2:].decode("utf-16-be", errors="replace")
    if raw.startswith(b"\xef\xbb\xbf"):
        return raw[3:].decode("utf-8", errors="replace")
    return raw.decode("latin-1")


class PasswordRequired(Exception):
    """Raised when a document is encrypted and no (or a wrong) password was supplied."""


class Operation(enum.Enum):
    """Things a PDF's permission bits can forbid. The value is how refusal messages name it."""

    MODIFY = "changing its content"
    ANNOTATE = "adding or changing comments"
    FILL_FORMS = "filling in forms"
    EDIT_FORMS = "creating or changing form fields"
    ASSEMBLE = "inserting, deleting, rotating or reordering pages"
    COPY = "copying or extracting its content"
    PRINT = "printing"
    CHANGE_SECURITY = "changing its security settings"


# Operation -> (any one of these bits suffices, all of these bits are needed), after ISO 32000-1
# table 22: form filling is allowed by bit 9 *or* bit 6; creating form fields needs bits 4 *and* 6.
_RULES: dict[Operation, tuple[int, int]] = {
    Operation.MODIFY: (0, pymupdf.PDF_PERM_MODIFY),
    Operation.ANNOTATE: (0, pymupdf.PDF_PERM_ANNOTATE),
    Operation.FILL_FORMS: (pymupdf.PDF_PERM_FORM | pymupdf.PDF_PERM_ANNOTATE, 0),
    Operation.EDIT_FORMS: (0, pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_ANNOTATE),
    Operation.ASSEMBLE: (0, pymupdf.PDF_PERM_ASSEMBLE),
    Operation.COPY: (0, pymupdf.PDF_PERM_COPY),
    Operation.PRINT: (0, pymupdf.PDF_PERM_PRINT),
    Operation.CHANGE_SECURITY: (0, ALL_PERMISSIONS),
}
# Revision 2 (40-bit RC4) handlers have no bits 9-12: bit 4 covers assembling pages, bit 6 filling forms.
_R2_RULES: dict[Operation, tuple[int, int]] = {
    Operation.ASSEMBLE: (0, pymupdf.PDF_PERM_MODIFY),
    Operation.FILL_FORMS: (0, pymupdf.PDF_PERM_ANNOTATE),
}


class EditNotPermitted(Exception):
    """Raised when the document's security settings forbid an operation."""

    def __init__(self, operation: Operation = Operation.MODIFY) -> None:
        self.operation = operation
        super().__init__(
            f"This document's security settings do not allow {operation.value}.\n"
            "Use Protect → Unlock with the permissions password to lift the restrictions."
        )


class SourceNotPermitted(EditNotPermitted):
    """Raised when another file's content would be copied into a document (Combine, Insert from File,
    Compare) but that file's security settings forbid copying; its permissions password lifts that."""

    def __init__(self, name: str) -> None:
        self.operation = Operation.COPY
        self.name = name
        Exception.__init__(self, f"The security settings of {name} do not allow copying its content.\n"
                                 "Enter its permissions password to use it here:")


class SecurityRequired(Exception):
    """Raised by save when the document was protected but its protection could not be carried over to
    the current state (a processing result whose encryption could not be rebuilt). Saving would silently
    write an unprotected file, so the user has to choose security explicitly first."""

    def __init__(self) -> None:
        super().__init__(
            "This document was password protected, but its protection could not be carried over to its "
            "current state.\nChoose Protect → Password Security (or Remove Security) before saving."
        )


class Role(enum.Enum):
    """How this session is authenticated against the document's encryption."""

    NONE = "none"     # the document is not encrypted
    USER = "user"     # opened with the open password, or without one when it is empty
    OWNER = "owner"   # authenticated with the permissions (owner) password


@dataclass
class SecuritySettings:
    """Encryption to apply on the next save. ``method == NONE`` removes security."""

    method: int = pymupdf.PDF_ENCRYPT_AES_256
    user_password: str = ""      # needed to open
    owner_password: str = ""     # needed to change permissions
    permissions: int = ALL_PERMISSIONS

    @property
    def removes_security(self) -> bool:
        return self.method == pymupdf.PDF_ENCRYPT_NONE


class _State(NamedTuple):
    """One undo/redo step: the PDF as the live document holds it (decrypted when the encryption is rebuilt
    on writing, else encrypted; None when only the pending security changed), and the security settings
    pending at that point."""

    label: str
    data: bytes | None
    security: SecuritySettings | None


class PdfDocument(QObject):
    """A PDF document open in the editor.

    Documents are loaded from bytes so no OS file handle is held (lets us overwrite the
    source on save, including on Windows). Every mutation goes through :meth:`edit`, which
    snapshots the document for undo.

    Encryption is part of the document state, kept apart from the content. A protected document is
    normally edited as a decrypted copy ("detached"), and every write of it at rest (save, auto-recovery)
    rebuilds the original encryption from the encrypted bytes as opened (:func:`_encrypt_like`: same
    handler, file key, passwords and permissions). Snapshots therefore stay decrypted, in memory only, and
    cost what they cost for an unprotected document: MuPDF re-encrypting every stream on each snapshot took
    seconds per edit on large AES files. When the rebuild is not possible for a file (tried once on
    opening), the live document keeps MuPDF's encryption instead and snapshots keep it
    (``PDF_ENCRYPT_KEEP``). Either way undo, redo and rollback never produce a less protected document.
    Permissions are checked per :class:`Operation` via :meth:`allows`.
    """

    changed = Signal()                # page content or structure changed
    modified_changed = Signal(bool)   # dirty flag toggled
    undo_state_changed = Signal()

    MAX_UNDO = 30
    MAX_UNDO_BYTES = 600 * 1024 * 1024

    def __init__(self, path: str | os.PathLike | None = None, *, data: bytes | None = None,
                 password: str | None = None, parent: QObject | None = None, detach: bool = True):
        """``detach=False`` skips setting up fast editing of a protected document (for documents that are
        only read once, such as sources)."""
        super().__init__(parent)
        self.path: Path | None = Path(path) if path else None
        self._password = password
        self._undo: list[_State] = []
        self._redo: list[_State] = []
        self._modified = False
        self.version = 0  # bumps on every content change; used as a render-cache key
        self.security: SecuritySettings | None = None   # pending; applied on save
        self.role = Role.NONE
        self.permissions = ALL_PERMISSIONS   # effective permission bits for this session
        self._was_encrypted = False          # the document as opened carried encryption
        self._revision = 0                   # the standard security handler's /R (0: none or unknown)
        self._template: bytes | None = None  # the encrypted bytes as opened: the encryption to rebuild
        self._detached = False               # the live document is a decrypted copy; writes rebuild encryption
        self._rebuild_failed = False         # a rebuild failed: save refuses until security is chosen
        self.file_permissions = -1           # the permission bits as the file reports them to this session
        self.encryption_method: str | None = None   # e.g. "Standard V5 R6 256-bit AES"
        self._detach_on_load = detach
        self.untitled_name: str | None = None   # display name for documents never saved

        converted = False
        if data is None and self.path is not None:
            if self.path.suffix.lower() in CONVERTIBLE_SUFFIXES:
                with pymupdf.open(self.path) as src:
                    data = src.convert_to_pdf()
                converted = True
            else:
                data = self.path.read_bytes()
        self._doc = self._load(data, initial=True)
        self.source_was_converted = converted
        if converted:
            # Converted documents have no PDF on disk yet: Save must ask for a location.
            self.path = self.path.with_suffix(".pdf") if self.path else None
            self._modified = True

    # ------------------------------------------------------------------ loading
    def _load(self, data: bytes | None, initial: bool = False) -> pymupdf.Document:
        doc = pymupdf.open(stream=data, filetype="pdf") if data else pymupdf.open()
        rc = 0
        if doc.needs_pass:
            rc = doc.authenticate(self._password) if self._password else 0
            if not rc:
                doc.close()
                raise PasswordRequired()
        elif self._password and _has_encryption(doc):
            # An empty open password opens the file as user; a known owner password still lifts restrictions.
            rc = doc.authenticate(self._password)
        if initial:
            # Track encryption independently of needs_pass: an empty open password needs none but the
            # permissions still apply. rc: 2 = user password, 4/6 = owner password.
            self._was_encrypted = _has_encryption(doc)
            self._revision = _handler_revision(doc) if self._was_encrypted else 0
            self.role = Role.NONE if not self._was_encrypted else Role.OWNER if rc & 4 else Role.USER
            self.permissions = doc.permissions & ALL_PERMISSIONS if self.role is Role.USER else ALL_PERMISSIONS
            self.file_permissions = doc.permissions
            self.encryption_method = (doc.metadata or {}).get("encryption") if self._was_encrypted else None
            if self._was_encrypted:
                self._template = data
                if self._detach_on_load:
                    doc = self._detach(doc, data)
        return doc

    def _detach(self, doc: pymupdf.Document, data: bytes) -> pymupdf.Document:
        """A decrypted copy of ``doc`` to edit, if the original encryption can be rebuilt on it exactly
        (tried once, on the whole content); otherwise ``data`` opened again, keeping MuPDF's encryption.
        A decrypting write drops MuPDF's crypt state, after which ``doc`` reads its remaining streams
        undecrypted, so ``doc`` itself is never used after it."""
        plain = doc.tobytes(garbage=0, deflate=False, encryption=pymupdf.PDF_ENCRYPT_NONE)
        doc.close()
        try:
            _encrypt_like(data, self._password or "", plain)
        except Exception:  # noqa: BLE001 — unsupported by pyHanko: keep MuPDF's encryption (slower snapshots)
            return self._load(data)
        self._detached = True
        return pymupdf.open(stream=plain, filetype="pdf")

    @property
    def fitz(self) -> pymupdf.Document:
        """The underlying PyMuPDF document (read access; mutate only inside :meth:`edit`)."""
        return self._doc

    def unlock(self, owner_password: str) -> bool:
        """Lift permission restrictions with the permissions (owner) password."""
        if self.role is not Role.USER or self._template is None:
            return False
        with pymupdf.open(stream=self._template, filetype="pdf") as probe:
            if not probe.authenticate(owner_password) & 4:
                return False
            self.file_permissions = probe.permissions
        if _has_encryption(self._doc):
            self._doc.authenticate(owner_password)
        self._password = owner_password   # later reloads and rebuilds authenticate as owner too
        self.role = Role.OWNER
        self.permissions = ALL_PERMISSIONS
        return True

    @property
    def password(self) -> str | None:
        """The password this session authenticated with (reused when the same file is read as a source)."""
        return self._password

    # ------------------------------------------------------------------ permissions
    @property
    def restricted(self) -> bool:
        """This session lacks at least one permission (Protect → Unlock can lift that)."""
        return self.permissions != ALL_PERMISSIONS

    def allows(self, operation: Operation) -> bool:
        """Whether this session may perform ``operation``: always for unencrypted documents and for the
        owner; otherwise as the permission bits say, also when the open password is empty."""
        if self.role is not Role.USER:
            return True
        rules = _R2_RULES if self._revision == 2 and operation in _R2_RULES else _RULES
        any_of, all_of = rules[operation]
        p = self.permissions
        return (not any_of or bool(p & any_of)) and p & all_of == all_of

    def require(self, operation: Operation) -> None:
        """Raise :class:`EditNotPermitted` unless this session :meth:`allows` ``operation``."""
        if not self.allows(operation):
            raise EditNotPermitted(operation)

    # ------------------------------------------------------------------ info
    @property
    def page_count(self) -> int:
        return self._doc.page_count

    @property
    def display_name(self) -> str:
        if self.path:
            return self.path.name
        if self.untitled_name:
            return self.untitled_name
        title = (self._doc.metadata or {}).get("title")
        return f"{title}.pdf" if title else "Untitled.pdf"

    @property
    def modified(self) -> bool:
        return self._modified

    @property
    def is_encrypted(self) -> bool:
        """The document is password protected (whether or not opening it needed a password)."""
        return bool(self._was_encrypted or self._password or _has_encryption(self._doc))

    @property
    def security_required(self) -> bool:
        """The document was protected, its current state cannot be written with that protection, and no
        security is pending: saving would downgrade it, so :meth:`save` refuses until the user chooses
        security explicitly. (A detached document finds out when a rebuild first fails.)"""
        if not self._was_encrypted or self.security is not None:
            return False
        return self._rebuild_failed if self._detached else not _has_encryption(self._doc)

    @property
    def has_signatures(self) -> bool:
        try:
            return self._doc.get_sigflags() == 3
        except Exception:  # noqa: BLE001 — malformed AcroForm
            return False

    def page_size(self, index: int) -> tuple[float, float]:
        """Displayed page size in points (honours the page's /Rotate)."""
        r = self._doc[index].rect
        return r.width, r.height

    def page_label(self, index: int) -> str:
        label = self._doc[index].get_label()
        return decode_pdf_string(label) if label else str(index + 1)

    def render(self, index: int, scale: float, view_rotation: int = 0, annots: bool = True) -> QImage:
        page = self._doc[index]
        mat = pymupdf.Matrix(scale, scale).prerotate(view_rotation)
        pix = page.get_pixmap(matrix=mat, alpha=False, annots=annots)
        img = QImage(pix.samples, pix.width, pix.height, pix.stride, QImage.Format.Format_RGB888)
        return img.copy()  # detach from pix buffer

    # ------------------------------------------------------------------ editing
    def _snapshot(self) -> bytes:
        # KEEP: an encrypted live document must stay encrypted (a decrypting write also breaks it, see
        # _detach). A detached one has no encryption to keep, so this is a plain, fast copy.
        return self._doc.tobytes(garbage=0, deflate=False, encryption=pymupdf.PDF_ENCRYPT_KEEP)

    @contextmanager
    def edit(self, label: str, operation: Operation = Operation.MODIFY) -> Iterator[pymupdf.Document]:
        """Context manager for a single undoable mutation, refused with :class:`EditNotPermitted` unless
        the document's permissions allow ``operation``.

        Usage::
            with doc.edit("Rotate pages", Operation.ASSEMBLE) as d:
                d[0].set_rotation(90)
        """
        self.require(operation)
        before = self._snapshot()
        try:
            yield self._doc
        except BaseException:
            self._replace(before)
            raise
        self._push_undo(_State(label, before, self.security))
        self._redo.clear()
        self._content_changed()

    def replace_content(self, label: str, data: bytes, operation: Operation = Operation.MODIFY) -> None:
        """Swap in a whole new PDF (e.g. OCR or optimize result) as one undoable step.

        Processing works on decrypted bytes. A detached document takes them as they are: writing it
        rebuilds the document's own encryption, so the open password, the permissions password and the
        permissions all survive even though only one of the passwords is known. Otherwise (the rebuild is
        not possible for this file) the step still applies, but :attr:`security_required` makes save
        refuse until the user decides.
        """
        self.require(operation)
        before = self._snapshot()
        self._replace(data)
        self._push_undo(_State(label, before, self.security))
        self._redo.clear()
        self._content_changed()

    def _push_undo(self, state: _State) -> None:
        self._undo.append(state)
        del self._undo[:-self.MAX_UNDO]
        total = sum(len(s.data or b"") for s in self._undo)
        while len(self._undo) > 1 and total > self.MAX_UNDO_BYTES:
            total -= len(self._undo.pop(0).data or b"")

    def _replace(self, data: bytes) -> None:
        old = self._doc
        self._doc = self._load(data)
        old.close()

    def _content_changed(self) -> None:
        self.version += 1
        self._set_modified(True)
        self.changed.emit()
        self.undo_state_changed.emit()

    def notify_view_changed(self) -> None:
        """Re-render without marking the document dirty (e.g. layer visibility)."""
        self.version += 1
        self.changed.emit()

    def mark_modified(self) -> None:
        """Flag a document that has no saved file yet (e.g. a merge result) as unsaved."""
        self._set_modified(True)

    def _set_modified(self, value: bool) -> None:
        if value != self._modified:
            self._modified = value
            self.modified_changed.emit(value)

    @property
    def undo_label(self) -> str | None:
        return self._undo[-1].label if self._undo else None

    @property
    def redo_label(self) -> str | None:
        return self._redo[-1].label if self._redo else None

    def _step(self, source: list[_State], target: list[_State]) -> None:
        """Undo or redo: restore the PDF and the pending security of ``source``'s last step."""
        state = source.pop()
        target.append(_State(state.label, None if state.data is None else self._snapshot(), self.security))
        if state.data is not None:
            self._replace(state.data)
        self.security = state.security
        self._content_changed()

    def undo(self) -> None:
        if self._undo:
            self._step(self._undo, self._redo)

    def redo(self) -> None:
        if self._redo:
            self._step(self._redo, self._undo)

    # ------------------------------------------------------------------ metadata
    def set_metadata(self, meta: dict[str, str]) -> None:
        with self.edit("Edit document properties") as d:
            current = dict(d.metadata or {})
            current.update(meta)
            d.set_metadata(current)

    def set_security(self, settings: SecuritySettings | None) -> None:
        """Security is applied when the document is next saved; the change itself is undoable."""
        self.require(Operation.CHANGE_SECURITY)
        self._push_undo(_State("Change security", None, self.security))
        self._redo.clear()
        self.security = settings
        self._set_modified(True)
        self.undo_state_changed.emit()

    # ------------------------------------------------------------------ saving
    def _save_kwargs(self) -> dict:
        s = self.security
        if s is None:
            return {"encryption": pymupdf.PDF_ENCRYPT_KEEP}
        if s.removes_security:
            return {"encryption": pymupdf.PDF_ENCRYPT_NONE}
        owner = s.owner_password or s.user_password
        return {"encryption": s.method, "user_pw": s.user_password, "owner_pw": owner,
                "permissions": s.permissions}

    def _write(self, path: str | None, garbage: int, security: dict | None = None) -> bytes | None:
        """Save to ``path`` (or return the bytes) with ``security`` (default: the pending security).

        Writing with a different encryption (including none) replaces the *live* document's encryption
        in MuPDF, after which snapshots and reloads with the stored password no longer match (and a
        decrypting export would leave the live document unprotected). So any change of encryption is
        written from a throwaway copy, and the live document keeps its own encryption.
        """
        kwargs = dict(garbage=garbage, deflate=True, **(security or self._save_kwargs()))
        if kwargs["encryption"] == pymupdf.PDF_ENCRYPT_KEEP and self._detached:
            data = self._rebuild_encryption(self._doc.tobytes(garbage=garbage, deflate=True))
            if path is None:
                return data
            Path(path).write_bytes(data)
            return None
        unchanged = kwargs["encryption"] == pymupdf.PDF_ENCRYPT_KEEP or (
            kwargs["encryption"] == pymupdf.PDF_ENCRYPT_NONE and not _has_encryption(self._doc))
        target = self._doc if unchanged else self._load(self._snapshot())
        try:
            if path is None:
                return target.tobytes(**kwargs)
            target.save(path, **kwargs)
            return None
        finally:
            if target is not self._doc:
                target.close()

    def _rebuild_encryption(self, plain: bytes) -> bytes:
        """``plain`` (the detached document's bytes) with the document's original encryption, or
        :class:`SecurityRequired` (also from then on, via :attr:`security_required`)."""
        if self._rebuild_failed:
            raise SecurityRequired()
        try:
            return _encrypt_like(self._template, self._password or "", plain)
        except Exception as e:  # noqa: BLE001
            self._rebuild_failed = True
            raise SecurityRequired() from e

    def save(self, path: str | os.PathLike | None = None) -> Path:
        """Write the document atomically; returns the path written.

        Raises :class:`SecurityRequired` rather than write a protected document without its protection.
        """
        target = Path(path) if path else self.path
        if target is None:
            raise ValueError("No path to save to")
        if self.security_required:
            raise SecurityRequired()
        target.parent.mkdir(parents=True, exist_ok=True)
        fd, tmp = tempfile.mkstemp(prefix=".axentra-", suffix=".pdf", dir=target.parent)
        os.close(fd)
        try:
            self._write(tmp, garbage=3)
            _replace(tmp, target)
        except BaseException:
            Path(tmp).unlink(missing_ok=True)
            raise
        self.path = target
        self.source_was_converted = False
        self._set_modified(False)
        return target

    def to_bytes(self, garbage: int = 3) -> bytes:
        """Unencrypted PDF bytes of the current state (for processing and export). Never persist these
        for a protected document; :meth:`protected_bytes` is for that."""
        return self._write(None, garbage, {"encryption": pymupdf.PDF_ENCRYPT_NONE})

    def protected_bytes(self) -> tuple[bytes, bool] | None:
        """PDF bytes of the current state for storing at rest (auto-recovery), never less protected than
        the document, and whether they are protected. Pending security wins over the original encryption;
        a pending removal still keeps the original encryption, as the file on disk stays protected until
        the user saves. None when the state cannot be protected (:attr:`security_required`)."""
        s = self.security
        if s is not None and not s.removes_security:
            return self._write(None, garbage=1), True
        if (self._detached and not self._rebuild_failed) or _has_encryption(self._doc):
            try:
                return self._write(None, 1, {"encryption": pymupdf.PDF_ENCRYPT_KEEP}), True
            except SecurityRequired:
                pass
        if self.security_required:
            return None
        return self.to_bytes(0), False

    def close(self) -> None:
        self._doc.close()


def _has_encryption(doc: pymupdf.Document) -> bool:
    """The document has an /Encrypt dictionary, whether or not it needs a password to open."""
    try:
        return doc.xref_get_key(-1, "Encrypt")[0] != "null"
    except Exception:  # noqa: BLE001 — no trailer yet (new, empty document)
        return False


def _handler_revision(doc: pymupdf.Document) -> int:
    try:
        kind, value = doc.xref_get_key(-1, "Encrypt/R")
        return int(value) if kind == "int" else 0
    except Exception:  # noqa: BLE001 — malformed /Encrypt
        return 0


def source_bytes(data: bytes, password: str | None = None, name: str = "this file") -> bytes:
    """Unencrypted bytes of another PDF whose content is about to go into a document (Combine, Insert from
    File, Compare). A protected source is checked like a document of its own, also when its open password
    is empty: it needs its open password (:class:`PasswordRequired`) and, unless authenticated as owner,
    permission to copy (:class:`SourceNotPermitted`), as Copy and Export need on an open tab."""
    if not _bytes_encrypted(data):
        return data
    src = PdfDocument(data=data, password=password, detach=False)
    try:
        if not src.allows(Operation.COPY):
            raise SourceNotPermitted(name)
        return src.to_bytes(0)
    finally:
        src.close()


def _bytes_encrypted(data: bytes) -> bool:
    with pymupdf.open(stream=data, filetype="pdf") as d:
        return _has_encryption(d)


def _encrypt_like(original: bytes, password: str, data: bytes) -> bytes:
    """Encrypt ``data`` (an unencrypted PDF) with the security handler, file key and /ID of ``original``.

    The /Encrypt dictionary (O, U, OE, UE, P, Perms) is reused verbatim, so the result opens with exactly
    the same open and permissions passwords and keeps the same permissions, without needing whichever
    password the user did not enter. PyMuPDF cannot do this, so pyHanko supplies the handler and a writer
    that copies a whole document. The result is checked by reopening it; any mismatch raises.
    """
    from pyhanko.pdf_utils import generic
    from pyhanko.pdf_utils.crypt import AuthStatus
    from pyhanko.pdf_utils.crypt.filter_mixins import RC4CryptFilterMixin
    from pyhanko.pdf_utils.reader import PdfFileReader
    from pyhanko.pdf_utils.writer import copy_into_new_writer

    # Take the handler from the reader: building it from the trailer directly fails when /Encrypt is an
    # indirect object (the usual layout outside MuPDF), as that is read through the locked reader.
    # Authenticate on the handler itself: the reader's decrypt() also demands an ISO 32004 MAC whenever
    # the reserved /P bit 13 is clear, which many producers leave clear on files without a MAC.
    src = PdfFileReader(io.BytesIO(original), strict=False)
    handler = src.security_handler
    if handler.authenticate(password, id1=src.document_id[0]).status == AuthStatus.FAILED:
        raise ValueError("cannot authenticate against the document's encryption")
    # pyHanko reads an RC4 crypt filter's /Length as bits although it is in bytes (16 -> 2-byte keys);
    # per-object keys derive from the file key length, so use that.
    for cf in handler.crypt_filter_config.filters():
        if isinstance(cf, RC4CryptFilterMixin) and cf.keylen < 5:
            cf._keylen = len(handler.get_file_encryption_key())
    # Likewise on writing, it would add a MAC for that bit and fail for lack of a KDF salt. Without a salt
    # the original has no MAC, so the copy gets none either.
    if getattr(handler, "_kdf_salt", None) is None and hasattr(handler, "_mac_required"):
        handler._mac_required = False
    writer = copy_into_new_writer(PdfFileReader(io.BytesIO(data), strict=False))
    # RC4/AES-128 file keys depend on the first /ID entry
    writer._document_id = generic.ArrayObject(generic.ByteStringObject(i) for i in src.document_id)
    writer._assign_security_handler(handler)
    out = io.BytesIO()
    writer.write(out)
    result = out.getvalue()
    _check_encrypted_like(original, password, data, result)
    return result


def _check_encrypted_like(original: bytes, password: str, data: bytes, result: bytes) -> None:
    """Raise unless ``result`` opens like ``original`` (same role for ``password``, same permissions and
    method) and holds ``data``'s content (page count and first-page text)."""
    def security(d: pymupdf.Document) -> tuple:
        rc = d.authenticate(password) if d.needs_pass or password else 1
        if not rc:
            raise ValueError("re-encrypted result does not open with the document's password")
        return rc, d.permissions, (d.metadata or {}).get("encryption")

    with pymupdf.open(stream=original, filetype="pdf") as a, pymupdf.open(stream=result, filetype="pdf") as b, \
            pymupdf.open(stream=data, filetype="pdf") as plain:
        if not _has_encryption(b) or security(a) != security(b):
            raise ValueError("re-encrypted result has different security")
        if b.page_count != plain.page_count or (
                plain.page_count and b[0].get_text() != plain[0].get_text()):
            raise ValueError("re-encrypted result cannot be read back")


def _replace(src: str, dst: Path, attempts: int = 10, delay: float = 0.2) -> None:
    """os.replace, retried briefly: on Windows a preview handler, antivirus scan or indexer can hold the
    target open for a moment, which makes the rename fail with PermissionError."""
    for i in range(attempts):
        try:
            os.replace(src, dst)
            return
        except PermissionError:
            if i == attempts - 1:
                raise
            time.sleep(delay)
