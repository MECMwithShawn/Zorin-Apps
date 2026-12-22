# Local MuPDF binding patches

The `mupdf` and `mupdf-sys` directories originate from crates.io version 0.8.0.
Their upstream licenses and native MuPDF sources are retained. These are
third-party document-rendering libraries; Axentra's application model is Rust.

Local changes support permission-sensitive editing and layer viewing:

- `mupdf/src/pdf/document.rs`: decode the native permission mask with
  `Permission::from_bits_truncate`. Reserved PDF bits must not cause a fallback
  that grants every permission.
- `mupdf-sys/wrapper/document.c` and `mupdf/src/document.rs`: add a
  `TRY_CATCH`-protected authentication result API that preserves MuPDF's integer
  role flags (user 2, owner 4). The existing boolean API remains unchanged.
  Having every document permission does not itself prove owner authentication.
- `mupdf-sys/wrapper/pdf_document.c` and `mupdf/src/pdf/document.rs`: expose
  transient layer UI entries and visibility with `TRY_CATCH` around native
  exceptions. Bounds checks precede native layer operations, including the
  no-layer case. Rust limits the UI size, respects locks and labels, and copies
  native text into owned strings. Radio groups use MuPDF's native selection
  rules. This does not write the configuration back as the PDF's default state.

Axentra regression tests cover restricted user passwords, all-permission user
passwords, owner passwords, permission-preserving saves, and rollback.

`mupdf-sys/wrapper/document.c` also fixes multipage conversion ownership:
`pdf_page_write` reuses non-null resource/content outputs, so these pointers must
be reset between pages after being dropped. The upstream wrapper reused freed
buffers, duplicated page contents and corrupted the heap. The conversion now
starts each page with fresh outputs, drops its page object on failure and frees
the output document if conversion throws. A multipage text test verifies every
line appears once. Valgrind confirms the invalid reads/frees are gone. A full
leak audit separately reports 320 bytes from host Fontconfig initialization
(plus a 48-byte possibly-lost runtime block); this is not a zero-leak claim.

Runtime font packages `mupdf-fonts-droid`, `mupdf-fonts-noto` and
`mupdf-fonts-sil` 0.8.0 provide Unicode fallback for native conversion.
Their notices and licenses are retained in `vendor/font-licenses` and bundled
with the Debian package.

Image editing adds exception-protected `pdf_load_image` and native PNG encoding
adapters. Rust retains native image handles to match displayed instances to
their PDF XObject references; PNG encoding uses MuPDF's RGB/gray conversion,
including CMYK images. As in the original extraction workflow, a separate PDF
soft mask is not merged into the extracted image. New image insertion isolates
the page's resources, while replacement/deletion updates the shared image
object as the original application's image commands do.
