# Rust / Zorin migration status

This is an unfinished migration, not a feature-equivalent replacement for the
existing PDF application. The original Python implementation and its regression
fixtures remain intact as the acceptance reference.

The Rust application currently provides a native Qt window with the existing
ribbon tab names, light/dark styles and 118 original icon paths. Its working
commands include PDF open/password entry, multiple documents, Save/Save As,
page navigation, zoom, text insertion, page insertion/deletion/duplication/
rotation, undo/redo, notes, text highlights, marking/applying/clearing redactions,
and text/HTML/image/Office/PDF-A export. Unsaved changes prompt for Save/Discard/Cancel before close.
The Forms ribbon creates and fills text, checkbox, radio, combo, list, button and
unsigned signature fields. It provides in-place typing, Enter/Escape/Tab,
properties, required-field checks, reset, JSON/XFDF export, JSON/XFDF/simple FDF
import and flattening. Signature fields are placeholders for signing, not signed
documents. Embedded PDF JavaScript is not executed.

Page Layout now supports blank-page count/size/orientation/location, insert from
PDF, page-range rotation/deletion/moving, duplication, extraction, split and
combining PDFs. Copied comments and form fields are retained; copied fields have
independent names/values. Extraction and combining check source copy permissions.
Generated tabs prompt before discarding their unsaved contents. Image/Office
sources and the original ordered combine-files dialog remain migration work.

Properties retains Summary, Description, Security and Fonts tabs, with editable
Unicode metadata. Attachments can be added, saved, opened after confirmation or
deleted through the original pane controls. Existing nested attachment name
trees, duplicate filenames, descriptions and binary contents are retained.
Mutations support undo/redo and signed/permission restrictions. Attachment
extraction additionally requires copy permission. The pane and ribbon fit the
desktop; narrow ribbon panels scroll horizontally.

File → Print / Ctrl+P uses the native Qt printer dialog and renders selected
pages through Rust. All/current/range selection, page order, page fitting and
software copies are supported. Print permission is separate from copy permission;
low-resolution printing is capped at 150 dpi, consistent with
[Adobe's permission definitions](https://helpx.adobe.com/acrobat/desktop/protect-documents/protect-with-passwords/restrict-printing-editing-and-copying-pdfs.html).
The original 300 dpi rendering cap is retained for unrestricted printing.

Protect → Password Security retains the original open-password confirmation,
permissions-password, eight permission controls and encryption-method choices.
AES-256, AES-128 and legacy RC4-128 creation, owner unlocking and security removal
are implemented in Rust. Password changes and removal support undo/redo across
subsequent edits and saves. The file on disk changes only on Save. Failed unlock
attempts leave the active document's role and bytes unchanged. Passwords held in
Rust settings and undo history are cleared from memory when dropped. Legacy
encryption accepts up to 32 ASCII characters; AES-256 accepts up to 127 UTF-8
bytes. Embedded NUL characters and mismatched confirmation are rejected.

The document model honors encryption permissions, distinguishes owner and user
passwords, preserves encryption when editing, and prepares edits on a separate
document before committing them. Saves replace files atomically. Unchanged files
are saved byte for byte. PDFs containing signatures open read-only and retain
their original bytes; signature validation is not implemented yet. Redaction
rewrites the file with garbage collection, with tests inspecting every decoded
stream for removed text. It does not sanitize unrelated metadata or attachments.

The Bookmarks pane supports adding the current page, inline Unicode rename,
delete, move up/down, indent/outdent and undo/redo. Existing bookmark objects
retain named destinations, external actions, styles and additional metadata.
Internal destinations navigate to their target page; exact destination-point
and zoom positioning remain work. The Layers pane retains hierarchical labels,
checkboxes, locked entries and radio groups. Visibility changes alter rendering
without changing the saved default state or marking the document edited.

Convert retains From File and From Clipboard. Native MuPDF-supported documents,
images and UTF-8 text create new unsaved PDFs, leaving input files intact.
Clipboard images retain image content; literal Unicode text is escaped, shaped
with bundled fallback fonts and paginated into searchable PDF text. PNG, SVG,
clipboard image/text and multipage Unicode text have explicit regression checks.
Office/HTML import uses the native LibreOffice engine with a private profile and
input copy. Macros are disabled for conversion. Cancellation stops the conversion
process group and leaves the input and open documents unchanged. RTF, DOCX, XLSX
(including formula rendering) and PPTX imports have explicit regression checks;
other supported format fixtures and remaining export formats are still work.

Convert → To Text / To HTML / To Image retain the original page-range,
output-path, Browse, format, resolution, layout and Open-result controls. Text
exports preserve Unicode and page separators; HTML embeds images and selectable
text in one file. PNG, JPEG and TIFF exports retain selected page numbers, page
rotation and DPI metadata; TIFF can contain multiple pages. Every export requires
copy permission. The open PDF and its filesystem aliases cannot be replaced by
text/HTML export. Existing text/HTML files require confirmation; image filename
conflicts fail without overwriting files. Cancellation discards staged output,
including after earlier pages have finished. Rendering is bounded to 32 megapixels
per page and output to 512 MiB. Independent image readers verify pixels, page
geometry, resolution and TIFF frame order. HTML uses extracted fonts/text/images;
exact browser font substitution and complex layout fidelity remain limitations.

To Word, To Excel and To PowerPoint retain their original export dialogs. Rust
writes the Office packages directly. Word exports editable text with font, colour
and size, fully ruled tables and embedded images. Excel supports separate sheets
or one combined sheet, numeric cell values, literal formula-like text and exact
long identifiers. PowerPoint preserves page images and puts extracted text into
slide notes. Selection, cancellation, copy permissions and source-file protection
apply to all three formats. Complex Word columns, merged/partially ruled tables,
and vector artwork remain fidelity work. CMYK images convert to RGB for Word.

PDF/A exports a separate archival copy using native Ghostscript with an sRGB
output intent and strict compatibility policy. PDF/A-1b, 2b and 3b fixture outputs
pass independent veraPDF 1.30.3 validation. Cancellation stops the process group
without replacing the destination. Source documents and history are unchanged.
The application checks the output's page count, output intent and conformance
metadata; those checks alone are not a conformance certificate for arbitrary
documents. The dialog recommends independent validation. veraPDF and Java are
test tools, not application runtime dependencies.

Edit Text supports click-to-edit text, Ctrl+Enter, Escape, a formatting context
menu and the original font/size/colour/alignment dialog. It preserves unchanged
mixed font/colour runs and reuses embedded fonts that contain the replacement
characters. Table columns remain separate. Cropped and rotated pages retain
their geometry; horizontal source text is edited in unrotated page coordinates.
Replacement is laid out before content removal, avoids neighbouring text and
rejects overflowing or unsupported text without changing the document. Edits
are undoable. Pending redaction dictionaries, images, graphics and unrelated
page content remain unchanged. Copy and Cut are blocked when the owner allows
editing but forbids copying. Directly rotated/skewed text, unreadable fonts and
invisible OCR text over scans still require their original editing workflows to
be migrated; these cases are explicitly refused rather than silently damaged.

Edit → Add Image retains file selection and click/drag placement, with aspect
ratio preservation and Escape cancellation. Edit Images retains Replace Image,
Save Image As and Delete Image. Shared image objects update together, including
references inside nested forms. Cropped/rotated page placement and image
orientation are tested. Extraction preserves original JPEG bytes and converts
other image encodings to PNG; separate soft masks are not merged into extracted
images, matching the original extractor. Inline images without object IDs are
not selectable. Input is capped at 128 MiB and 32 megapixels. Replacement/deletion
support undo/redo, preserve unrelated text/pixels and enforce Modify/Copy
permissions. Deletion uses an empty drawing object to avoid transparency
compositing changes to unrelated content.

Edit → Add Link and Edit Links retain rectangle placement, page/web target radio
buttons, page number, address, Cancel and Delete Link controls. Ordinary clicks
follow internal and named destinations; web/mail addresses retain the original
confirmation before opening. Local PDF file links can open in another tab;
other file types and executable/custom URI schemes are not launched. Link edits
preserve appearance, tooltips and unrelated comments/form fields. Shared
annotation arrays and objects are isolated before edits. Rotated/cropped
geometry, selection staleness, Modify restrictions and exact undo are tested.
Destination vertical positions are honored; exact zoom/fit navigation remains
work. Accepted external-browser opening is a live integration check.

OCR retains the original settings dialog, page ranges, installed language choices,
second language, resolution and skip-existing-text option. Rust runs native
Tesseract to create an invisible text layer and inserts its resources/content
through MuPDF without replacing the original page. Original images, forms,
annotations, crop boxes and display rotation are retained. The operation is one
undoable edit; cancellation, including after a page has been recognised, leaves
the document unchanged. Tests compare rendered pixels, original image data and
text-selection positions, including cropped/rotated and encrypted documents.
English language data is packaged as a dependency. Additional-language downloads
from within the application remain work; installed language data is selectable.

Page Layout → Page Marks retains the original Header & Footer, Watermark, Bates
Numbering and Background dialogs, defaults, tokens (page, pages, date, time,
filename, title) and Apply/Cancel buttons. Each applies as one undoable edit over
the chosen pages. Marks are placed in displayed page space, so they read upright
on rotated and cropped pages; text marks are real, extractable text in the
Latin base-14 fonts. Characters outside Latin-1 are rejected rather than dropped.
Image watermarks keep the original upright placement and uniform opacity.
Page Layout → Crop Pages is new in the Rust app: it trims white margins down
to the visible content (with padding) or removes fixed margins, as displayed,
by setting each page's crop box. Blank pages are left alone when trimming.
The light and dark themes now set the original application palette as well as
the stylesheet, so the document canvas and unstyled widgets follow the theme.

Current limitations include digital signature creation and validation,
full text-layout fidelity and Unicode font selection/shaping,
complex Office export fidelity, OCR language downloads, exact bookmark destination positioning, search
options/ligatures, accessibility, recovery, tray behavior, and full original
ribbon/pane/start-page workflows. Text insertion currently uses a Latin font,
wraps within the available area, and rejects content that does not fit; rotated
page insertion is explicitly unavailable. There is no claim of full feature
parity, Windows support, or Wayland verification for this migration build.

The generated Qt bindings use Qt 5 development libraries. The small
`rust/qt_close_bridge.cpp` forwards Qt close/input events to Rust handlers and
adapts Qt's virtual clipboard methods to the permission supplied by Rust.
`rust/qt_print_bridge.cpp` exposes QtPrintSupport objects absent from the
generated bindings; print selection, permissions and painting remain in Rust.
Qt and MuPDF are third-party native libraries. Tesseract and English language data are native OCR dependencies; LibreOffice
Writer/Calc/Impress are recommended for Office import. Ghostscript is required for PDF/A export. QPDF 11.9 or newer is a native
runtime dependency for structural page copying: MuPDF's low-level graft routine
does not copy annotations/widgets. Rust controls QPDF jobs, permission checks,
private temporary files, time/output limits, encryption validation and undo.
Passwords are not passed on the command line. No Python or .NET application
process is used. Build/test tools may use Python independently of product runtime.

## 0.3.9 fixes

From the 2026-12-01 core and UI audits:

- Redaction: applying marks now also deletes form fields, comments, stamps and
  other annotations that overlap a mark (they used to stay visible above the
  black box and keep their values). Fields left without widgets are removed
  from the form tree.
- Opening: a self-referencing form value array no longer overflows the stack;
  Latin-1 field state names no longer make the field list fail; a damaged or
  very large field tree opens read-only (treated as possibly signed) instead of
  refusing to open; FIFOs and other non-regular files are refused at once
  instead of hanging.
- Edit Text keeps links and FreeText comments that overlap the edited text.
- Document Properties updates the XMP metadata (title, author, subject,
  keywords, creator tool, producer) or, if it cannot be updated safely, removes
  it and says so.
- New files (saves, exports, split parts) get 0666 minus the umask instead of 0600.
- Form data: importing exported data skips read-only fields instead of failing.
- Excel export keeps "3,5" and "1,2,3" as text; commas count only as thousands
  separators.
- MuPDF is built without mujs, bundled Tesseract/Leptonica and the extract
  (DOCX output) library, none of which the app used.
- UI: Esc cancels an inline text edit (it used to apply it); closing the last
  tab while Edit Links is on no longer leaves dangling highlight frames;
  cancelling a tab's close button refreshes the window for that tab; the
  save prompt on close/quit switches to and names the document; Find moves on
  to the next page with a match; the bookmark tree keeps folders the user
  opened or closed; Note, Highlight and redaction commands are disabled on
  signed or locked documents, and exports/PDF-A without copy permission.
- Dialogs: one shared helper sizes each dialog before it is shown, repaints it
  once ~60 ms after it appears (blink mitigation on GNOME) and frees it
  afterwards; progress dialogs, popup menus and the print dialog are freed too.
  Insert From File chooses the file inside the Insert Pages dialog.
  Validation messages use a dark-theme colour with at least 4.5:1 contrast.
- Display: high-DPI scaling with pass-through rounding and pages rendered at
  the screen's pixel ratio; native Wayland is preferred when the Qt Wayland
  plugin is installed (`AXENTRA_PDF_X11=1` or an explicit `QT_QPA_PLATFORM`
  keeps XWayland).
- Help → About shows the version; Ctrl+Shift+Z redoes, Ctrl+= zooms in, and
  the window title shows the document name.

Regression tests were added for the redaction, form-value, field-tree, FIFO,
umask, Edit Text link, XMP, read-only import and Excel number fixes; the Xvfb
smoke run now also checks Find, read-only command states, Edit Links after
closing the last tab, tab-close Cancel, the named quit prompt, Esc in Edit
Text, bookmark expansion and About.

## Verification

Recorded on Zorin 18.1 / Ubuntu 24.04 x86_64, Rust/Cargo 1.99.1, Qt 5.15.13.
Seventy-four Rust model tests cover permissions/authentication, page marks and cropping, transactional edits,
undo/redo, save/reopen, safe save destinations, signature-byte preservation,
rendering, page operations, annotation/redaction persistence, obsolete-stream
removal, text-fit failure, form catalog/font resources, field operations,
independent page copies, page ranges, split overwrite protection and encryption
preservation, Unicode metadata, nested attachments and exact binary round trips,
print selections and permission-dependent rendering resolution.
Security tests exercise all three methods, owner/open password distinctions,
Unicode passwords, validation failures and changing credentials through history.
Native X11/Xvfb workflows exercise ribbon actions, field drawing
and inline editing, properties, page/file/folder dialogs, saving/reopening and
actual window-close Save/Discard/Cancel buttons, Properties tabs and attachment
add/save/delete/undo. Declining Open creates no temporary file; accepting Open
in an external default application remains a live integration check.
Native printing checks cancel the dialog and print all/current/range/reversed
pages into disposable PDF files. A physical printer and spooler delivery remain
untested. OCR of independently rendered print output confirms the page order.
The native Password Security dialog, its validation, Save As, restricted reopen,
owner Unlock, Remove Security and undo/redo pass. Native bookmark operations,
inline rename, navigation, layer checkboxes and locked-layer behavior pass.
Native Page Marks and Crop Pages dialogs, cancellation, rotated-page placement,
crop undo/redo and both theme canvases pass.
Seven additional native-engine integration tests cover LibreOffice formats and
cancellation, Office export round trips, PDF/A levels and cancellation, OCR
rotation/cropping/selection/forms, permissions and rollback.
Model checks cover malformed/cyclic bookmark trees, retained actions/styles,
Unicode titles, restricted assembly, layer radio groups and byte-identical saves
after visibility changes. Native From File/From Clipboard checks cover generated
document state, Unicode/literal text, images and retained vector text.
Native export dialogs, page selection, all three image formats, multipage TIFF,
settings/progress cancellation and unchanged source bytes pass. The export files
also pass independent Pillow/PyMuPDF image and HTML/text checks.
Office exports are read by independent Office libraries and round-tripped through
LibreOffice. PDF/A fixtures pass veraPDF's three conformance profiles. Native
text editing checks include formatting, cancellation, mixed styles, Unicode font
reuse, copy restrictions and pending redactions. Independent rendering checks
require unchanged pixels outside the edited area, retained image bytes and
identical pending annotation dictionaries.
Forty-three resulting PDFs are also
checked with QPDF and an independent PyMuPDF reader. Four original page-model
reference tests pass. Three original Python Forms tests fail under PyMuPDF 2.0;
those reference failures are recorded separately, not counted as passing.

Install Qt 5 development libraries and QPDF, then use `cargo test --locked`,
`cargo build --release --locked`; run the seven native-engine tests with
`cargo test --locked --lib -- --ignored`, and run
`AxentraPDF --smoke-test /absolute/disposable/output` in an isolated desktop
session. Dependency patches are listed in `vendor/AXENTRA-PATCHES.md`.

Package it with `python3 packaging/linux/package-rust.py` (writes
`dist/linux/axentra-pdf_<version>-<revision>_amd64.deb`). The package is
`axentra-pdf`, installs to `/opt/axentra/pdf` and replaces the earlier
`axentra-pdf-preview` package on upgrade.
