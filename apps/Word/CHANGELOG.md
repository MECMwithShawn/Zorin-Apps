# Changelog

## 0.1.0 (package 0.1.0-3) - 2026-10-22

The same version with the fixes below. 0.1.0-2 had been installed on the build machine,
so this build is 0.1.0-3 and apt and Axentra Command offer it as an update.

### New
- Floating pictures, shapes, groups and drawing canvases in opened documents are drawn
  where the file places them (relative to the page, margins, column, paragraph, line,
  character or table cell; offsets, alignments and percentages), in front of or behind the
  text, in the window, in PDF export, in printing and in page thumbnails: pictures with
  cropping, 34 preset shapes and custom shapes with solid, gradient (as its average
  colour) and pattern fills, outlines with dashes, caps, joins and arrowheads, theme
  colours, groups and canvases. Shapes and groups placed in line with the text take their
  room in the line. "Some objects in this document can't be shown yet" now appears only
  for what is still not drawn (charts, SmartArt, ink, OLE objects, linked pictures,
  picture fills, VML-only shapes, text boxes with text). The XML is saved back unchanged.
  Copying text that holds a floating picture or group and pasting it (also into another
  document) keeps the object's own pictures. A shape whose outline is absurdly complex (tens of thousands of
  edges) is left unfilled rather than stalling the window.
- KeyTips: F10 shows them like a lone Alt; the Quick Access Toolbar takes 1, 2, 3 ...;
  File (Backstage) has KeyTips for its pages and commands; in a narrow window a group
  collapsed to one button has a KeyTip that drops it down (and the hidden commands have
  none); galleries and the table grid opened by KeyTips take the arrow keys and Enter.
- Dialogs underline their access keys while Alt is held, as Windows does.
- Spelling: about 120 everyday computing words and product names that Word's dictionary
  accepts and Hunspell's en_US list lacks (cybersecurity, failover, rollout, VMs, VMware,
  PowerShell, Kubernetes) are accepted in English, with Hunspell's casing rules and a
  possessive 's. Text formatted as All Caps is skipped with "Ignore words in UPPERCASE";
  text marked "Do not check spelling", hidden text and text marked as another language are
  not underlined.
- Text files: UTF-32 with a byte-order mark opens and saves as UTF-32. A plain-text save
  whose file would not open again as what was written (another encoding would be
  detected) says so in the status bar.
- `AXENTRA_WORD_LOG=debug` logs the time of every frame with keyboard input and of every
  frame over 16 ms (target `axentra_word::frames`).

### Fixed
- Text files with bytes that aren't valid text (shown as �): each � now holds its own
  bytes in the document, so they follow the character through every edit. Replace All (or
  an edit to a long run of lines) together with deleting a line that holds such a byte no
  longer writes the other such bytes as U+FFFD or changes a mixed file's line ends (High
  in 0.1.0-2); lines that are moved and edited before one save no longer trade their bytes
  (Medium); two lines that differ only in such bytes keep their own. Cut, copy and paste
  (also between Axentra Word windows), Replace All with `^&` and wildcard groups, Change
  Case, Undo/Redo and Document Recovery keep them. A .docx or web page that carries
  Axentra's markers cannot plant bytes in a text file (the markers are signed per user).
- Text files: a save's notes (bytes dropped, bytes that could not be written as they
  were, characters saved as "?") are one status-bar line that "Saved to …" no longer
  hides, and bytes that could not be written also go in the yellow bar. An empty line
  between a CR line and an LF line stays a line.
- Text-file detection: ASCII padded with NULs (fixed-width records, a log ending in a NUL
  block) and UTF-32 without a byte-order mark are no longer read as UTF-16, and a short
  UTF-16 file with an unpaired surrogate is read as UTF-16. `--qa-render` reads text
  files the way the window does (Windows-1252, UTF-16, files without an extension).
- Keyboard: Tab and Shift+Tab in an open ribbon drop-down, in File or in a dialog go round
  its own items and never reach the title bar's buttons (Tab, Tab, Enter used to close
  the window; Medium). The Font dialog's lists are one Tab stop each and Enter applies the
  font the dialog shows (Medium). Menus take the arrow keys and Enter; tabbing into Find
  what selects its text; the status bar's background is no Tab stop.
- KeyTips: with "Show tabs only", a KeyTip command or a second Alt folds the dropped-down
  tab away; a drop-down opened inside a collapsed group is drawn on top and Esc goes back
  one level.
- Go To Footnote or Endnote with a number past the end goes to the last one (and below
  the first to the first), as page, line, section, heading and table already did.
- Document Recovery: an entry that "could not be opened yet" keeps its place in the list;
  the recovery notes fit the status bar; Delete in a list that another window has changed
  since acts on the entry shown; entries opened or deleted in other windows leave every
  window's list; a click acts on the entry it was pressed on when the list changes under
  it. An AutoRecover copy left by a 0.1.0-1 window (no start-time stamp) is matched to
  its window by the program file, not only by the process name.
- Interrupted saves: the copy of an in-place save is listed per user, so it is found
  through a hard link in another folder too. A recovered document's Save As starts in
  its original file's folder.
- File > Info: Total Editing Time is counted while the window has the keyboard, starts
  from the file's own value and is saved (app.xml TotalTime), as in Word.
- Printing: when the print server does not answer (a print server off the network),
  Print reports "The print system did not answer…" after at most 3 seconds instead of
  freezing the window for about a minute and then saying no printers are installed; the
  backstage Print page's printer list is bounded the same way.
- Status bar: "Page N of M" follows the page in view when the caret is scrolled out of
  sight, as in Word (the Navigation pane's current page too); a long note is cut off with
  "…" before Focus and shown whole when the pointer rests on it. The Search box's results
  close when a question opens over the window.
- Pagination, measured against Word for the web: in long tables no inside border is drawn
  at a page break (each side gets the cell's or the table's own edge), a row that
  continues on the next page keeps its paragraph spacing (only the Space Before the
  previous paragraph's Space After did not absorb, as Word does), and widow/orphan
  control and Keep lines together apply inside cells. Multiple line spacing puts the
  extra space below the text. Bullets in the Symbol font size their line with Word's
  Symbol metrics and are drawn with the Calibri substitute's bullet. A shadow text effect
  makes its line taller as in Word. Bidirectional formatting characters take no room. A
  border shared by two table rows is drawn once (it looked darker in PDF viewers), above
  the next row's shading.
- QA script: `type:` steps keep leading and trailing spaces.
- Tests: an ignored release test checks keystroke latency on a 55-page document; the
  scratch folders older test runs left in the source tree (target/app-test-tmp, 406 MB,
  and target/t) are gone.

### Not in this release
- Hidden from the ribbon (shortcuts say "isn't available yet"): adding, showing or
  deleting comments; recording, accepting or rejecting tracked changes, Reviewing mode and
  the markup views; the thesaurus; inserting text boxes, shapes and floating pictures;
  Wrap Text and selecting, moving or resizing floating objects; picture Crop and Alt Text;
  Select Objects; the Styles pane, Create a Style, Modify Style, Define New List, Set
  Numbering Value, Select Similar Formatting, text effects; Paste Special, Paste as
  Picture, the Clipboard pane; Delete Cells, Table Properties, Sort, Convert Text to Table,
  the Borders and Shading dialog, diagonal borders, Horizontal Line; field codes,
  bookmarks, Format Page Numbers, alignment tabs, Show Notes, More Columns; Read Mode, Web
  Layout, Outline and Draft views, New Window and F6 pane switching.
- Not on the ribbon at all: Split Cells, Text Direction, Cell Margins, Convert to Text and
  Formula (Table Layout); Shapes, Icons, SmartArt, Chart, Screenshot, Cover Page, WordArt
  and Drop Cap (Insert).
- Not drawn yet (kept in the file): text wrapping around floating objects (text runs under
  or over them), the text inside text boxes, picture shadows, glow and soft edges, picture
  rotation and flips, charts, SmartArt, ink, OLE objects, linked pictures, picture fills
  and VML-only shapes.
- Not built: grammar checking, mail merge, running macros, .doc/.rtf/.odt files,
  formatted Markdown, cloud storage and co-authoring.
- KeyTips are not built for the items of an open drop-down menu.

### Known issues
Open findings of the reviews of this build, by severity (VALIDATION.txt has the repro of
each):
- Medium: a text file whose name does not end in .txt, .text, .md, .csv or .log (README,
  LICENSE, notes.conf) is refused ("isn't a document Axentra Word can open") when a
  multi-byte UTF-8 character straddles its 512th byte: the content check reads the first
  512 bytes and takes the cut character for invalid text.
- Low: applying a paragraph style keeps direct character formatting that covers the whole
  paragraph (Word removes it); Format Painter copies paragraph formatting from a
  selection of a paragraph's whole text made without its ¶ (Shift+Home); `"quoted" --
  word` is not turned into a dash; after Merge Cells and Insert Right the caret is in the
  cell where Word selects it; the Table Layout Height box shows 0" for rows with
  automatic height.
- Low: Change Case > UPPERCASE turns ß into SS (Word's result not checked).
- Low: Replace All with tens of thousands of matches on one line is slow (deleting the �
  of a 40,000-byte run of invalid bytes: about 8 s in a release build) and the window
  does not respond meanwhile.
- Low: a UTF-8 file with many invalid bytes can be read as Western European (Windows);
  its bytes are saved back unchanged.
- Low: some KeyTip letters for less common commands differ from Word's.
- Low: a paragraph with left and right borders at zero spacing has its shading drawn at
  the text edges, about 2.4 pt narrower on each side than Word for the web draws it;
  about one line in a hundred breaks a word differently from Word (Carlito's glyphs and
  kerning are not Calibri's).
- Ctrl+Alt+NumMinus (em dash) does nothing: the standard XKB layout maps that chord to
  XF86_Prev_VMode, so no key event reaches the app. Ctrl+NumMinus (en dash) works.
  Use `word--word` or Insert > Symbol.

### Not yet validated
- Installing 0.1.0-3 (only `apt-get install -s` was run; the build machine has 0.1.0-2
  installed), the Wayland session, IME composition, printing to a physical printer,
  GNOME's real logout dialog listing Axentra Word (the inhibitor was tested against a
  stand-in session manager on a private bus), KeyTips with a real window manager's
  Alt+Tab, a recovered document's window coming to the front (no window manager ran under
  Xvfb), and floating objects against Word itself beyond the one résumé measured in Word
  for the web. VALIDATION.txt records what was tested.

## 0.1.0 (package 0.1.0-2) - 2026-10-22

Its open issues at release (the High and Medium text-file, Tab and Font dialog findings
among them) are fixed in 0.1.0-3 above or listed there.

### New
- First native Rust preview of Axentra Word for Zorin OS 18 / Ubuntu 24.04 (x86_64),
  on GNOME Wayland and X11.
- Word-style window: title bar with Quick Access, ribbon (Home, Insert, Layout,
  References, Review, View, Help and the contextual Table Design, Table Layout, Header &
  Footer and Picture Format tabs), File (Backstage) pages, dialogs, status bar with zoom,
  rulers and a Navigation pane with Headings, Pages (thumbnails) and Results (each search
  match in context). Light and dark themes.
- KeyTips: a lone Alt (or Alt with a tab's letter) shows letters for the tabs (F, H, N, P,
  S, R, W, Y), Q for the Search box and JT, JL, JH, JP for the contextual tabs, then one
  for every command, dialog launcher and gallery of the tab (Alt, H, 1 Bold; Alt, H, F, N
  Font dialog; Alt, N, T Insert Table). Esc goes back a level; keys that name no KeyTip
  do nothing and are never typed. With "Show tabs only", Alt, H drops the ribbon down.
- Editing on a paginated Print Layout drawn by Axentra's own layout engine and page
  renderer: typing with AutoCorrect, selection by mouse and keyboard, character and
  paragraph formatting, styles (right-click a gallery style for Update to Match Selection),
  lists, tables, inline pictures, headers and footers with page numbers ("Page X of Y" with
  bold numbers), footnotes and endnotes, table of contents, section breaks, column presets
  (balanced above a continuous section break), find and replace, Go To, undo/redo/repeat,
  Format Painter, clipboard (rich between windows, text and pictures from other apps).
- .docx open and save keeping the parts it does not use, .txt open and save, .dotx templates
  (opened from Files they start a new document; File > New lists personal templates from
  `~/.local/share/axentra/word/templates/`), PDF export with embedded fonts and links,
  printing through CUPS, AutoRecover and Document Recovery.
- File > Options changes (AutoCorrect, proofing, editing, display) apply to the open window
  at once.
- Spell checking with the system's Hunspell dictionaries (spellbook 0.4.2): checks words as
  they are completed, never the word under the caret; skips UPPERCASE words, words with
  numbers, Internet and e-mail addresses and file paths; flags repeated words; accepts
  abbreviations such as "e.g." and "Ph.D." and, in English, accented spellings such as
  "café" and "naïve"; up to five suggestions, ranked so common slips ("teh", "recieve",
  "speling") come first, with a 100 ms limit per word.
- Custom dictionary at `~/.config/axentra/word/custom.dic`. Add to Dictionary saves at once,
  replaces the file atomically and keeps words other windows added; a CUSTOM.DIC copied from
  Word (UTF-16) is read and kept in its format. Ignore All lasts for the session.
- Debian package `axentra-word` with the suite layout (`/opt/axentra/word/AxentraWord`,
  `/usr/bin/axentra-word`), a desktop entry for .docx, .dotx and plain text files (Files also
  lists it for .docm and .dotm under Open With), AppStream metadata, an Axentra Command card (order 44, before Excel; cobalt accent #2E64E6) and hicolor icons from
  16 to 512 px plus SVG.
- Original app icon: a cobalt page with a pen nib on the suite's dark metallic tile. No
  letters and no Microsoft artwork.
- Ending the session with unsaved documents: while a window has unsaved changes, logging
  out, restarting or shutting down lists Axentra Word in GNOME's unsaved-work dialog (a
  logout inhibitor through the GNOME session manager, or the desktop portal where that is
  not running), as GNOME apps do; it is released once everything is saved. A window
  ended from outside (SIGTERM, SIGHUP or SIGINT, as at logout or shutdown, or a lost
  display connection) first writes a last AutoRecover copy of the unsaved document, which
  Document Recovery offers at the next start; its socket, a fallback file chooser it has
  open and its light/dark theme monitor end with it. A window started under `nohup` keeps
  ignoring hang-ups.

### Fixed
- Opening several files at once (Files passes a multi-selection) gives every file its own
  window, as in Word: a .dotx listed first is no longer dropped, and each .dotx starts a
  new document from that template instead of being opened for editing.
- Package: declares the programs the app runs (Depends: fontconfig, xdg-utils; Recommends:
  zenity, libglib2.0-bin), ships DEBIAN/md5sums, and computes Installed-Size as
  dpkg-gencontrol does. The Axentra Command card's tray menu offers New document.
- Licences: the copyright file and THIRD-PARTY-NOTICES.txt now name the egui interface
  fonts built into the program (Ubuntu Light, Hack, Noto Emoji, emoji-icon-font), with their
  licence texts in /usr/share/doc/axentra-word/egui-fonts/, and point to the system copies
  of the Apache-2.0 and MPL-2.0 texts.
- Tests: the 50 ms spell-checking budget is checked in release builds only, so a busy
  machine no longer fails the default test run.
- A document named more than once when several files are opened (`a.docx a.docx`, or the
  same file by another path or symlink) opens in one window instead of two.
- Macro-enabled files: a .dotm opened from Files starts a new document from it, as a .dotx
  does, and Files offers Axentra Word for .docm and .dotm files (macros are kept, never
  run).
- Package: the 0.1.0-1 package built before these packaging fixes is replaced by 0.1.0-2,
  and packaging now refuses to build a version and revision that the output folder already
  holds, so apt and Axentra Command always see a fixed build as an update.
  THIRD-PARTY-NOTICES.txt counts all four egui-winit changes (the fourth sets the X11
  WM_CLASS instance).
- Deleting text that includes a section break keeps the headers and footers the following
  section showed through "Link to Previous"; cutting section breaks and pasting them back
  gives back the original sections.
- Pasting into a header, footer, footnote or endnote leaves out what Word keeps out of them
  (note references in headers and notes, comments in headers), so the file stays readable
  by other programs.
- AutoSave never saves a document as plain text (or without its macros): it turns itself
  off with a note, as Word offers AutoSave for Word documents only.
- "Keep the last AutoRecovered version if I close without saving" keeps the last snapshot
  as "<name> (Unsaved <date>).docx" in the AutoRecover folder (Recover Unsaved Documents);
  kept copies are deleted after 4 days.
- Find and Replace: Match prefix, Match suffix, Ignore punctuation, Ignore white-space and
  Use wildcards (Word's syntax, with \1..\9 in the replacement) are applied by Find, Replace
  and Replace All.
- AutoFormat "Border lines": ---, ___, ===, ***, ~~~ or ### and Enter draw a bottom border.
- A .txt is saved again in the encoding (UTF-8 with or without BOM, UTF-16, Windows-1252)
  and with the line ends it was opened with.
- Save As on a .docm proposes .docm, and a typed .docm/.dotm name keeps the macros (no
  more "x.docm.docx"); "Save as Macro-Free Document?" No returns to Save As.
- The macro warning is the first info-bar message.
- Copy and paste: comments in text boxes get their own copy, comment replies stay replies
  (and keep their resolved state), a reply anchored in deleted text stays with its thread,
  and content-control, permission-range and VML shape ids are unique in the saved file.
- Package: installing no longer makes Axentra Word the default app for .docm and .dotm
  files. The desktop entry names only .docx, .dotx and plain text again; Files still offers
  Axentra Word for the macro-enabled types under Open With, and packaging now checks with
  `gio mime` that no default changes.
- Package: declares libdbus-1-3, which the desktop-portal file chooser loads, and
  libxrender1, which the OpenGL setup loads on X11.
- Opening several templates at once: the template given first is Document1 every time (the
  other windows used to start first and sometimes took that number).
- A file opened as plain text (.txt, .md, .csv, .log or a text file without an extension)
  is saved as plain text again on Ctrl+S, never replaced by a .docx package under its old
  name; "Keep Text Only?" asks first when formatting would be lost.
- A write-protected file opens read-only (info bar) and is never overwritten; Save goes to
  Save As. Saving a document reached through a symbolic link replaces the file the link
  points to and keeps the link.
- AutoRecover: a copy opened from the AutoRecover folder opens as a recovered unsaved
  document (Save goes to Save As, it is not added to Recent, nothing is saved into that
  folder). Document Recovery > Open keeps the snapshot until the document is saved or
  closed.
- A template named on the command line that cannot be read shows the Open error once the
  window is up. A new document made from a .dotm has no macros and saves as .docx.
- The text clipboard and Keep Text Only leave out tracked deletions, moved-from text and
  hidden text (unless hidden text is shown).
- Hyperlinks: a link made from a selected word leaves its trailing space outside the link;
  text typed over part of a link stays in the link.
- Replace All keeps a selected match selected over its replacement and also replaces text
  inside text boxes. A copy or cut carries a comment reply only together with its thread's
  first comment.
- Saved files: footnotes and endnotes whose reference was deleted are no longer written,
  and renamed VML shapes keep their OLE object and control references in step.
- Package: the description apt and Software show is wrapped evenly (one line ended early).
- Table styles: the six styles in the Table Design gallery (Table Grid, Plain Table 1,
  Grid Table 1 Light, Grid Table 4 - Accent 1, Grid Table 5 Dark - Accent 1 and
  List Table 3 - Accent 2) draw their header row, banded rows, first column and borders,
  and so do the table styles of opened documents; Bold in a styled header cell shows and
  toggles as in Word. A saved file always holds the definition of every table style it names
  (documents saved by earlier 0.1.0 builds get it on their next save), so other programs
  no longer show those tables unformatted.
- Table Layout > View Gridlines follows the cell edges of tables without borders, and a
  double border hides the gridline under it.
- Saved files: a footnote with a custom mark keeps the mark in its reference's run, and
  pictures and note references get no empty run in front of them.
- Plain text: each line keeps its own line end (in files that mix CRLF and LF), a save
  changes only the lines that were edited (untouched lines are written back byte for
  byte, invalid bytes included), and form feeds, vertical tabs, soft and non-breaking
  hyphens come back as they were. The info bar says when a file had bytes that aren't
  valid UTF-8, when it was read as Western European (Windows), when a typed character
  makes such a file save as UTF-8, and when it holds characters that can't be kept
  (NUL). Save As Plain Text leaves out what the shown (final) text hides.
- A zero-byte .docx opens as a blank document and saves into that file.
- Saving: errors are given in Word's words (no permission for the folder, read-only
  disk, disk full) and name the folder; Save never creates a folder that was moved or
  deleted; a leftover temporary file never blocks a save. A document with more than one
  hard link is written in place after a synced safety copy, so every name shows the new
  version; if that save is cut off, opening the file offers the version that was being
  saved ("SAVE INTERRUPTED" in the info bar).
- A read-only file says "(Read-Only)" in the title, as in Word. Save As (also Save on a
  read-only file) and Export to PDF start in the document's own folder.
- AutoRecover: property changes on an unsaved document are included; a recovered
  document keeps naming its original file in later copies; a copy left by a window ended
  at shutdown is still offered after a restart when another process got its process
  number.
- Find and Replace: Find what starts selected and takes a selected word (a short
  selection within one paragraph, as in Word); the dialog's Alt access keys work; Ctrl+F,
  Ctrl+H and Ctrl+G inside its boxes switch tabs and keep the text. Replace All after
  selecting a word replaces it everywhere; with a selection that holds no match it says
  how many there are elsewhere, and Replace All again replaces them; Replace All with ^p
  keeps the selection on its text. A search that finds something clears the "We couldn't
  find" note, and a match stops being shown as current once the caret moves. Ctrl+F with
  a selection searches the Navigation pane for it.
- Dialogs: Down and Up choose values in a closed drop-down, as in Windows.
- Typing over a double-clicked word keeps the space after it (Word's smart cut and
  paste), also inside a link.
- Header & Footer: Show Document Text is checked again when the header and footer close.
- The Search box (Alt+Q) finds the table commands while the caret is in a table.
- `axentra-word --help | head -1`, or a closed standard error, no longer ends the
  program with a panic (exit code 101).
- Alt chords (Alt+A, Alt+W, Alt+H, Alt+F, Alt+1 ...) no longer type their letter into the
  document or a box; AltGr still types (@, €, { } on German and French layouts). KeyTips
  appear only for an Alt pressed and released on its own, never after Ctrl+Alt or
  Shift+Alt shortcuts released in any order or after switching windows with Alt held.
- Replace All in a selection asks Word's question ("... has finished searching the
  selection. N replacements were made. Do you want to search the remainder of the
  document?"); Yes (or Y) replaces the rest, No (or N) leaves it and the next Replace All
  asks again. A table-cell selection limits Replace All to those cells. All Yes/No
  questions take Y and N.
- Find and Replace: Tab goes round the dialog and never leaves it, in left-to-right
  button order; the access keys work after Tab moved to a button; the More options have
  access keys (Alt+H, Y, U, X, T, S, W).
- Typing punctuation over a double-clicked word keeps the space; a shortcut pressed
  right after typing runs after the typed text, not before it; Ctrl+K, Ctrl+U, Ctrl+W and
  Ctrl+H no longer delete text in the ribbon's and dialogs' text boxes.
- Search (Alt+Q) finds Font Color, Text Highlight Color and Shading; Go To a number past
  the end goes to the last page, line, section, heading or table; Undo no longer takes back
  File > Info properties; File > Info shows Last Modified and Created in local time
  ("Today, 1:12 AM").
- Table styles saved by earlier 0.1.0 builds under old names (GridTable4Accent1 ...), also
  inside text boxes, are repaired when the document opens, so the window, PDF export,
  printing and Save agree; opening does not mark the document changed.
- Text files: bytes that aren't valid text are written back where they were when lines
  around them are edited, moved, joined or split, and Undo after a save brings back bytes
  the save dropped; the per-line line ends are kept after every save; UTF-16 files
  without a byte-order mark are recognised; a UTF-8 file with a stray invalid byte opens
  as UTF-8; a doubled BOM is kept; typing a character a Windows-1252 file can't hold asks
  Word's File Conversion question (UTF-8, or keep Windows-1252 with "?") instead of
  converting silently; a text file restored from Document Recovery keeps its encoding and
  line ends; file names near the 255-byte limit can be saved.
- Interrupted saves: the copy is offered in place only when the file is unchanged since
  the save began; otherwise it opens as a separate "*name* (Recovered)" document whose
  Save As starts in the file's folder with that name, so the newer file is never
  overwritten by default. Interrupted-save copies and AutoRecover snapshots record the
  boot and process start time, so a process number reused after a restart can't hide or
  claim them; snapshots from 0.1.0-1 windows are checked the same way where possible.
- Document Recovery: an entry opens in one window only; a second window says it "is
  already open in another window" and asks that window to come to the front, and the two
  windows' AutoRecover copies stay separate.
- The test modes (--screenshot, --run-commands, --qa-render, --dialog, --backstage) exit
  normally when standard output or error is closed; the test suite keeps its scratch files
  under the build folder instead of the source tree.
- Packaging: the check that every program the app starts comes from a declared package
  reads the app's own list (app/src/programs.rs), so it passes again;
  THIRD-PARTY-NOTICES.txt names dpi 0.1.2 (Apache-2.0, through winit), and a packaging
  test now checks that every Apache-2.0-only crate in the program is named.
