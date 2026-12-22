# Contract changes

Additive changes to the fixed cross-crate contracts, newest first.

## 2026-10-22 — regression review of the floating/pagination/mirror work (package "harden")

Who needs to know: edit (clipboard), layout/pdf (border paint order), render (fills), QA.
Every test document is synthetic.

- **aw-model (additive)**: `DrawingSlot::images()` (the pictures a drawing draws, groups
  included) and `DrawingSlot::map_images(f)` (renumber them, copy on write).
- **aw-edit clipboard (fix)**: copy and paste now carry and renumber the pictures of an
  object's drawing like its fallback image. Before, a pasted floating picture kept the
  source document's image ids, so in the fragment and in another document it drew
  nothing or another picture (`clipboard_find::pasted_drawings_draw_their_own_pictures`).
- **aw-layout `page::finish_page` (fix)**: of exactly repeated lines the *last* copy is
  kept, not the first. Items paint in order in PDF, and the next table row's shading comes
  between the two copies of a shared border, so keeping the first let shaded rows cover
  the lower half of their inside borders
  (`word_pagination::shared_row_borders_stay_above_the_next_rows_shading`).
- **aw-model custom geometry (performance)**: guide values are looked up in a hash map. A
  drawing with the most guides and path commands allowed took 6 s (debug) per outline,
  and outlines are rebuilt on every layout; now 0.08 s
  (`drawing::tests::many_guides_and_commands_stay_fast`).
- **Render (performance)**: `shapes::fill_triangles` gives up (no fill, outline still
  drawn) past `MAX_FILL_WORK` band-edge visits, so an absurd outline (thousands of edges
  crossing every band) cannot stall a frame; a 100 000-point circle still fills
  (`shapes::tests::absurd_fills_give_up_instead_of_stalling`).
- **Privacy**: test strings that used the user's name now use made-up names.

## 2026-10-22 — final fidelity pass against Word for the web (package "mirror")

No public type changed. Who needs to know: layout/render/pdf (line positions, border
items), edit (none), proofing (app), aw-text users of `map_symbol_char`, QA. Measured
against Word for the web on a twelve-page one-table résumé (all page starts match; text
rows agree to 0.93 px RMS at 96 dpi over 479 rows). Every test document is synthetic.

- **aw-layout: space before at the top of a continued row (behaviour)**: a row that breaks
  across pages keeps only the part of the next paragraph's Space Before that the previous
  paragraph's Space After did not absorb (HTML auto spacing: `max(0, before - prev.after)`;
  the whole Space Before with `doNotUseHTMLParagraphAutoSpacing`; none with contextual
  spacing). Before, the whole Space Before was kept, so pages that start mid-row sat 2 pt
  low. `table::space_before_at_top` takes the `add` flag. Supersedes the first bullet of the
  pagination entry below.
- **aw-layout: text effects and multiple line spacing (behaviour)**: a `w14:shadow`'s room
  is part of the line's natural height, so `lineRule=auto` multiples scale it too
  (`(natural + shadow) × multiple`; single spacing is unchanged). The baseline stays at the
  ascent plus any room above. Supersedes "on top of the line spacing" in the entry below.
- **aw-layout: bidi formatting characters (behaviour)**: U+061C, U+200E/F, U+202A–202E and
  U+2066–2069 are laid out like other control characters (zero width, no glyph). Before,
  font fallback drew them with a face that has them, and its taller metrics grew the line
  (a phone number followed by U+202C marks was 1.6 pt too tall).
- **aw-layout: repeated lines (behaviour)**: `page::finish_page` drops an `Item::Line` that
  exactly repeats an earlier one on the page. Neighbouring table rows both emitted their
  shared border (bottom of one row, top of the next), so each inside border was drawn twice:
  darker when anti-aliased (PDF viewers, zoom levels that do not snap).
- **aw-text: Symbol bullet (behaviour)**: `map_symbol_char("Symbol", U+F0B7 | U+00B7)` now
  returns `("Calibri", '•')` instead of `("DejaVu Sans", '•')`. Calibri's (Carlito's) bullet
  is the size of Symbol's and is what Word for the web draws; DejaVu's is a third smaller
  and about 1 pt higher. `resolve_symbol` still falls back by coverage. Line metrics are
  unchanged (para.rs sizes Symbol runs with Word's Symbol metrics).
- **aw-spell (additive, internal)**: English spellers accept a built-in supplement of
  everyday computing words and product names that Word accepts and Hunspell's en_US list
  lacks (`src/supplement.rs`: "cybersecurity", "rollout", "VMware", "PowerShell", "LANs",
  ...), with Hunspell casing rules and possessive `'s`.
- **app proofing (`engine::proofing::proof_text`, signature changed, app-internal)**: now
  `proof_text(doc, para, proofing_lang, ignore_uppercase)`. Spans are resolved through the
  styles, and these are left unchecked: resolved `noProof`/hidden, text whose language has
  a different primary subtag from the proofing language (Word checks it with that
  language's dictionary, or not at all without its proofing tools), and All Caps text
  (not small caps) when "Ignore words in UPPERCASE" is on.
- **Tests**: `aw-layout/tests/word_pagination.rs`
  (`continued_row_starts_with_the_unabsorbed_space_before`, `continued_row_keeps_space_after`,
  shadow test now expects the scaled room at 1.0/1.15/1.2/1.5, `bidi_formatting_characters_take_no_room`,
  `shared_row_borders_are_drawn_once`); `aw-text/tests/fonts.rs`
  (`symbol_bullet_draws_with_the_calibri_substitute`); `aw-spell` (`supplement` unit tests,
  `english_knows_common_computing_words`); app `engine::proofing` tests
  (`proof_text_skips_other_languages_and_all_caps`).
- **Not done**: picture effects (the soft `a:outerShdw` drop shadow on floating pictures),
  so logos have no shadow. A paragraph box with left/right borders and `w:space="0"` is
  drawn at the text edges; Word for the web draws its shading about 2.4 pt wider on each
  side (one sample, cause unknown, unchanged). Glyph shapes and kerning are Carlito's, not
  Calibri's: the asterisk differs, and one line in a hundred breaks a word earlier or later
  (0.9 pt of slack).

## 2026-10-22 — floating drawings: DrawingML anchors, shapes, groups (package "floating")

Who needs to know: everyone who builds `InlineObject::Opaque` (edit, docx, tests), every
exhaustive `match` on `aw_layout::Item` (render, pdf, tests), layout (page assembly), QA.

- **aw-model (breaking, every site updated)**: `InlineObject::Opaque` gains
  `drawing: DrawingSlot`, what the reader understood of a DrawingML graphic. It is derived
  from `xml`, never written, and a `DrawingSlot` always compares equal and hashes to nothing
  (objects are equal when their XML is), so round-trip comparisons are unaffected. Build
  new objects with `drawing: Default::default()`; copy it along when copying an object.
  Sites updated: `table_style.rs`, `aw-edit/src/ops.rs`, aw-docx/aw-edit tests.
- **aw-model (additive)**: module `aw_model::drawing` (root re-exports `Drawing`,
  `DrawingSlot`): `Drawing { placement: Inline | Anchor(Box<Anchor>), cx, cy, effect,
  hidden, root: Shape, complete }`; `Anchor` (simplePos, `AxisPos<HRel|VRel>` with
  `PosSpec::{Offset, Align(PosAlign), Percent}`, `Wrap` + `WrapSide`, dist, behindDoc,
  layoutInCell, allowOverlap, locked, `z` = relativeHeight, wp14 size-relative);
  `Shape { xfrm: Xfrm, kind: Vector | Picture { image, crop } | Group { ch_off, ch_ext,
  children }, geometry: Preset | Custom, fill: Fill, line: Line, style, has_text }`;
  `Color { base: Rgb | Scheme(index) | Placeholder, mods }` with `Color::resolve(scheme,
  phClr)` (lumMod/lumOff/sat/hue/tint/shade/alpha/comp/inv/gray) and `Fill::resolve`
  (gradients give their average colour); `Geometry::outline(w, h)` gives paths in shape
  EMU for 34 presets (`drawing::PRESETS`; others draw their bounding box and make the
  drawing incomplete) and for `a:custGeom` (guide formulas evaluated, `arcTo` to cubics).
- **aw-docx (reader)**: `read/drawing.rs` reads `w:drawing` (and the DrawingML
  `mc:Choice` of an `mc:AlternateContent`, never the VML fallback) into a `Drawing`:
  pictures (`a:blip` -> `ImageId`, `a:srcRect`, `a:xfrm` rot/flips, outline), `wps:wsp`
  (`a:prstGeom` + avLst, `a:custGeom`, solid/gradient/pattern/no fill, `a:ln` width/fill/
  dash/cap/join/arrows, `wps:style` lnRef/fillRef colours), `wpg:wgp` groups (nested
  `wpg:grpSp`, chOff/chExt) and `wpc:wpc` canvases. **`ReadReport::has_unsupported_objects`
  is no longer set for drawings that are drawn completely**, so "Some objects in this
  document can't be shown yet" is gone for them; it stays for charts, SmartArt, OLE, ink,
  VML-only shapes, text boxes with text, picture fills, linked pictures and unknown preset
  shapes. The XML is still written verbatim (byte-identical round trip).
- **aw-layout (additive)**: `Item::Path(Box<ShapePath>)` (`segs: Vec<PathSeg>` in page
  points, `fill: Option<ShapePaint>`, `even_odd`, `stroke: Option<ShapeStroke>` with width,
  paint, dash lengths in points, `StrokeCap`, `StrokeJoin`; `story`; `behind`) and
  `Item::Picture { rect, clip, image, story, behind }` (the whole picture in `rect`, only
  `clip` visible; `clip == rect` when uncropped). `ShapePath::bounds()`. `behind` = drawn
  under the text layer (under shading too). Floating pictures are always `Item::Picture`;
  inline pictures stay `Item::Image`; solid opaque horizontal/vertical strokes in front of
  text become `Item::Line` (crisp like borders).
- **aw-layout (behaviour)**: new `float.rs`, called from `page::finish_page`. Each anchored
  drawing is placed on the page where its anchor's line is, per `relativeFrom`: page,
  margin (section margins vertically, the body horizontally), column (the column holding
  the anchor line), character (caret x), leftMargin/rightMargin/inside/outside (by page
  parity), paragraph (top of the paragraph's first line on that page), line, top/bottom
  margin; offsets, alignments and percentages; simplePos. **In a table cell with
  `layoutInCell`, "page" means the cell's box and "margin"/"column" the cell's text area
  (inside its cell margins)** — measured against Word on a two-column résumé table to
  within a pixel. Paint order: header/footer drawings (all under the body), body drawings
  behind text, body text, notes, body drawings in front, each layer by relativeHeight then
  document order. Inline DrawingML graphics (shapes, groups, canvases in `wp:inline`)
  reserve extent + effectExtent in their line (`para.rs`, `SegKind::Image` without a
  picture) and are drawn in that box.
- **Render (app)**: `scene::Prim::Shape(ShapePrim)` (flattened to device px) and
  `Prim::Image::clip`. egui path: convex fills use egui's anti-aliased polygon fill, other
  fills a trapezoid decomposition (holes, self-intersections, non-zero/even-odd) with a
  feathered edge; outlines tessellated by egui (dashes split, square/round caps extend the
  ends). CPU path (QA PNGs, thumbnails): vello_cpu fill/stroke. Cropped pictures clip the
  image cache's quads (`shapes::clip_shapes`). Behind-text drawings go to the fill layer,
  others above the text.
- **PDF**: `Item::Path` as a krilla path (fill rule, stroke caps/joins/dashes, opacity),
  `Item::Picture` as the image under a clip path. PDF/A-2b still validates.
- **Tests**: `aw-model` (presets, guides, arcs, colours), `aw-docx/src/read/drawing.rs`,
  `aw-docx/tests/drawings.rs` (parsing, info bar, byte-identical round trip),
  `aw-layout/tests/drawings.rs` (page-relative group with chOff/chExt, column/paragraph
  picture with negative offset, behindDoc and z order, prstGeom fill/outline/alignment,
  cell-relative positions, inline drawings, crop/rotation/hidden/absurd values, XML with
  AlternateContent end to end), `aw-pdf/tests/drawings.rs` (rendered with poppler),
  `app/src/engine/render/{shapes.rs, tests.rs}` (GPU vs CPU pixels). All documents are
  synthetic. `aw-layout/tests/hardening.rs` covers the new variants (it compiles again).
- **Not done yet (behave as noted)**: text inside text boxes (`wps:txbx`) is not drawn (the
  shape is; the info bar stays); wrapSquare/Tight/Through/TopAndBottom do not move text
  (every object is "in front of"/"behind" text); picture effects (shadows, glow, soft
  edges) are not drawn; rotated pictures are drawn unrotated and picture flips are
  ignored (shapes rotate and flip); VML-only shapes (`w:pict` without DrawingML) are not
  drawn; floating pictures cannot be clicked to select them yet (hit-testing needs a
  floating-object lookup in `geom.rs`); group fills (`a:grpFill`) count as no fill; theme
  line widths (`lnRef` idx 1-3) use the Office 2013+ theme values.

## 2026-10-22 — aw-layout (pagination): Word's page breaks in long tables, line heights

No public type, field or signature changed. Who needs to know: render/pdf (border items at
table page breaks), edit (baselines of lines with multiple line spacing), aw-text (request
below), QA. Measured against Word for the web on a one-table document whose middle row runs
over ten pages; all 12 page starts and the line counts of every paragraph now match.

- **Tables at page breaks (behaviour)**:
  - A row that continues on a new page starts with its next paragraph's space before, and
    the cell's last paragraph keeps its space after above the row's bottom border (both
    were dropped).
  - Inside borders (`insideH`) are never drawn at a page or column break, whether the break
    splits a row or falls between rows: the fragment that ends a page gets the cell's own
    bottom border, else the table's bottom border; the fragment that starts the next page
    gets the cell's own top border, else the table's top border. Before, the inside border
    was drawn at both the page bottom and the next page's top (a stray rule at the bottom
    of the page in tables with only inside borders, such as Word's résumé templates).
  - Widow/orphan control and keep-lines apply to the paragraphs of a row that breaks across
    pages (they were ignored inside cells).
- **Line heights (behaviour)**:
  - Multiple line spacing (`lineRule=auto` above 240) puts the extra leading *below* the
    text: the baseline stays at the ascent from the line top. This supersedes
    research/GAPS.md §2.1 and editing-behaviours §14.3 ("above"); Word places 1.2- and
    1.5-spaced text 2.4 and 6.1 pt higher than that rule did. Line heights do not change;
    text, carets and underlines move up inside their lines. Multiples below one still cut
    from the top.
  - Characters in the Symbol font (Word's default bullet U+F0B7) size their line with Word's
    Symbol metrics (ascent 0.992 em, descent 0.222 em, measured) instead of the substitute's:
    a 10 pt bullet line at 1.2 spacing is 0.48 pt taller than a Calibri line, as in Word.
    **Request (aw-text)**: these belong in `word_fonts` beside `WORD_LINE_EM` (it only
    knows the total em, not the ascent split); `para.rs` keeps them in
    `WORD_SYMBOL_METRICS` until then. Symbol runs now pass the symbol font's name (not the
    substitute's) as the family to `FontSystem::line_metrics`.
  - A run with a `w14:shadow` text effect (from the run, its character style, its paragraph
    style or the defaults) grows its line by the shadow's vertical offset (`dist`·sin
    `dir`): below the text for a falling shadow, above it for a rising one, on top of the
    line spacing (2.1 pt for Word's "Offset: Bottom Right" preset at single, 1.2 and 1.5
    spacing). Exact line spacing ignores it.
- **Internals (crate-private)**: `table::Piece::{lead, line_of}`, `CellLayout::{page_edges,
  tail}`, `RowFrag::{bottom_items, page_end_bottom}`, `render_row(.., page_top, story)`
  (replaces the two border flags), `table::keep_break`, `flow::RowEnd`.
- **Tests**: `crates/aw-layout/tests/word_pagination.rs` (synthetic documents for each rule);
  `paragraphs.rs` expects the new baseline.

## 2026-10-21 — wave 3 completion (finish, QA fixes)

Who needs to know: shell/app, layout, render, QA.

- **aw-layout (additive)**: `MarkKind::ObjectAnchor` marks where a floating (anchored)
  object sits that layout cannot position yet; screen-only and drawn only with formatting
  marks (before, a dotted box was always drawn). Floating objects no longer size the line
  they are anchored in (their run's font was making lines taller than Word's).
- **aw-layout (behaviour)**: the columns of a section that a continuous section break ends
  are balanced (shortest even column height, found by trial placement on the page), so
  the next section starts below them as in Word. Sections that run onto later pages are
  placed unbalanced. `Flow::snapshot/restore` and `set_balance_bottom` support this.
- **DocumentHost (additive, default no-ops)**: `settings_changed(&Settings)` (File >
  Options applied live: AutoCorrect, spelling on/off, language and ignore rules, Smart
  Cut and Paste, hidden text, Ctrl+Click, dark page), `search_results(max)`,
  `page_sizes()`, `paint_page_thumbnail(painter, index, rect)` (Navigation pane Results
  and Pages tabs) and `new_from_template_file(path)`.
- **AppCommand (additive)**: `GoToSearchResult(usize)` (host) and
  `NewFromTemplateFile(PathBuf)` (shell). `TemplateKind::{cli_name, parse}`.
- **CLI (additive)**: `--template <blank|single-spaced|FILE>`; a `.dotx` given as the
  first file starts a new document from it.
- **paths (additive)**: `write_document_atomic` keeps a replaced document's permission
  bits and creates new documents with 0666 minus the umask (settings stay 0600).
- **QA script**: while steps remain the window reports itself focused to egui, so typed
  text reaches the document under Xvfb without a window manager.
- `PlaceholderHost` (the pre-engine stand-in) was removed.

## 2026-10-21 — app/engine (host): `EditorHost`, canvas, input, clipboard, files, proofing

The real `DocumentHost` is `axentra_word::engine::EditorHost` (`main.rs` uses it instead of
`PlaceholderHost`). No fixed crate contract changed; one additive aw-edit API (below). Who
needs to know: shell/app (new QA flags, the shell-request queue, wheel zoom), edit (new
method), render (call order used), QA.

- **Cross-crate fixes (aw-edit, additive API)**: `Editor::edit_document(label, &mut |doc, sel| ..)` —
  an app-defined property edit applied as **one undo record** named `label` (selection
  clamped before and after; nothing recorded when the document is unchanged). The host uses it
  for edits that have no dedicated command: table style options (`tblLook` attribute and hex
  `w:val` kept consistent), cell shading/borders/alignment, row height, column width, AutoFit,
  numbering/bullet library formats and multilevel lists, odd/even headers, mirror margins,
  Link to Previous, Remove Page Numbers, footnote/endnote insertion, TOC insert/update/remove,
  Update Style to Match Selection, Move Paragraph Up/Down. Tests:
  `crates/aw-edit/tests/edit_document.rs`.
- **Engine layout** (`app/src/engine/`): `host.rs` (EditorHost, `HostConfig::from_settings` /
  `headless`), `commands.rs` (`classify(cmd)` sorts every `AppCommand` into Shell / Host /
  NotYet without a wildcard arm; `supports()` hides only NotYet), `state.rs` (RibbonState,
  style gallery in Word's order with document previews), `layout_job.rs` (UI-thread layout
  while a pass is < 12 ms, else a worker with the latest `Document` snapshot; back to the UI
  thread below 6 ms), `canvas.rs`, `input.rs`, `clipboard.rs`, `files.rs`, `proofing.rs`,
  `qa.rs`.
- **Not implemented yet** (hidden from the ribbon; `Unavailable` with a message if invoked):
  Paste as Picture, Paste Special, Clipboard pane, Text Effects, Define New List, Set
  Numbering Value, Sort, Borders and Shading dialog, diagonal borders / Horizontal Line,
  Styles pane, Create/Modify Style, Select Objects / Similar Formatting, Convert Text to
  Table, Bookmark, comments (new/browse/delete), Text Box, Format Page Numbers, field codes
  and empty fields, More Columns, Show Notes, Thesaurus, tracked-change recording and
  accept/reject, Table Properties, Delete Cells, Alignment Tab, Alt Text, Crop.
- **Conventions**: Date/Time fields insert the date/time as text (aw-model has no DATE
  field kind). Table of Contents is a real `TOC \o "1-3" \h \z \u` complex field (begin +
  separate on the first entry, end on an empty paragraph after) with TOC n styles and a
  right dot-leader tab; Update/Remove find it by its begin marker. Footnotes get a
  FootnoteReference-styled reference object and a FootnoteText paragraph starting with the
  NoteNumber object. Saving stamps `core.modified`, `lastModifiedBy` (Options user name),
  `created` if missing and `revision + 1`; `.dotx` sets the template main content type,
  `.docx` drops a template/macro one. Properties edits are not undo records (as in Word) but
  make the document dirty.
- **Clipboard** (GAPS §2.9): one arboard `Clipboard` on a worker thread; copy/cut write
  `text/html` = `<meta charset>` + `<!--AxentraWord:BASE64(Fragment::to_docx_bytes())-->` +
  `Fragment::to_html()`, plus plain text; `ctx.copy_text` only when arboard is unavailable.
  Paste uses the marker's fragment when its plain text equals the clipboard text (line
  endings and trailing newlines ignored), else the last internal copy when its text matches,
  else the text; an image-only clipboard becomes a picture.
- **Files**: AutoRecover writes `<id>.docx` + `<id>.json` `{original_path, saved_at, pid,
  title}` (id = time-pid-counter hex) when dirty and changed since the last snapshot; a clean
  save or closing the window removes them; snapshots whose pid is gone are offered in a
  "Document Recovery" window at startup (opened as "<title> (Recovered)", unsaved). Print:
  PDF into `$XDG_RUNTIME_DIR/axentra-word/print-<pid>-<n>.pdf`, then `lp [-d dest] -n N
  [-o page-ranges=..] -o sides=.. [-o collate=..] [-o number-up=..]
  [-o orientation-requested=4] [-t title] -- file` (argument vector, no shell); Word's Pages
  syntax `1-3, 5, p1s2` is parsed. No printers → a message suggesting Export to PDF.
- **Shell wiring (app.rs)**: `engine::request_shell(cmd)` / `take_shell_requests()` — the
  canvas context menu asks the shell for Font..., Paragraph..., Link... (and dropped
  .docx files to open); the shell drains the queue every frame. Ctrl+wheel zoom now steps 10 %
  per wheel notch from the raw `MouseWheel` events (egui's smoothed `zoom_delta` kept
  decaying for frames after one notch and zoomed 100 % → 10 % in two notches).
- **QA flags (cli.rs)**: `--type-text "<text>"` (typed as egui text events; `\n` Enter,
  `\t` Tab), `--run-commands "<step;step>"` (`select-all`, `bold`, `style:Heading 1`,
  `key:ctrl+shift+Left`, `click:x,y`, `dblclick:x,y`, `rclick:x,y`, `save:/p.docx`,
  `export-pdf:/p.pdf`, `open:..`, `zoom:80`, `table:3x4`, `find:..`, `replace:a=>b`,
  `wait:N`, ... see `engine/qa.rs`), `--exit-after-commands`, `--qa-render <file|sample>
  <dir>` (render agent's CPU path, no window). `--screenshot` waits for the script. Steps
  print `qa: <step>: ok` / errors to stderr and a failed step makes the exit status 1.
  `--context table,header,picture` now puts the real document into that state.
- **Requests**: layout — a picture wider than its table cell overflows into the next cell
  (Word scales it down on insert; the host fits inserted pictures to the cell, but opened
  files can still overflow). Shell — the Options dialog's settings reach the host only at
  startup (`HostConfig::from_settings`); a `DocumentHost::settings_changed(&Settings)`
  hook would let AutoCorrect/proofing options apply live.

## 2026-10-21 — app/engine/render (render): page renderer implemented, additions

`app/src/engine/render/mod.rs`: every contract signature is unchanged (no field added to
`PaintOptions`; `paint_page` keeps its 8 arguments). No crate under `crates/` was changed.
Who needs to know: the host/canvas agent (call order, new optional calls), QA.

- **Additions** (all optional): `impl Default for PaintOptions` (body editing: no marks,
  header/footer dimmed, `clip = Rect::EVERYTHING`, `MARK_COLOR`, light page);
  `PageRenderer::set_document_sections(&Document)` (call after open and after section edits so
  section-break marks read "Section Break (Next Page)" / "(Continuous)" / "(Even Page)" /
  "(Odd Page)" — the label is the start type of the section that follows; without it they read
  "Section Break"); `paint_grammar_underline(..)` (Word's blue double underline);
  `render_page_cpu_with(page, images, px_per_pt, &CpuRenderOptions { show_marks, dim,
  mark_color, dark_page })` (`render_page_cpu` = no marks, nothing dimmed; returns
  `(Vec::new(), 0, 0)` for invalid pages or above 16384 px a side / 120 Mpx); `invalidate()`
  (after `FontSystem::add_font_*`); `stats() -> RenderStats { atlas, meshes, images }`;
  `fonts()`; constants `MARK_COLOR` (#5B6F8F), `DARK_PAGE_COLOR` (#262626), `SELECTION_COLOR`
  (#C6DBF4) / `SELECTION_COLOR_DARK`, `SELECTION_TINT`, `FIND_COLOR` / `FIND_CURRENT_COLOR` (+
  `_DARK`), `SPELLING_COLOR` (#E81123), `GRAMMAR_COLOR`; QA: `qa_render_file(input, out_dir,
  &QaRenderOptions)` (input = .docx, .txt or the word `sample`), `qa_render_document`,
  `sample_document()` — lay out and write `page-NNN.png` through the CPU path, no GPU needed
  (the host may expose it as e.g. `--qa-render <file|sample> <dir>`).
- **Call order / semantics**:
  - Per frame: `paint_page_background`, then `paint_selection` / `paint_find_highlight` (before
    *or* after `paint_page`), `paint_page`, then squiggles and caret; `end_frame()` once at the
    end (if it is forgotten the next frame does its housekeeping).
  - `paint_page` leaves a slot between the page's fills (shading, highlight, cell colour,
    pictures) and its text. Selection and find highlights for the same page (same painter
    layer, same snapped origin, same egui pass) land in it in either call order: they cover
    shading and the text stays in its colour, like Word. Requested before `paint_page` they are
    drawn at once as a provisional tint and moved into the slot when the page is painted;
    for a page painted elsewhere they stay a multiply-like tint (`SELECTION_TINT`: exactly
    #C6DBF4 over white, black text stays near-black).
  - Dark page: text/ink colours invert HSL lightness (white -> #262626, black -> white); fills
    are additionally capped at lightness 0.25 so light text stays readable on them (yellow
    highlight becomes dark yellow); pictures are unchanged; selection/find use the `_DARK`
    colours. The host should pass a light caret colour on a dark page.
  - Dimming fades a story 55 % toward the page. Glyph runs use their `story`; fills, lines and
    pictures (which carry no story) count as header/footer when their centre lies above
    `Page::header.bottom()` or at/below `Page::footer.y`.
  - Marks: ¶ · → ↵ ¤ in the mark colour at the item's size (Calibri's substitute, fallback
    per character); a tab narrower than its arrow gets a shrunken arrow; page/section breaks
    are a dotted / double-dotted line with the label centred, dots only when the text leaves
    no room. `MarkKind::PageBreak` is also used for column breaks by layout, so those read
    "Page Break" too. `ObjectPlaceholder` is always drawn (dotted grey outline).
  - Lines follow aw-pdf's patterns (dash unit max(width, 0.5 pt), Dotted [u,u], Dashed
    [4u,2u], DashDot [4u,2u,u,2u], Wavy = aw-pdf's quadratic wave), snapped to device pixels,
    at least one device pixel thick. Pictures that cannot be decoded (EMF/WMF/SVG/TIFF,
    corrupt) get PDF export's #E7E6E6 box with a picture icon.
  - Synthetic bold/italic: aw-text's rasteriser already applies them for the run's face
    (`FaceInfo`), so the renderer adds nothing; only a run whose flags disagree with its face
    is emboldened (second pass 1/24 em right) or sheared (`SYNTHETIC_ITALIC_SKEW`) here.
  - Caret: 1 device px at 100 %, growing with zoom to 2 device px. Squiggle: Word's 3 px tall,
    4 px period triangle wave at 100 % (pixel-exact below 150 %, anti-aliased above).
- **Implementation notes**: glyph atlas of 2048² pages (shelf packer, key = face, gid, ppem
  in 1/4 px, subpixel bin of 1/4 px, tone), coverage mapped with a mild contrast boost on the
  light page (`a(1+k)/(ak+1)`, k = 0.35, measured against egui's own text) and egui's
  `2c - c²` on the dark page; uploads once per frame per dirty shelf; LRU per atlas page (4
  pages, up to 6 while every page is used by the current frame; never evicts a page used this
  frame). Page meshes cached by a content hash of the page + scale + options, in chunks of 384
  primitives with bounds (culled against `PaintOptions::clip` ∩ painter clip); scrolling only
  translates cached meshes. Pictures decode on two worker threads at the drawn device size
  (re-decoded after large zoom changes). Glyphs above 512 px/em are rasterised at 512 and scaled.
- **Measured** (3 dense Letter pages, 9,396 glyphs, ppp 1.25, `--profile` release-like):
  first frame (rasterise + atlas + build) 6 ms; unchanged frame 0.045 ms; scrolling 0.06 ms;
  rebuilding all three pages after edits 0.33 ms. Unoptimised dev build: 22 ms / 0.1 ms /
  0.12 ms / 2.4 ms. Real eframe+glow under Xvfb: 0.02–0.07 ms per frame for the visible pages.
- **Tests** (`app/src/engine/render/tests.rs` and per-file): atlas packer/LRU/eviction,
  glyph keys and subpixel bins, page-pt -> device-px transforms, mesh building for a glyph
  run, line patterns, marks, dimming/dark colours, headless egui frames (garbage pages, NaN,
  huge sizes), mesh reuse/scroll/zoom, culling, the egui path rasterised in software
  (`softgl.rs`, like egui_glow) matching the CPU path (mean |Δluma| 0.003), highlights under
  text in both call orders; ignored: `qa_render_pngs` (`AXENTRA_RENDER_QA_DIR=dir`) and
  `paint_timing`.
- **Requests**: none blocking. Nice to have from layout: the section-break type on
  `MarkKind::SectionBreak` marks and a separate kind for column breaks.

## 2026-10-21 — aw-edit (edit review/hardening)

No signature changed (`crates/aw-edit/src/lib.rs`: doc comments only). Who needs to know: app
(cell ranges it sets, breaks in headers/footers, Shift+click in the selection bar), docx
(wrapper marks are now respected), layout (nothing new).

- **Panics fixed**: an app-set `Selection::cells` range beyond the table grid (Distribute
  Columns sliced out of range; Insert Columns could add millions of columns) is now clamped to
  the table's rows and grid columns before every command. Increase Indent / Tab at a paragraph
  start overflowed on huge indents: indents now step to at most 22" (31680 twips, Word's limit).
  Grid width sums overflowed on huge `gridCol` values (now summed in i64 and clamped). Pasting a
  note into a document that already uses note id `i32::MAX` overflowed (the smallest free id is
  used then).
- **Invalid structure fixed**: copying a cell range that covers no cell produced a table without
  rows (`copy()` now returns `None`). Paste repairs every `Fragment` first (tables without rows
  dropped, cells ending with a paragraph, spans fixed), so a foreign or hand-made fragment can
  never break the document.
- **Behaviour fixes**:
  - New rows (Tab in the last cell, Insert Rows), new cells (Insert Columns) and copied partial
    rows no longer copy content-control wrapper marks (`aw_docx::conv::WRAP_PREFIX` entries in
    `CellProps::extra` / `Row::extra`), as the docx entry asks. Splitting a table
    (Ctrl+Shift+Enter) keeps a block wrapper's start on the first table and moves its end to the
    second.
  - AutoCorrect and Replace change only the characters that differ and keep markers: "hello" →
    "Hello" rewrites only the "h" (the rest keeps its own formatting), and a bookmark or field
    around a corrected or replaced word stays around the new text (it used to collapse to the
    word's start).
  - Text typed at a caret right before a complex field (`FieldBegin` marker) goes before the
    field, not into its result (which Word replaces on update). Typing right after a field
    result drops the Hyperlink character style (§4.1 rule 4). Paste Text Only inside a link
    drops the Hyperlink style along with the link.
  - Backspace at the start of a paragraph with a direct left indent steps it back 0.5" per
    press, then merges (§5.2 "reduce the left indent by 720"); it used to drop the whole indent
    at once. List items are unchanged at level 0 (number, then indent, then merge).
  - Page, column and section breaks are ignored outside the main story (headers, footers,
    notes), as in Word.
  - Delete / Backspace no longer remove an empty paragraph next to a table when that paragraph
    carries a section break (the break mark survives, as it does in merges).
  - `select_line(.., extend: true)` after a plain click extends from the selection's anchor
    (Shift+click in the selection bar) instead of selecting only that line; `select_line`
    validates an app-set selection first.
  - HTML clipboard: `data:` URIs use standard MIME types (`svg+xml`, `jpeg`, `tiff`, `x-emf`,
    `x-wmf`).
- **Performance** (these were quadratic): Change Case Title/Sentence and the per-character span
  lookup are linear; the selected-lines count (`counts(Some(layout), true)`) looks lines up in a
  map; Page Setup on a long selection computes the section list once; `selection_format()`
  resolves each distinct (paragraph style, table style, run properties) once. Release, 5000
  paragraphs (about 200 pages): select-all ribbon state 7 ms, Bold 20 ms, Title Case 27 ms,
  copy 7 ms, paste in the middle 5 ms, Replace All with 5000 hits 5 ms; Title Case of a
  200,000-character paragraph 14 ms (`cargo test --release -p aw-edit --test perf -- --ignored`).
- **Limits worth knowing**: tables nested about 150 levels deep work on a 2 MB thread stack
  (model `Clone`/`PartialEq` recursion); .docx files cannot nest beyond about 84 levels.
- **Tests**: `tests/robustness.rs` (13 unusual and malformed documents × random sequences of every
  public command, including garbage app-set selections and cell ranges; an every-command-at-
  every-position sweep; visual moves and line selection against fresh and stale real layouts;
  an ignored `explore` test for long runs, `AW_SEEDS=n`), `tests/review.rs` (regressions for the
  above and a .docx round trip of an edited document), `tests/perf.rs` (ignored timings).
- **Requests**: none. The aw-layout cell-range request of the entry below is done on the layout
  side (`selection_rects` reads grid columns).

## 2026-10-21 — aw-layout (layout review/hardening)

No type, field or signature removed or renamed. Who needs to know: edit (cell selections), app
(diagnostics), pdf/canvas (unchanged paint conventions).

- **Addition**: `LayoutStats::notes_laid_out` — footnotes/endnotes laid out from scratch in the
  last pass. Notes are now cached like headers/footers (keyed by note id, display number and
  width, validated by the note story's block pointers), so typing in the body no longer lays out
  every note again (400 footnotes: 5.0 ms → 0.6 ms per keystroke).
- **Edit request done**: `selection_rects` reads `CellRange::first_col..=last_col` as **grid
  columns** (gridBefore and gridSpan count); a cell is highlighted when its grid span meets the
  range. Cells unknown to the model (stale layout) fall back to their cell index.
- **Behaviour fixes**:
  - A table row that does not fit below repeated header rows on a fresh page used to move on
    forever (one header-only page per attempt; 1216 pages for a 450 pt picture under a 260 pt
    header). Such a row is now placed below the header and overflows the page bottom, also
    when the table itself starts a page. Repeated header rows add no `LayoutDoc::headings`
    entries and no footnotes (both belong to the first occurrence).
  - Table rows reserve room for the footnotes they reference (a row with a footnote could
    overlap the note area).
  - Keep-with-next chains are measured incrementally and the walk stops once the chain is
    taller than a column (Word gives up then). A document with keepNext on every paragraph was
    quadratic: 3000 paragraphs took 90 ms per relayout, now 3.7 ms.
  - Long paragraphs: a line's glyphs are found by binary search instead of scanning the whole
    run once per line (a 20,000-word single-run paragraph: 94 ms → 12 ms per layout).
  - "Page break before" at the top of a later column now starts a new page (it stayed in that
    column).
  - Kerning (`w:kern`) applies in every compatibility mode; only ligatures/contextual
    alternates need mode 14+ (Word 2007-mode documents lost their kerning).
  - Mirror margins: on even (left-hand) pages the text starts at the outside margin (`w:right`)
    and the gutter sits on the inside (right); the gutter used to be added on the left.
  - Tables without `w:tblGrid` (or with zero-width grid columns) take those columns from the
    cells' `w:tcW`; columns nobody describes share the rest of the text width.
  - Tables nested more than 64 levels deep are not laid out (stack guard for in-memory models;
    400 levels used to overflow a 2 MB thread stack; files cannot nest that deep).
- **Measured** (release): 52 Letter pages 21.7 ms full / 3.6 ms per edit (unchanged); 212 pages:
  6–8 ms per edit inside `layout()` plus about 1 ms to drop the previous `LayoutDoc`.
- **Tests**: new `crates/aw-layout/tests/hardening.rs`, including a randomized test (8 seeds × 40
  mixed edits: text, paragraphs, keeps, breaks, lists, tables with merges, footnotes, PAGE
  fields, sections/columns, tabs, RTL, hidden runs, images, alignment, both display options)
  asserting incremental layout == fresh layout and layout invariants after every edit (run once
  with 60 × 120 edits as well).
- **Requests**: none.

## 2026-10-21 — aw-edit (edit): editor implemented, additions and conventions

Every original type, field, variant and signature in `crates/aw-edit/src/lib.rs` is unchanged
(the private `_private: ()` field became the editor's private state). Who needs to know: app
(DocumentHost wiring, ribbon state, clipboard, Ctrl+Y), layout (cell-range request below).

- **Additions**: `Editor::options: EditOptions { smart_cut_paste, show_hidden_text }` (pub
  field; set `show_hidden_text` together with `LayoutOptions::show_hidden_text`).
  `AutoCorrectOptions` gains `correct_two_initial_capitals`, `capitalize_table_cells`,
  `replace_text`, `fractions`, `tabs_set_indent` (all on by default, as Word) and
  `AutoCorrectOptions::none()`. `SelectionFormat` gains `double_underline`, `double_strike`,
  `small_caps`, `all_caps`, `hidden` (`None` = mixed) and `painter_armed`. `Editor::redo_label`,
  `undo_labels` (newest first, for the Undo drop-down), `undo_many(n)`, `repeat_label`
  (`None` = "Can't Repeat"), `clear_pending_format` (Esc). `Fragment::to_docx_bytes`,
  `from_docx_bytes`, `to_html` (semantic HTML, inline CSS, images as data: URIs, wrapped in
  `<!--StartFragment-->`/`<!--EndFragment-->`), `from_plain_text`.
- **Return-value conventions**: `undo_label()` is "Undo Typing" style; labels are Word's
  (Typing, Clear, AutoCorrect, AutoFormat, Bold, Font Size, Paragraph Formatting, Style, Paste,
  Cut, Insert Table, Replace All, Page Number, Header/Footer...). `repeat()` returns whether there
  was a command to repeat (true even when it changed nothing); Ctrl+Y = `redo()` when
  `can_redo()`, else `repeat()`. `paste_format()` returns whether the painter is *still armed*
  (sticky mode); false when it was single-use or not armed. Toggles/sizes with a collapsed caret
  outside a word set a pending format (no undo record, no revision change); `selection_format()`
  reports it.
- **Selection conventions**: a selection that reaches offset 0 of the next paragraph includes the
  paragraph mark. `select_all` and `select_paragraph_at`/`select_line` on the last paragraph of a
  story or cell include that final mark while the selection stays unchanged (copy is then
  closed-ended; character formatting also reaches the mark). **`CellRange::first_col..=last_col`
  are grid columns** (honouring `gridBefore`/`gridSpan`, editing-behaviours §3.6); a text
  selection whose ends are in different cells of one table becomes a cell range automatically.
  Positions are clamped before every command (bad paths go to the nearest paragraph), so the app
  may set `ed.sel` directly.
- **Visual moves**: when the `LayoutDoc` has no line for the caret (empty or stale layout) the
  editor falls back to paragraphs as lines (PageUp/Down = 10 paragraphs); layout caret stops
  inside hidden text/deleted revisions snap to the start of that text.
- **Undo/dirty**: `revision()` changes on every document change including undo/redo;
  `is_dirty()` compares content-state ids, so undoing back to the saved state is clean;
  `mark_saved()` also ends the open typing record. 1000 records or ~64 MB of unshared snapshot
  content. `Editor::new` repairs malformed structure (spans vs text, object count, markers,
  tables without rows, rows without cells, stories/cells not ending with a paragraph) before any
  record exists; nothing else in the document is changed.
- **Fragments**: carry only the styles they use (plus `basedOn`/`link`/`next` chains and the
  default styles), their numbering, images (renumbered), notes and the package relationships
  opaque content needs. Plain text uses the *source* list labels ("3.\t"), Symbol/Wingdings
  bullets mapped to Unicode. In .docx form `open_end` is
  `<w:docVars><w:docVar w:name="AxentraWord.OpenEnd" w:val="1"/></w:docVars>` in settings. Paste
  maps styles by name (destination wins), reuses an identical list definition (same-document
  copies continue their list), drops bookmarks whose names exist, drops comment anchors, strips
  section breaks when pasting into a cell or header/footer and clears header/footer references
  of pasted section breaks.
- **Model writes worth knowing**: typed URLs become `Hyperlink { url, history: true }` +
  Hyperlink character style (GAPS A11; `www.` gets `http://`, addresses `mailto:`). Insert Table
  writes Table Grid, `tblW auto`, `tblLook 04A0` flags, grid = text width − 10 split evenly
  (remainder to the last columns, GAPS A10), `tcW dxa` per cell. Header/footer creation adds a
  part with the Header/Footer style and references it from the first section (later sections
  inherit); First sets `title_page`, Even sets `Settings::even_and_odd_headers`. Page numbers are
  `InlineObject::Field { Page, " PAGE   \* MERGEFORMAT " }`. Section breaks split the paragraph;
  the new break paragraph gets a copy of the current section and the following section starts
  the requested way. Merging across a section-break paragraph keeps the break (two breaks never
  merge).
- **Dependencies**: `base64` (workspace pin) for HTML images; dev-only `aw-text` (layout tests).
- **Requests**:
  - aw-layout: `selection_rects` reads `CellRange::first_col..=last_col` as cell indices; the
    editor uses grid columns (identical for tables without merged cells or `gridBefore`). Please
    highlight the cells whose grid span intersects `first_col..=last_col`.
  - aw-model (nice to have): `builtin_style` has no "List Bullet"/"List Number" (Ctrl+Shift+L);
    `ensure_builtin_style("List Bullet")` currently adds nothing.

## 2026-10-21 — aw-layout (layout): paginated layout implemented, additions and conventions

All original types, fields and signatures in `crates/aw-layout/src/lib.rs` are unchanged (no
field was added to any struct). Who needs to know: edit (caret/line semantics), app/canvas
renderer (marks, lines, header/footer areas), pdf (already matches its conventions above).

- **Additions**: `Layouter::invalidate()` (drop every cache, e.g. after `FontSystem::add_font_*`,
  which changes font resolution without the layouter noticing), `Layouter::stats() ->
  LayoutStats { blocks_laid_out, blocks_reused, passes }` (re-exported `aw_layout::LayoutStats`),
  `impl Debug for Layouter`. `Layouter` is `Send`; `LayoutDoc` is `Send + Sync`.
- **Line/caret conventions** (documented in the crate docs):
  - A soft-wrapped line's `end` equals the next line's `start`; affinity decides the line there
    (`Upstream` = end of the earlier line, after its hanging trailing spaces).
  - A line ending in a manual break (U+000B / U+000C / U+000E) ends **before** the break char
    (`end` = its offset, the last caret stop) and the next line starts **after** it, so those
    offsets are never ambiguous. A trailing manual line break puts the paragraph mark on its own
    empty line; a page/column break that is the last char of a paragraph keeps the mark on the
    same line (Word 2013+), so that line has `ends_paragraph` and two stops (before/after the
    break).
  - Caret stops exist at every grapheme boundary, also inside hidden text and deleted revisions
    (all at the same x there); the editor skips those. List labels have no caret stops (the first
    stop of a list item is after the label and its tab).
  - Lines of a repeated table header row are listed on every page they are drawn on and
    header/footer lines on every page; `caret`/`line_of`/`page_of` use the first occurrence.
- **Geometry**: `LineBox::cell` is the innermost cell's rectangle for this page fragment and
  equals that cell's `CellBox::rect`. `Page::header`/`Page::footer` are the full-width top and
  bottom margin strips (header strip grows if the header is taller). `Hit::in_selection_bar` is
  set left of `Page::body` (line/row selection) and in the 3 pt zone inside a cell's left edge
  (cell selection). `HitScope::Any` prefers the region under the point (header strip, footer
  strip, body). `selection_rects` extends a line whose paragraph mark is selected to the right
  edge of its text column; a selected manual break adds a 4 pt block; `sel.cells` selects
  `CellBox`es by model row and cell index (`first_col..=last_col` are cell indices).
- **Paint conventions**: double underlines and double borders are two `Solid` lines (never
  `LineStyle::Double`); `PageBreak` marks are also used for column breaks; anchored drawings
  (`InlineObject::Opaque { anchored: true }`) become a zero-width `ObjectPlaceholder` mark (floating
  layout is P1), unknown inline objects a 1 em placeholder, and fallback images of inline opaque
  objects an `Item::Image`. Tracked changes: deleted runs are hidden, lines with revisions get a
  0.75 pt #C00000 change bar 9 pt left of the body; comment ranges get a #FFF2B3 `Fill` behind
  the text. Paint order on a page: header/footer, body, footnotes; `Page::lines` order: body,
  header/footer, notes.
- **Word rules chosen where the research was open** (research/GAPS.md §3): tab stops and default
  tab stops are measured from the container's left edge (page margin / cell content box), not
  from the paragraph indent (Word's ruler shows default stops at fixed 0.5" marks; LibreOffice
  imports DOCX with indent-relative tabs off); a custom stop clears default stops before it and a
  hanging indent is an implicit stop. Lines ending in Shift+Enter are justified unless
  `do_not_expand_shift_return`. Multiple line spacing scales the whole line (pictures included)
  and puts the extra above the text; exact spacing cuts from the top. Super/subscript 58 %
  raised 33 % / lowered 8 %, small caps 80 %. PAGE uses the section's `pgNumType fmt`;
  NUMPAGES/SECTIONPAGES stay Arabic unless their field code has a `\*` switch. Paragraph
  borders of adjacent paragraphs with identical borders and indents form one box. An autofit
  table nested in a cell is scaled down to fit the cell; top-level tables use the grid as is.
  Footnotes are numbered 1, 2, 3 in reference order, endnotes i, ii, iii and placed after the
  body.
- **Right-to-left text** (simplified bidi in LTR paragraphs): strong RTL characters (Hebrew,
  Arabic, ...) and neutrals between them are shaped with `ShapeFeatures::rtl` (glyphs in visual
  order, as aw-pdf expects) and each maximal RTL range on a line is drawn mirrored within its
  extent; line breaking, caret stops and selection stay in logical order (carets inside RTL text
  are approximate). RTL paragraphs (`w:bidi`) are laid out left to right.
- **Performance** (release, `cargo test --release -p aw-layout --test pagination -- --ignored`):
  52 Letter pages full layout 21 ms (25 ms with cold font caches), single-paragraph edit 3.2 ms
  worst of 20; 212 pages: 87 ms full, 17 ms per edit (linear in pages: copying and dropping page
  items).
- **Dependencies**: dev-only `aw-docx` (fixture tests).
- **Requests**: none blocking. Nice to have for later waves: a horizontal scale on `GlyphRun`
  (`w:w` character scaling is ignored today because a glyph run cannot express it).

## 2026-10-21 — aw-pdf (pdf review/hardening)

No signature changed. Behaviour fixes and two conventions. Who needs to know: layout (RTL glyph
order, run sizes), app (font licensing behaviour, error texts).

- **Restricted-licence fonts** (OS/2 `fsType` permission nibble exactly 2) are now drawn as
  outlines in every export, not only under PDF/A — Word's default "Bitmap text when fonts may
  not be embedded". Their text is not extractable (as in Word). Installable / Preview & Print /
  Editable fonts are embedded as before.
- **Runs under 0.1 pt are not drawn** (`paint::MIN_FONT_SIZE`; Word's minimum is 1 pt). Smaller
  sizes used to write numbers like -3.7e33 into the content stream, which readers reject.
- **Long runs**: one `GlyphRun` is drawn in pieces of about 4096 glyphs, never splitting a cluster,
  so PDF/A's 32767-byte string limit holds (a 25,000-glyph run used to fail PDF/A).
  Each glyph's text range is capped at 256 bytes (`paint::MAX_CLUSTER_BYTES`): ActualText and
  ToUnicode stay short (a whole-text range on every glyph used to fail PDF/A).
- **Synthetic italic**: a glyph raised or lowered by `PlacedGlyph::y` keeps its x. The shear
  applies about each glyph's own origin, as on screen. Before, it was sheared about the run
  baseline and moved by 0.21 × y.
- **Damaged images**: after krilla rejects one PNG/GIF/WebP, all remaining pass-through images
  of those formats are decoded once and broken ones become placeholders. The retry loop runs
  while each retry changes something, so any number of damaged pictures exports. Before, the
  export failed after 6 retries.
- **A krilla panic while drawing a page** is returned as `PdfError("internal error: ...")` instead of
  aborting the process. Before, `Surface::drop` asserted during unwinding.
- **Internal links**: a bookmark at a soft-wrap offset jumps to the line it starts on (the next
  line). A paragraph laid out several times (repeated table header row) resolves to its first
  occurrence. A hyperlink whose URL is `#name` is an internal jump to bookmark `name`. Link
  rectangles and destinations beyond ±1e6 pt are dropped or clamped.
- **Dates**: a UTC offset between -00:59 and -00:01 cannot be written with its sign (PDF/XMP put
  the sign on the hour), so such a date is written in UTC.
- **Language**: Word's "no language" `x-none` is not written as `/Lang`.
- **Layout note (RTL)**: right-to-left runs must arrive in visual order (shape with
  `ShapeFeatures { rtl: true, .. }`; clusters then decrease along the run). krilla then writes
  `/ReversedChars` and the text copies in logical order (verified with pdftotext for Hebrew and
  Arabic). A Hebrew run shaped LTR is drawn left to right and copies reversed.
- **Tests**: the end-to-end tests through the real `aw_layout::Layouter` are enabled now that
  layout is implemented (model paragraphs, the docx fixture with its internal link and heading
  bookmarks, and unusual documents with formatting marks on, in both modes).
- **Requests**: none.

## 2026-10-21 — aw-pdf (pdf): export_pdf implemented, additions and conventions

`export_pdf(layout, doc, fonts, opts)` is unchanged. Who needs to know: app (Export > Create PDF,
print via PDF), layout (the conventions below), canvas/renderer (line style numbers).

- **`PdfOptions` additions** (still `Default`; build it with `..PdfOptions::default()`): `subject`,
  `keywords` (`,`/`;` separated), `language` (BCP 47, written as `/Lang`), `creation_date:
  Option<PdfDateTime>`, `omit_document_properties: bool`. Semantics: `title`/`author`/`subject`/
  `keywords` left `None` are taken from `Document::core` (title, creator, subject, keywords) unless
  `omit_document_properties` is set (Word's "Document properties" checkbox off). `language: None`
  uses `styles.default_run.lang`. Creator is "Axentra Word"; Producer "Axentra Word 0.1.0 (krilla 0.8.2)".
- **New `aw_pdf::PdfDateTime`** `{ year, month, day, hour, minute, second, utc_offset_minutes }` with
  `new`, `with_time`, `from_unix_seconds`, `now_utc`, `parse_w3cdtf` (core.xml dates). The crate
  reads no clock unless PDF/A has no date (PDF/A requires one): then `core.modified`,
  `core.created`, else `now_utc()`. App: pass `creation_date: Some(PdfDateTime::now_utc())`, as Word
  stamps the export time.
- **App mapping** from `command::PdfOptions`: `range` -> `pages` (0-based inclusive),
  `bookmarks_from_headings` -> `bookmarks`, `!document_properties` -> `omit_document_properties`.
  `structure_tags` (tagged PDF) and `minimum_size` are not implemented yet (no structure tree is
  written; the PDF does not claim to be tagged).
- **Errors**: `Err` only for a page range that is reversed or starts after the last page (the end
  is clamped), or a PDF/A rule the content cannot meet. An empty `LayoutDoc` exports one blank page
  sized from `final_section`. Malformed layout values (NaN, out-of-font glyph ids, text ranges off
  char boundaries, zero/negative boxes, absurd sizes) are clamped or skipped; krilla panics are
  caught and reported as `PdfError`.
- **Layout conventions the PDF relies on** (layout: please keep; they match what `para.rs` does now):
  - `PlacedGlyph::x` is the draw position (pen + shaping x offset) relative to `origin.0`, `y` is
    y down, `text_start..text_end` is the cluster's byte range in `GlyphRun::text` (all glyphs of a
    cluster share it). This range is the ToUnicode/ActualText source, so copy/search depend on it.
  - `Item::Line` (x0,y0)-(x1,y1) is the stroke's **centre line**, `width` its thickness. PDF styles,
    with u = max(width, 0.5 pt), butt caps: Dotted dashes [u, u], Dashed [4u, 2u], DashDot
    [4u, 2u, u, 2u]; Double = two strokes of `width` centred ±width (gap = width); Wavy = quadratic
    wave, half wavelength max(3u, 1.5 pt), peaks ±u. The screen renderer should use the same
    numbers (`crates/aw-pdf/src/paint.rs` constants).
  - `Item::Mark` is never exported (ObjectPlaceholder included). Images that cannot be embedded
    (EMF/WMF/SVG/TIFF, corrupt data, unknown `ImageId`) get a #E7E6E6 box with a 0.5 pt #A6A6A6
    border, so layout should emit `Item::Image` with an object's `fallback_image` when it has one.
  - Links: adjacent runs with the same target on one line become one annotation (rect = glyph x
    extent x face ascent/descent). `url` (+ `#anchor`) -> URI action, percent-encoded to ASCII;
    anchor-only -> XYZ destination at the body `LineBox` holding the bookmark's offset (`_top` =
    page 1), so internal links need `Page::lines` for body paragraphs. Targets outside an exported
    page range are dropped.
  - Bookmarks: `LayoutDoc::headings` (level 0-based; a skipped level nests under the previous
    shallower heading), destination (0, `y`) on the heading's page.
- **Fallbacks, so one resource never fails an export**: a font with no glyf/CFF/CFF2 table, a
  restricted-licence font (fsType) under PDF/A, or a font krilla fails to subset is drawn as
  outlines (its text is then not extractable). An image krilla cannot decode is decoded with
  `image` and embedded as RGBA, else replaced by the placeholder. CMYK JPEGs are converted to RGB
  under PDF/A. Faces that differ only in synthetic bold/italic share one embedded font.
- **Measured**: 100 Letter pages / 55,200 glyph runs export in 88 ms (release) and 266 ms (dev profile).
- **Dependencies**: `skrifa` and `log` (workspace pins); dev-only `aw-docx`, `serde_json`. Tests
  use poppler-utils (and qpdf when present) and skip cleanly without them.
- **Requests**: none.

## 2026-10-21 — aw-docx (docx review/hardening)

No signature changed. Additions in `aw_docx::conv` and behaviour fixes. Who needs to know:
edit (wrapper marks in `extra` lists), layout (unchanged), app (new warning text).

- **New wrapper conventions** (content controls / custom XML that enclose table structure are
  now kept instead of losing their `sdtPr`):
  - a block wrapper whose content starts (ends) with a table is kept on that table as a
    `TableProps::extra` entry with `after == conv::WRAP_BLOCK` (`WRAP_BLOCK_END`);
  - row-level wrappers: `Row::extra` entries with `after == conv::WRAP_ROW` (shell, first
    enclosed row) / `conv::WRAP_ROW_END` (last row);
  - cell-level wrappers: `CellProps::extra` entries with `after == conv::WRAP_CELL` /
    `conv::WRAP_CELL_END`;
  - `conv::WRAP_PREFIX` ("wrap:") prefixes every wrapper mark. Such entries are never written
    inside a property container. **Edit:** when cloning a row, cell or table to create a new
    one, drop `extra` entries whose `after` starts with `WRAP_PREFIX` (otherwise the content
    control is duplicated). Unmatched halves are tolerated by the writer.
- **Writer fixes**: id allocation can no longer overflow (bookmark/revision ids stay in
  0..=i32::MAX, `wp:docPr` ids in 1..=u32::MAX; out-of-range model ids are renumbered); a
  block-wrapper end mark moved into a table cell can no longer close an element outside the
  cell (it used to produce ill-formed XML); tables without rows are not written; a grid with
  fewer columns than a row needs is extended (last column width repeated, at most 1024);
  an attribute repeated in `Paragraph::attrs` / `Row::attrs` / `Hyperlink::extra_attrs` /
  `TableProps::look` is written once (first wins); verbatim children of a field object's run
  properties (e.g. `w:rPrChange` with its id) are written on the result run only; a modelled
  picture whose part is also kept as a passthrough part (verbatim XML uses it too) shares
  that part instead of writing a duplicate copy.
- **Reader fixes**: a complex field that is never closed no longer swallows the rest of its
  story as field instruction (its begin is ignored and `ReadReport::warnings` gets "A field in
  the document is not closed; its field code was ignored."); header/footer references whose
  relationship or part is missing are dropped instead of being kept with a dangling `r:id`;
  relationships referenced from verbatim property children (e.g. `w:printerSettings`) are kept;
  a picture whose relationship is also used elsewhere in the same drawing keeps that
  relationship; a `w:document` without `w:body` reads as one empty paragraph; all range
  markup (move/customXml ranges, not only bookmarks/comments/perms) between rows or cells is
  kept as markers of the next paragraph; children of `w:tblGrid` other than `w:gridCol`
  (`w:tblGridChange`) are kept in `TableProps::extra` as a child supplement with
  `after == "@w:tblGrid/"` and written back inside the grid.

## 2026-10-21 — app (app-shell review/hardening)

No fixed crate contract changed; additions to the app-side interfaces the canvas/editing
wave uses. Who needs to know: whoever wires the real `DocumentHost` and keyboard handling.

- **Keyboard**: the shell now calls `keymap::Keymap::translate_in(events, mods,
  InputFocus { text_field, popup_open, backstage })` (`translate` is unchanged and is the
  focus-agnostic core). With a drop-down/menu open, Esc is left to egui so the popup closes;
  while Backstage is shown only `Scope::Global` shortcuts fire (Ctrl+B/Ctrl+Z no longer reach
  the hidden document) and Esc leaves Backstage. Shortcuts are also paused while the ribbon's
  More Colors dialog is open (`RibbonUi::modal_open`).
- **Underline Color**: Home > Underline > Underline Color ▸ is now a real picker
  (`ColorTarget::UnderlineColor`, `MenuItem::ColorPicker`) that sends
  `AppCommand::UnderlineColor(ColorChoice)` to the host; `AppCommand::MoreColors` is no longer
  produced by the ribbon.
- **Files**: `instance::route_startup_files` — `AxentraWord FILE...` focuses the window that
  already has a file and exits when every file is open elsewhere (GAPS §2.10). Save As /
  Export names typed without a known extension get one (`app::with_format_extension`), with a
  replace prompt if that name exists. `Settings::save_merged` (three-way merge; windows no
  longer overwrite each other's settings) and `RecentList::reload` (the file is the shared
  truth; a removed entry stays removed).
- **AutoSave** now saves ~2 s after the last input instead of on the first change and every
  2 s while typing; the host's `save` is called at most once per 2 s.

## 2026-10-21 — aw-docx (docx): reader/writer implemented, conventions inside model fields

No aw-model type changed. `crates/aw-docx/src/lib.rs` keeps its signatures; added: `pub mod conv`
(the constants below), `impl From<std::io::Error> for DocxError`, `Error::source`. Who needs to
know: edit (keep/move markers and `extra` lists as opaque data), layout (what the opaque items
mean), app (ReadReport, `conv`).

- **`InlineObject::Opaque`**: `xml.after == Some(conv::PARA_LEVEL)` ("w:p") means the element
  sits directly in the paragraph (`m:oMath`, paragraph-level `mc:AlternateContent`, unknown
  visible elements); anything else is run content (`w:drawing` with `wp:anchor`, `w:pict`,
  `w:object`, run-level `mc:AlternateContent`, `w:separator`...). Both take one U+FFFC.
  `fallback_image` is the first `a:blip`/`v:imagedata` found, sized from `wp:extent` or the VML
  style; `anchored` is true for `wp:anchor` / VML `position:absolute`.
- **Read-through wrappers** (`w:sdt`, `w:customXml`, `w:smartTag`, `w:dir`, `w:bdo`) are pairs of
  `MarkerKind::Opaque` whose `after` is `conv::WRAP_INLINE`/`WRAP_END` (inside a paragraph) or
  `conv::WRAP_BLOCK`/`WRAP_BLOCK_END` (first marker of the first enclosed paragraph / last
  marker of the last one). The start marker's `xml` is the wrapper shell (start tag + `sdtPr` /
  `sdtEndPr` / `customXmlPr` / `smartTagPr` + end tag); end markers have empty `xml`. Editors
  should keep them as zero-width markers; the writer tolerates a lost half (unmatched ends are
  dropped, open wrappers are closed at the end of the paragraph / block list). Row- and
  cell-level content controls are read through without their wrapper.
- **Fields**: a field nested in another field's *instruction* is encoded inside the outer
  `FieldBegin::instr` as `U+0001 instr U+0002 result U+0003` (illegal in XML text, so
  unambiguous). `FieldBegin::extra`, when set, is the verbatim begin `<w:fldChar>` (form-field
  `w:ffData`, `w:dirty`, `w:fldLock`) and is written instead of a plain begin. PAGE / NUMPAGES /
  SECTIONPAGES become `InlineObject::Field` only when their result is plain text in one
  paragraph; otherwise they stay markers. Unbalanced FieldBegin/Separate/End markers in a story
  are dropped on write so the output is always balanced.
- **`extra` lists**: preserved children carry `after` = canonical name (e.g. "w:pStyle") of the
  closest preceding sibling whose schema position is known; entries whose `after` starts with
  `'@'` are *attribute supplements* (unmodelled attributes of a modelled element, e.g.
  `@w:pgSz` holding `w:code`, `@w:pPr/w:spacing` holding `w:beforeLines`, `@w:abstractNum`
  holding `w15:restartNumberingAfterBreak`; `@w:tcBorders/` holds diagonal border children).
  Copy `extra` wholesale; never emit supplements as elements.
- **`InlineImage::original`** is set only for pictures the writer could not regenerate exactly
  (crop, rotation, effects, extLst...). Its `a:blip/@r:embed` is `""` and `wp:docPr/@id` is
  `"0"`; the writer fills in the relationship id and a unique id and patches extent, `a:ext`,
  name and descr from the model, so resizing/alt-text edits work on such pictures too.
- **`Package`**: `raw_parts` keys `word/fontTable.xml`, `word/webSettings.xml` (verbatim, BOM
  removed), `docProps/app.xml` (normalised: no statistics, our Application/AppVersion; the writer
  adds computed Words/Characters/Paragraphs and Company from `CoreProps`), `docProps/core.xml`
  (unknown core children only), `aw:main-content-type` (template / macro-enabled main part).
  `part_rels` keys: passthrough part names (raw rels), owned part names (their preserved
  relationships) and `""` (package-level). `document_root_attrs` / `HeaderFooter::root_attrs`
  hold only declarations and `mc:Ignorable` prefixes beyond Word's standard set.
- **Ids and attributes**: on every save, bookmark, docPr and revision ids that are unique are
  kept and duplicates get fresh ids (bookmark ends follow their own start; verbatim
  table-column bookmarks share the id space); duplicate/invalid `w14:paraId`s are dropped.
  `Paragraph::attrs`, `Row::attrs`, `Hyperlink::extra_attrs` use canonical prefixes plus
  `("xmlns:p", uri)` pairs for unknown namespaces. Comment anchors are written only when the
  comment id exists in the package's comments part (passthrough).
- **Model invariants on read**: every cell and every story ends with a paragraph (an empty one is
  added when the file has none, as the writer would). `w:t` without `xml:space="preserve"` is
  trimmed, as Word does. `Settings::compat_mode` is written as at least 15 and Word's five other
  standard compatSettings are always written; an empty `Settings::extra` means "new document"
  and gets Word 365's default settings children (deterministic `w15:docId`).
  `Theme::raw` is written back only while its parsed colours/fonts equal the model's; otherwise
  the bundled Office 2023+ theme is filled with the model's values.

## 2026-10-21 — app (app-shell): the shell side of the app, for the canvas/editing wave

No fixed crate contract changed (the shell depends only on aw-model types). New app-side
interfaces later waves plug into (all in `app/src/`, library crate `axentra_word`):

- **`host::DocumentHost`** (trait): what the shell calls on the document. Required:
  `title`, `path`, `is_dirty`, `ribbon_state` (-> `&RibbonState`), `status` (-> `DocStatus`),
  `apply(&AppCommand) -> CommandOutcome`, `ui_canvas(ui, &ViewState)`, `open`, `save(path,
  SaveFormat)`, `new_document(TemplateKind)`. Defaulted: `is_pristine`, `supports(&AppCommand)`
  (unsupported ribbon controls are hidden), `focus_id`, `export_pdf`, `print`,
  `suggested_file_name`, `properties`/`set_properties`, `word_count`, `outline`, `autorecover`.
  `PlaceholderHost` is the stand-in (grey canvas, one Letter page, caret, rulers). Pass your host
  in `app::Startup { host: Box<dyn DocumentHost>, .. }` from `main.rs`.
- **`command::AppCommand`**: every ribbon/menu/shortcut/dialog action with payload types
  (`FontSettings`, `ParagraphSettings`, `PageSetupSettings`, `FindQuery`, `ReplaceQuery`,
  `GoToTarget`, `HyperlinkSpec`, `PrintSettings`, `PdfOptions`, `ColorChoice`, ...). Lengths are
  points. Conventions: `SetFont("+Body" | "+Headings")` means the theme fonts;
  `Paste { text: None, .. }` means "read the clipboard yourself" (button, Shift+Ins, image-only
  clipboard); `InsertSymbol(char)` carries NBSP U+00A0, U+2011, U+00AD, en/em dashes too.
  The shell handles view/dialog/file commands itself and forwards the rest to `apply`.
- **`host::RibbonState`** (toggle states, font/size, style gallery `Vec<StyleInfo>`, paragraph
  values, undo labels/history, contextual flags `ContextFlags { table, picture, header_footer }`
  that show the contextual tabs, table/header-footer/picture/page state) and **`host::ViewState`**
  (zoom 1.0 = 100 % at 96 px/in, view mode, marks/ruler/gridlines, theme canvas colours, GNOME
  caret blink and double-click timing, measurement unit).
- **Keyboard**: `keymap::Keymap::translate` consumes the events it maps (including the
  patched egui-winit's clipboard companion keys) before `ui_canvas` runs; the canvas sees only
  unmapped keys and text. See AXENTRA-PATCHES.md.

## 2026-10-21 — aw-text (text review/hardening)

All additive; no signature changed. Who needs to know: layout, pdf, app (font picker, renderer).

- **New in `word_fonts`**: `GENERIC_SERIF_CHAIN` (Noto Serif, DejaVu Serif, Liberation Serif), `GENERIC_MONO_CHAIN` (DejaVu Sans Mono, Liberation Mono, Noto Sans Mono) and `generic_chain(FontClass)`. An *unknown* family whose name says Serif/Roman/Mincho/Ming/Song (or Mono/Code/Courier/Console) now tries that chain before the sans `GENERIC_CHAIN`, so it no longer lands on Noto Sans.
- **Alias table**: localised East Asian names Word writes in `w:eastAsia` (ＭＳ 明朝, ＭＳ ゴシック, ＭＳ Ｐ明朝/Ｐゴシック, 游明朝, 游ゴシック, メイリオ, 新宋体, 黑体, 微软雅黑, 仿宋, 楷体, 新細明體, 細明體, 微軟正黑體, 標楷體, 맑은 고딕, 바탕(체), 굴림(체), 돋움(체), 궁서) plus MS UI Gothic, Yu Gothic UI, FangSong, KaiTi, DFKai-SB, BatangChe, GulimChe, DotumChe, Gungsuh, all to Noto Sans/Serif CJK. A leading `@` (vertical-text form, "@ＭＳ 明朝") is ignored by `resolve`, `line_metrics` and `substitute_name`.
- **Behaviour fixes**:
  - `resolve` never returns a bitmap-only face (no glyf/CFF outlines, e.g. Noto Color Emoji): such a family is treated as not installed, so its text stays drawable on screen and in PDF and emoji reach monochrome fallback.
  - Face choice within a family ranks the regular/bold side of weight 600 above the slope (GDI-like). In a family with Regular, Bold and Bold Italic only, an italic request now gives Regular + `synthetic_italic` instead of silently drawing bold.
  - Shaped runs heavier than 1 MB (about 50k glyphs) are returned but not cached, so one unbroken giant paragraph cannot flush the 20k-word shape cache.

## 2026-10-21 — aw-spell (spellpkg review/hardening)

No signature changes; behaviour fixes the app should know about. Who needs to know: app (proofing thread, Language dialog).

- **Language list = loadable tags**: `available_languages()` / `available_languages_in()` now report normalised tags, and `find_dictionary()` / `Speller::load()` also find dictionaries whose file names are spelled differently (`en_us.aff` is "en-US", Debian's `sr-Latn.aff` is "sr-Latn"). Every listed tag loads under exactly that tag; `DictionaryFiles.lang` is the normalised tag.
- **check_text caret rule**: an apostrophe or hyphen typed straight after a word, with the caret right after it, still counts as the word being typed ("isn'" before "isn't", "e-" before "e-mail"), so the half-typed word is not flagged.
- **English accents**: with an English dictionary, accented spellings of dictionary words are accepted ("café", "naïve", "résumé"; hunspell-en-us is ASCII only). Other languages keep exact accents.
- **Custom dictionary formats**: a UTF-16 file with a BOM (Word's CUSTOM.DIC) is read and rewritten as UTF-16; BOM and CRLF line ends of UTF-8 files are kept. A file with NUL bytes or broken UTF-16 is treated as unreadable and never rewritten.
- `remove_from_dictionary()` and `is_ignored()` clean the word like `add_to_dictionary()` / `ignore_all()` (trim, soft hyphens removed). A parser panic in spellbook on a malformed per-user dictionary becomes an `InvalidData` error instead of a crash.

## 2026-10-21 — aw-model (model review/hardening)

Additive, plus behaviour fixes in existing bodies; no signature changed. Who needs to know: layout, edit, docx.

- **New**: `aw_model::format_field_number(n, instr, page_fmt)` (re-exported from `numfmt`): result text of PAGE / NUMPAGES / SECTIONPAGES honouring the field code's `\*` switches (`Arabic`, `ArabicDash`, `alphabetic`/`ALPHABETIC`, `roman`/`ROMAN`, `Ordinal`, `CardText`, `OrdText`, `Hex`, `DollarText`, then `Upper`/`Lower`/`Caps`/`FirstCap`), else the section `pgNumType fmt`. Layout should use it for field results (GAPS §2.11).
- **New**: `Story::first_paragraph()` / `Story::last_paragraph()`; `testing::even_grid(total, cols)`.
- **Behaviour fixes**:
  - `Story::next_paragraph` / `prev_paragraph`, `Document::start_pos` / `end_pos` walk the tree instead of building every paragraph path (they were O(n) per call); `Document::cmp_pos` compares paths lexicographically (= document order), O(depth). Results are unchanged for valid paths; paths not in the story now order by their indices instead of sorting first.
  - `Numbering::resolve_abstract` always follows `numStyleLink` to the abstractNum with the matching `styleLink` (chains followed, cycles stop), even when the linking abstractNum repeats levels; `Numbering::level` falls back to the num's own abstractNum for a level the linked definition lacks.
  - `Numbering::next_abstract_id` / `next_num_id` no longer overflow on ids of `u32::MAX` (they return the smallest unused id then).
  - `SectionProps::text_width` saturates instead of overflowing on absurd margins (it can still be zero or negative).
  - `format_number(n, &NumFmt::Other("lowerRoman"))` (a known ST_NumberFormat spelled as `Other`) renders like the matching variant.
  - `testing::table` splits the grid like Insert Table (remainder to the last columns: 3116/3117/3117).

## 2026-10-21 — aw-text (text): FontSystem implemented, additions and conventions

All additive; every original type, field and signature in `crates/aw-text/src/lib.rs` is unchanged. Who needs to know: layout, pdf, app (renderer, font picker, ribbon).

- **Conventions now documented on the types** (these were unspecified):
  - `LineMetrics` decoration positions are offsets of the stroke's *top edge* from the baseline, **y down**: `underline_position > 0` (below), `strikeout_position < 0` (above). Draw `baseline + position .. + thickness`. `ascent + descent == single`; line gap / external leading sits below the baseline.
  - `ShapedGlyph.y_offset` is **y up** (OpenType/HarfBuzz); subtract it from a y-down baseline. Glyphs are in **visual order** (RTL runs come back reversed); `cluster` is a byte offset into the shaped text.
  - `FaceInfo.bold`/`italic` describe how the face is drawn (real face or synthetic). `FaceInfo.requested` is the first request that produced the face (`FaceId` identifies file + index + synthetic flags, so Calibri and Carlito share one id).
  - `FaceId(0)` is a built-in empty face, returned by `resolve` only when no font can be loaded at all; unknown ids describe it instead of panicking. It shapes to half-em `.notdef`s and has 0.8/0.2 em metrics.
  - `rasterize` quantises `ppem` to 1/4 px and `subpixel_x` to 1/4 px (a value rounding to 1.0 returns the bin-0 bitmap with `left + 1`). Place at `(floor(pen_x) + left, baseline_y - top)` with `subpixel_x = fract(pen_x)`. Returns `None` for ppem <= 0 / NaN / > 4096.
  - `shape` with default `ShapeFeatures` turns `kern`, `liga`, `clig`, `calt` **off** for simple scripts (Latin, Greek, Cyrillic, CJK...). For complex scripts (Arabic, Hebrew, Indic, Thai...) only features requested **on** are added and HarfBuzz defaults stay, so joining/conjuncts are never broken.
  - `line_metrics(face, size, requested)`: `requested` is matched case-insensitively against `word_fonts::WORD_LINE_EM` (Aptos/Aptos Display/Calibri/Calibri Light 2500/2048, Times New Roman/Arial 2355/2048, Courier New 2320/2048, Cambria 1.30 = Caladea GDI until measured).
- **New constants**: `SYNTHETIC_ITALIC_SKEW` (0.21, x += skew * height) and `SYNTHETIC_BOLD_STROKE_EM` (1/24 em stroke over the fill; advances unchanged). PDF export should apply the same synthetic styling.
- **New `FontSystem` methods**: `face_class(FaceId) -> FontClass` (Sans/Serif/Mono), `resolve_symbol(font, ch, bold, italic) -> (FaceId, char)` (map_symbol_char + resolve + coverage fallback in one call; use it for `w:sym` and runs in Symbol/Wingdings), `add_font_file(&Path) -> io::Result<Vec<String>>`, `add_font_data(Vec<u8>) -> Vec<String>` (embedded/de-obfuscated .docx fonts), `add_font_dir(&Path) -> usize` (bundled fonts), `cache_stats() -> CacheStats`, `clear_caches()`. Adding fonts keeps issued `FaceId`s valid and clears name-based caches. `FontSystem` implements `Debug`.
- **New public types/modules**: `CacheStats { shape, raster: LruStats, faces }`, `LruStats { hits, misses, entries, weight }`, `FontClass`, and `pub mod word_fonts` (the alias table `ALIASES`, `GENERIC_CHAIN`, `WORD_LINE_EM`, `aliases()`, `word_line_em()`, `split_weight_suffix()` / `weight_suffix()` for legacy names like "Calibri Light", `script_group()`, `fallback_families()`, `class_from_name()`).
- **Derives**: `ShapeFeatures` now also derives `Eq` and `Hash` (usable as a cache key).
- **Resolution rules worth knowing**: legacy weight-suffixed names ("Calibri Light" -> Carlito26 Light, "Aptos SemiBold" -> Intos Semibold, "Segoe UI Semilight" -> Selawik Semilight) select one weight and make bold synthetic, as GDI does. `fallback(ch, base)` returns `base` when it has the glyph, keeps base bold/italic (synthesising when the fallback family lacks them) and serif/sans class, never returns colour-only emoji fonts (Noto Color Emoji), and finally searches every installed family via a lazily built cmap coverage index.
- **Dependency**: aw-text now also uses `log` (workspace pin) for font-load warnings.


## 2026-10-21 — aw-model (model-core): resolution, template, helpers

All additive; every existing signature is unchanged. Who needs to know: layout, edit, docx, app.

- **New modules**: `numfmt`, `helpers`, `testing` (re-exported: `format_number`, `format_page_number`, `number_to_words`, `overlay_run`).
- **Number formats** (`aw_model::format_number(n, &NumFmt)`, `format_page_number(n, Option<&str>)` taking ST_NumberFormat text, `number_to_words(n, ordinal)` lower-case for `\* CardText`/`\* OrdText`). Letters are Word's a..z, aa..zz; roman/letters fall back to decimal for 0 and > 32767; cardinal/ordinal text in lists is capitalised ("Twenty-one"); unknown formats render decimal. Layout should use these for PAGE/NUMPAGES with the section's `pgNumType fmt`.
- **resolve.rs**: `Document::resolve_list_label(para, &ListLabel, table_style)` (mark rPr + level rPr, how Word draws numbers), `Document::shading_rgb(&Shading)` (pctN blended over fill, `solid` = pattern colour, `nil` = none), `Theme::color(ThemeColor)`, `resolve::theme_color_slot`, `resolve::FALLBACK_FONT` ("Times New Roman") / `FALLBACK_SIZE` (20 hp) used when no layer sets a font/size. Semantics worth knowing: a missing/non-paragraph `pStyle` resolves as Normal (`ResolvedPara.style` reports the id actually used); an `rStyle` naming a linked paragraph style uses its linked character style; zero `w:sz`/`w:w` at a layer are ignored; `outline_lvl` 9 resolves to `None`; `numbering` is `None` for numId 0 *and* for undefined numIds. Tint FF / shade FF are identities; with a real tint and a real shade, the tint wins.
- **numbering.rs**: `Numbering::resolve_abstract(id)` follows `numStyleLink` -> the abstractNum with matching `styleLink`; `Numbering::level()` now uses it (previously returned None for such lists); `Numbering::abstract_for_num(num_id)`. `ListCounters`: use one per story; `startOverride` restarts every overridden level the first time a num is used, and is that level's start value on later restarts too.
- **template.rs**: `Paper::from_locale_values(lc_all, lc_paper, lc_measurement, lang)` (pure, for tests), `Paper::from_locale_name`, `Paper::section()`, `language_tag_from_locale`, `locale_language_tag()`, `new_blank_document_with_lang(paper, "en-GB")`, `default_bullet_levels()`, `default_numbered_levels()`, `builtin_ui_name(w:name)` ("toc 1" -> "TOC 1", "annotation text" -> "Comment Text"), `builtin_name_for_id`, `header_footer_tabs(text_width)`, `LATENT_STYLES_XML` (desktop Word's 376-entry latentStyles, stored in `StyleSheet.latent` of new documents), `W_NS`. `builtin_style` also accepts English ids and UI names. Subtitle keeps Word's `numPr`/`ilvl 1`-only quirk as `ParaProps.extra` opaque XML; TOC n keeps `<w:autoRedefine/>` in `Style.extra`.
- **helpers (impl Document)**: `ensure_builtin_style(name) -> id` (adds built-in + basedOn/next/link deps via `Arc::make_mut`, reuses localised styles found by `w:name`, de-duplicates ids, Header/Footer tabs from `final_section.text_width()`), `paragraph_style_name(id)`, `heading_level(&Paragraph) -> Option<u8>` (**1-based**: Heading 1 = `Some(1)`, body text / outline 9 = `None`), `default_tab_stop()` (720 when not positive), `check()` (all stories' paragraphs, non-empty body, cells end with a paragraph).
- **testing**: `doc_with_paragraphs`, `doc_with_blocks`, `para`, `para_with_runs`, `bold`/`italic`/`char_style`, `cell`, `table` (Table Grid, Letter grid), `text_table`, `body_paragraph(_mut)`, `apply_style` / `styled`, `with_list(doc, ListKind, &[(idx, ilvl)])`, `list_labels` / `story_list_labels`.
- **Behaviour fixes in existing bodies**: `SectionProps::a4()` now has column gap 708 (Word's metric default); `Style::display_name()` uses Word's UI names for built-ins; `BlockPath::top_index/last/with_last` no longer panic on an empty path, new `BlockPath::child(row, cell, i)`; `Story::block/block_mut` return `None` (no panic, no copy-on-write clone) for malformed paths such as `[b, r]`.

## 2026-10-21 — aw-spell (spellpkg): Speller contract implemented, additions

All additive; the original `Speller::{load, check_word, suggest, add_to_dictionary, ignore_all, check_text}` and `Issue::{Misspelled, RepeatedWord}` are unchanged. Who needs to know: app (proofing thread, context menu, Options > Proofing, status bar language).

- **New constructor** `Speller::load_with_paths(aff, dic, custom_dic: Option<&Path>) -> io::Result<Speller>` (tests and explicit locations; `None` keeps added words in memory only). `load(lang)` searches `dictionary_search_path()`: `~/.local/share/axentra/word/dictionaries` (or `$AXENTRA_WORD_HOME/data/dictionaries`), absolute `$DICPATH` entries, `/usr/share/hunspell`, `/usr/share/myspell`, `/usr/share/myspell/dicts`. Tags are normalised ("en_us" = "en-US"); "en"/"de" fall back to en_US/de_DE then any regional dictionary; "en-AU" never falls back to another region. Dictionaries in UTF-8, ISO-8859-1/15 and Windows-1252 load.
- **Options**: `SpellOptions { ignore_uppercase, ignore_words_with_numbers, ignore_internet_and_file_addresses, flag_repeated_words }` (all `true` by default, as Word) with `Speller::options()` / `set_options()`. Plain numbers are never flagged.
- **Suggestions**: `suggest_with_timeout(word, max, Duration)`; `suggest()` uses `DEFAULT_SUGGEST_TIMEOUT` (100 ms). The search runs on a detached worker (panic-isolated); on timeout the quick edit-based list is returned. Results are ranked (case-only fix, swapped letters and doubled letters first), cased like the input, include custom-dictionary words within 1–2 edits, and never include "t eh"-style splits. Words over 64 chars get custom matches only. Call it from the proofing thread, not the UI thread.
- **Custom dictionary**: `remove_from_dictionary(word) -> io::Result<bool>`, `reload_custom_dictionary()` (call when a window gains focus so words added in other windows appear), `custom_words()`, `custom_dictionary_path()`. Saves are read-merge-write with an atomic rename (0600 file, 0700 folders); unreadable files are never overwritten; a failed save keeps the word for the session and is retried on the next change. `add_to_dictionary` rejects empty words, whitespace/control characters and > 256 bytes with `ErrorKind::InvalidInput`. Default path `$XDG_CONFIG_HOME/axentra/word/custom.dic` (`$AXENTRA_WORD_HOME/config/custom.dic`).
- **Ignore list**: `is_ignored(word)`, `clear_ignored()` (Recheck Document). Matching ignores case and apostrophe style.
- **Free functions/consts**: `find_dictionary(lang, &[PathBuf]) -> Option<DictionaryFiles { lang, aff, dic }>`, `dictionary_search_path()`, `available_languages()` / `available_languages_in(dirs)` (sorted BCP 47 tags, for the Language dialog), `default_custom_dictionary_path()`, `HOME_ENV`, `SYSTEM_DICTIONARY_DIRS`, `CUSTOM_DICTIONARY_FILE`. `Speller::lang()` returns the loaded tag. `Issue` now also derives `Copy` and `Hash`; `Speller` is `Send + Sync` and implements `Debug`.
- **check_text semantics** the UI relies on: ranges are byte ranges on char boundaries, in order, non-overlapping; the second word of a repeat is `RepeatedWord` (instead of any spelling issue); a word (or whole hyphenated compound) touching the caret, ends included, is skipped; tab, U+000B/U+000C/U+000E and U+FFFC separate words, but only whitespace joins a repeat. `check_word` applies no option skips.
- **Dependency**: aw-spell now also uses `log` (workspace pin) for load warnings.

## 2026-10-21 — integrity round: comments, sections, macros, plain text (aw-docx, aw-edit, aw-model, app files)

All additive. Who needs to know: app (save flow, info bar), anyone writing package parts.

- **aw-docx `pub mod package`**: comment bodies for clipboard fragments (`CommentBody { id, xml }`, `comment_ids`, `comment_bodies(doc, Option<&ids>)`, `CommentBody::renumbered(id, fresh_paragraph_ids)`, `add_comments` creates `word/comments.xml` and its relationship when missing, `CT_COMMENTS`), `deleted_comments` / `set_deleted_comments`, macro handling (`MainKind {Document, Template, MacroDocument, MacroTemplate}` with `from_extension`/`content_type`/`macro_enabled`, `main_kind`, `set_main_kind`, `has_macros`, `remove_macros` (VBA project, its vbaData and relationship), `REL_VBA_PROJECT`, `CT_VBA_PROJECT`), kept-relationship helpers (`document_target`, `related_parts`), and `document_protection(doc) -> Option<Protection { edit, enforced }>`.
- **aw-docx conv**: `RAW_DELETED_COMMENTS` (`Package::raw_parts` key, never written): comments whose anchors an edit deleted. The writer leaves exactly those out of comments.xml and its extension parts (commentsExtended / commentsIds / commentsExtensible) while they stay unanchored; comments that were unanchored in the file as read are written unchanged.
- **aw-docx writer**: revision ids (`w:ins`, `w:del`, `w:rPrChange`, `w:pPrChange`, `w:sectPrChange`, row/cell revisions...) are unique across document, header/footer and note parts, also inside verbatim property XML (a pasted copy repeats them); footnote/endnote references, inline pictures and verbatim run content (ruby, ptab, drawings) get runs of their own; pictures with identical bytes share one media part.
- **aw-docx reader**: `ReadReport.warnings` now also says when Track Changes is on (`w:trackRevisions`) or the document restricts editing (`w:documentProtection` enforced: tracked changes, read-only, comments, forms). Both settings are kept on save.
- **aw-model**: `ImageStore::find_or_add(bytes, ext)` (paste reuses an identical picture).
- **aw-edit behaviour** (Word's rules): a comment whose every anchor lies in a deleted range is deleted with it; one reaching outside keeps its anchors at the deletion point (also when its paragraph is removed). Copy and cut carry the comments they wholly contain (with their bodies) and the headers/footers of the section breaks they contain; paste re-anchors a cut comment under its own id and gives a copied one a new id and body, and re-uses a cut header/footer (or adds a copy). Deleting a range that includes a paragraph mark carrying a section break deletes the break (the text joins the following section; the next paragraph is untouched). Backspace/Delete at a break keep the existing behaviour. Find and Replace skip tracked deletions/moved-from text and hidden text (unless shown); Replace All without a selection covers headers, footers, footnotes and endnotes. Typed text never inherits an earlier reviewer's `w:rPrChange`.
- **app**: `DocumentHost::save_check(path, format) -> Option<SaveCheck>` (default `None`; `SaveCheck::{PlainTextLosesContent, MacrosNotSaved}`), asked by `save_to` before writing; `ConfirmToken::{KeepPlainText, SaveWithoutMacros}`. `engine::files`: `SaveTarget`, `kind_for(path, format)` (a .docm/.dotm name keeps a macro-enabled package on Ctrl+S), `prepare_save` (author set only for new documents; PAGE/NUMPAGES/SECTIONPAGES cached results refreshed from the layout), `plain_text_loses_content`, `save_check`, `update_page_fields`, `has_page_fields`.

## 2026-10-21 — integrity round 2 (aw-docx, aw-edit, app files)

All additive. Who needs to know: app (Find dialog, Options, save flow), anyone pasting.

- **aw-edit `FindOptions`**: new fields `match_prefix`, `match_suffix`, `ignore_punctuation`, `ignore_white_space`, `use_wildcards` (default false; build literals with `..FindOptions::default()`). Wildcards follow Word's syntax (`?`, `*` shortest, `[a-z]`, `[!x]`, `{n,m}` / `{n;m}`, `@`, `<`, `>`, `( )`, `\x`), are always case-sensitive, ignore the other options, and the replacement may use `\1`..`\9`; an invalid pattern finds nothing. `engine::commands::find_options` maps all of them from `FindQuery`, so the Find dialog can offer the checkboxes again.
- **aw-edit `AutoCorrectOptions::border_lines`** (default true, `none()` false): `---`, `___`, `===`, `***`, `~~~`, `###` alone in a paragraph + Enter become a bottom border (single 0.75 pt, single 1.5 pt, double, dotted, wave, thin-thick-thin), one "AutoFormat" undo step. The host maps `settings.autocorrect.border_lines`.
- **aw-edit behaviour**: deleting a range that removes section breaks gives the surviving section, for each header/footer type it linked, the reference of the nearest removed break that had one (Word keeps linked headers); pasting breaks back in front of it links it again. Paste into a header/footer drops footnote/endnote references and comment anchors, into a note drops note references. A comment thread is deleted as a whole (a reply anchored in deleted text stays while its parent stays; replies go with a deleted parent). Comment anchors inside text boxes (verbatim XML) count for copy, cut, delete and paste; a copy gets a new id and body.
- **aw-docx `package`**: `CommentState { parent, done }`, `comment_states`, `comment_parents`, `comment_para_ids`, `add_comment_states` (writes commentsExtended, created when missing; `CT_COMMENTS_EXTENDED`), `CommentBody::renumbered_with_para_ids`, `opaque_comment_ids`, `remap_opaque_comments`. Copies of comments keep reply links and the done flag, also through the clipboard fragment.
- **aw-docx writer**: content-control ids (`w:sdtPr/w:id`), permission ranges (`w:permStart`/`w:permEnd`, renumbered in pairs) and VML `o:spid` / `_x0000_` shape ids are unique across the story parts (the first keeps its id; shape types keep theirs).
- **app**: `SaveFormat::from_path` maps `.docm` to `Docx` and `.dotm` to `Dotx` (the name keeps the package macro-enabled); `SaveFormat::save_as_extension(current)`; `app::autosave_unavailable(format, check)` (AutoSave refuses .txt/.pdf and anything `save_check` would ask about). `engine::files`: `TextFormat` / `TextEncoding` / `LineEnd`, `detect_text_format`, `encode_text`, `encode_as` (`Opened::text_format`), `keep_unsaved_autorecover`, `KEEP_UNSAVED_DAYS`; info-bar messages are ordered macros first. `HostConfig::keep_last_autorecovered`.


## 2026-10-21 — integrity round 3 (aw-docx, aw-edit, app files)

All additive. Who needs to know: app (save flow, info bar, Options), anyone calling `DocumentHost`.

- **app `DocumentHost::file_format() -> SaveFormat`** (default: the format the path's extension implies, else Docx). Save, AutoSave, the AutoSave toggle and Rename use it instead of `SaveFormat::from_path(...).unwrap_or(Docx)`. `EditorHost` returns `Txt` for any file opened as plain text (.txt, .md, .csv, .log, .text, extension-less text), so Ctrl+S never replaces such a file with a .docx zip (it asks "Keep Text Only?" when formatting would be lost).
- **app `paths`**: `resolve_symlinks(path)`, `is_read_only_file(path)`. `write_document_atomic` saves through a symbolic link (the target is replaced; the link stays). `engine::files::write_file` refuses to replace a read-only file (`read_only_message`); opening one shows the `READ-ONLY` info-bar line, and Save goes to Save As.
- **app AutoRecover**: `HostConfig::autorecover_folder` (set by `from_settings` even when the recovery prompt is off). A file opened from that folder opens as an untitled recovered unsaved document (`RECOVERED UNSAVED FILE` info bar; Save goes to Save As, not listed in Recent), and nothing is saved into the folder (`files::save_refusal`, `in_autorecover_dir`). Document Recovery > Open no longer deletes the snapshot: the window takes it over (`files::adopt_autorecover` rewrites the sidecar with its pid), and saving or closing removes it.
- **app `Startup::open_error`**: a template named on the command line that can't be read is shown as the Open error once the window is up. A new document from a .dotm has no VBA project and is a plain document.
- **aw-edit behaviour**: the text clipboard and Keep Text Only leave out tracked deletions, moved-from text and hidden text (unless shown); a deleted paragraph mark joins the lines. A link made from a word selection leaves the selection's trailing spaces outside the link. Text typed over part of a link stays in the link. Replace All maps the selection through its edits (a selected match covers its replacement) and replaces matches inside text boxes (`w:txbxContent` in verbatim drawing XML, one `w:t` at a time, the VML fallback kept in step and not counted). A copy or cut carries a reply only with its thread's first comment.
- **aw-docx writer**: footnotes and endnotes with no reference left (in the stories or in verbatim XML) are not written; separators stay. A renamed VML shape's `o:OLEObject/@ShapeID` and `w:control/@w:shapeid` in the same `w:object`/`w:pict` follow it.


## 2026-10-21 — integrity round 4 (aw-model, aw-layout, aw-docx, aw-edit, app files)

All additive. Who needs to know: the ribbon (Table Design gallery), anyone resolving run/paragraph properties inside tables, the save flow.

- **aw-model table styles**: `TableStyleProps::cond: Vec<TableCondFormat>` (the `w:tblStylePr` blocks read into properties; `conditional` stays the verbatim copy that is written back), `TableCond` (wholeTable ... swCell, `ALL` in Word's layering order), `CondSet`, `TableCondFormat`, `TableLook::of(&TableProps)` (Word's 04A0 defaults), `CellStyle`, `Document::{table_style_of, table_cell_conds, table_cell_style, repair_table_style_refs, has_dangling_table_styles}`, and `resolve_para_in` / `resolve_run_in` / `resolve_mark_in` / `resolve_list_label_in` (the old functions are the same with no cell regions). `template::BUILTIN_TABLE_STYLES` lists the table styles defined in full: Table Grid, Plain Table 1, Grid Table 1 Light, Grid Table 4 - Accent 1, Grid Table 5 Dark - Accent 1, List Table 3 - Accent 2 (`builtin_style` takes their ids, names or UI names; `ensure_builtin_style` adds them with Normal Table).
- **aw-layout**: cells take their style's region shading and borders (below the cell's own, above the table's), and paragraphs/runs in them their regions' properties (header row bold white text, bands, first column bold).
- **aw-docx**: `tblStylePr` is read into `cond` as well; a style with no verbatim blocks writes `cond`. `write_docx` never writes a dangling `w:tblStyle`: a built-in table style's definition is added, any other reference is dropped. A note reference with `w:customMarkFollows` keeps its mark in the same run; objects in runs of their own get no empty run in front. `plain_text_unkept_chars(text)`.
- **aw-edit**: `PlainTextOptions`, `document_plain_text(doc, opts)` (Save As Plain Text by the text clipboard's rules). Replace All moves the selection down with its paragraph when a replacement adds paragraphs (`^p`), and leaves moved-from text in text boxes alone. Bold/italic state and toggles in a table cell see its style's regions.
- **app `engine::files`**: `TextFormat::specials` (`TextSpecials`: form feeds, vertical tabs, soft/non-breaking hyphens written back as they were), `dominant_line_end` (majority, ties LF), `plain_text_of`, `plain_text_loses_content_as`, `save_check_as(.., text)`, `unkept_chars_message` (info bar when a text file holds NUL or other characters that can't be kept), `Opened::empty_package` (a zero-byte .docx opens as a blank document and saves into the file), `write_error` (permission, read-only disk, disk full in Word's words, naming the folder). `paths::write_in_place`: a document with more than one hard link is written in place after an fsynced safety copy, so every name shows the new content.


## 2026-10-22 — integrity round 5 (aw-model, aw-docx, app files)

Who needs to know: the save flow (app.rs), Document Recovery, anyone reading a .docx.

- **aw-docx `read_docx`** now repairs dangling `w:tblStyle` references as it reads (`Document::repair_table_style_refs`, the same repair `write_docx` makes): a 0.1.0 id such as `GridTable4Accent1`, or a built-in style left out of styles.xml, gets the built-in definition; any other reference is left out. So the open window, PDF export and printing show what Ctrl+S writes, and opening alone does not make a document dirty.
- **aw-model `repair_table_style_refs` / `has_dangling_table_styles`** also cover tables kept as verbatim XML: text boxes and other drawings (`InlineObject::Opaque`, `Block::Opaque`) and passthrough comments.xml.
- **app `host::SaveCheck::TextEncoding`** (Word's File Conversion question: a Windows-1252 text file holding characters it can't), **`command::AppCommand::TextFileEncoding { keep }`** (the answer, sent with `DocumentHost::apply` before the save; `EditorHost` keeps it for the document's current revision), **`dialogs::ConfirmToken::TextEncoding { path }`** (Yes saves as UTF-8, No keeps the encoding with "?" for those characters). A new save question must be handled in `app::save_question` and `app::autosave_unavailable`.
- **app `engine::files`**: `TextFormat { memory, trailing }` replaces `mixed_line_ends` / `undecodable` (`TextMemory`: the text as last read or written, each line end of a mixed file, the bytes each U+FFFD stands for; the next save starts from what the last one wrote). `TextEncoding::{Utf16LeNoBom, Utf16BeNoBom}` (UTF-16 without a BOM, by its NUL bytes). `Unencodable`, `encode_text_with`, `encode_report_with`, `text_unencodable`, `encoding_question`, `undecodable_message(_of)`, `UNDECODABLE_INFO_START`, `Encoded::{raw_dropped, substituted}`. `write_text_record` / `read_text_record` / `text_record_path`: a document opened from a text file keeps its text format beside its AutoRecover snapshots (`<id>.textformat`, removed with them), so Document Recovery gives it back. `process_started_at(pid)`.
- **app `paths`**: temporary files of a save are `.axentra-word-<pid>-<n>.tmp` and an in-place save's copy `.axentra-word-saving-<inode>-<pid>-<n>[.ext]` with a record (`.info`: the file's content hash and length when the save began, the writer's boot id and start time); fixed-length names, so a 255-byte file name can be saved. `interrupted_saves` / `interrupted_save` return `InterruptedSave { copy, info }` (found through every hard-linked name in the folder; `file_unchanged(current)`), `adopt_interrupted_save(&InterruptedSave, path)`, `remove_interrupted_save(copy)`. A copy is opened over the file only while the file is unchanged since; otherwise it opens as a separate unsaved document (Save As).


## 2026-10-22 — lifecycle round 5, second pass (app recovery)

Who needs to know: Document Recovery (`EditorHost::recover`), integrity (text-format records).

- **app `recovery`**: a claim is recorded in `.recovery-claims` as soon as it is made and the lock is released before the document is read, so a second window is told at once that the entry is open elsewhere (it used to wait 5 s on its UI thread, then go ahead without the lock and open it too). `Claim::Busy`: the claim file stayed locked for `LOCK_WAIT` (2 s); nothing is claimed and `EditorHost::recover` puts the entry back in the pane. `Pending::commit` returns `Result<Claimed, NotMoved>`: `NotMoved::OpenElsewhere { pid }` / `NotMoved::Gone` (a window that does not claim took the snapshot over in place or deleted it meanwhile; nothing opens, `NotMoved::notice` says why) or `NotMoved::Failed(io)` (could not move it; opens under the window's own id, as before, and the claim stays while the window runs). `Pending::text_format()`: the `<id>.textformat` record is read with the claim, while the snapshot is in place, and `commit` writes it under the new id before the snapshot moves (it used to be read after the move, so another window's `find_recoverable` could prune it first). Records that led to a claimed entry are pointed at the new window, so a listing that is two or more moves old still finds it.


## 2026-10-22 — integrity round 6 (aw-docx, aw-edit, app files)

All additive. Who needs to know: the Find and Replace shell (remainder question), Save As (recovered documents), anyone decoding text files.

- **aw-edit `Editor::decline_replace_remainder()`**: the answer No/Esc to "search the remainder of the document?"; the next Replace All searches the selection again (and asks again). `engine::commands::forget_search_remainder` can call it instead of an empty Replace All. **Replace All with selected table cells** is limited to those cells (`ReplaceAllReport::in_selection`, `remaining` count the rest), like a text selection.
- **aw-docx `import_plain_text_exact(text)`**: `import_plain_text` for a decoded text file whose byte-order mark is already off (a U+FEFF at the start is kept: a doubled BOM survives an unedited save). `engine::files::read_document_bytes` uses it.
- **app `engine::files`**: text files keep their undecodable bytes and line ends by position through any edit (`map_marks`: character alignment inside edited lines and stretches, moved-and-edited lines paired by similarity); `TextMemory::earlier` keeps the bytes a save dropped, so Undo + Save writes them again; `raw_dropped_message` (the status line when a save drops such bytes). Detection: `mostly_utf8` ignores the UTF-8 characters two Windows-1252 characters make by accident (`„Grüß“` stays Windows-1252); BOM-less UTF-16 is found with a few control characters (coloured logs) and NUL padding. `writer_alive(pid, stamp, written)`: an unstamped (0.1.0) AutoRecover sidecar or save copy names its window only while that pid is this program started before it was written (`find_recoverable`, `paths::interrupted_saves`).
- **app `EditorHost`**: a document recovered from a file (interrupted-save copy opened separately, or Document Recovery) suggests "<name> (Recovered)" for Save As, never the file's own name in another folder; `EditorHost::recovered_from_folder()` is the folder Save As should start in (not yet wired: needs a `DocumentHost` method passed through `session_end::GuardedHost` and `app::chooser_folder`). Recovering a crashed window's snapshot also takes over the interrupted-save copy that window had open over the same file (`paths::InterruptedSave::adopted_by`), so saving it does not leave a stale "SAVE INTERRUPTED" copy.


## 2026-10-22 — textfiles round 7 (aw-model, aw-edit, aw-docx, app files)

All additive to the model and editor contracts. Who needs to know: anything that builds `Span` or `Paragraph` literals, the status bar (save notes), Document Recovery, the clipboard.

- **aw-model**: a U+FFFD read from bytes a text file's encoding can't read holds them in its own span: `Span::raw: Option<Arc<RawBytes>>` (`RawBytes { id, bytes, encoding: RawEncoding }`). It is not formatting: `same_attrs` never merges such a span, `normalize` drops `raw` from a span that is not exactly one U+FFFD (`RAW_CHAR`), `check` reports one. `Paragraph::line_end: Option<TextLineEnd>`: the line end that ended the paragraph's line in a file that mixes them. `Paragraph::{set_raw, raw_chars, strip_text_file_identity}`, `Document::{has_text_file_identity, strip_text_file_identity, stories, stories_mut}`. `CoreProps::total_time` (app.xml TotalTime, minutes).
- **aw-edit**: new spans (`SpanAttrs::span`: typing, pasted text, replacements) never get `raw`; cut/copy/paste (all three modes), drag-like cut+paste, splitting (`split_off`, Enter at either end of a paragraph), joining (`merge_with_next`, `merge_deleting_mark`: the merged paragraph keeps the *second* paragraph's line end), Change Case and Undo/Redo carry it. Replace All keeps the characters of a match its replacement leaves unchanged when the match holds such a U+FFFD (`^&`, wildcard groups). `MarkedPlainText` / `document_plain_text_marked(doc, opts)`: Save As Plain Text's text with each U+FFFD's bytes and each paragraph's line end.
- **aw-docx**: `write_docx` writes a document's text-file identity as `<axw:raw .../>` in the run's `w:rPr` and `<axw:eol .../>` in `w:pPr` (namespace `urn:axentra:word:textfile:2026`, listed in `mc:Ignorable`), and `read_docx` takes it back into the model, so clipboard fragments and AutoRecover snapshots keep it. `app.xml` TotalTime is read (`CoreProps::total_time`, 0 = none) and written from it.
- **app `engine::files`**: `TextFormat { mixed, raw }` replace `memory` (`TextMemory`, `map_marks` and the text diffing are gone). `text_document(&DecodedText)` builds a text file's document with its identity; `encode_marked` writes it (bytes of another encoding are never written: `EncodedText::raw_unwritten`, `Encoded::raw_unwritten`, `raw_unwritten_message`, `RAW_UNWRITTEN_INFO_START`). `encode(doc, Docx)` keeps the identity (AutoRecover); `encode_report_with(.., Docx/Dotx, ..)` (a user's save) strips it. `is_word_process(pid)` (by `/proc/<pid>/exe`, then `AxentraWord`/`axentra-word` or this process's comm) for unstamped writers. Text records store `mixed` and `raw` (older records' `memory` is read only for whether lines were mixed).
- **app `paths`**: in-place save copies are listed per user in `<data>/in-place-saves/` (`index_copy`), so a hard link in another folder finds the copy (`interrupted_saves`).
- **app `EditorHost`**: Total Editing Time counts while the window has the keyboard, starts from the file's TotalTime and is stored on every save. A save's notes (bytes dropped, bytes that could not be written, "?" substitutions) are one status line; bytes that could not be written as they were also go in the info bar.


## 2026-10-22 — textfiles round 7, second pass (aw-model, aw-edit, aw-docx, app files)

All additive. Who needs to know: the clipboard (`engine::clipboard`), Document Recovery, the status bar (save notes), anyone reading or writing Axentra's own packages.

- **aw-model**: `Paragraph::set_raws(Vec<(offset, Arc<RawBytes>)>)` gives many U+FFFDs their bytes in one pass (`set_raw` is one of them); opening a line of 40,000 undecodable bytes was quadratic. `RawEncoding::{Utf32Le, Utf32Be}` and `RawEncoding::is_undecodable(bytes)`: exactly one sequence the encoding can't read (a UTF-8 maximal invalid subpart of 1 to 3 bytes, one unpaired UTF-16 surrogate, one UTF-32 unit that is no character).
- **aw-docx**: the text-file identity is now written as attributes of `w:rPr` (`axw:raw`, `axw:enc`, `axw:id`, `axw:mac`) and `w:pPr` (`axw:eol`, `axw:mac`), which no reader keeps (a 0.1.0 window that pastes a fragment drops them instead of writing unlisted `axw` elements into the user's .docx). `read_docx` takes back only identity Axentra Word signed (`axw:mac`, SipHash-2-4 under a key this process accepts) with bytes `is_undecodable` accepts; anything else of ours (the older element form, a crafted file, a web page's clipboard HTML with our marker) is dropped. `set_text_identity_key([u8; 16])` (keys set before stay accepted), `random_key()`. Without a key set, a process signs with its own random one.
- **aw-edit**: Replace All builds a replacement from pieces (typed text, `^&`, wildcard groups); each U+FFFD copied from the match keeps its own bytes wherever the piece goes (groups in another order, `^&^&`, `^&^p`); a typed U+FFFD has none (`autocorrect::changed_part` is no longer used for this). Keep Text Only of the editor's own copy gives each whole pasted line its own line end (as Keep Source does) and keeps C1 control characters (`edit::sanitize_document_text`).
- **app `engine::files`**: `text_identity_key(autorecover_dir)` / `use_text_identity_key(dir)` and `TEXT_IDENTITY_KEY` (`<data>/text-identity.key`, 0600, made once per user; `EditorHost::with_fonts` uses it). `TextEncoding::{Utf32Le, Utf32Be}` (UTF-32 with a BOM, saved as such). `reopen_differs_message` and `Encoded::reopens_differently` / `EncodedText::reopens_differently`: a plain-text save whose file would not open again as what was written (another encoding detected, or stray bytes now read as a character) adds a save note. `encode_marked` writes an empty LF line that follows a CR line with CR (CR then LF reads back as one CRLF), and never writes bytes `is_undecodable` rejects (counted in `raw_unwritten`).


## 2026-10-22 — functional QA round 1 (app only; see docs/QA-FINDINGS.md)

All additive, inside the app crate. Who needs to know: anyone printing or reading the status bar, anyone adding a program the app starts.

- **app `desktop`**: `run_with_timeout(cmd, args, timeout) -> RunOutcome { Success(stdout), Failed, TimedOut }` (output read on its own thread; the child is killed and reaped on timeout), `query_printers(timeout)` / `query_printers_with(lpstat)` -> `Result<Vec<Printer>, PrintSystemNotAnswering>`, `PRINTER_QUERY_TIMEOUT` (3 s). `list_printers()` keeps its signature and is now bounded (a print server that does not answer lists none). `programs::tests` also scans `run_with_timeout(` calls for their literal program.
- **app `EditorHost::print`** asks for printers with the time limit and fails with `engine::files::PRINT_SYSTEM_NOT_ANSWERING` when CUPS does not answer (it used to block the UI thread ~60 s and then report "No printers are installed"); the `lp` timeout uses the same message.
- **app `engine::canvas::Geometry::status_page(caret)`**: the page "Page N of M" names — the caret's page while the caret is in the window, otherwise the page filling most of the window. `EditorHost::status().page` uses it, so the status bar and the Navigation pane's current page follow scrolling as in Word; headless hosts (no geometry) keep the caret's page.
- **app `engine::qa`**: `type:` / `text:` steps keep their text exactly (leading and trailing spaces).
- **app frame timing**: with `AXENTRA_WORD_LOG=debug`, frames with key input and frames over 16 ms are logged under the target `axentra_word::frames`.
