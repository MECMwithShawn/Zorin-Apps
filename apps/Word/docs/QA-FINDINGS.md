# Functional QA findings

Functional QA of the release build, run end to end under a private Xvfb display with
xdotool and the built-in QA script (`--type-text`, `--run-commands`), every run with its
own disposable `HOME`, `XDG_*` and `AXENTRA_WORD_HOME`, a private D-Bus session and, for
printing, `CUPS_SERVER` pointing at nothing. Saved files were checked part by part
(package part list, paragraph texts, verbatim drawing XML), re-rendered, converted with
LibreOffice 26.2 headless (private profile) and inspected with poppler.

The user's own document was used read-only (opened, scrolled, edited in memory, saved only
under another name in a scratch folder). Nothing from it is in this tree: every test and
screenshot here uses synthetic documents.

## 2026-10-22 — round 1 (package `qa-functional`)

Build state at the start: the working tree compiled and the app's tests passed
(445 unit tests + integration tests, 3 ignored); no half-finished edit was found in `app/`.

### Fixed in `app/`

| # | Area | Found | Fix | Regression test |
|---|---|---|---|---|
| F1 | Printing | **Print froze the window for about a minute** when the print server did not answer (a `ServerName`/`$CUPS_SERVER` host that is off the network): `EditorHost::print` ran `lpstat -e` and `lpstat -d` on the UI thread without a time limit (~30 s each), then said "No printers are installed", which is wrong. | `desktop::run_with_timeout` (output read on its own thread, child killed and reaped on timeout), `desktop::query_printers(timeout)` / `query_printers_with` (an `lpstat` that times out is `PrintSystemNotAnswering`; `-d` is not asked after `-e` timed out), `PRINTER_QUERY_TIMEOUT` = 3 s. `print` reports `files::PRINT_SYSTEM_NOT_ANSWERING` ("The print system did not answer…"), also used for the `lp` timeout. `list_printers()` (backstage Print page, on a worker) is bounded the same way. Measured: 60.7 s → 4.7 s for a whole `--run-commands print` run including start-up. | `desktop::tests::a_print_system_that_does_not_answer_is_reported_not_listed_as_empty`, `desktop::tests::programs_run_with_a_time_limit` |
| F2 | Status bar | Scrolled to the last page of a 12-page document with the caret still on page 1, the status bar kept saying "Page 1 of 12" (Word's page number follows the page in view; so does the Navigation pane's current-page highlight, which uses the same number). | `canvas::Geometry::status_page(caret)`: the caret's page while the caret is in the window, otherwise the page filling most of the window. `EditorHost::status()` uses it (headless hosts, with no geometry, keep the caret's page). Verified in the window: 1 → 10 → 12 → 1 while scrolling and Ctrl+Home. | `canvas::tests::the_status_page_follows_scrolling_when_the_caret_is_out_of_view` |
| F3 | QA script | `type:` steps were trimmed, so `type:teh ;` lost the space that fires AutoCorrect and `type: end` lost its leading space. | `qa::parse_step` keeps the text of `type:`/`text:` exactly (still `\;` for a literal semicolon). | `qa::tests::bad_commands_are_errors` (new assertions) |
| F4 | Performance tooling | No way to see frame times of the real window. | `AXENTRA_WORD_LOG=debug` now logs, under the target `axentra_word::frames`, every frame with keyboard input and every frame over 16 ms: time spent in `ui()` and eframe's CPU time of the previous frame. Zero cost when the level is off. | — (diagnostic) |
| F5 | Performance test | No keystroke-latency check on a long document. | `app/tests/keystroke_latency.rs` (ignored; run in release): 55 pages with Heading 1 chapters, bulleted lists and tables; 120 keystrokes at the start and at the end. Asserts p95 < 16 ms for the UI thread and for "layout ready". | itself |

### Scenario results

| Scenario | Result |
|---|---|
| 1. Blank document | Pass. Typing, Ctrl+Alt+1/2 and the Styles gallery, Ctrl+B/I/U and the ribbon B, font name and size boxes, font colour and highlight pickers, Ctrl+E, "* " and "1. " AutoFormat, ribbon bullets, Tab/Shift+Tab list levels, Enter on an empty item ends the list, smart quotes, `--` dashes, `(c)`, `...`, sentence capitalisation, Undo/Redo, Format Painter, Ctrl+Space, Shift+F3 cycling. Saved XML checked: styles, `numPr`, run properties in schema order. Unsaved-changes prompt on Ctrl+W (Save / Don't Save / Cancel). See E1–E3 for differences. |
| 2. Tables, pictures, breaks, header/footer | Pass. Insert Table 3x3, Tab through cells, Tab in the last cell adds a row, Insert Right, Delete Columns, Merge Cells, Ctrl+Enter, Insert > Page Number > Bottom of Page > Page X of Y (Bold Numbers 2), header editing via Go to Header, Close Header and Footer. A generated 400x240 PNG inserts at 4.17" (96 dpi) and a corner drag keeps the aspect ratio (2.43" x 1.46" written as `wp:extent`). |
| 3. Page setup | Pass. Margins > Narrow, Orientation > Landscape, Size > A4, Columns > Two → `pgSz 16838x11906 landscape`, `pgMar 720`, `cols num=2`; the body starts below a header taller than the narrow top margin. |
| 4. Find & Replace | Pass. Match case + whole words: "cat" → "dog" made 2 replacements of 5 candidates ("All done. We made 2 replacements."). Go To page 1 works. |
| 5. Save, reopen, LibreOffice | Pass. Re-saving each saved file changes only `docProps/core.xml` (revision, modified) and renumbered relationship ids; paragraph texts, tables and drawings byte-identical. LibreOffice opens all three test files with the same content and formatting (header, Page X of Y, merged cells, landscape A4, picture). |
| 6. Other documents | Pass, no crash, no loss: `research/reference/word365-sample.docx`, both `research/docx-fixtures/minimal-sample*.docx`, the one `.docx` on the system (`reference-a4.docx` from a Flatpak) and seven LibreOffice templates converted to .docx (letters, CV, résumé, business card with 12 drawings, Japanese default). Typing at start and end, PageDown, save, reopen, save again: only the typed text differs; drawings, AlternateContent and VML byte-identical; a second save is stable. |
| 7. PDF | Pass. Page count equals the window's (1, 2, 1 and 12 pages); every font embedded and subset; text extractable. No table gridlines in PDF or print output. |
| 8. Print, no printer | Pass after F1: "No printers are installed…" in about a second with no CUPS destinations; "The print system did not answer…" within the 3 s limit when the server is unreachable. |
| 9. Spelling | Pass. Squiggles, right-click suggestions (replace works), Add to Dictionary writes `custom.dic` in the profile under `AXENTRA_WORD_HOME` (the real `~/.config` untouched). |
| 10. Clipboard | Pass. Copy/paste inside the window keeps bold italic; Ctrl+Shift+V pastes text with the formatting at the insertion point. |
| 11. Performance (55 pages, release) | Pass. Headless: UI-thread time per keystroke p50 1.9 ms / p95 2.4 ms / max 4.6 ms at the start, p50 2.2 / p95 2.8 / max 3.1 ms at the end; layout ready in the same time. Real window (Xvfb, llvmpipe): typed-key frames 0.4–1 ms in `ui()`, previous-frame CPU 1.5–3 ms; two one-off frames of ~15 ms (first edit, Ctrl+End); select-all + bold + undo on 55 pages stay under 3 ms per frame. Page-by-page and wheel scrolling: no frame over 16 ms. |
| 12. Close / AutoRecover / crash | Pass. With AutoRecover set to 1 minute a snapshot and sidecar appear after 60 s; after `kill -9` the next start shows Document Recovery, Open restores the text ("RECOVERED" info bar, title "Document1 (Recovered)"), and Don't Save keeps an "Unsaved" copy as Word does. (Document Recovery is not shown in `--screenshot` runs, by design.) |
| 13. The user's 12-page document | Pass for function: opens in about 0.35 s to the first frame (headless layout of all 12 pages 0.12 s), 12 pages as in Word, wheel scrolling through all pages, click/double-click/triple-click in table cells, Tab to the next cell selects its content, typing and Enter in a cell, Undo back to the saved state (title shows "Saved" again). Save As into a scratch folder: same 27 package parts, all paragraph texts equal, the 4 anchored drawings and the AlternateContent group with its VML fallback **byte-identical**, media identical, and every page re-renders pixel-identical. After an edit + Save the anchors are still byte-identical. The original file's hash is unchanged. Visual differences (floating drawings not drawn, pagination from page 2, squiggles on IT words, gridlines) belong to the render/layout/spell packages; see below. |

### Gridlines (known difference 4)

`DisplaySettings::show_table_gridlines` defaults to **on**, which is Word desktop's
default for Table Layout > View Gridlines (Word for the web has no gridlines). The dashed
lines are drawn only by the window's canvas: PDF export and printing (which prints the
same PDF) contain none (checked by colour on the exported pages); Read Mode is not
available yet ("Read Mode isn't available yet."), so it cannot show them either. The
toggle is remembered in settings.

### For other packages (not fixed here)

| # | Owner | Finding |
|---|---|---|
| E1 | aw-edit | Applying a paragraph style (gallery or Ctrl+Alt+1) to a paragraph whose whole text carries direct character formatting keeps that formatting (here Courier New 16 pt red, highlighted). Word removes direct character formatting that covers most of the paragraph when a paragraph style is applied (keeps partial formatting such as one bold word). To verify against Word before changing. |
| E2 | aw-edit | Format Painter: a selection of a paragraph's whole text made with Shift+Home (no ¶ selected) also copies the paragraph formatting (centring), because `covers_whole_paragraph` counts it as the whole paragraph; editing-behaviours §11.1 says only a selection that includes the ¶ copies paragraph formatting. |
| E3 | aw-edit | `"quoted" -- word ` (a closing quote before the spaced double hyphen) is not turned into a dash; after a letter it is (`alpha -- beta ` → em dash). Word's behaviour after a quote not verified. |
| E4 | aw-edit | Merge Cells leaves the caret at the start of the merged cell; Word selects the merged cell. Insert Right puts the caret in the new cell; Word selects the inserted column. Minor. |
| E5 | app ribbon (later round) | Table Layout lacks Split Cells (no editor support either), Text Direction, Cell Margins, Sort, Convert to Text, Formula; the Insert tab lacks Shapes, Text Box, Cover Page, WordArt and others. The Height box shows 0" for rows with automatic height. |
| E6 | aw-spell | Known difference 3: common IT/brand words (e.g. VMware, cybersecurity) are flagged; a supplemental general-vocabulary list would match Word. |
| E7 | render / layout | Known differences 1 and 2 (floating drawings, pagination from page 2, a horizontal rule at the bottom of page 1 instead of the top of page 2) are visible in the user's document; the round trip keeps those objects intact. |

### How to repeat

- Unit and integration tests: `CARGO_TARGET_DIR=target/<key> cargo test -p axentra-word --locked`.
- Latency: `cargo test --release -p axentra-word --test keystroke_latency -- --ignored --nocapture`.
- Frame times in the window: run with `AXENTRA_WORD_LOG=debug` and look for `axentra_word::frames`.
- Printing without a print server: run the window with `CUPS_SERVER=10.255.255.1` (a
  non-routable address) and `--run-commands "print"`.
