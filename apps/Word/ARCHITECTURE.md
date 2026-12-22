# Axentra Word — architecture and build contracts

Axentra Word is a native Rust word processor modelled on Microsoft Word (Microsoft 365),
for the Axentra suite on Zorin OS 18 / Ubuntu 24.04 (GNOME, Wayland and X11).

## Crates

```
aw-model   document model, properties, styles, numbering, positions, resolution, template
   ^
   |---------------------------------------------.
aw-text    fonts, substitution, metrics, shaping, |   (no aw-model dependency)
   ^       rasterisation (no egui)                |
   |                                              |
aw-layout  pages, lines, glyph runs, hit-testing  |
   ^                                              |
   |-- aw-pdf     PDF export (krilla)             |
   |-- aw-edit    editor: selection, commands, undo, autocorrect, clipboard fragments
   |-- aw-docx    .docx read/write  <-------------'   (depends on aw-model only)
   |-- aw-spell   Hunspell spell checking (no model dependency)
   v
app (axentra-word, binary AxentraWord)  eframe 0.36.2 UI: chrome, ribbon, canvas, dialogs,
                                         backstage, clipboard, print, settings, packaging
```

## Fixed contracts

The public types in these files are the contracts between crates. Implementers fill in
the `todo!()` bodies and may **add** fields, variants and functions, but must not rename or
remove anything others depend on:

- `crates/aw-model/src/*.rs` — model types (props, style, numbering, doc, pos). `resolve.rs`
  and `template.rs` bodies belong to the model-core work package.
- `crates/aw-text/src/lib.rs` — `FontSystem` API.
- `crates/aw-layout/src/lib.rs` — `LayoutDoc`, `Page`, `Item`, `LineBox`, `Layouter`.
- `crates/aw-docx/src/lib.rs` — `read_docx`, `write_docx`, `import_plain_text`.
- `crates/aw-pdf/src/lib.rs` — `export_pdf`.
- `crates/aw-spell/src/lib.rs` — `Speller`.

If a contract is wrong or missing something, add the change additively and record it in
`docs/CONTRACT-CHANGES.md` (what, why, who needs to know).

## Model essentials

- Paragraph text is one `String`. Special characters: `\t` tab, U+000B line break,
  U+000C page break, U+000E column break, U+FFFC inline object (the k-th one is
  `objects[k]`), U+2011 non-breaking hyphen, U+00AD soft hyphen. Offsets are bytes on
  char (and for carets, grapheme) boundaries; `offset == len()` is before the paragraph mark.
- `spans` cover the text exactly; each has `Arc<RunProps>`, optional hyperlink and
  revision. Call `Paragraph::normalize()` after edits and `check()` in tests.
- Zero-width things (bookmarks, comment ranges, complex-field begin/separate/end) are
  `markers` at offsets.
- Top-level blocks are `Arc<Block>`; edit through `Story::block_mut` / `paragraph_mut`
  (copy-on-write). An undo snapshot is a `Document` clone.
- Positions: `DocPos { story, path: BlockPath, offset }`. Paths go into tables as
  `[block, row, cell, block, ...]`.
- Unknown XML is kept as `OpaqueXml` at property, inline and block level, and passthrough
  package parts live in `Document::package`, so open-save loses nothing we did not edit.

## Research (read before implementing your part)

`research/` — `word-features.md` (Word UI, defaults, shortcuts, P0/P1/P2), 
`editing-behaviours.md` (exact editing semantics + test matrix), `docx-format.md`
(OOXML reader/writer spec), `rust-stack.md` (verified crate APIs on this machine),
`suite-conventions.md` (Axentra packaging, identity, theme, icon), `GAPS.md` (corrections
that override the other reports — read §0 first), `word-web-observed.md` (first-hand
Word for the web values), `reference/` (a real Word-saved .docx), `docx-fixtures/`
(validated minimal package), `rust-stack-spike/` (working spike code: glyph renderer,
krilla, spellbook, arboard, rfd, IME, close guard).

## Working rules for parallel agents

- Only edit files in the crate/directory your work package owns.
- Build and test with your own target dir to avoid lock contention:
  `CARGO_TARGET_DIR=target/<package> cargo test -p <crate>`.
- No sudo, no system package installs, no pip installs. Do not modify anything outside
  this project folder except your scratch directory.
- `cargo fmt` your crate; no warnings in your crate (`cargo clippy -p <crate>` clean
  where practical).
- Tests must not depend on network access. Font-dependent tests may use the system fonts
  listed in research (Carlito, Caladea, Liberation, DejaVu, Intos) and must skip cleanly
  with a message if a font is missing.
- Pin nothing new without adding it to `[workspace.dependencies]` with an exact `=` version.

## Product decisions already taken

- One process per document window (Ctrl+N / Open-in-new-window spawn a new process).
- AutoSave for local files: off by default. AutoRecover every 10 minutes to
  `$XDG_DATA_HOME/axentra/word/autorecover/` as normal .docx files.
- No lock files in v0.1.
- egui-winit 0.36.2 is vendored with the 3-change keyboard patch from GAPS.md §2.4 and an
  X11 WM_CLASS fix, recorded in `AXENTRA-PATCHES.md`.
- Identity: package `axentra-word`, binary `AxentraWord`, app id / WM class / desktop id
  `axentra-word`, Command id `word`, accent `#2E64E6` (light) / `#7FA3FF` (dark).
- Never use Microsoft logos or fonts; Fluent UI System Icons (MIT) are used for ribbon glyphs.
