"""Digital signatures (pyHanko): digital IDs, signing, certifying and validation."""

from __future__ import annotations

import datetime as dt
import io
import logging
import os
import warnings
from dataclasses import dataclass
from pathlib import Path

import pymupdf
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.hazmat.primitives.serialization import pkcs12
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

DOCUMENT_SIGNING_EKU = x509.ObjectIdentifier("1.3.6.1.4.1.311.10.3.12")  # MS document signing
ADOBE_AUTHENTIC_DOCUMENTS = x509.ObjectIdentifier("1.2.840.113583.1.1.5")


# ---------------------------------------------------------------------------- digital IDs
@dataclass
class DigitalId:
    path: Path
    name: str
    email: str
    issuer: str
    expires: dt.datetime
    self_signed: bool


def create_digital_id(path: str | os.PathLike, *, name: str, password: str, organization: str = "",
                      email: str = "", country: str = "", years: int = 5) -> Path:
    """Create a self-signed signing certificate + key as a password-protected PKCS#12 file."""
    if not password:
        raise ValueError("A digital ID needs a password")
    key = rsa.generate_private_key(public_exponent=65537, key_size=3072)
    attrs = [x509.NameAttribute(NameOID.COMMON_NAME, name)]
    if organization:
        attrs.append(x509.NameAttribute(NameOID.ORGANIZATION_NAME, organization))
    if email:
        attrs.append(x509.NameAttribute(NameOID.EMAIL_ADDRESS, email))
    if country:
        attrs.append(x509.NameAttribute(NameOID.COUNTRY_NAME, country[:2].upper()))
    subject = x509.Name(attrs)
    now = dt.datetime.now(dt.timezone.utc)
    builder = (
        x509.CertificateBuilder().subject_name(subject).issuer_name(subject).public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - dt.timedelta(minutes=5))
        .not_valid_after(now + dt.timedelta(days=365 * years))
        .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
        .add_extension(x509.KeyUsage(digital_signature=True, content_commitment=True, key_encipherment=False,
                                     data_encipherment=False, key_agreement=False, key_cert_sign=False,
                                     crl_sign=False, encipher_only=False, decipher_only=False), critical=True)
        .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.EMAIL_PROTECTION, DOCUMENT_SIGNING_EKU,
                                              ADOBE_AUTHENTIC_DOCUMENTS]), critical=False)
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
    )
    if email:
        builder = builder.add_extension(x509.SubjectAlternativeName([x509.RFC822Name(email)]), critical=False)
    cert = builder.sign(key, hashes.SHA256())
    data = pkcs12.serialize_key_and_certificates(
        name.encode(), key, cert, None, serialization.BestAvailableEncryption(password.encode()))
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    try:
        os.chmod(path, 0o600)
    except OSError:
        pass
    return path


def read_digital_id(path: str | os.PathLike, password: str) -> DigitalId:
    key, cert, _extra = pkcs12.load_key_and_certificates(Path(path).read_bytes(), password.encode())
    if cert is None or key is None:
        raise ValueError("The file does not contain a certificate and private key")

    def attr(name: x509.Name, oid) -> str:
        vals = name.get_attributes_for_oid(oid)
        return str(vals[0].value) if vals else ""
    return DigitalId(Path(path), attr(cert.subject, NameOID.COMMON_NAME) or cert.subject.rfc4514_string(),
                     attr(cert.subject, NameOID.EMAIL_ADDRESS), attr(cert.issuer, NameOID.COMMON_NAME),
                     cert.not_valid_after_utc, cert.subject == cert.issuer)


# ---------------------------------------------------------------------------- signing
def fitz_rect_to_pdf_box(page: pymupdf.Page, rect: pymupdf.Rect) -> tuple[float, float, float, float]:
    """MuPDF (top-left origin, unrotated) rect -> PDF user-space box (x1, y1, x2, y2)."""
    r = pymupdf.Rect(rect) * ~page.transformation_matrix
    r.normalize()
    return (r.x0, r.y0, r.x1, r.y1)


@dataclass
class SignOptions:
    pkcs12_path: str
    password: str
    field_name: str | None = None          # existing empty field, or name for a new one
    page: int = 0
    rect: pymupdf.Rect | None = None       # MuPDF coords for a new visible field; None = invisible
    reason: str = ""
    location: str = ""
    contact: str = ""
    certify: bool = False
    certify_permission: str = "FILL_FORMS"  # NO_CHANGES | FILL_FORMS | ANNOTATE
    timestamp_url: str = ""
    stamp_text: str = "Digitally signed by %(signer)s\nDate: %(ts)s"
    document_password: str = ""            # opens an encrypted PDF (the open or permissions password)


def _authenticate_writer(writer, password: str) -> None:
    """Authenticate pyHanko's incremental writer for an encrypted PDF, so the signature's update is
    encrypted with the file's own key (the file is never decrypted or rewritten)."""
    from pyhanko.pdf_utils import generic

    writer.encrypt(password.encode())
    # MuPDF writes /Encrypt as a direct trailer dictionary; pyHanko's writer expects an indirect object and
    # compares object numbers with it to leave that object unencrypted. A direct one matches no object.
    if writer._encrypt is not None and not isinstance(writer._encrypt, generic.IndirectObject):
        writer._encrypt.idnum = -1


def sign_pdf(data: bytes, opts: SignOptions) -> bytes:
    """Return the signed PDF (incremental update of ``data``)."""
    from pyhanko.pdf_utils.incremental_writer import IncrementalPdfFileWriter
    from pyhanko.sign import fields, signers
    from pyhanko.stamp import TextStampStyle

    signer = signers.SimpleSigner.load_pkcs12(opts.pkcs12_path, passphrase=opts.password.encode())
    if signer is None:
        raise ValueError("Could not open the digital ID — wrong password?")
    writer = IncrementalPdfFileWriter(io.BytesIO(data), strict=False)

    field_name = opts.field_name
    new_field = None
    with pymupdf.open(stream=data, filetype="pdf") as probe:
        if probe.is_encrypted:
            if probe.needs_pass and not probe.authenticate(opts.document_password):
                raise ValueError("This PDF is password-protected: its password is needed to sign it.")
            _authenticate_writer(writer, opts.document_password)
        existing = {w.field_name for p in probe for w in (p.widgets() or [])
                    if w.field_type == pymupdf.PDF_WIDGET_TYPE_SIGNATURE}
        if not field_name or field_name not in existing:
            n = 1
            field_name = field_name or "Signature1"
            while field_name in existing:
                n += 1
                field_name = f"Signature{n}"
            box = fitz_rect_to_pdf_box(probe[opts.page], opts.rect) if opts.rect is not None else None
            new_field = fields.SigFieldSpec(sig_field_name=field_name, on_page=opts.page, box=box)

    meta_kwargs = dict(field_name=field_name, reason=opts.reason or None, location=opts.location or None,
                       contact_info=opts.contact or None)
    if opts.certify:
        meta_kwargs.update(certify=True, docmdp_permissions=getattr(fields.MDPPerm, opts.certify_permission))
    meta = signers.PdfSignatureMetadata(**meta_kwargs)
    timestamper = None
    if opts.timestamp_url:
        from pyhanko.sign.timestamps.requests_client import HTTPTimeStamper
        timestamper = HTTPTimeStamper(opts.timestamp_url)
    style = TextStampStyle(stamp_text=opts.stamp_text, border_width=1)
    pdf_signer = signers.PdfSigner(meta, signer=signer, timestamper=timestamper, stamp_style=style,
                                   new_field_spec=new_field)
    out = io.BytesIO()
    pdf_signer.sign_pdf(writer, output=out)
    return out.getvalue()


# ---------------------------------------------------------------------------- validation
VALID, WARNING, INVALID = "valid", "warning", "invalid"   # SignatureStatus.overall and .checks levels

# pyHanko ModificationLevel / MDPPerm names in words
_CHANGE_WORDS = {"NONE": "no changes", "LTA_UPDATES": "signature maintenance (validation data, timestamps)",
                 "FORM_FILLING": "form filling and signing", "ANNOTATIONS": "comments and annotations",
                 "OTHER": "changes other than form filling, signing or comments"}
_PERMISSION_WORDS = {"NO_CHANGES": "no changes", "FILL_FORMS": "form filling and signing",
                     "ANNOTATE": "form filling, signing and comments"}


@dataclass
class SignatureStatus:
    """One signature's validation outcome. Four questions are kept apart: are the signed bytes intact and the
    signature cryptographically valid; is the signer trusted; are later changes permitted (DocMDP and pyHanko's
    diff policy); is the timestamp valid and trusted. ``overall`` combines them."""
    field: str
    signer: str
    signing_time: dt.datetime | None
    intact: bool
    valid: bool
    trusted: bool                          # signer's certificate: trusted chain, in date, not revoked, right usage
    covers_whole_document: bool
    modification: str                      # pyHanko ModificationLevel name (or coverage name if unknown)
    certified: bool                        # a certification signature (its own /Reference has a DocMDP transform)
    timestamped: bool                      # a signature timestamp token is embedded (says nothing about its trust)
    reason: str
    location: str
    error: str = ""
    certify_permission: str = ""           # MDPPerm name this signature enforces, e.g. "NO_CHANGES": its certification
                                           # level, or for an approval signature its field's /Lock /P
    changes_permitted: bool | None = None  # pyHanko's docmdp_ok; None = could not be determined
    change_problem: str = ""               # pyHanko's explanation when it could not justify a later revision
    changes_unexplained: bool = False      # pyHanko's diff policy could not classify a later change (a
                                           # SuspiciousModification), as opposed to classifying it above the permission
    trust_problem: str = ""                # why the signer is not trusted (expired, revoked, key usage, ...)
    revoked: bool = False
    timestamp_time: dt.datetime | None = None
    timestamp_valid: bool = False          # the timestamp token is intact and cryptographically valid
    timestamp_trusted: bool = False        # the TSA is trusted; independent of the signer's trust
    timestamp_problem: str = ""
    content_timestamped: bool = False      # a CAdES content-time-stamp (taken before signing) is embedded
    content_timestamp_time: dt.datetime | None = None
    content_timestamp_valid: bool = False
    content_timestamp_trusted: bool = False
    content_timestamp_problem: str = ""
    seed_value_problem: str = ""           # the field's /SV signing constraints were not met
    bottom_line: bool = False              # pyHanko's own overall judgement
    doc_timestamp: bool = False            # a document timestamp: the "signer" is the TSA

    @property
    def _who(self) -> str:
        return "timestamp authority's" if self.doc_timestamp else "signer's"

    @property
    def _done(self) -> str:
        if self.changes_unexplained:
            return "changes that could not be classified"
        return _CHANGE_WORDS.get(self.modification, self.modification.lower())

    @property
    def _digest_ok(self) -> bool:
        """The change verdicts below mean nothing when the signature itself does not verify: pyHanko then
        still reports no modifications and docmdp_ok for the (altered) signed revision."""
        return self.intact and self.valid

    @property
    def _changes_violated(self) -> bool:
        """A later change proven to exceed what is permitted. pyHanko's diff policy cannot classify some
        permitted edits (e.g. comments added by other PDF tools); that is only a proven violation when the
        signature permits no changes at all."""
        return (self._digest_ok and self.changes_permitted is False
                and (not self.changes_unexplained or self.certify_permission == "NO_CHANGES"))

    @property
    def _changes_unverified(self) -> bool:
        """Later changes pyHanko could not classify, under a permission that might allow them."""
        return self._digest_ok and self.changes_permitted is False and not self._changes_violated

    @property
    def _allowed(self) -> str:
        return _PERMISSION_WORDS.get(self.certify_permission, self.certify_permission.lower())

    @property
    def _policy(self) -> str:
        """Who set the change permission: a certification, or (approval signatures) the field's lock."""
        return "certification" if self.certified else "field lock"

    @property
    def failures(self) -> list[str]:
        """Reasons the signature must be shown as invalid."""
        if self.error:
            return [f"could not validate: {self.error}"]
        out = []
        if not self.intact:
            out.append("the document was altered after signing (signed content does not match)")
        elif not self.valid:
            out.append("the signature does not verify")
        if self.revoked:
            out.append(f"the {self._who} {self.trust_problem}")
        if self._changes_violated:
            if self.certify_permission:
                who = "certifier" if self.certified else "signature field's lock"
                out.append(f"{self._policy} violated: the {who} allowed {self._allowed}, but the document was "
                           f"later changed ({self._done})")
            else:
                out.append(f"the document was changed after signing in a way that is not permitted ({self._done})")
        if self.timestamped and not self.timestamp_valid:
            out.append("the timestamp is invalid (it does not verify)")
        if self.content_timestamped and not self.content_timestamp_valid:
            out.append("the content timestamp is invalid (it does not verify)")
        if self.seed_value_problem:
            out.append(f"the signature does not meet its field's requirements ({self.seed_value_problem})")
        return out

    @property
    def warnings(self) -> list[str]:
        """Reasons, short of a failure, the signature cannot be shown as fully valid."""
        if self.failures:
            return []
        out = []
        if not self.trusted:
            out.append(f"the {self._who} identity is not verified ({self.trust_problem or 'untrusted certificate'})")
        if self._digest_ok and self.changes_permitted is None:
            out.append("could not determine whether later changes are permitted")
        if self._changes_unverified:
            out.append("later changes could not be verified as permitted"
                       + (f" ({self.change_problem})" if self.change_problem else ""))
        if self.timestamped and not self.timestamp_trusted:
            out.append(f"the timestamp is not trusted ({self.timestamp_problem or 'untrusted timestamp authority'})")
        if self.content_timestamped and not self.content_timestamp_trusted:
            out.append("the content timestamp is not trusted "
                       f"({self.content_timestamp_problem or 'untrusted timestamp authority'})")
        return out

    @property
    def overall(self) -> str:
        """VALID only when every check passes *and* pyHanko's bottom line agrees."""
        if self.failures:
            return INVALID
        if self.warnings or not self.bottom_line:
            return WARNING
        return VALID

    @property
    def summary(self) -> str:
        if self.error:
            return f"Could not validate: {self.error}"
        kind = "Document timestamp" if self.doc_timestamp else "Signature"
        if failures := self.failures:
            return f"INVALID — {'; '.join(failures)}."
        if warnings_ := self.warnings:
            return f"{kind} is cryptographically valid, but {'; '.join(warnings_)}."
        if self.overall != VALID:  # pyHanko disagrees for a reason not mapped above
            return f"{kind} is cryptographically valid, but could not be fully validated."
        parts = [f"{kind} is valid", f"{self._who} identity is trusted"]
        if self.certified:
            parts.append("certification is intact")
        if self.timestamped:
            parts.append("includes a trusted timestamp")
        if self.content_timestamped:
            parts.append("includes a trusted content timestamp")
        return "; ".join(parts) + "."

    @property
    def checks(self) -> list[tuple[str, str]]:
        """(VALID | WARNING | INVALID, text) for each aspect, for the signatures pane."""
        if self.error:
            return []  # the header icon and the summary row already say "Could not validate"
        out: list[tuple[str, str]] = []
        if not self.intact:
            out.append((INVALID, "The document was altered after signing"))
        elif not self.valid:
            out.append((INVALID, "The signature does not verify"))
        else:
            out.append((VALID, "Signed content is intact and the signature verifies"))
        who = self._who[0].upper() + self._who[1:]
        if self.trusted:
            out.append((VALID, f"{who} identity is trusted"))
        elif self.trust_problem == _TRUST_NOT_CHECKED:
            out.append((WARNING, f"{who} identity not checked: the signature does not verify"))
        else:
            out.append((INVALID if self.revoked else WARNING,
                        f"{who} identity is not verified: {self.trust_problem or 'untrusted certificate'}"))
        if self.certify_permission:
            ok = self._digest_ok and self.changes_permitted
            out.append((VALID if ok else INVALID if self._changes_violated else WARNING,
                        f"Certified document; permits {self._allowed}" if self.certified
                        else f"Signature field lock permits {self._allowed}"))
        if not self._digest_ok:
            out.append((WARNING, "Later changes not checked: the signature does not verify"))
        elif self._changes_violated:
            out.append((INVALID, (f"{self._policy.capitalize()} violated" if self.certify_permission
                                  else "Changes not permitted")
                        + f": the document was later changed ({self._done})"
                        + (f". {self.change_problem}" if self.change_problem else "")))
        elif self._changes_unverified:
            out.append((WARNING, "Later changes could not be verified as permitted"
                        + (f": {self.change_problem}" if self.change_problem else "")))
        elif self.changes_permitted is None:
            out.append((WARNING, "Could not determine whether later changes are permitted"))
        elif self.covers_whole_document or self.modification == "NONE":
            # NONE with partial coverage: only trailing bytes or an empty update follow the signed revision
            out.append((VALID, "No changes since signing"))
        else:
            out.append((VALID, f"Later changes are permitted ({self._done})"))
        if self.timestamped:
            when = f" ({self.timestamp_time:%Y-%m-%d %H:%M %Z})" if self.timestamp_time else ""
            if not self.timestamp_valid:
                out.append((INVALID, f"Timestamp{when} is invalid: it does not verify"))
            elif not self.timestamp_trusted:
                out.append((WARNING, f"Timestamp{when} is not trusted: "
                            f"{self.timestamp_problem or 'untrusted timestamp authority'}"))
            else:
                out.append((VALID, f"Trusted timestamp{when}"))
        if self.content_timestamped:
            when = f" ({self.content_timestamp_time:%Y-%m-%d %H:%M %Z})" if self.content_timestamp_time else ""
            if not self.content_timestamp_valid:
                out.append((INVALID, f"Content timestamp{when} is invalid: it does not verify"))
            elif not self.content_timestamp_trusted:
                out.append((WARNING, f"Content timestamp{when} is not trusted: "
                            f"{self.content_timestamp_problem or 'untrusted timestamp authority'}"))
            else:
                out.append((VALID, f"Trusted content timestamp{when}"))
        if self.seed_value_problem:
            out.append((INVALID, f"Signature field requirements not met: {self.seed_value_problem}"))
        return out


_TRUST_NOT_CHECKED = "not checked, because the signature does not verify"


def _trust_problem(st, *, tsa: bool = False) -> str:
    """Words for why pyHanko did not trust a certificate, from its AdES sub-indication and revocation details."""
    if st.trusted:
        return ""
    rev = st.revocation_details
    if rev is not None:
        what = "issuing CA certificate was revoked" if rev.ca_revoked else "certificate was revoked"
        why = rev.revocation_reason.native if rev.revocation_reason is not None else ""
        return f"{what} on {rev.revocation_date:%Y-%m-%d}" + (f" ({why.replace('_', ' ')})" if why else "")
    if st.trust_problem_indic is None and not (st.intact and st.valid):
        # pyHanko's ``trusted`` requires a verifying signature; with no sub-indication it found no fault with
        # the chain itself (or, for an invalid signature, never evaluated it)
        return _TRUST_NOT_CHECKED
    name = st.trust_problem_indic.name if st.trust_problem_indic is not None else ""
    if name == "NO_CERTIFICATE_CHAIN_FOUND":
        return "certificate is not issued by a trusted authority (not in your trusted certificates)"
    if name in ("OUT_OF_BOUNDS_NO_POE", "OUT_OF_BOUNDS_NOT_REVOKED", "EXPIRED"):
        return "certificate expired" + (f" on {st.error_time_horizon:%Y-%m-%d}" if st.error_time_horizon else "")
    if name == "NOT_YET_VALID":
        return "certificate is not yet valid"
    if name == "CHAIN_CONSTRAINTS_FAILURE":
        # InvalidCertificateError: either the key-usage policy or an untrusted self-signed certificate.
        # Re-run pyHanko's own usage policy for this status type to tell which.
        from pyhanko_certvalidator.errors import InvalidCertificateError
        try:
            type(st).default_usage_constraints().validate(st.signing_cert)
        except InvalidCertificateError:
            return ("certificate is not authorised for timestamping (time-stamping extended key usage)" if tsa
                    else "certificate is not permitted for document signing (key usage / extended key usage)")
        if st.signing_cert.self_signed in ("yes", "maybe"):
            return "self-signed certificate that is not in your trusted certificates"
        return "certificate does not meet the validation policy's constraints"
    if name.startswith("CRYPTO_CONSTRAINTS_FAILURE"):
        return "certificate or signature uses a weak or disallowed algorithm"
    if name == "TRY_LATER":
        return "revocation information is out of date"
    if name.startswith("REVOKED"):
        return "certificate was revoked"
    # pyHanko folds other path-validation errors (e.g. missing revocation data) into a general failure
    return "certificate chain could not be validated (for example, revocation status unknown)"


def _is_unexplained(diff_result) -> bool:
    from pyhanko.sign.diff_analysis import SuspiciousModification
    return isinstance(diff_result, SuspiciousModification)


def _change_problem(diff_result) -> str:
    """The first line of pyHanko's explanation when its diff policy rejected a later revision."""
    from pyhanko.sign.diff_analysis import SuspiciousModification
    if isinstance(diff_result, SuspiciousModification):
        return (str(diff_result).strip().splitlines() or [""])[0][:200]
    return ""


def _status_from_pyhanko(sig, st, reason: str = "", location: str = "") -> SignatureStatus:
    """Map pyHanko's PdfSignatureStatus / DocumentTimestampStatus onto ours without dropping any verdict."""
    from pyhanko.sign.diff_analysis import ModificationLevel
    from pyhanko.sign.validation.pdf_embedded import _extract_docmdp_for_sig
    from pyhanko.sign.validation.status import DocumentTimestampStatus

    cert = st.signing_cert
    signer = cert.subject.native.get("common_name") or cert.subject.human_friendly
    cov = st.coverage.name if st.coverage else ""
    level = st.modification_level
    common = dict(field=sig.field_name, signer=signer, intact=bool(st.intact), valid=bool(st.valid),
                  trusted=bool(st.trusted), covers_whole_document=cov == "ENTIRE_FILE",
                  modification=level.name if level else cov, reason=reason, location=location,
                  change_problem=_change_problem(st.diff_result),
                  changes_unexplained=_is_unexplained(st.diff_result), revoked=st.revocation_details is not None)
    if isinstance(st, DocumentTimestampStatus):
        # pyHanko leaves docmdp_ok unset for document timestamps; apply its signature rule (OTHER = not ok)
        permitted = None if level is None else level != ModificationLevel.OTHER
        return SignatureStatus(**common, signing_time=st.timestamp, certified=False, timestamped=False,
                               changes_permitted=permitted, trust_problem=_trust_problem(st, tsa=True),
                               bottom_line=bool(st.intact and st.valid and st.trusted and permitted),
                               doc_timestamp=True)
    # docmdp_level falls back to the field's /Lock /P, which an approval signature can carry too; only the
    # signature's own DocMDP transform makes it a certification (pyHanko has no public accessor for that)
    docmdp = sig.docmdp_level
    certified = _extract_docmdp_for_sig(sig.sig_object) is not None
    ts = st.timestamp_validity
    cts = st.content_timestamp_validity   # part of pyHanko's bottom line, so it must be shown too
    sv_error = st.seed_value_constraint_error
    return SignatureStatus(
        **common, signing_time=st.signer_reported_dt, certified=certified, timestamped=ts is not None,
        certify_permission=docmdp.name if docmdp is not None else "", changes_permitted=st.docmdp_ok,
        trust_problem=_trust_problem(st), timestamp_time=ts.timestamp if ts is not None else None,
        timestamp_valid=bool(ts is not None and ts.intact and ts.valid),
        timestamp_trusted=bool(ts is not None and ts.trusted),
        timestamp_problem=_trust_problem(ts, tsa=True) if ts is not None else "",
        content_timestamped=cts is not None, content_timestamp_time=cts.timestamp if cts is not None else None,
        content_timestamp_valid=bool(cts is not None and cts.intact and cts.valid),
        content_timestamp_trusted=bool(cts is not None and cts.trusted),
        content_timestamp_problem=_trust_problem(cts, tsa=True) if cts is not None else "",
        seed_value_problem=sv_error.failure_message if sv_error is not None else "",
        bottom_line=bool(st.bottom_line))


def _validation_context(trust_roots: list[bytes] | None):
    """The OS trust list plus the user's trusted certificates. (``trust_roots=`` would replace the OS list,
    so trusting one self-signed ID would stop CA-issued signatures from validating as trusted.)"""
    from asn1crypto import x509 as ax509
    from pyhanko_certvalidator import ValidationContext

    roots = [ax509.Certificate.load(der) for der in trust_roots or []]
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", DeprecationWarning)  # OS trust list fallback
        return ValidationContext(extra_trust_roots=roots, allow_fetching=False)


def validate_signatures(data: bytes, trust_roots: list[bytes] | None = None, *,
                        validation_context=None, password: str | None = None) -> list[SignatureStatus]:
    """Validate every signature and document timestamp. ``validation_context`` (a pyHanko ValidationContext,
    e.g. one carrying CRLs) replaces the default built from ``trust_roots``. One context judges both signer
    and TSA certificates, but their trust is reported separately. ``password`` opens an encrypted PDF."""
    from pyhanko.pdf_utils.reader import PdfFileReader
    from pyhanko.sign.validation import validate_pdf_signature, validate_pdf_timestamp

    # pyHanko logs expected trust failures (e.g. self-signed IDs) with full tracebacks
    for name in ("pyhanko", "pyhanko_certvalidator"):
        logging.getLogger(name).setLevel(logging.CRITICAL)
    vc = validation_context or _validation_context(trust_roots)
    reader = PdfFileReader(io.BytesIO(data), strict=False)
    if reader.encrypted:
        reader.decrypt((password or "").encode())
    out = []
    for sig in reader.embedded_signatures:
        sig_obj = sig.sig_object
        reason = str(sig_obj.get("/Reason", "")) if sig_obj is not None else ""
        location = str(sig_obj.get("/Location", "")) if sig_obj is not None else ""
        try:
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", DeprecationWarning)
                if sig.sig_object_type == "/DocTimeStamp":
                    st = validate_pdf_timestamp(sig, validation_context=vc)
                else:
                    st = validate_pdf_signature(sig, signer_validation_context=vc)
            out.append(_status_from_pyhanko(sig, st, reason, location))
        except Exception as e:  # noqa: BLE001 — report per-signature failures
            out.append(SignatureStatus(sig.field_name, "", None, False, False, False, False, "", False, False,
                                       reason, location, error=str(e)))
    return out
