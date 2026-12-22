"""Document security: encryption survives every state change (B01), recovery never stores a protected
document decrypted (B02), and permissions are enforced per operation (B03, B08). Fixtures are generated."""

import json
import os

import pymupdf
import pytest

from axentra.core import annotations as an
from axentra.core import editing as ed
from axentra.core import forms, pages
from axentra.core import compare
from axentra.core.document import (
    ALL_PERMISSIONS, EditNotPermitted, Operation, PasswordRequired, PdfDocument, Role, SecurityRequired,
    SecuritySettings, SourceNotPermitted,
)
from axentra.core.recovery import RecoveryStore

METHODS = {
    "aes256": pymupdf.PDF_ENCRYPT_AES_256,
    "aes128": pymupdf.PDF_ENCRYPT_AES_128,
    "rc4-128": pymupdf.PDF_ENCRYPT_RC4_128,
}
SECRET = "AUDIT SECRET"
# Enough for the edits below when authenticated as user, but not everything (so the doc is restricted).
EDITABLE = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_ASSEMBLE


def make_pdf(method=pymupdf.PDF_ENCRYPT_AES_256, user="reader", owner="owner", perms=EDITABLE,
             form=False) -> bytes:
    d = pymupdf.open()
    for i in range(2):
        d.new_page().insert_text((72, 72), f"{SECRET} page {i + 1}", fontsize=14)
    if form:
        w = pymupdf.Widget()
        w.field_type = pymupdf.PDF_WIDGET_TYPE_TEXT
        w.field_name = "name"
        w.rect = pymupdf.Rect(72, 120, 300, 145)
        d[0].add_widget(w)
    kw = {} if method is None else dict(encryption=method, user_pw=user, owner_pw=owner, permissions=perms)
    return d.tobytes(garbage=3, deflate=True, **kw)


def make_hanko_pdf(kind: str, user="reader", owner="owner", perms=EDITABLE) -> bytes:
    """Like make_pdf, but encrypted by pyHanko, which (like Acrobat, qpdf or iText) writes /Encrypt as an
    indirect object; MuPDF writes it directly into the trailer."""
    import io

    from pyhanko.pdf_utils.crypt import StandardSecurityHandler
    from pyhanko.pdf_utils.crypt import StandardSecuritySettingsRevision as Rev
    from pyhanko.pdf_utils.crypt.permissions import StandardPermissions
    from pyhanko.pdf_utils.reader import PdfFileReader
    from pyhanko.pdf_utils.writer import copy_into_new_writer
    w = copy_into_new_writer(PdfFileReader(io.BytesIO(make_pdf(None))))
    p = StandardPermissions.from_uint(perms)
    if kind == "aes256":
        h = StandardSecurityHandler.build_from_pw(owner, desired_user_pass=user, perms=p, pdf_mac=False)
    else:
        h = StandardSecurityHandler.build_from_pw_legacy(
            Rev.RC4_BASIC if kind == "rc4-40" else Rev.RC4_OR_AES128, w.document_id[0], owner.encode(),
            user.encode(), keylen_bytes=5 if kind == "rc4-40" else 16, use_aes128=kind == "aes128", perms=p)
    h._mac_required = False     # /P with the reserved bits clear (common), but no ISO 32004 MAC
    w._assign_security_handler(h)
    out = io.BytesIO()
    w.write(out)
    data = out.getvalue()
    with pymupdf.open(stream=data, filetype="pdf") as d:
        assert d.xref_get_key(-1, "Encrypt")[0] == "xref"
    return data


def check_protection(path_or_bytes, user="reader", owner="owner", perms=EDITABLE, method=None) -> pymupdf.Document:
    """Reopen a written PDF and assert it has exactly the original protection."""
    data = path_or_bytes if isinstance(path_or_bytes, bytes) else open(path_or_bytes, "rb").read()
    d = pymupdf.open(stream=data, filetype="pdf")
    assert d.needs_pass == bool(user)
    assert d.xref_get_key(-1, "Encrypt")[0] != "null"
    if user:
        assert d.authenticate("wrong") == 0
        assert d.authenticate(user) == 2
    assert d.permissions & ALL_PERMISSIONS == perms & ALL_PERMISSIONS   # as seen without the owner password
    if method is not None:
        expected = {pymupdf.PDF_ENCRYPT_AES_256: "256-bit AES", pymupdf.PDF_ENCRYPT_AES_128: "128-bit AES",
                    pymupdf.PDF_ENCRYPT_RC4_128: "128-bit RC4", "aes256": "256-bit AES", "aes128": "128-bit AES",
                    "rc4-128": "128-bit RC4", "rc4-40": "40-bit RC4"}[method]
        assert expected in d.metadata["encryption"]
    owner_view = pymupdf.open(stream=data, filetype="pdf")
    assert owner_view.authenticate(owner) & 4
    _check_pypdf(data, user, owner)
    return d


def _check_pypdf(data: bytes, user: str, owner: str) -> None:
    """Independent check when pypdf is installed (it is optional)."""
    try:
        import pypdf
    except ImportError:
        return
    import io
    r = pypdf.PdfReader(io.BytesIO(data))
    assert r.is_encrypted
    if user:
        assert r.decrypt(user) == pypdf.PasswordType.USER_PASSWORD
    r = pypdf.PdfReader(io.BytesIO(data))
    assert r.decrypt(owner) == pypdf.PasswordType.OWNER_PASSWORD


def text_of(path, password="owner") -> str:
    d = pymupdf.open(path)
    d.authenticate(password)
    return "".join(p.get_text() for p in d)


# ---------------------------------------------------------------------------- B01: state changes
@pytest.mark.parametrize("method", METHODS.values(), ids=METHODS.keys())
@pytest.mark.parametrize("password", ["owner", "reader"])
def test_save_undo_redo_rollback_keep_encryption(tmp_path, method, password):
    doc = PdfDocument(data=make_pdf(method), password=password)
    assert doc.role is (Role.OWNER if password == "owner" else Role.USER)
    assert doc.restricted == (password == "reader")

    pages.rotate_pages(doc, [0], 90)
    doc.save(tmp_path / "save.pdf")
    assert check_protection(tmp_path / "save.pdf", method=method)[0].rotation == 90
    doc.save(tmp_path / "save-as.pdf")
    check_protection(tmp_path / "save-as.pdf", method=method)

    doc.undo()
    doc.save(tmp_path / "undo.pdf")
    assert check_protection(tmp_path / "undo.pdf", method=method)[0].rotation == 0
    doc.redo()
    doc.save(tmp_path / "redo.pdf")
    assert check_protection(tmp_path / "redo.pdf", method=method)[0].rotation == 90

    with pytest.raises(RuntimeError):
        with doc.edit("Failing edit") as d:
            d[1].set_rotation(180)
            raise RuntimeError("boom")
    assert doc.fitz[1].rotation == 0 and doc.role is (Role.OWNER if password == "owner" else Role.USER)
    doc.save(tmp_path / "rollback.pdf")
    check_protection(tmp_path / "rollback.pdf", method=method)


def test_pending_security_survives_undo_and_is_itself_undoable(tmp_path):
    doc = PdfDocument(data=make_pdf(), password="owner")
    new = SecuritySettings(user_password="new-open", owner_password="new-owner", permissions=pymupdf.PDF_PERM_PRINT)
    doc.set_security(new)
    pages.rotate_pages(doc, [0], 90)
    doc.undo()                       # undoing an edit keeps the pending security
    assert doc.security == new
    doc.save(tmp_path / "new.pdf")
    check_protection(tmp_path / "new.pdf", "new-open", "new-owner", pymupdf.PDF_PERM_PRINT)
    assert doc.undo_label == "Change security"
    doc.undo()                       # undoing the security change restores the original protection
    assert doc.security is None
    doc.save(tmp_path / "original.pdf")
    check_protection(tmp_path / "original.pdf")
    doc.redo()
    assert doc.security == new


@pytest.mark.parametrize("method", METHODS.values(), ids=METHODS.keys())
@pytest.mark.parametrize("password", ["owner", "reader"])
def test_replace_content_keeps_both_passwords(tmp_path, method, password):
    doc = PdfDocument(data=make_pdf(method), password=password)
    with pymupdf.open(stream=doc.to_bytes(), filetype="pdf") as processed:   # e.g. an OCR result
        processed[0].insert_text((72, 300), "RECOGNISED LAYER")
        result = processed.tobytes()
    doc.replace_content("OCR", result)
    assert doc.security is None      # no user == owner fallback
    doc.save(tmp_path / "ocr.pdf")
    check_protection(tmp_path / "ocr.pdf", method=method)
    assert "RECOGNISED LAYER" in text_of(tmp_path / "ocr.pdf")
    doc.undo()
    doc.save(tmp_path / "ocr-undone.pdf")
    check_protection(tmp_path / "ocr-undone.pdf", method=method)
    assert "RECOGNISED LAYER" not in text_of(tmp_path / "ocr-undone.pdf")


@pytest.mark.parametrize("kind", ["aes256", "aes128", "rc4-128", "rc4-40"])
@pytest.mark.parametrize("password", ["owner", "reader"])
def test_replace_content_with_indirect_encrypt_dictionary(tmp_path, kind, password):
    """Re-encryption must also work for /Encrypt as an indirect object (most producers other than MuPDF)."""
    src = make_hanko_pdf(kind)
    with pymupdf.open(stream=src, filetype="pdf") as d:
        d.authenticate("reader")
        perms = d.permissions              # pyHanko sets the bits revision 2 lacks
    doc = PdfDocument(data=src, password=password)
    with pymupdf.open(stream=doc.to_bytes(), filetype="pdf") as processed:
        processed[0].insert_text((72, 300), "RECOGNISED LAYER")
        result = processed.tobytes()
    doc.replace_content("OCR", result)
    assert not doc.security_required and doc.security is None
    doc.save(tmp_path / "ocr.pdf")
    check_protection(tmp_path / "ocr.pdf", perms=perms, method=kind)
    assert "RECOGNISED LAYER" in text_of(tmp_path / "ocr.pdf")
    pages.rotate_pages(doc, [0], 90)                # the re-encrypted state snapshots and reloads too
    doc.undo()
    doc.save(tmp_path / "undo.pdf")
    check_protection(tmp_path / "undo.pdf", perms=perms, method=kind)


def test_replace_content_refuses_silent_downgrade(tmp_path, monkeypatch):
    import axentra.core.document as document

    def fail(*a, **k):
        raise ValueError("unsupported handler")
    monkeypatch.setattr(document, "_encrypt_like", fail)
    doc = PdfDocument(data=make_pdf(), password="reader")
    doc.replace_content("Optimize", doc.to_bytes())
    assert doc.security_required
    with pytest.raises(SecurityRequired):
        doc.save(tmp_path / "x.pdf")
    assert not (tmp_path / "x.pdf").exists()
    assert doc.protected_bytes() is None            # nor parked decrypted for recovery
    doc.undo()                                        # back to the encrypted state: saving is fine again
    doc.save(tmp_path / "undone.pdf")
    check_protection(tmp_path / "undone.pdf")
    doc.redo()
    doc.unlock("owner")
    doc.set_security(SecuritySettings(user_password="a", owner_password="b", permissions=pymupdf.PDF_PERM_PRINT))
    doc.save(tmp_path / "explicit.pdf")             # explicit security resolves it
    check_protection(tmp_path / "explicit.pdf", "a", "b", pymupdf.PDF_PERM_PRINT)


# ---------------------------------------------------------------------------- B02: recovery
def test_recovery_store_round_trip_keeps_protection(tmp_path):
    doc = PdfDocument(data=make_pdf(), password="owner")
    pages.rotate_pages(doc, [0], 90)
    data, protected = doc.protected_bytes()
    assert protected
    store = RecoveryStore(tmp_path / "recovery")
    store.save("abc", data, original_path=None, name="secret.pdf", protected=True)
    (item,) = store.pending()
    assert item.protected
    at_rest = check_protection(item.data_path)       # encrypted at rest with the original passwords
    with pymupdf.open(item.data_path) as raw:
        assert raw.needs_pass and raw.authenticate("") == 0
    with pytest.raises(PasswordRequired):
        PdfDocument(data=item.data_path.read_bytes())
    restored = PdfDocument(data=item.data_path.read_bytes(), password="reader")
    assert restored.is_encrypted and restored.restricted and restored.fitz[0].rotation == 90
    restored.save(tmp_path / "restored.pdf")
    check_protection(tmp_path / "restored.pdf")
    assert at_rest[0].rotation == 90


def test_recovery_uses_pending_security(tmp_path):
    doc = PdfDocument(data=make_pdf(None))
    doc.set_security(SecuritySettings(user_password="fresh", owner_password="boss", permissions=0))
    data, protected = doc.protected_bytes()
    assert protected
    check_protection(data, "fresh", "boss", 0)


def test_ui_autosave_and_recovery_prompt_for_password(win, tmp_path, monkeypatch, qtbot):
    from PySide6.QtWidgets import QInputDialog, QMessageBox
    path = tmp_path / "locked.pdf"
    path.write_bytes(make_pdf())
    tab = win.add_document(PdfDocument(path, password="owner"))
    pages.rotate_pages(tab.doc, [0], 90)
    win._autosave()
    (item,) = win.recovery.pending()
    assert item.protected
    check_protection(item.data_path)
    meta = item.data_path.with_suffix(".json")
    stored = json.loads(meta.read_text(encoding="utf-8"))
    assert stored["protected"] is True
    stored["pid"] = -1                                # pretend it was left behind by a crashed session
    meta.write_text(json.dumps(stored), encoding="utf-8")

    asked = []
    monkeypatch.setattr(QMessageBox, "question", lambda *a, **k: QMessageBox.StandardButton.Yes)
    monkeypatch.setattr(QInputDialog, "getText", lambda *a, **k: asked.append(a[2]) or ("reader", True))
    before = win.tabs.count()
    win.offer_recovery()
    assert asked and "password" in asked[0]
    assert win.tabs.count() == before + 1
    recovered = win.tabs.widget(win.tabs.count() - 1).doc
    assert recovered.is_encrypted and recovered.fitz[0].rotation == 90
    recovered.save(tmp_path / "recovered.pdf")
    check_protection(tmp_path / "recovered.pdf")


def test_ui_recovery_cancelled_password_keeps_data(win, tmp_path, monkeypatch):
    from PySide6.QtWidgets import QInputDialog, QMessageBox
    data, _ = PdfDocument(data=make_pdf(), password="owner").protected_bytes()
    win.recovery.save("left", data, original_path=None, name="locked.pdf", protected=True)
    meta = win.recovery.folder / "left.json"
    stored = json.loads(meta.read_text(encoding="utf-8"))
    stored["pid"] = -1
    meta.write_text(json.dumps(stored), encoding="utf-8")
    monkeypatch.setattr(QMessageBox, "question", lambda *a, **k: QMessageBox.StandardButton.Yes)
    monkeypatch.setattr(QInputDialog, "getText", lambda *a, **k: ("", False))
    told = []
    monkeypatch.setattr(QMessageBox, "information", lambda *a, **k: told.append(a[2]))
    before = win.tabs.count()
    win.offer_recovery()
    assert win.tabs.count() == before and "kept" in told[0]
    assert [p.id for p in win.recovery.pending(exclude_pid=os.getpid())] == ["left"]


# ---------------------------------------------------------------------------- B03 / B08: permissions
def test_empty_open_password_still_enforces_permissions(tmp_path):
    src = make_pdf(user="", perms=pymupdf.PDF_PERM_PRINT)
    doc = PdfDocument(data=src)                    # opens without a password ...
    assert doc.is_encrypted and doc.role is Role.USER and doc.restricted
    for op in (Operation.ASSEMBLE, Operation.MODIFY, Operation.ANNOTATE, Operation.COPY, Operation.FILL_FORMS):
        assert not doc.allows(op)
    assert doc.allows(Operation.PRINT)
    with pytest.raises(EditNotPermitted) as e:     # ... but owner-only restrictions apply
        pages.rotate_pages(doc, [0], 90)
    assert "pages" in str(e.value)
    with pytest.raises(EditNotPermitted):
        doc.set_security(SecuritySettings(method=pymupdf.PDF_ENCRYPT_NONE))
    assert not doc.unlock("wrong")
    assert doc.unlock("owner") and not doc.restricted and doc.role is Role.OWNER
    pages.rotate_pages(doc, [0], 90)
    doc.undo()
    doc.redo()
    doc.save(tmp_path / "out.pdf")
    check_protection(tmp_path / "out.pdf", user="", perms=pymupdf.PDF_PERM_PRINT)
    assert PdfDocument(tmp_path / "out.pdf").restricted


def test_owner_password_on_empty_open_password_document():
    doc = PdfDocument(data=make_pdf(user="", perms=pymupdf.PDF_PERM_PRINT), password="owner")
    assert doc.role is Role.OWNER and not doc.restricted
    pages.rotate_pages(doc, [0], 90)


def test_copy_and_export_refused_without_copy_permission(win, tmp_path, monkeypatch, qtbot):
    from PySide6.QtGui import QGuiApplication
    from PySide6.QtWidgets import QMessageBox
    path = tmp_path / "nocopy.pdf"
    path.write_bytes(make_pdf(perms=pymupdf.PDF_PERM_PRINT))
    tab = win.add_document(PdfDocument(path, password="reader"))
    win.tabs.setCurrentWidget(tab)
    doc, view = tab.doc, tab.view
    view.select_all_on_page()
    assert SECRET in view.selected_text()
    QGuiApplication.clipboard().setText("untouched")
    with pytest.raises(EditNotPermitted) as e:
        view.copy_selection()
    assert e.value.operation is Operation.COPY
    warnings = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    win.copy_text()
    assert QGuiApplication.clipboard().text() == "untouched"
    assert warnings and "copying" in warnings[-1]

    with pytest.raises(EditNotPermitted):
        pages.extract_pages(doc, [0], tmp_path / "extract.pdf")
    with pytest.raises(EditNotPermitted):
        pages.split_document(doc, 1, tmp_path / "split")
    assert not (tmp_path / "extract.pdf").exists()
    with pytest.raises(EditNotPermitted):
        ed.extract_image(doc, 1)         # refused before the xref is even looked at
    convert = win._feature("Convert")
    with pytest.raises(EditNotPermitted):
        convert._source_bytes()
    n = len(warnings)
    convert.export("text")          # refused before any dialog opens
    convert.to_pdfa()
    win.extract_pages()
    win.split_document()
    assert len(warnings) == n + 4

    # Printing is allowed here; a print-forbidding document refuses with a message.
    tab2 = win.add_document(PdfDocument(data=make_pdf(perms=pymupdf.PDF_PERM_COPY), password="reader"))
    win.tabs.setCurrentWidget(tab2)
    win.print_document()
    assert "printing" in warnings[-1]
    # Owner authentication lifts the restrictions.
    assert doc.unlock("owner")
    win.tabs.setCurrentWidget(tab)
    view.select_all_on_page()
    win.copy_text()
    assert SECRET in QGuiApplication.clipboard().text()


def test_form_filling_allowed_when_only_form_permitted(tmp_path):
    """B08: PDF_PERM_FORM alone allows filling but not other changes."""
    doc = PdfDocument(data=make_pdf(perms=pymupdf.PDF_PERM_FORM, form=True), password="reader")
    assert doc.restricted and doc.allows(Operation.FILL_FORMS)
    (field,) = forms.list_fields(doc)
    forms.set_field_value(doc, field.page, field.xref, "Jane")
    with pytest.raises(EditNotPermitted):
        pages.rotate_pages(doc, [0], 90)
    with pytest.raises(EditNotPermitted):
        an.add_note(doc, 0, pymupdf.Point(100, 100), "note")
    with pytest.raises(EditNotPermitted):
        forms.create_field(doc, 0, pymupdf.Rect(72, 200, 200, 220), "text")
    with pytest.raises(EditNotPermitted):
        forms.flatten_forms(doc)
    doc.save(tmp_path / "filled.pdf")
    check_protection(tmp_path / "filled.pdf", perms=pymupdf.PDF_PERM_FORM)
    with pymupdf.open(tmp_path / "filled.pdf") as d:
        d.authenticate("reader")
        assert next(d[0].widgets()).field_value == "Jane"


def test_annotate_permission_allows_comments_and_forms_only(tmp_path):
    doc = PdfDocument(data=make_pdf(perms=pymupdf.PDF_PERM_ANNOTATE, form=True), password="reader")
    an.add_note(doc, 0, pymupdf.Point(100, 100), "note")
    (field,) = forms.list_fields(doc)
    forms.set_field_value(doc, field.page, field.xref, "x")     # bit 6 also allows filling
    with pytest.raises(EditNotPermitted):
        forms.create_field(doc, 0, pymupdf.Rect(72, 200, 200, 220), "text")   # needs bits 4 and 6
    with pytest.raises(EditNotPermitted):
        ed.add_text(doc, 0, pymupdf.Rect(72, 400, 300, 430), "x")       # page content needs bit 4


# ---------------------------------------------------------------------------- unencrypted: unchanged
def test_unencrypted_documents_unchanged(tmp_path):
    doc = PdfDocument(data=make_pdf(None))
    assert doc.role is Role.NONE and not doc.restricted and not doc.is_encrypted
    assert all(doc.allows(op) for op in Operation)
    pages.rotate_pages(doc, [0], 90)
    doc.undo()
    doc.replace_content("Optimize", doc.to_bytes())
    data, protected = doc.protected_bytes()
    assert not protected and not pymupdf.open(stream=data, filetype="pdf").needs_pass
    doc.save(tmp_path / "plain.pdf")
    with pymupdf.open(tmp_path / "plain.pdf") as d:
        assert not d.needs_pass and d.metadata.get("encryption") is None
    doc.set_security(SecuritySettings(method=pymupdf.PDF_ENCRYPT_NONE))
    doc.save(tmp_path / "plain2.pdf")
    assert not pymupdf.open(tmp_path / "plain2.pdf").needs_pass


def test_exports_and_new_security_do_not_change_the_live_encryption(tmp_path):
    """MuPDF replaces a document's in-memory encryption when it is written with another one, so exporting
    decrypted bytes or saving with new passwords must not touch the live document."""
    doc = PdfDocument(data=make_pdf(), password="reader")
    doc.to_bytes()                                   # export / OCR / optimize input
    doc.save(tmp_path / "after-export.pdf")
    check_protection(tmp_path / "after-export.pdf")

    doc.unlock("owner")
    doc.set_security(SecuritySettings(user_password="n", owner_password="o2", permissions=pymupdf.PDF_PERM_PRINT))
    doc.protected_bytes()                            # autosave with pending security
    doc.save(tmp_path / "new.pdf")
    check_protection(tmp_path / "new.pdf", "n", "o2", pymupdf.PDF_PERM_PRINT)
    pages.rotate_pages(doc, [0], 90)                 # snapshots and reloads still work afterwards
    doc.undo()
    doc.undo()                                       # the security change
    doc.save(tmp_path / "back.pdf")
    check_protection(tmp_path / "back.pdf")


def test_new_security_on_unencrypted_document_then_undo(tmp_path):
    doc = PdfDocument(data=make_pdf(None))
    doc.set_security(SecuritySettings(user_password="u", owner_password="o", permissions=pymupdf.PDF_PERM_PRINT))
    doc.save(tmp_path / "secured.pdf")
    check_protection(tmp_path / "secured.pdf", "u", "o", pymupdf.PDF_PERM_PRINT)
    pages.rotate_pages(doc, [0], 90)
    doc.undo()
    doc.undo()
    assert doc.security is None and not doc.is_encrypted
    doc.save(tmp_path / "plain.pdf")
    assert not pymupdf.open(tmp_path / "plain.pdf").needs_pass


def test_ui_save_refuses_downgrade_with_prompt(win, tmp_path, monkeypatch):
    from PySide6.QtWidgets import QMessageBox

    import axentra.core.document as document
    monkeypatch.setattr(document, "_encrypt_like", lambda *a: (_ for _ in ()).throw(ValueError("unsupported")))
    path = tmp_path / "locked.pdf"
    path.write_bytes(make_pdf())
    original = path.read_bytes()
    tab = win.add_document(PdfDocument(path, password="owner"))
    tab.doc.replace_content("Optimize", tab.doc.to_bytes())
    shown = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: shown.append(a[2]) or QMessageBox.StandardButton.Cancel)
    assert not win.save(tab)
    assert shown and "protect" in shown[0].lower()
    assert path.read_bytes() == original and tab.doc.modified


def test_autosave_keeps_protected_copy_when_state_cannot_be_protected(win, tmp_path, monkeypatch):
    import axentra.core.document as document
    tab = win.add_document(PdfDocument(data=make_pdf(), password="owner"))
    pages.rotate_pages(tab.doc, [0], 90)
    win._autosave()
    (item,) = win.recovery.pending()
    parked = item.data_path.read_bytes()
    monkeypatch.setattr(document, "_encrypt_like", lambda *a: (_ for _ in ()).throw(ValueError("unsupported")))
    tab.doc.replace_content("Optimize", tab.doc.to_bytes())
    win._autosave()                                   # the rebuild fails: nothing is parked decrypted
    assert tab.doc.security_required
    (item,) = win.recovery.pending()                  # the earlier encrypted copy is kept, unchanged
    assert item.data_path.read_bytes() == parked
    check_protection(item.data_path)


def test_ui_recovery_accepts_password_after_several_wrong_ones(win, monkeypatch):
    from PySide6.QtWidgets import QInputDialog, QMessageBox
    data, _ = PdfDocument(data=make_pdf(), password="owner").protected_bytes()
    win.recovery.save("left", data, original_path=None, name="locked.pdf", protected=True)
    meta = win.recovery.folder / "left.json"
    stored = json.loads(meta.read_text(encoding="utf-8"))
    stored["pid"] = -1
    meta.write_text(json.dumps(stored), encoding="utf-8")
    monkeypatch.setattr(QMessageBox, "question", lambda *a, **k: QMessageBox.StandardButton.Yes)
    answers = iter(["a", "b", "c", "reader"])
    prompts = []
    monkeypatch.setattr(QInputDialog, "getText", lambda *a, **k: prompts.append(a[2]) or (next(answers), True))
    before = win.tabs.count()
    win.offer_recovery()
    assert win.tabs.count() == before + 1 and len(prompts) == 4
    assert all("locked.pdf" in p for p in prompts)
    assert win.tabs.widget(win.tabs.count() - 1).doc.is_encrypted


# ---------------------------------------------------------------------------- other files as sources
def restricted_source(tmp_path, perms=pymupdf.PDF_PERM_PRINT, name="restricted.pdf"):
    """Empty open password: opens without asking, but the owner-only restrictions apply."""
    path = tmp_path / name
    path.write_bytes(make_pdf(user="", perms=perms))
    return path


def test_combine_insert_compare_refuse_sources_that_forbid_copying(tmp_path):
    path = restricted_source(tmp_path)
    data = path.read_bytes()
    with pytest.raises(SourceNotPermitted):
        pages.merge_files([path])
    with pytest.raises(SourceNotPermitted):
        pages.merge_files([data])
    host = PdfDocument(data=make_pdf(None))
    with pytest.raises(SourceNotPermitted):
        pages.insert_from_file(host, path, 1)
    assert host.page_count == 2 and not host.modified
    plain = make_pdf(None)
    with pytest.raises(SourceNotPermitted):
        compare.compare_text(data, plain)
    with pytest.raises(SourceNotPermitted):
        compare.build_report(data, compare.compare_text(plain, plain), "a", "b")
    with pytest.raises(SourceNotPermitted):
        compare.visual_compare(plain, data)
    # An open password is asked for as on opening; the owner password lifts the copy restriction.
    locked = tmp_path / "locked.pdf"
    locked.write_bytes(make_pdf(perms=pymupdf.PDF_PERM_PRINT))
    with pytest.raises(PasswordRequired):
        pages.read_source(locked)
    with pytest.raises(SourceNotPermitted):
        pages.read_source(locked, "reader")
    for source in (path, locked):
        decrypted = pages.read_source(source, "owner")
        merged = pages.merge_files([decrypted])
        assert SECRET in pymupdf.open(stream=merged, filetype="pdf")[0].get_text()
        assert pages.insert_from_file(host, decrypted, 0) == 2
        compare.compare_text(decrypted, plain)
    # Sources that allow copying, and unprotected files, need nothing.
    allowed = restricted_source(tmp_path, pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_COPY, "allowed.pdf")
    (tmp_path / "plain.pdf").write_bytes(plain)
    merged = pages.merge_files([allowed, tmp_path / "plain.pdf"])
    with pymupdf.open(stream=merged, filetype="pdf") as d:
        assert d.page_count == 4 and SECRET in d[0].get_text()


def test_ui_combine_insert_compare_ask_for_source_passwords(win, tmp_path, monkeypatch):
    from PySide6.QtWidgets import QFileDialog, QInputDialog

    from axentra.ui import main_window
    from axentra.ui.features import review
    path = restricted_source(tmp_path)
    monkeypatch.setattr(QFileDialog, "getOpenFileNames", lambda *a, **k: ([str(path)], ""))
    monkeypatch.setattr(QFileDialog, "getOpenFileName", lambda *a, **k: (str(path), ""))
    monkeypatch.setattr(main_window.InsertPositionDialog, "exec", lambda self: True)
    prompts = []
    answer = [("", False)]
    monkeypatch.setattr(QInputDialog, "getText", lambda *a, **k: prompts.append(a[2]) or answer[0])

    class FakeCompare:
        def __init__(self, *a):
            self.old = self.new = type("Edit", (), {"text": lambda _s: str(path)})()
            self.text_mode = type("Check", (), {"isChecked": lambda _s: True})()

        def exec(self):
            return True
    monkeypatch.setattr(review, "CompareDialog", FakeCompare)

    host = win.add_document(PdfDocument(data=make_pdf(None)))
    win.tabs.setCurrentWidget(host)
    n = win.tabs.count()
    win.combine_files()                       # each route stops at the permissions prompt (cancelled)
    win.insert_from_file()
    win._feature("Review").compare()
    assert len(prompts) == 3 and all("copying" in p for p in prompts)
    assert win.tabs.count() == n and host.doc.page_count == 2 and not host.doc.modified

    answer[0] = ("owner", True)               # the permissions password lifts it
    win.combine_files()
    assert win.tabs.count() == n + 1
    assert SECRET in win.tabs.widget(n).doc.fitz[0].get_text()
    # The same file open in a tab as owner supplies its password without asking.
    win.add_document(PdfDocument(path, password="owner"))
    win.tabs.setCurrentWidget(host)
    asked = len(prompts)
    win.insert_from_file()
    assert len(prompts) == asked and host.doc.page_count == 4


# ---------------------------------------------------------------------------- copy restrictions elsewhere
def test_markup_comments_omit_text_when_copying_forbidden():
    doc = PdfDocument(data=make_pdf(user="", perms=pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_ANNOTATE))
    rect = pymupdf.Rect(60, 50, 300, 80)
    an.add_text_markup(doc, 0, "highlight", [rect])
    assert [c.contents for c in an.list_comments(doc)] == [""]
    with pytest.raises(EditNotPermitted):
        an.summarize_comments(doc)
    assert doc.unlock("owner")
    an.add_text_markup(doc, 0, "underline", [rect])
    assert any(SECRET in c.contents for c in an.list_comments(doc))
    plain = PdfDocument(data=make_pdf(None))     # unchanged for unprotected documents
    an.add_text_markup(plain, 0, "highlight", [rect])
    assert SECRET in an.list_comments(plain)[0].contents
    an.summarize_comments(plain)


def test_ui_summarize_and_edit_text_refused(win, monkeypatch):
    from PySide6.QtWidgets import QMessageBox
    tab = win.add_document(PdfDocument(data=make_pdf(user="", perms=pymupdf.PDF_PERM_PRINT)))
    win.tabs.setCurrentWidget(tab)
    warnings = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    n = win.tabs.count()
    win._feature("Review").summarize()
    assert win.tabs.count() == n and "copying" in warnings[-1]
    win.actions_["edit_text"].trigger()          # refused before any page text is shown
    assert "changing" in warnings[-1]
    assert tab.view.interaction is None and not win.actions_["edit_text"].isChecked()
    edit = win._feature("Edit")
    opened = []
    monkeypatch.setattr(type(edit.text_editor), "open", lambda *a: opened.append(a))
    edit._edit_block(0, None, None)
    assert not opened


# ---------------------------------------------------------------------------- revision 2 handlers
def test_rc4_40_assemble_follows_modify_bit():
    """Revision 2 (40-bit RC4) has no bits 9-12: bit 4 governs assembling pages, bit 6 filling forms."""
    perms = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_ANNOTATE
    doc = PdfDocument(data=make_pdf(pymupdf.PDF_ENCRYPT_RC4_40, perms=perms), password="reader")
    assert doc.role is Role.USER and doc.allows(Operation.ASSEMBLE) and doc.allows(Operation.FILL_FORMS)
    assert not doc.allows(Operation.COPY)
    pages.rotate_pages(doc, [0], 90)
    no_modify = PdfDocument(data=make_pdf(pymupdf.PDF_ENCRYPT_RC4_40, perms=pymupdf.PDF_PERM_PRINT),
                            password="reader")
    assert not no_modify.allows(Operation.ASSEMBLE) and not no_modify.allows(Operation.FILL_FORMS)
    r3 = PdfDocument(data=make_pdf(pymupdf.PDF_ENCRYPT_RC4_128, perms=perms), password="reader")
    assert not r3.allows(Operation.ASSEMBLE)      # revision 3+ keeps bit 11 separate


# ---------------------------------------------------------------------------- review follow-ups
NO_COPY = (pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_ANNOTATE | pymupdf.PDF_PERM_FORM
           | pymupdf.PDF_PERM_ASSEMBLE)   # the usual "no copying" setting: everything but bit 5


def _key(widget, key, modifiers):
    """Send a key the way a user would: ShortcutOverride first (where window shortcuts compete), then press."""
    from PySide6.QtCore import QEvent
    from PySide6.QtGui import QKeyEvent
    from PySide6.QtWidgets import QApplication
    for kind in (QEvent.Type.ShortcutOverride, QEvent.Type.KeyPress):
        QApplication.sendEvent(widget, QKeyEvent(kind, key, modifiers))


@pytest.mark.parametrize("perms", [NO_COPY, NO_COPY | pymupdf.PDF_PERM_COPY], ids=["no-copy", "copy"])
def test_ui_edit_text_editor_not_copyable_without_copy_permission(win, perms):
    from PySide6.QtCore import Qt
    from PySide6.QtGui import QGuiApplication

    from axentra.ui.features import edit as edit_mod
    copyable = bool(perms & pymupdf.PDF_PERM_COPY)
    tab = win.add_document(PdfDocument(data=make_pdf(user="", perms=perms)))
    win.tabs.setCurrentWidget(tab)
    assert tab.doc.allows(Operation.MODIFY) and tab.doc.allows(Operation.COPY) == copyable
    win.actions_["edit_text"].trigger()                    # editing is allowed (MODIFY)
    assert win.actions_["edit_text"].isChecked()
    edit = win._feature("Edit")
    block = next(b for b in ed.text_blocks(tab.doc, 0) if SECRET in b.text)
    edit._edit_block(0, block, None)
    box = edit.text_editor.box
    assert box is not None and SECRET in box.toPlainText()
    clip = QGuiApplication.clipboard()
    clip.setText("untouched")
    box.selectAll()
    box.copy()                                             # the programmatic route
    assert (SECRET in clip.text()) == copyable
    clip.setText("untouched")
    box.selectAll()
    _key(box, Qt.Key.Key_C, Qt.KeyboardModifier.ControlModifier)
    assert (SECRET in clip.text()) == copyable
    assert (box.createMimeDataFromSelection().text() != "") == copyable   # drag and drop use this too
    names = {a.objectName() for a in box.copy_safe_menu().actions()}
    assert ("edit-copy" in names) == copyable and ("edit-cut" in names) == copyable
    assert "edit-paste" in names
    box.selectAll()
    box.insertPlainText("x")                               # editing still works
    assert box.toPlainText() == "x"
    # The classic dialog (Font, Size and Colour) shows the same text, as copyable as the editor.
    dlg = edit_mod.EditTextDialog(block, win, copyable=box.copyable)
    clip.setText("untouched")
    dlg.text.selectAll()
    dlg.text.copy()
    assert (SECRET in clip.text()) == copyable
    names = {a.objectName() for a in dlg.text.copy_safe_menu().actions()}
    assert ("edit-copy" in names) == copyable
    edit.text_editor.close(commit=False)


@pytest.mark.parametrize("perms", [pymupdf.PDF_PERM_PRINT, pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_COPY],
                         ids=["no-copy", "copy"])
def test_ui_find_seeded_from_selection_only_when_copying_allowed(win, perms):
    tab = win.add_document(PdfDocument(data=make_pdf(user="", perms=perms)))
    win.tabs.setCurrentWidget(tab)
    win.find_bar.edit.setText("")
    tab.view.select_all_on_page()
    assert SECRET in tab.view.selected_text()
    win.actions_["find"].trigger()
    assert (SECRET in win.find_bar.edit.text()) == bool(perms & pymupdf.PDF_PERM_COPY)


@pytest.mark.parametrize("method", METHODS.values(), ids=METHODS.keys())
@pytest.mark.parametrize("password", ["owner", "reader"])
def test_snapshots_stay_decrypted_in_memory_and_writes_rebuild_encryption(tmp_path, method, password):
    """Snapshots must not re-encrypt the whole file on every edit (seconds on large AES files): the live
    document is a decrypted copy, and only writes at rest rebuild the original encryption."""
    from axentra.core.document import _bytes_encrypted
    doc = PdfDocument(data=make_pdf(method), password=password)
    assert doc._detached and not doc.fitz.needs_pass and doc.fitz.xref_get_key(-1, "Encrypt")[0] == "null"
    pages.rotate_pages(doc, [0], 90)
    assert not _bytes_encrypted(doc._undo[-1].data)        # in memory only, never written out
    data, protected = doc.protected_bytes()                 # auto-recovery: encrypted at rest
    assert protected
    check_protection(data, method=method)
    doc.save(tmp_path / "out.pdf")
    assert check_protection(tmp_path / "out.pdf", method=method)[0].rotation == 90
    # What the file says about itself is still reported (Document Properties, accessibility check).
    assert doc.encryption_method
    if password == "reader":
        assert doc.file_permissions & ALL_PERMISSIONS == EDITABLE
    plain = PdfDocument(data=make_pdf(None))                # unprotected documents are not affected
    assert not plain._detached and plain._template is None


def test_unsupported_rebuild_keeps_mupdf_encryption(tmp_path, monkeypatch):
    """When the encryption cannot be rebuilt for a file, it is edited encrypted (slower, but exact)."""
    import axentra.core.document as document
    from axentra.core.document import _bytes_encrypted
    monkeypatch.setattr(document, "_encrypt_like", lambda *a: (_ for _ in ()).throw(ValueError("unsupported")))
    doc = PdfDocument(data=make_pdf(), password="reader")
    assert not doc._detached and doc.fitz.xref_get_key(-1, "Encrypt")[0] != "null"
    pages.rotate_pages(doc, [0], 90)
    assert _bytes_encrypted(doc._undo[-1].data)
    doc.undo()
    doc.redo()
    doc.save(tmp_path / "out.pdf")
    assert check_protection(tmp_path / "out.pdf")[0].rotation == 90
    assert doc.unlock("owner") and doc.role is Role.OWNER


def test_ui_source_password_prompts_name_the_right_problem(win, tmp_path, monkeypatch):
    from PySide6.QtWidgets import QInputDialog
    path = tmp_path / "r.pdf"
    path.write_bytes(make_pdf(perms=pymupdf.PDF_PERM_PRINT))      # open password "reader", print only
    prompts, answers = [], []
    monkeypatch.setattr(QInputDialog, "getText",
                        lambda *a, **k: prompts.append(a[2]) or (answers.pop(0) if answers else ("", False)))
    # Case 1: the tab's password is tried silently and works; only copying is missing.
    tab = win.add_document(PdfDocument(path, password="reader"))
    assert win.read_source(path, "Combine Files") is None
    assert len(prompts) == 1 and "did not work" not in prompts[0]
    assert "open password was accepted" in prompts[0] and "permissions password" in prompts[0]
    # Case 2: no tab. A wrong open password, the right one, a wrong permissions password, the right one.
    win.tabs.removeTab(win.tabs.indexOf(tab))
    prompts.clear()
    answers[:] = [("wrong", True), ("reader", True), ("nope", True), ("owner", True)]
    assert win.read_source(path, "Combine Files")
    assert len(prompts) == 4
    assert "did not work" not in prompts[0] and "password protected" in prompts[0]
    assert prompts[1].startswith("That password did not work")           # "wrong" was typed and failed
    assert "open password was accepted" in prompts[2] and "did not work" not in prompts[2]
    assert prompts[3].startswith("That password did not work")           # "nope" opens nothing


def test_ui_optimize_and_ocr_refused_before_processing(win, monkeypatch):
    from PySide6.QtWidgets import QMessageBox

    from axentra.ui.features import convert as convert_mod
    from axentra.ui.features import share as share_mod
    perms = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_COPY
    tab = win.add_document(PdfDocument(data=make_pdf(user="", perms=perms)))
    win.tabs.setCurrentWidget(tab)
    warnings, started = [], []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    monkeypatch.setattr(share_mod.OptimizeDialog, "exec", lambda self: started.append("optimize") or False)
    monkeypatch.setattr(convert_mod, "ocr_languages", lambda *a: started.append("ocr") or ["eng"])
    monkeypatch.setattr(convert_mod.OcrDialog, "exec", lambda self: started.append("ocr dialog") or False)
    win._feature("Share").optimize()
    win._feature("Convert").run_ocr()
    assert not started
    assert len(warnings) == 2 and all("changing its content" in w for w in warnings)


@pytest.mark.parametrize("perms", [NO_COPY, NO_COPY | pymupdf.PDF_PERM_COPY], ids=["no-copy", "copy"])
def test_ui_edit_text_overflow_fallback_respects_copy_permission(win, perms, monkeypatch):
    """An edit that doesn't fit falls back to the clipboard when the editor is torn down; the editor
    starts with the page's own text, so on a no-copy document that fallback must not run."""
    from PySide6.QtCore import Qt
    from PySide6.QtGui import QGuiApplication
    from PySide6.QtWidgets import QMessageBox

    copyable = bool(perms & pymupdf.PDF_PERM_COPY)
    warnings = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a, **k: warnings.append(a[2]))
    tab = win.add_document(PdfDocument(data=make_pdf(user="", perms=perms)))
    win.tabs.setCurrentWidget(tab)
    win.actions_["edit_text"].trigger()
    edit = win._feature("Edit")
    block = next(b for b in ed.text_blocks(tab.doc, 0) if SECRET in b.text)
    too_long = block.text + "".join(f"\nline {i}" for i in range(400))
    clip = QGuiApplication.clipboard()

    # Torn down straight away (scroll, zoom, tab change, leaving the tool): the full warning.
    edit._edit_block(0, block, None)
    edit.text_editor.box.setPlainText(too_long)
    clip.setText("untouched")
    edit.text_editor.close(commit=True, keep_on_failure=False)
    assert edit.text_editor.box is None and not tab.doc.modified
    assert (clip.text() == too_long) == copyable and (SECRET in clip.text()) == copyable
    assert ("copied to the clipboard" in warnings[-1]) == copyable

    # Refused by Ctrl+Enter (stays open), then the view zooms: the already-rejected branch.
    edit._edit_block(0, block, None)
    edit.text_editor.box.setPlainText(too_long)
    clip.setText("untouched")
    _key(edit.text_editor.box, Qt.Key.Key_Return, Qt.KeyboardModifier.ControlModifier)
    assert edit.text_editor.box is not None and clip.text() == "untouched"
    tab.view.set_zoom(3.0)
    assert edit.text_editor.box is None and not tab.doc.modified
    assert (SECRET in clip.text()) == copyable
    assert ("copied to the clipboard" in win.status_msg.text()) == copyable
