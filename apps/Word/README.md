# Axentra Word

A native Rust word processor for Zorin OS 18 / Ubuntu 24.04 with a Word-style ribbon and a
paginated print layout. Version 0.1.0 is a **preview**. It is not a replacement for Microsoft
Word, and feature parity with Word is not claimed.

The interface uses egui/eframe 0.36 (OpenGL through glow, windows through winit and a
patched egui-winit), not GTK, WebKit or tao/wry like some other Axentra apps. Document layout
is Axentra's own Rust engine, so the screen, PDF export and printing share one page layout.
No Electron, browser engine, Java or Python runtime is used. Document fonts and spelling
dictionaries come from the system; only egui's small interface fonts are built in (their
licences are in THIRD-PARTY-NOTICES.txt).

## Install

    sudo apt install ./axentra-word_0.1.0-3_amd64.deb

This also upgrades an earlier preview package (0.1.0-2 or 0.1.0-1), if one is installed
(0.1.0-3 is the same version with the fixes listed in CHANGELOG.md). The package installs
`/opt/axentra/word/AxentraWord`, the `/usr/bin/axentra-word` launcher, a menu entry, icons,
an AppStream entry and an Axentra Command card. Installing does **not**
make Axentra Word the default app for any file type; `.docx`, `.dotx`, `.docm` and `.dotm`
stay with the current default (LibreOffice Writer on Zorin) until you choose otherwise in
Files > Open With, where Axentra Word is listed for all four and for plain text. (The
packaging checks this with `gio mime` against the computer's own desktop entries.)

Recommended packages, installed with it by default: Carlito, Caladea and Liberation fonts
(metric-compatible with Calibri, Cambria, Times New Roman and Arial), `hunspell-en-us`, the
desktop file-chooser portal (with `zenity` as the fallback chooser), `cups-client` for
printing and `libglib2.0-bin` for following the desktop's light or dark setting. The font
list comes from `fc-list` (`fontconfig`), links open with `xdg-open` (`xdg-utils`) and the
file chooser reaches the desktop portal through `libdbus-1-3`, so those three are
dependencies. All of these are already present on Zorin OS.

## Launch

- Applications menu: **Axentra Word**. Right-click the icon for **New Document**.
- Axentra Command: the **Axentra Word** card.
- Terminal: `axentra-word [FILE...]`. `axentra-word --new` opens a blank document.

Each document opens in its own window and process, like Word. Opening several files at
once (from Files or the terminal) gives each one its own window, and each template
(`.dotx` or `.dotm`) among them starts a new document from that template (a template given
first is Document1 and the others number on from it). A document named twice opens once.
Closing a window with unsaved changes asks "Want to save your changes to …?" with Save,
Don't Save and Cancel.

## What works

Checked on 2026-10-22 against this release build: 1,344 unit, integration and doc tests
(0 failures, 13 slow or tool-dependent ones run on demand), 38 packaging checks, a smoke
run of the packaged program under Xvfb (X11) and .docx files checked in LibreOffice; the
hand-driven window sessions of earlier builds are listed in VALIDATION.txt with the build
each ran on. VALIDATION.txt has the details, what was not tested and every known issue;
the important ones are under [Known issues](#known-issues) below.

| Word | Axentra Word | Status |
|---|---|---|
| File > New, Open, Save, Save As (.docx) | Same. Parts of a .docx that Axentra Word does not use are kept on save | Works |
| Templates (.dotx) and plain text (.txt) | A .dotx or .dotm opened from Files (or `--template`) starts a new document; File > Open edits the template itself; File > New lists your templates; macro-enabled .docm and .dotm files open with their macros kept but never run. Plain text (.txt, and .md, .csv, .log or other text files, shown as plain text) opens and saves back as plain text in the same encoding (UTF-8, UTF-16 with or without a byte-order mark, UTF-32 with one, Windows-1252), with each line's own line end, and only the lines you edited change; bytes that aren't valid text (shown as �) stay with their own character through edits, Replace All, moving lines, copy and paste between windows, Undo and Document Recovery; a UTF-8 file with a stray invalid byte opens as UTF-8 and keeps the byte; typing a character a Windows-1252 file can't hold asks Word's File Conversion question (save as UTF-8, or keep Windows-1252 with "?"); the yellow bar says when a file had invalid bytes, and the status bar after Save says when any could not be written back; Save asks "Keep Text Only?" before formatting would be lost | Works |
| Saving safely | Write-protected files open read-only ("(Read-Only)" in the title; Save goes to Save As, which starts in the file's folder); saving through a symbolic link updates the file it points to; a document with several hard links stays one file under all its names; save errors say why (permission, read-only disk, disk full) and name the folder; file names up to the 255-byte limit save; a copy opened from the AutoRecover folder opens as a recovered unsaved document; a copy left by an interrupted save is offered in place only while the file is unchanged since, otherwise it opens as a separate "*name* (Recovered)" document whose Save As starts in the file's folder | Works |
| Logging out with unsaved documents | GNOME's logout, restart and power-off dialog lists Axentra Word while a document is unsaved; a window ended by the session (or a lost display) keeps its unsaved document for Document Recovery | Works; the GNOME dialog itself not yet seen (tested against a stand-in session manager) |
| Print Layout, rulers, zoom 10–500% | Same, plus the Navigation pane: headings, page thumbnails and search results | Works |
| Home tab: font, size, B/I/U, colour, highlight, alignment, spacing, borders, shading, styles | Same | Works |
| Bullets, numbering, multilevel lists | Same, with Word's Tab / Enter / Backspace rules | Works |
| Format Painter, Clear Formatting, Change Case | Same | Works |
| Tables: insert, rows and columns, merge, split table, borders, shading, table styles, AutoFit | Same; long tables break across pages as in Word (no inside border drawn at a page break, a row that continues keeps its paragraph spacing, widow and orphan control inside cells); the Table Design gallery has six built-in styles (Table Grid, Plain Table 1, Grid Table 1 Light, Grid Table 4 - Accent 1, Grid Table 5 Dark - Accent 1, List Table 3 - Accent 2) with Header Row, First Column and Banded Rows drawn, and table styles in opened documents are drawn too; files saved by earlier 0.1.0 builds under the old style names are repaired when they open, so the screen, PDF, printing and saving agree (Delete Cells, Table Properties and Sort are not there yet) | Works |
| Pictures: insert inline PNG/JPEG/GIF/BMP/WebP, resize | Same | Works |
| Floating pictures, shapes and groups in opened documents | Drawn where the file places them (relative to the page, margins, column, paragraph, line or table cell), in front of or behind the text, on screen, in PDF export and in printing: pictures (cropped), 34 preset shapes and custom shapes with their fills, outlines, dashes and arrows, groups and drawing canvases; shapes and groups in line with the text too | Works; text does not wrap around them yet, the text inside text boxes, picture effects and rotation, and VML-only shapes are not drawn, and they cannot be clicked or moved (see [Limits](#limits)) |
| Layout: margins, orientation, size, column presets, breaks, section breaks | Same; columns above a continuous section break are balanced, as in Word | Works |
| Headers, footers, page numbers (Page X of Y) | Same | Works |
| Footnotes, endnotes, table of contents | Insert, edit in place, update | Works |
| Find (Ctrl+F), Replace (Ctrl+H), Go To (Ctrl+G) | Same, with Match case, whole words, Match prefix/suffix, Ignore punctuation/white-space and Use wildcards, each with its Alt access key; Replace All in a selection (or in selected table cells) asks "Do you want to search the remainder of the document?" as Word does; Go To a page past the end goes to the last page (Sounds like, word forms and Format/Special searches are not there) | Works |
| KeyTips (Alt or F10) | A lone Alt or F10, or Alt with a tab's letter, shows KeyTips: F, H, N, P, S, R, W, Y for the tabs, Q for the Search box, JT, JL, JH, JP for the contextual tabs and 1, 2, 3 for the Quick Access Toolbar, then one for each command (Alt, H, 1 is Bold; Alt, H, F, N opens the Font dialog). File (Backstage) has KeyTips for its pages and commands; in a narrow window a collapsed group has one that drops it down; galleries and the table grid opened by KeyTips take the arrow keys and Enter. Esc goes back a level. Alt chords never type their letter; AltGr still types | Works; not inside drop-down menus, and some letters for less common commands differ from Word's |
| Keyboard in menus, File and dialogs | Tab and Shift+Tab go round an open drop-down, File (Backstage) or a dialog and never reach the title bar's buttons; the arrow keys and Enter work in menus; the Font dialog's lists are one Tab stop each and Enter applies the font the dialog shows; dialogs underline their access keys while Alt is held | Works |
| Spelling as you type, suggestions, Ignore All, Add to Dictionary | Hunspell dictionaries from the system, plus a built-in English list of common computing words and product names that Word's dictionary knows (cybersecurity, failover, VMware, PowerShell); File > Options changes apply at once | Works |
| Word count in the status bar and Review > Word Count | Same; the status bar's "Page N of M" follows the page in view while the caret is scrolled out of sight, as in Word | Works |
| Undo / Redo / Repeat | Same; as in Word, File > Info properties (Title, Tags, ...) are not undone with the text | Works |
| Copy / paste | Rich between Axentra Word windows, plain text and pictures from other apps; Ctrl+Shift+V pastes text only | Works |
| File > Export > PDF | Same layout as the screen, embedded fonts, selectable text, links | Works |
| File > Print | Through CUPS (`lp`) | Works without a printer it reports "No printers"; a print server that does not answer is reported within about 3 seconds ("The print system did not answer…") instead of freezing the window; not tried on a physical printer |
| AutoRecover | Every 10 minutes and when the session ends the window, offered after a crash (Document Recovery). An entry opens in one window only: Open in a second window says it "is already open in another window", entries opened or deleted in another window leave the list, and a recovered text file keeps its encoding and line ends | Works |
| File > Info | Properties, statistics, and Total Editing Time, which is counted while the window has the keyboard and saved in the file as Word does | Works |

Not in 0.1.0 (these ribbon commands are hidden rather than shown disabled; their
shortcuts show an "isn't available yet" message):

- **Review:** adding, showing or deleting comments; recording, accepting or rejecting
  tracked changes, the Reviewing mode and the markup views (opened files keep comments and
  changes; the text is shown as final and comments as highlights); the thesaurus
  (Shift+F7); grammar checking.
- **Objects:** inserting text boxes, shapes or floating pictures; Wrap Text (text does
  not flow around floating objects: each is drawn in front of or behind the text, where
  the file places it); selecting, moving or resizing floating objects; the text inside
  text boxes (the box is drawn); picture effects (shadow, glow, soft edges), picture
  rotation and flips; charts, SmartArt, ink, OLE objects, linked pictures, picture fills
  and VML-only shapes (all kept in the file, and the yellow bar says when a document has
  any; with formatting marks on, an anchor is shown); picture Crop and Alt Text; Select
  Objects.
- **Styles and lists:** the Styles pane, Create a Style, Modify Style, Define New List,
  Set Numbering Value, Select Text with Similar Formatting, text effects (kept and shown,
  not applied).
- **Clipboard:** Paste Special, Paste as Picture, the Clipboard pane.
- **Tables:** Delete Cells, Table Properties, Sort, Convert Text to Table, the Borders and
  Shading dialog, diagonal borders, Horizontal Line. The gallery has six table styles and
  no Modify Table Style or New Table Style. Split Cells, Text Direction, Cell Margins,
  Convert to Text and Formula are not on the Table Layout tab at all yet.
- **Insert:** Shapes, Icons, SmartArt, Chart, Screenshot, Cover Page, WordArt and Drop
  Cap are not on the Insert tab yet.
- **Other:** View > Gridlines (the drawing grid; table gridlines are Table Layout > View
  Gridlines), Help > Feedback.
- **Fields and references:** editing or showing field codes, bookmarks, Format Page
  Numbers, alignment tabs, Show Notes, More Columns (the column presets work).
- **Views and windows:** Read Mode, Web Layout, Outline and Draft (only Print Layout),
  View > New Window, F6 pane switching.
- **Not built at all:** mail merge, macros (kept, never run), `.doc` / `.rtf` / `.odt`
  files and formatted Markdown (Markdown opens as plain text), cloud storage and
  co-authoring.

## Appearance

Follows the system light or dark setting; File > Options > General changes it (System,
Light, Dark) and the choice is remembered. The page itself stays white. The window draws
its own title bar and controls, like the other Axentra apps.

## Your files and settings

Documents are saved where you choose. Saves write a temporary file and then replace the
document, so a failed save never leaves a half-written file. A write-protected file is
never replaced (Save goes to Save As), and a document reached through a symbolic link is
saved into the file the link points to; the link stays. A document with more than one
hard link is written in place, after a safety copy of the new version is on disk, so
every name keeps showing the same file; if that save is cut off, the next time the
document is opened it offers the version that was being saved. Save never re-creates a
folder that was moved or deleted; it says the folder doesn't exist.

| What | Where |
|---|---|
| Settings | `~/.config/axentra/word/settings.json` |
| Custom dictionary (Add to Dictionary) | `~/.config/axentra/word/custom.dic`, one word per line |
| Recent files, AutoRecover copies, templates | `~/.local/share/axentra/word/` (`recent.json`, `autorecover/`, `templates/`) |
| Extra spelling dictionaries | `~/.local/share/axentra/word/dictionaries/` (`<lang>.aff` + `<lang>.dic`) |
| Cache (font index, thumbnails) | `~/.cache/axentra/word/` |
| Running-window sockets, print files | `$XDG_RUNTIME_DIR/axentra-word/` (private, removed at logout) |

`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` are honoured when they are absolute
paths. `AXENTRA_WORD_HOME=<dir>` moves everything under `<dir>` (`config/`, `data/`,
`cache/`, `run/`) for testing.

Removing the package does not delete these folders. Delete them by hand to remove all
traces. Axentra Word has no telemetry and does not connect to the internet.

## Spelling

Spelling uses Hunspell dictionaries already on the system: your own folder above first,
then `$DICPATH`, `/usr/share/hunspell`, `/usr/share/myspell`. Zorin ships `en_US`; other
languages need their `hunspell-xx` package. A language without a dictionary shows no red
underlines, as in Word.

Following Word's defaults, words in UPPERCASE (typed in capitals, or formatted as All
Caps), words containing numbers, Internet and e-mail addresses and file paths are not
checked, and repeated words ("the the") are flagged. Text marked "Do not check spelling"
or hidden, and text marked as another language than the one being checked, is not
underlined. In English, accented spellings such as café, naïve and résumé are accepted
(the system's en_US list has only the unaccented forms), and so are about 120 everyday
computing words and product names that Word's dictionary knows but the Linux en_US list
lacks (cybersecurity, failover, rollout, VMs, VMware, PowerShell, Kubernetes; with a
possessive 's too). "Add to Dictionary" writes the custom dictionary immediately and
safely; other open windows pick the word up the next time they reload it. A CUSTOM.DIC
copied from Word (UTF-16) can be used as the custom dictionary; it stays in Word's format
when words are added.

## Limits

- **Preview.** Formatting Axentra Word cannot display yet is kept in the file on save
  wherever possible, but not every Word feature round-trips; keep a copy of important
  documents until you have checked the result.
- **Fonts.** Fonts not installed here are substituted (Aptos → Intos, Calibri → Carlito,
  Cambria → Caladea, Times New Roman → Liberation Serif, Arial → Liberation Sans). Metric
  substitutes keep most line breaks; page breaks can still differ from Word.
- **Documents with tracked changes or comments** open and save, but changes are shown as
  final and comments as highlights only. Accept, Reject and new comments come later.
- **Older documents** (Word 2010 "Compatibility Mode") are laid out and saved in the current
  format (compatibilityMode 15), as the yellow bar says; Word may then place tables a few
  points differently than before.
- **Floating objects** (pictures with text wrapping, shapes, groups, drawing canvases) are
  drawn where the file places them, but text does not wrap around them yet: text set to
  wrap Square, Tight, Through or Top and Bottom runs under or over the object instead of
  around it, so such pages can look crowded where Word moves the text aside. The text
  inside text boxes is not drawn (the box is), picture shadows, glow and soft edges are
  not drawn, rotated pictures are drawn unrotated, and floating objects cannot be
  selected, moved or resized. Charts, SmartArt, ink, OLE objects, linked pictures,
  picture fills and VML-only shapes are not drawn; the yellow bar says so when a
  document has any. Everything is kept in the file unchanged.
- **Plain text files** cannot keep a NUL character; the yellow bar names such characters
  when the file opens. When a Windows-1252 file holds a character Windows-1252 has no code
  for, Save asks first (File Conversion): Yes saves it as UTF-8 with a BOM, No keeps
  Windows-1252 and writes those characters as "?". UTF-32 is recognised only with a
  byte-order mark. Which encoding a file is in is a guess, as in Word and Notepad: a
  UTF-8 file with many invalid bytes can be read as Western European (Windows); its bytes
  are saved back unchanged either way.
- **Keyboard.** GNOME reserves Ctrl+Alt+F1–F12, Ctrl+Alt+T, Alt+F7 and Alt+F8, so Word's
  shortcuts on those keys do not work. Ctrl+NumMinus inserts an en dash (Ctrl+Minus stays
  zoom out), but Ctrl+Alt+NumMinus (em dash) does not: the standard Linux keyboard layout
  turns that key into "previous video mode", which never reaches the app. Type
  `word--word` (AutoFormat) or use Insert > Symbol for an em dash. KeyTips cover the
  ribbon, the Quick Access Toolbar and File (see the table above) but not the items of an
  open drop-down menu (use the arrow keys and Enter there); some letters for less common
  commands differ from Word's.
- **Fonts and line breaks.** Carlito's glyphs and kerning are close to Calibri's but not
  the same: about one line in a hundred breaks a word earlier or later than in Word.
- **Printing** needs a printer configured in Settings > Printers; without one, use Export
  to PDF. If the print server does not answer within 3 seconds, Print says so and
  nothing is printed.
- **Spelling** has no grammar checking, no thesaurus and only the dictionaries installed on
  this computer. Suggestions are limited to about 100 ms per word.
- **Sessions.** Wayland and X11 are both supported; see VALIDATION.txt for which was
  tested. Right-to-left and CJK text are rendered but have had little testing.
- Feature parity with Microsoft Word is not claimed.

## Known issues

Found in the reviews of this build and not fixed yet (VALIDATION.txt lists every open
issue with its severity):

- **Some text files without a .txt-style extension are refused.** A file such as
  `README`, `LICENSE` or `notes.conf` is opened as plain text when its first 512 bytes
  are text, but when a character such as é or € happens to straddle byte 512 the file is
  refused ("… isn't a document Axentra Word can open"). Files ending in .txt, .text, .md,
  .csv or .log always open. Rename or copy the file to a .txt name to open it.
- **Applying a paragraph style keeps direct formatting** that covers the whole paragraph
  (a font, size or colour set by hand); Word removes it. Press Ctrl+Space (remove
  character formatting) first.
- **Format Painter** copies the paragraph formatting too when the selection is a
  paragraph's whole text without its ¶ (made with Shift+Home); Word copies only the
  character formatting then.
- **Tables:** after Merge Cells the caret is at the start of the merged cell and after
  Insert Right it is in the new cell, where Word selects them; the Table Layout Height
  box shows 0" for rows with automatic height.
- **AutoFormat:** `"quoted" -- word` (a closing quote before a spaced double hyphen) is
  not turned into a dash.
- **Change Case > UPPERCASE** turns ß into SS (Word's own result was not checked).
- **Replace All with tens of thousands of matches on one line** (for example deleting
  every � of a 40,000-byte run of invalid bytes) takes seconds, and the window does not
  respond meanwhile.

## Validation

See VALIDATION.txt for the exact tests, toolchain, session types and what remains
unverified.

## Development

    cargo fmt --check
    cargo clippy --all-targets --locked -- -D warnings
    cargo test --locked
    cargo build --release --locked                         # target/release/AxentraWord
    python3 -m unittest discover -s packaging/linux -v     # packaging checks
    python3 packaging/linux/render_icons.py --check        # icons match the SVG masters
    python3 packaging/linux/package.py --output dist       # builds, packages and verifies the .deb
                                                           # (add --revision N for a rebuild of
                                                           # the same version)
    (cd dist && sha256sum -c SHA256SUMS.txt)

Rust 1.99.1 (edition 2024); `Cargo.lock` pins every dependency. The workspace is split into
`aw-model` (document model), `aw-text` (fonts and shaping), `aw-layout` (pagination),
`aw-docx` (file format), `aw-edit` (editing), `aw-pdf` (PDF export), `aw-spell` (spelling)
and `app` (the window). ARCHITECTURE.md describes the contracts between them. Python 3 is
used only at build time for packaging and icon rendering; nothing Python ships in the
package. The user guide is docs/USER-GUIDE.md.

"Microsoft", "Microsoft Word" and "Microsoft 365" are trademarks of Microsoft Corporation.
Axentra Word is an independent application and is not affiliated with, sponsored by or
endorsed by Microsoft. It uses no Microsoft logos, artwork or fonts; ribbon glyphs are from
the MIT-licensed Fluent UI System Icons.
