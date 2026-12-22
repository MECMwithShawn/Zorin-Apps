import datetime as dt
import io

import pymupdf
import pytest
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

from axentra.core import forms as fm
from axentra.core import signatures as sg
from axentra.core.document import PdfDocument


def test_create_id_sign_validate(sample_pdf, tmp_path):
    p12 = sg.create_digital_id(tmp_path / "me.p12", name="Jane Tester", password="s3cret",
                               organization="Axentra QA", email="jane@example.org")
    info = sg.read_digital_id(p12, "s3cret")
    assert info.name == "Jane Tester" and info.self_signed and info.email == "jane@example.org"
    data = sample_pdf.read_bytes()
    signed = sg.sign_pdf(data, sg.SignOptions(str(p12), "s3cret", page=0,
                                              rect=pymupdf.Rect(72, 600, 272, 660), reason="Approval",
                                              location="Remote"))
    status = sg.validate_signatures(signed)
    assert len(status) == 1
    s = status[0]
    assert s.intact and s.valid and not s.trusted and s.signer == "Jane Tester"
    assert s.covers_whole_document and s.reason == "Approval"
    assert s.overall == sg.WARNING and "self-signed certificate that is not in your trusted" in s.summary
    # trusted when we supply the cert as a root
    from cryptography.hazmat.primitives.serialization import Encoding, pkcs12
    _k, cert, _ = pkcs12.load_key_and_certificates(p12.read_bytes(), b"s3cret")
    assert sg.validate_signatures(signed, [cert.public_bytes(Encoding.DER)])[0].trusted
    doc = PdfDocument(data=signed)
    assert doc.has_signatures
    # tampering breaks it
    tampered = signed.replace(b"Hello World", b"Hello Wxrld")
    if tampered != signed:
        bad = sg.validate_signatures(tampered)[0]
        assert not bad.intact and bad.overall == sg.INVALID


def test_sign_existing_field_and_certify(sample_pdf, tmp_path):
    p12 = sg.create_digital_id(tmp_path / "id.p12", name="Signer", password="pw")
    doc = PdfDocument(sample_pdf)
    fm.create_field(doc, 1, pymupdf.Rect(72, 500, 272, 560), "signature", name="Approver")
    data = doc.to_bytes()
    signed = sg.sign_pdf(data, sg.SignOptions(str(p12), "pw", field_name="Approver", certify=True))
    st = sg.validate_signatures(signed)
    assert st[0].field == "Approver" and st[0].certified and st[0].valid


def test_trusted_certs_extend_os_trust_list(tmp_path):
    from cryptography.hazmat.primitives.serialization import Encoding, pkcs12
    p12 = sg.create_digital_id(tmp_path / "me.p12", name="Jane Tester", password="pw")
    _k, cert, _ = pkcs12.load_key_and_certificates(p12.read_bytes(), b"pw")
    os_roots = list(sg._validation_context(None).path_builder.trust_manager.iter_certs())
    der = cert.public_bytes(Encoding.DER)
    roots = list(sg._validation_context([der]).path_builder.trust_manager.iter_certs())
    assert len(roots) == len(os_roots) + 1  # added, not a replacement for the OS list
    assert any(r.dump() == der for r in roots)


# ---------------------------------------------------------------------------- B06: policy- and timestamp-aware status
# A small offline PKI. RSA because pyHanko's DummyTimeStamper (a local TSA, no network) is RSA-only.
NOW = dt.datetime.now(dt.timezone.utc)


def _cert(cn, issuer=None, *, ca=False, eku=None, non_repudiation=True, days=(-1, 365)):
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, cn)])
    issuer_cert, issuer_key = issuer or (None, key)
    b = (x509.CertificateBuilder().subject_name(name)
         .issuer_name(issuer_cert.subject if issuer_cert else name).public_key(key.public_key())
         .serial_number(x509.random_serial_number())
         .not_valid_before(NOW + dt.timedelta(days=days[0])).not_valid_after(NOW + dt.timedelta(days=days[1]))
         .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True)
         .add_extension(x509.KeyUsage(digital_signature=True, content_commitment=non_repudiation and not ca,
                                      key_encipherment=False, data_encipherment=False, key_agreement=False,
                                      key_cert_sign=ca, crl_sign=ca, encipher_only=False, decipher_only=False),
                        critical=True))
    if eku:
        b = b.add_extension(x509.ExtendedKeyUsage(eku), critical=False)
    return b.sign(issuer_key, hashes.SHA256()), key


def _der(cert) -> bytes:
    return cert.public_bytes(serialization.Encoding.DER)


def _a(cert):
    from asn1crypto import x509 as ax509
    return ax509.Certificate.load(_der(cert))


def _akey(key):
    from asn1crypto import keys
    return keys.PrivateKeyInfo.load(key.private_bytes(serialization.Encoding.DER, serialization.PrivateFormat.PKCS8,
                                                      serialization.NoEncryption()))


@pytest.fixture(scope="module")
def pki():
    root = _cert("Test Root CA", ca=True)
    tsa_root = _cert("Test TSA Root", ca=True)
    return {"root": root, "signer": _cert("Test Signer", root), "tsa_root": tsa_root,
            "tsa": _cert("Test TSA", tsa_root, eku=[ExtendedKeyUsageOID.TIME_STAMPING])}


def _tsa(tsa, tsa_root):
    from pyhanko.sign.timestamps.dummy_client import DummyTimeStamper
    return DummyTimeStamper(_a(tsa[0]), _akey(tsa[1]), certs_to_embed=[_a(tsa_root[0])])


def _sign(data, signer, chain=(), *, tsa=None, certify=None, field="Sig1"):
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    from pyhanko.sign import signers
    from pyhanko_certvalidator.registry import SimpleCertificateStore

    s = signers.SimpleSigner(_a(signer[0]), _akey(signer[1]),
                             SimpleCertificateStore.from_certs([_a(c[0]) for c in chain]))
    kw = dict(field_name=field)
    if certify is not None:
        kw.update(certify=True, docmdp_permissions=certify)
    out = io.BytesIO()
    signers.PdfSigner(signers.PdfSignatureMetadata(**kw), signer=s, timestamper=tsa).sign_pdf(
        IncrementalPdfFileWriter(io.BytesIO(data), strict=False), output=out)
    return out.getvalue()


def _annotate_incrementally(data, tmp_path) -> bytes:
    """Append a comment with an incremental save: the signed bytes stay untouched."""
    p = tmp_path / "annotated.pdf"
    p.write_bytes(data)
    doc = pymupdf.open(p)
    doc[0].add_text_annot((100, 100), "added after signing")
    doc.saveIncr()
    doc.close()
    return p.read_bytes()


def _fill_field(data, value="Jane") -> bytes:
    """A pure form fill (field /V only) appended with pyHanko, so its diff policy can classify it."""
    from pyhanko.pdf_utils import generic
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    w = IncrementalPdfFileWriter(io.BytesIO(data), strict=False)
    fields = w.root["/AcroForm"]["/Fields"]
    ref = next(fields.raw_get(i) for i in range(len(fields)) if fields[i].get("/T") == "Name")
    ref.get_object()["/V"] = generic.TextStringObject(value)
    w.mark_update(ref)
    out = io.BytesIO()
    w.write(out)
    return out.getvalue()


def _p12_and_root(tmp_path, name="Certifier"):
    from cryptography.hazmat.primitives.serialization import Encoding, pkcs12
    p12 = sg.create_digital_id(tmp_path / f"{name}.p12", name=name, password="pw")
    _k, cert, _ = pkcs12.load_key_and_certificates(p12.read_bytes(), b"pw")
    return p12, cert.public_bytes(Encoding.DER)


def test_certified_no_changes_then_annotation_is_a_violation(sample_pdf, tmp_path):
    p12, root = _p12_and_root(tmp_path)
    signed = sg.sign_pdf(sample_pdf.read_bytes(), sg.SignOptions(str(p12), "pw", certify=True,
                                                                  certify_permission="NO_CHANGES"))
    clean = sg.validate_signatures(signed, [root])[0]
    assert clean.overall == sg.VALID and clean.certify_permission == "NO_CHANGES" and clean.changes_permitted
    assert "certification is intact" in clean.summary

    s = sg.validate_signatures(_annotate_incrementally(signed, tmp_path), [root])[0]
    # the digest and the signer are fine - exactly what used to produce a green check
    assert s.intact and s.valid and s.trusted and s.certified
    assert s.changes_permitted is False and not s.bottom_line
    assert s.overall == sg.INVALID
    assert s.summary.startswith("INVALID") and "certification violated" in s.summary
    assert "cryptographically valid" not in s.summary
    assert (sg.INVALID, "Certified document; permits no changes") in s.checks
    assert any(lvl == sg.INVALID and text.startswith("Certification violated") for lvl, text in s.checks)


def test_form_fill_is_judged_against_the_certification_level(tmp_path):
    doc = pymupdf.open()
    page = doc.new_page()
    w = pymupdf.Widget()
    w.field_type, w.field_name, w.rect = pymupdf.PDF_WIDGET_TYPE_TEXT, "Name", pymupdf.Rect(72, 200, 300, 230)
    page.add_widget(w)
    base = doc.tobytes()
    p12, root = _p12_and_root(tmp_path)

    allowed = sg.sign_pdf(base, sg.SignOptions(str(p12), "pw", certify=True, certify_permission="FILL_FORMS"))
    s = sg.validate_signatures(_fill_field(allowed), [root])[0]
    assert s.modification == "FORM_FILLING" and s.changes_permitted and not s.covers_whole_document
    assert s.overall == sg.VALID
    assert (sg.VALID, "Later changes are permitted (form filling and signing)") in s.checks

    locked = sg.sign_pdf(base, sg.SignOptions(str(p12), "pw", certify=True, certify_permission="NO_CHANGES"))
    s = sg.validate_signatures(_fill_field(locked), [root])[0]
    assert s.modification == "FORM_FILLING" and s.changes_permitted is False and s.overall == sg.INVALID
    assert "certifier allowed no changes" in s.summary


def test_untrusted_timestamp_is_reported_and_kept_apart_from_signer_trust(sample_pdf, pki):
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]], tsa=_tsa(pki["tsa"], pki["tsa_root"]))
    root, tsa_root = _der(pki["root"][0]), _der(pki["tsa_root"][0])

    s = sg.validate_signatures(signed, [root])[0]          # signer trusted, TSA not
    assert s.trusted and s.timestamped and s.timestamp_valid and not s.timestamp_trusted
    assert "not issued by a trusted authority" in s.timestamp_problem
    assert s.overall == sg.WARNING and not s.bottom_line
    assert "the timestamp is not trusted" in s.summary and "trusted timestamp" not in s.summary
    assert any(lvl == sg.WARNING and text.startswith("Timestamp") for lvl, text in s.checks)
    assert (sg.VALID, "Signer's identity is trusted") in s.checks

    s = sg.validate_signatures(signed, [root, tsa_root])[0]
    assert s.trusted and s.timestamp_trusted and s.overall == sg.VALID
    assert "includes a trusted timestamp" in s.summary

    s = sg.validate_signatures(signed, [tsa_root])[0]      # TSA trusted, signer not
    assert not s.trusted and s.timestamp_trusted and s.overall == sg.WARNING
    assert "signer's identity is not verified" in s.summary and "timestamp" not in s.summary


def test_timestamp_from_tsa_without_timestamping_eku(sample_pdf, pki):
    bad_tsa = _cert("Plain Cert", pki["tsa_root"])   # chains to a trusted root, but no time-stamping EKU
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]], tsa=_tsa(bad_tsa, pki["tsa_root"]))
    s = sg.validate_signatures(signed, [_der(pki["root"][0]), _der(pki["tsa_root"][0])])[0]
    assert s.trusted and s.timestamp_valid and not s.timestamp_trusted and s.overall == sg.WARNING
    assert "not authorised for timestamping" in s.timestamp_problem


def test_expired_signer_certificate(sample_pdf, pki):
    expired = _cert("Expired Signer", pki["root"], days=(-30, -1))
    s = sg.validate_signatures(_sign(sample_pdf.read_bytes(), expired, [pki["root"]]), [_der(pki["root"][0])])[0]
    assert s.intact and s.valid and not s.trusted and s.overall == sg.WARNING
    assert s.trust_problem.startswith("certificate expired on ")
    assert "certificate expired" in s.summary


def test_signer_without_signing_key_usage(sample_pdf, pki):
    wrong = _cert("Wrong Usage", pki["root"], non_repudiation=False)
    s = sg.validate_signatures(_sign(sample_pdf.read_bytes(), wrong, [pki["root"]]), [_der(pki["root"][0])])[0]
    assert s.intact and s.valid and not s.trusted and s.overall == sg.WARNING
    assert "not permitted for document signing" in s.trust_problem


def test_revoked_signer_certificate_is_invalid(sample_pdf, pki):
    from asn1crypto import crl as acrl
    from pyhanko_certvalidator import ValidationContext
    root_cert, root_key = pki["root"]
    revoked = _cert("Revoked Signer", pki["root"])
    entry = (x509.RevokedCertificateBuilder().serial_number(revoked[0].serial_number)
             .revocation_date(NOW - dt.timedelta(minutes=30))
             .add_extension(x509.CRLReason(x509.ReasonFlags.key_compromise), critical=False).build())
    crl = (x509.CertificateRevocationListBuilder().issuer_name(root_cert.subject)
           .last_update(NOW - dt.timedelta(hours=1)).next_update(NOW + dt.timedelta(days=7))
           .add_revoked_certificate(entry).add_extension(x509.CRLNumber(1), critical=False)
           .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(root_key.public_key()), critical=False)
           .sign(root_key, hashes.SHA256()))
    # "require": the test certificate has no CRL distribution point, which soft-fail would skip
    vc = ValidationContext(trust_roots=[_a(root_cert)], allow_fetching=False, revocation_mode="require",
                           crls=[acrl.CertificateList.load(crl.public_bytes(serialization.Encoding.DER))])
    signed = _sign(sample_pdf.read_bytes(), revoked, [pki["root"]])
    s = sg.validate_signatures(signed, validation_context=vc)[0]
    assert s.intact and s.valid and s.revoked and not s.trusted and s.overall == sg.INVALID
    assert "certificate was revoked on" in s.trust_problem and "key compromise" in s.trust_problem
    assert s.summary.startswith("INVALID") and "revoked" in s.summary

    # no revocation data at all although it is required: unknown status, never valid, but not "revoked"
    vc = ValidationContext(trust_roots=[_a(root_cert)], allow_fetching=False, revocation_mode="require", crls=[])
    s = sg.validate_signatures(signed, validation_context=vc)[0]
    assert not s.revoked and not s.trusted and s.overall == sg.WARNING
    assert "revocation status unknown" in s.trust_problem


def test_multiple_signatures_and_revisions(sample_pdf, pki, monkeypatch):
    from pyhanko.sign import signers
    from pyhanko.sign.fields import MDPPerm
    root = [_der(pki["root"][0])]
    second = _cert("Second Signer", pki["root"])
    data = sample_pdf.read_bytes()

    ok = _sign(_sign(data, pki["signer"], [pki["root"]], certify=MDPPerm.FILL_FORMS),
               second, [pki["root"]], field="Sig2")
    first, last = sg.validate_signatures(ok, root)
    assert (first.field, first.signer, last.field, last.signer) == ("Sig1", "Test Signer", "Sig2", "Second Signer")
    assert first.certified and not first.covers_whole_document and first.modification == "FORM_FILLING"
    assert first.overall == sg.VALID and last.overall == sg.VALID and last.covers_whole_document

    # adding a signature counts as form filling, which NO_CHANGES forbids: only the certification breaks.
    # pyHanko refuses to sign such a document, so act like a non-compliant third-party signer.
    monkeypatch.setattr(signers.PdfSigner, "_enforce_certification_constraints", lambda self, reader: None)
    bad = _sign(_sign(data, pki["signer"], [pki["root"]], certify=MDPPerm.NO_CHANGES),
                second, [pki["root"]], field="Sig2")
    first, last = sg.validate_signatures(bad, root)
    assert first.overall == sg.INVALID and first.changes_permitted is False
    assert last.overall == sg.VALID


def test_document_timestamp_is_validated_not_errored(sample_pdf, pki):
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    from pyhanko.sign import signers
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]])
    out = io.BytesIO()
    signers.PdfTimeStamper(_tsa(pki["tsa"], pki["tsa_root"])).timestamp_pdf(
        IncrementalPdfFileWriter(io.BytesIO(signed), strict=False), md_algorithm="sha256", output=out)
    roots = [_der(pki["root"][0])]
    sig, ts = sg.validate_signatures(out.getvalue(), roots)
    assert sig.overall == sg.VALID and sig.modification == "LTA_UPDATES"
    assert ts.doc_timestamp and not ts.error and ts.signer == "Test TSA" and ts.overall == sg.WARNING
    assert "timestamp authority's identity is not verified" in ts.summary
    ts = sg.validate_signatures(out.getvalue(), roots + [_der(pki["tsa_root"][0])])[1]
    assert ts.overall == sg.VALID and ts.summary.startswith("Document timestamp is valid")


def test_signatures_pane_shows_certification_violation(win, sample_pdf, tmp_path, qtbot):
    from axentra.ui.features.protect import SignaturesPane
    p12, root = _p12_and_root(tmp_path)
    signed = sg.sign_pdf(sample_pdf.read_bytes(), sg.SignOptions(str(p12), "pw", certify=True,
                                                                  certify_permission="NO_CHANGES"))
    path = tmp_path / "violated.pdf"
    path.write_bytes(_annotate_incrementally(signed, tmp_path))
    feature = win._feature("Protect")
    (feature.trusted_dir() / "certifier.cer").write_bytes(root)
    win.open_path(path)
    tree = feature.pane.tree
    qtbot.waitUntil(lambda: tree.topLevelItemCount() == 1)
    top = tree.topLevelItem(0)
    rows = [top.child(i).text(0) for i in range(top.childCount())]
    assert top.text(0) == "Signature1: certified by Certifier"
    assert rows[0].startswith("INVALID") and any(r.startswith("Certification violated") for r in rows)
    assert not any("trusted timestamp" in r for r in rows)
    assert SignaturesPane.LEVEL_ICONS[sg.INVALID][0] == "close"


# ---------------------------------------------------------------------------- B06 review follow-ups
class _TwoTsas:
    """A TimeStamper whose content timestamp (the first real request) comes from one TSA and whose signature
    timestamp (the second) comes from another. Size-estimation dummies always go to the second."""

    def __new__(cls, content_tsa, signature_tsa):
        from pyhanko.sign.timestamps.api import TimeStamper
        from pyhanko.sign.timestamps.common_utils import dummy_digest

        class Stamper(TimeStamper):
            def __init__(self):
                super().__init__()
                self.real_calls = 0

            async def async_timestamp(self, message_digest, md_algorithm):
                if message_digest != dummy_digest(md_algorithm):
                    self.real_calls += 1
                    if self.real_calls == 1:
                        return await content_tsa.async_timestamp(message_digest, md_algorithm)
                return await signature_tsa.async_timestamp(message_digest, md_algorithm)
        return Stamper()


def _sign_with_content_timestamp(data, signer, chain, stamper):
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    from pyhanko.sign import signers
    from pyhanko.sign.ades.api import CAdESSignedAttrSpec
    from pyhanko_certvalidator.registry import SimpleCertificateStore

    s = signers.SimpleSigner(_a(signer[0]), _akey(signer[1]),
                             SimpleCertificateStore.from_certs([_a(c[0]) for c in chain]))
    meta = signers.PdfSignatureMetadata(field_name="Sig1",
                                        cades_signed_attr_spec=CAdESSignedAttrSpec(timestamp_content=True))
    out = io.BytesIO()
    signers.PdfSigner(meta, signer=s, timestamper=stamper).sign_pdf(
        IncrementalPdfFileWriter(io.BytesIO(data), strict=False), output=out)
    return out.getvalue()


def test_untrusted_content_timestamp_is_reported(sample_pdf, pki):
    rogue_root = _cert("Rogue TSA Root", ca=True)
    rogue_tsa = _cert("Rogue TSA", rogue_root, eku=[ExtendedKeyUsageOID.TIME_STAMPING])
    stamper = _TwoTsas(_tsa(rogue_tsa, rogue_root), _tsa(pki["tsa"], pki["tsa_root"]))
    signed = _sign_with_content_timestamp(sample_pdf.read_bytes(), pki["signer"], [pki["root"]], stamper)
    assert stamper.real_calls == 2
    roots = [_der(pki["root"][0]), _der(pki["tsa_root"][0])]

    s = sg.validate_signatures(signed, roots)[0]
    # signer and signature timestamp are fine; only the content timestamp's TSA is untrusted
    assert s.trusted and s.timestamp_trusted and s.content_timestamped and s.content_timestamp_valid
    assert not s.content_timestamp_trusted and not s.bottom_line and s.overall == sg.WARNING
    assert "not issued by a trusted authority" in s.content_timestamp_problem
    assert "the content timestamp is not trusted" in s.summary
    assert "could not be fully validated" not in s.summary
    assert any(lvl == sg.WARNING and text.startswith("Content timestamp") for lvl, text in s.checks)

    s = sg.validate_signatures(signed, roots + [_der(rogue_root[0])])[0]
    assert s.content_timestamp_trusted and s.overall == sg.VALID
    assert "includes a trusted content timestamp" in s.summary
    assert any(lvl == sg.VALID and text.startswith("Trusted content timestamp") for lvl, text in s.checks)


def test_content_timestamp_that_does_not_verify_is_invalid():
    s = sg.SignatureStatus("Sig1", "Signer", None, True, True, True, True, "NONE", False, False, "", "",
                           content_timestamped=True, content_timestamp_valid=False, bottom_line=False)
    assert s.overall == sg.INVALID and "the content timestamp is invalid" in s.summary
    assert any(lvl == sg.INVALID and text.startswith("Content timestamp") for lvl, text in s.checks)


def _locked_field_approval_signature(data, signer, chain, perm=None):
    """An approval signature in a field whose /Lock carries /P (FILL_FORMS by default) - not a certification."""
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    from pyhanko.sign import fields
    w = IncrementalPdfFileWriter(io.BytesIO(data), strict=False)
    fields.append_signature_field(w, fields.SigFieldSpec(
        "Locked", field_mdp_spec=fields.FieldMDPSpec(fields.FieldMDPAction.ALL),
        doc_mdp_update_value=perm or fields.MDPPerm.FILL_FORMS))
    out = io.BytesIO()
    w.write(out)
    return _sign(out.getvalue(), signer, chain, field="Locked")


def test_approval_signature_in_locked_field_is_not_called_certified(win, sample_pdf, pki, tmp_path, qtbot):
    root = [_der(pki["root"][0])]
    signed = _locked_field_approval_signature(sample_pdf.read_bytes(), pki["signer"], [pki["root"]])
    s = sg.validate_signatures(signed, root)[0]
    assert not s.certified and s.certify_permission == "FILL_FORMS" and s.overall == sg.VALID
    assert "certification" not in s.summary
    assert (sg.VALID, "Signature field lock permits form filling and signing") in s.checks
    assert not any("Certified" in text for _lvl, text in s.checks)

    # pyHanko cannot classify a comment added by another tool: unverified, not a proven violation
    s = sg.validate_signatures(_annotate_incrementally(signed, tmp_path), root)[0]
    assert s.changes_permitted is False and s.changes_unexplained and s.overall == sg.WARNING
    assert "later changes could not be verified as permitted" in s.summary and "certif" not in s.summary

    from pyhanko.sign.fields import MDPPerm
    locked = _locked_field_approval_signature(sample_pdf.read_bytes(), pki["signer"], [pki["root"]],
                                              MDPPerm.NO_CHANGES)
    s = sg.validate_signatures(_annotate_incrementally(locked, tmp_path), root)[0]
    assert s.changes_permitted is False and s.overall == sg.INVALID
    assert "field lock violated: the signature field's lock allowed no changes" in s.summary
    assert "certif" not in s.summary
    assert any(lvl == sg.INVALID and text.startswith("Field lock violated") for lvl, text in s.checks)

    from axentra.ui.features.protect import SignaturesPane  # noqa: F401 - the pane's header wording
    path = tmp_path / "locked.pdf"
    path.write_bytes(signed)
    feature = win._feature("Protect")
    (feature.trusted_dir() / "root.cer").write_bytes(root[0])
    win.open_path(path)
    tree = feature.pane.tree
    qtbot.waitUntil(lambda: tree.topLevelItemCount() == 1)
    assert tree.topLevelItem(0).text(0) == "Locked: signed by Test Signer"


def test_trailing_bytes_after_signing_read_as_no_changes(sample_pdf, pki):
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]])
    s = sg.validate_signatures(signed + b"\n% junk\n", [_der(pki["root"][0])])[0]
    assert not s.covers_whole_document and s.modification == "NONE" and s.overall == sg.VALID
    assert (sg.VALID, "No changes since signing") in s.checks
    assert not any(text.startswith("Later changes") for _lvl, text in s.checks)


# ---------------------------------------------------------------------------- B06 second review
def _assert_unverified_not_violated(s):
    assert s.intact and s.valid and s.trusted and s.changes_permitted is False and s.changes_unexplained
    assert s.overall == sg.WARNING and not s.failures
    assert "later changes could not be verified as permitted" in s.summary
    assert "violated" not in s.summary and "not permitted" not in s.summary
    assert not any(lvl == sg.INVALID for lvl, _text in s.checks)
    assert any(lvl == sg.WARNING and text.startswith("Later changes could not be verified") for lvl, text in s.checks)


def test_comment_after_approval_signature_is_unverified_not_a_violation(sample_pdf, pki, tmp_path):
    # pyHanko's diff policy has no rule for added annotations, so it reports an unexplained change
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]])
    s = sg.validate_signatures(_annotate_incrementally(signed, tmp_path), [_der(pki["root"][0])])[0]
    assert not s.certify_permission
    _assert_unverified_not_violated(s)


def test_comment_under_annotate_certification_is_unverified_not_a_violation(sample_pdf, pki, tmp_path):
    from pyhanko.sign.fields import MDPPerm
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]], certify=MDPPerm.ANNOTATE)
    s = sg.validate_signatures(_annotate_incrementally(signed, tmp_path), [_der(pki["root"][0])])[0]
    assert s.certified and s.certify_permission == "ANNOTATE"
    _assert_unverified_not_violated(s)
    assert (sg.WARNING, "Certified document; permits form filling, signing and comments") in s.checks


def test_unexplained_change_under_no_changes_is_still_a_violation(sample_pdf, pki, tmp_path):
    from pyhanko.sign.fields import MDPPerm
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]], certify=MDPPerm.NO_CHANGES)
    s = sg.validate_signatures(_annotate_incrementally(signed, tmp_path), [_der(pki["root"][0])])[0]
    assert s.changes_unexplained and s.overall == sg.INVALID and "certification violated" in s.summary


def _flip_signed_byte(data: bytes) -> bytes:
    """Flip one byte inside the signed byte range (before /Contents), leaving the file parseable."""
    i = data.index(b"Hello World") if b"Hello World" in data else 200
    bad = bytearray(data)
    bad[i] ^= 1
    return bytes(bad)


def test_tampered_signature_shows_no_green_change_or_trust_rows(sample_pdf, pki):
    from pyhanko.sign.fields import MDPPerm
    signed = _sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]], certify=MDPPerm.NO_CHANGES,
                   tsa=_tsa(pki["tsa"], pki["tsa_root"]))
    roots = [_der(pki["root"][0]), _der(pki["tsa_root"][0])]
    assert sg.validate_signatures(signed, roots)[0].overall == sg.VALID
    s = sg.validate_signatures(_flip_signed_byte(signed), roots)[0]
    assert not s.intact and s.overall == sg.INVALID
    # pyHanko still says NONE / docmdp_ok for the altered revision; that must not show as a pass
    valid_rows = [text for lvl, text in s.checks if lvl == sg.VALID]
    assert not any("change" in t.lower() or "permits" in t or "identity" in t for t in valid_rows), valid_rows
    assert (sg.WARNING, "Later changes not checked: the signature does not verify") in s.checks
    assert (sg.WARNING, "Certified document; permits no changes") in s.checks
    # the chain is fine; trust was simply not established for a broken signature
    assert s.trust_problem == sg._TRUST_NOT_CHECKED
    assert (sg.WARNING, "Signer's identity not checked: the signature does not verify") in s.checks
    assert "revocation" not in s.summary and not any("revocation" in t for _l, t in s.checks)


def test_validation_error_is_shown_once(win, sample_pdf, pki, tmp_path, qtbot, monkeypatch):
    s = sg.SignatureStatus("Sig1", "", None, False, False, False, False, "", False, False, "", "", error="boom")
    assert s.overall == sg.INVALID and s.summary == "Could not validate: boom" and s.checks == []

    import axentra.ui.features.protect as protect
    monkeypatch.setattr(protect.sg, "validate_signatures", lambda **_kw: [s])
    path = tmp_path / "signed.pdf"
    path.write_bytes(_sign(sample_pdf.read_bytes(), pki["signer"], [pki["root"]]))
    feature = win._feature("Protect")
    win.open_path(path)
    tree = feature.pane.tree
    qtbot.waitUntil(lambda: tree.topLevelItemCount() == 1)
    top = tree.topLevelItem(0)
    rows = [top.child(i).text(0) for i in range(top.childCount())]
    assert rows.count("Could not validate: boom") == 1


def test_pymupdf_form_fill_under_fill_forms_is_unverified_not_a_violation(pki, tmp_path):
    from pyhanko.sign.fields import MDPPerm
    doc = pymupdf.open()
    w = pymupdf.Widget()
    w.field_type, w.field_name, w.rect = pymupdf.PDF_WIDGET_TYPE_TEXT, "Name", pymupdf.Rect(72, 200, 300, 230)
    doc.new_page().add_widget(w)
    p = tmp_path / "filled.pdf"
    p.write_bytes(_sign(doc.tobytes(), pki["signer"], [pki["root"]], certify=MDPPerm.FILL_FORMS))
    doc = pymupdf.open(p)
    page = doc[0]
    widget = next(page.widgets())
    widget.field_value = "Jane"
    widget.update()   # MuPDF also rewrites the widget's appearance details, which pyHanko cannot explain
    doc.saveIncr()
    doc.close()
    s = sg.validate_signatures(p.read_bytes(), [_der(pki["root"][0])])[0]
    _assert_unverified_not_violated(s)


@pytest.mark.parametrize("password", ["reader", "owner"])
def test_sign_encrypted_pdf_keeps_its_encryption(sample_pdf, tmp_path, password):
    """B15: an encrypted PDF is signed as an incremental update encrypted with its own key."""
    p12 = sg.create_digital_id(tmp_path / "me.p12", name="Enc Signer", password="pw")
    with pymupdf.open(sample_pdf) as src:
        enc = src.tobytes(encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="reader", owner_pw="owner",
                          permissions=-1)
    with pytest.raises(ValueError, match="password"):
        sg.sign_pdf(enc, sg.SignOptions(str(p12), "pw"))
    signed = sg.sign_pdf(enc, sg.SignOptions(str(p12), "pw", document_password=password))
    assert signed.startswith(enc)                          # incremental: the original bytes are untouched
    with pymupdf.open(stream=signed, filetype="pdf") as out:
        assert out.needs_pass and out.authenticate("reader")
    (tmp_path / "signed.pdf").write_bytes(signed)
    doc = PdfDocument(tmp_path / "signed.pdf", password=password)
    assert doc.has_signatures
    s = sg.validate_signatures(signed, password=password)[0]
    assert s.intact and s.valid and s.covers_whole_document and s.signer == "Enc Signer"
