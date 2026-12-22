# Axentra Word user guide

Version 0.1.0 (preview), for Zorin OS 18 and Ubuntu 24.04.

Axentra Word works like the desktop Word in Microsoft 365: the same ribbon tabs, the same
keyboard shortcuts and the same .docx files. This guide covers what is different on Linux
and the parts people ask about most. README.md lists what 0.1.0 does and does not do.

## 1. Starting

- Open **Axentra Word** from the applications menu, from Axentra Command, or run
  `axentra-word` in a terminal. `axentra-word report.docx notes.txt` opens both files.
- Right-click the menu icon and choose **New Document** for a blank document.
- Every document has its own window, titled `Document1 - Axentra Word` until it is saved.
  Ctrl+N opens another window.
- Installing Axentra Word does not change which app opens .docx files. To use it for a
  file, right-click the file in Files and choose **Open With > Axentra Word**; tick
  "Always use for this file type" only if you want that.

## 2. The window

From top to bottom:

- **Title bar** with Save, Undo and Redo, the document name, the **Search** box (Alt+Q:
  type what you want to do, such as "font color", and press Enter) and the window buttons.
  Drag it to move the window; double-click it to maximise.
- **Ribbon** with the tabs File, Home, Insert, Layout, References, Review, View and Help.
  Ctrl+F1 collapses it. Commands that Axentra Word does not have yet are hidden, not greyed
  out.
- **KeyTips.** Press and release Alt (or press F10) to show a letter on each tab (F File,
  H Home, N Insert, P Layout, S References, R Review, W View, Y Help, Q the Search box,
  JT, JL, JH or JP for the Table, Header & Footer and Picture tabs when they are shown)
  and a number on each Quick Access Toolbar button. Press a tab's letter, then the letter
  or number on a command: Alt, H, 1 is Bold; Alt, H, F, F goes to the font box; Alt, H,
  F, N opens the Font dialog; Alt, N, T opens the table grid, where the arrow keys pick
  the size and Enter inserts it (galleries work the same way). Alt, F opens File, whose
  pages and commands have KeyTips too. In a narrow window, a group shown as one button
  has a KeyTip that drops it down. Alt+H (held together) goes straight to Home's KeyTips.
  Esc goes back one level. Keys that name no KeyTip do nothing, and no letter is ever
  typed into the document. AltGr still types its characters (@, €, { } on many layouts).
- **Rulers** (View > Ruler) and the **Navigation pane** (Ctrl+F or View > Navigation Pane)
  with three tabs: Headings (click one to go there), Pages (thumbnails) and Results (each
  match of the search with the text around it).
- **Pages** on a grey background, at the zoom shown in the status bar.
- **Status bar** with the page number, word count, proofing state, language, view buttons
  and the zoom slider. "Page N of M" is the caret's page, or, when you have scrolled the
  caret out of sight, the page that fills most of the window, as in Word. A note too long
  for the bar ends in "…"; rest the pointer on it to read all of it.

The interface follows the system's light or dark style. File > Options > General can force
Light or Dark. Pages stay white in both.

## 3. Files

| To | Do |
|---|---|
| Create a document | Ctrl+N, or File > New > Blank document or one of your templates |
| Open | Ctrl+O (File > Open, with recent files) or Ctrl+F12 (the file dialog directly) |
| Save | Ctrl+S. A new document asks for a name and folder |
| Save under another name or as plain text | F12 (File > Save As); choose "Plain Text (.txt)" for text |
| Export a PDF | File > Export > Create PDF |
| Print | Ctrl+P (File > Print; needs a printer set up in Settings > Printers) |
| Close | Ctrl+W; Alt+F4 closes the window |

Formats in 0.1.0: Word documents (.docx) open and save; plain text (.txt) opens and saves
in the encoding it had, every line keeps its own line end, and only the lines you edited
change; other text files (.md, .csv, .log, and text files with other names) open as plain
text and Ctrl+S keeps them plain text ("Keep Text Only?" asks first if you added
formatting); macro-enabled documents (.docm) open with their macros kept but never run.
Text files are read as UTF-8, UTF-16 (with or without a byte-order mark), UTF-32 (with a
byte-order mark) or Western European (Windows-1252), whichever the file is; a UTF-8 file
with a stray invalid byte stays UTF-8. The yellow bar tells you when a text file had bytes
that aren't valid text (shown as �), when it was read as Western European (Windows), and
when it holds characters a text file can't keep (NUL). Each � keeps its own bytes wherever
the character goes: edits around it, Replace All, moving or copying lines (also into
another Axentra Word window), Undo and Document Recovery; saving writes the bytes back,
and the status bar says when a save could not write some of them as they were (for
example after you pasted a � into a file of another encoding). If you type a character a
Western European file can't hold (→, for example), Save asks first (**File Conversion**):
Yes saves the file as UTF-8, No keeps Western European and saves those characters as "?".
A text file whose name does not end in .txt, .text, .md, .csv or .log is recognised by its
content; in this preview such a file is refused when a character like é happens to
straddle its 512th byte (README.md, Known issues): give it a .txt name to open it.

A Word template (.dotx, or the macro-enabled .dotm) double-clicked in Files, or given as
`axentra-word --template file.dotx`, starts a new untitled document based on it; File > Open
on a template edits the template itself. Templates saved in `~/.local/share/axentra/word/templates/` appear under
File > New > Personal. .doc, .rtf and .odt are not supported yet, and Markdown is shown
as plain text, not formatted.

Saving is safe: Axentra Word writes a temporary file next to the document and then
replaces the original in one step. If the disk fills up or the computer loses power during
a save, the previous version is still there. A write-protected file opens read-only (the
title says "(Read-Only)" and the yellow bar explains) and Save takes you to Save As. Save
As and Export to PDF start in the document's own folder. If you open a document through a
symbolic link, saving updates the file the link points to and the link stays. A document
with more than one hard link is updated in place, after a safety copy of the new version
is on disk, so all its names keep showing the same file; if such a save is cut off, the
next open offers the version that was being saved ("SAVE INTERRUPTED" in the yellow bar),
but only while the file itself is unchanged since. If the file changed afterwards, the
interrupted version opens as a separate document, "*name* (Recovered)"; its Save As
starts in the file's folder with that name, so nothing is replaced unless you choose the
file. When a save fails, the message says why (no permission for the folder, a read-only
disk, a full disk, a folder that was moved or deleted) and names the folder; Save never
re-creates a missing folder. Long file names, up to the system's 255-byte limit, save
normally.

**Logging out.** While a document has unsaved changes, logging out, restarting or shutting
down lists Axentra Word in GNOME's dialog, so you can go back and save. If the session
ends the window anyway (or the display goes away), the window first writes an AutoRecover
copy, and the next start offers it in Document Recovery.

**AutoRecover** keeps a copy of every unsaved document every 10 minutes in
`~/.local/share/axentra/word/autorecover/`, and a last one when the session ends the
window. After a crash, the next start offers to recover them in the **Document Recovery**
pane. Each entry opens in one window only: if you click Open on an entry another window
has already opened, the status bar says it "is already open in another window" (and that
window is asked to come to the front). A recovered text file keeps its encoding and line
ends, and a recovered document's Save As starts in its original file's folder. With
"Keep the last AutoRecovered version if I close without saving" (File > Options > Save)
the last copy is kept for 4 days; File > Info > Manage Document > Recover Unsaved
Documents opens that folder. A copy opened from there is a recovered unsaved document:
Save asks where to keep it. AutoSave for local files is off by default.

## 4. Spelling

Spelling is checked as you type. A misspelled word gets a red wavy underline once you have
finished it: the word you are typing is never underlined until you type a space or
punctuation, or move the caret away. Underlines appear on screen only; they are never
printed or exported.

Right-click an underlined word for:

- up to five **suggestions**, best first; choosing one replaces the word and keeps its
  capitalisation (Teh → The);
- **Ignore All**, which stops flagging that word (in any capitalisation) until Axentra Word
  closes;
- **Add to Dictionary**, which saves the word permanently.

A repeated word ("the the") gets the same underline and the menu offers **Delete Repeated
Word**. Only words separated by spaces, tabs or line breaks count as repeated; "the, the"
does not.

What is not checked, as in Word's default proofing options (File > Options > Proofing):

- words in UPPERCASE (NASA, FTP), whether typed in capitals or formatted as All Caps;
- text marked "Do not check spelling or grammar", hidden text, and text marked as another
  language than the one being checked;
- words that contain numbers (abc123, 3rd) and plain numbers;
- Internet addresses (https://…, www.…), e-mail addresses and file paths (/usr/share,
  ~/Documents, C:\Users, README.md);
- text in scripts written without spaces between words, such as Chinese, Japanese and Thai.

Words with apostrophes are checked whole (don't, O'Brien); typographic and straight
apostrophes are treated alike. Hyphenated words are accepted when the dictionary knows the
compound or each part. Abbreviations with periods (e.g., i.e., U.S., Ph.D., etc.) are
accepted. In English, accented spellings of dictionary words (café, naïve, résumé,
façade) are accepted as well as the plain ones, and so are about 120 computing words and
product names that Word knows and the Linux en_US dictionary does not (cybersecurity,
failover, rollout, VMs, VMware, PowerShell, Kubernetes).

**Dictionaries.** Axentra Word uses the Hunspell dictionaries installed on the computer.
Zorin includes US English (`hunspell-en-us`). For another language install its package,
for example `sudo apt install hunspell-en-gb hunspell-de-de`, or put a `<lang>.aff` and
`<lang>.dic` pair in `~/.local/share/axentra/word/dictionaries/`. Text in a language
without a dictionary is not underlined.

**Custom dictionary.** Added words are stored in `~/.config/axentra/word/custom.dic`, one
word per line, in UTF-8. You can edit the file in a text editor, or copy Word's CUSTOM.DIC
there: it is read as Word wrote it (UTF-16) and kept in that format when words are added. A word added in lower case
(axentra) also accepts Axentra and AXENTRA; a word added with a capital (Zorin) must be
written with it. Other open Axentra Word windows pick up an added word when you switch back
to them.

## 5. Formatting

Formatting works as in Word:

- **Font group** (Home): font, size, grow and shrink, Change Case, Clear All Formatting,
  bold, italic, underline, strikethrough, subscript, superscript, highlight and font
  colour.
- **Paragraph group**: alignment, line and paragraph spacing, indents, bullets, numbering,
  multilevel lists, Show/Hide ¶, borders and shading.
- **Styles**: Normal, No Spacing, Heading 1–3, Title and the other built-in styles in the
  gallery. Right-click a style for **Update to Match Selection**. (The Styles pane and Modify
  Style are not in 0.1.0.)
- **Format Painter**: click to copy formatting once, double-click to keep painting, Esc to
  stop.

Fonts Word uses that are not installed here are shown with a metric-compatible substitute:
Aptos with Intos, Calibri with Carlito, Cambria with Caladea, Times New Roman with
Liberation Serif and Arial with Liberation Sans. The file keeps the original font names, so
the document looks right again when opened in Word.

## 6. Tables, pictures and pages

- **Insert > Table**: drag over the grid or use Insert Table. Tab moves to the next cell
  and adds a row at the end. The Table Design and Layout tabs that appear in a table
  insert and delete rows, columns and tables, merge cells, split the table, and set
  styles, borders, shading, sizes and alignment. Split Cells, Delete Cells, Table
  Properties, Sort and Convert Text to Table are not in 0.1.0.
- **Table styles**: the Table Design gallery has Table Grid, Plain Table 1, Grid Table 1
  Light, Grid Table 4 - Accent 1, Grid Table 5 Dark - Accent 1 and List Table 3 - Accent 2.
  Header Row, First Column and Banded Rows (Table Style Options) change how the style
  formats the table, as in Word; table styles in documents from Word are drawn the same
  way. Saved files carry each style's definition, so other programs show the same
  formatting; documents saved by earlier 0.1.0 builds, which named some styles
  differently, are repaired as they open. Table Layout > View Gridlines shows dashed lines
  where a table has no borders (on screen only).
- **Insert > Pictures**: PNG, JPEG, GIF, BMP and WebP are inserted in line with the text and
  can be resized from the corners.
- **Floating pictures and shapes** in documents from Word (a logo in the header, a coloured
  band behind a heading, arrows and boxes) are drawn where the document places them, in
  front of or behind the text, on screen, in PDF export and in printing. In this preview
  text does not wrap around them, the text inside text boxes is not drawn, picture
  shadows and rotation are not drawn, and they cannot be clicked, moved or resized; they
  are saved back unchanged. Charts, SmartArt and other objects that cannot be drawn yet
  are named in the yellow bar.
- **Long tables** break across pages as in Word: a row that continues on the next page
  keeps its paragraph spacing, no inside border is drawn at the page break, and widow and
  orphan control works inside cells.
- **Layout**: margins, orientation, paper size, column presets, breaks and section breaks.
  Columns above a continuous section break are balanced, as in Word.
- **References**: footnotes and endnotes (typed in place at the page bottom; Shift+F5 goes
  back to the text) and a table of contents built from the headings.
- **Headers and footers**: double-click the top or bottom of a page. Insert > Page Number
  includes "Page X of Y".
- **Find and Replace** (Ctrl+F for the Navigation pane, Ctrl+H for the dialog): a word or
  short phrase you have selected becomes the search text. In the dialog, Ctrl+F, Ctrl+H and
  Ctrl+G switch between the Find, Replace and Go To tabs, and the Alt access keys work
  (Alt+N Find what, Alt+I Replace with, Alt+R Replace, Alt+A Replace All, Alt+F Find Next,
  Alt+M More; under More, Alt+H Match case, Alt+Y Find whole words only, Alt+U Use
  wildcards, Alt+X Match prefix, Alt+T Match suffix, Alt+S Ignore punctuation, Alt+W
  Ignore white-space). The labels are not underlined. Tab goes round the dialog's
  boxes and buttons and never leaves it.
  Replace All with a selection (or with table cells selected) replaces only inside it and
  then asks, as Word does, "Axentra Word has finished searching the selection. N
  replacements were made. Do you want to search the remainder of the document?". Yes (Y)
  replaces in the rest of the document; No (N) leaves it, and the next Replace All asks
  again. `^p` in Replace with starts a new paragraph.
- **Go To** (Ctrl+G or F5): a page, line or section number past the end goes to the last
  one, as in Word.
- **Double-click and type**: double-clicking a word selects it with the space after it,
  as in Word; typing over it keeps that space (typing punctuation such as ", " over it
  joins it to the word before).

## 7. Keyboard shortcuts

Axentra Word uses Word's current shortcuts. The most used:

| Keys | Action |
|---|---|
| Ctrl+N / Ctrl+O / Ctrl+S / F12 | New / Open / Save / Save As |
| Ctrl+P | Print |
| Ctrl+Z / Ctrl+Y | Undo / Redo (or Repeat) |
| Ctrl+X / Ctrl+C / Ctrl+V | Cut / Copy / Paste |
| Ctrl+Shift+V | Paste text only |
| Ctrl+Alt+C / Ctrl+Alt+V | Copy / paste formatting |
| Ctrl+B / Ctrl+I / Ctrl+U | Bold / Italic / Underline |
| Ctrl+Shift+Plus / Ctrl+Shift+Minus | Superscript / Subscript |
| Ctrl+Shift+> / Ctrl+Shift+< | Bigger / smaller font |
| Ctrl+Space / Ctrl+Q | Remove character / paragraph formatting |
| Ctrl+L / E / R / J | Align left / centre / right / justify |
| Ctrl+1 / Ctrl+2 / Ctrl+5 | Single / double / 1.5 line spacing |
| Ctrl+Alt+1 / 2 / 3, Ctrl+Shift+N | Heading 1 / 2 / 3, Normal |
| Ctrl+Enter / Shift+Enter | Page break / line break |
| Ctrl+F / Ctrl+H / Ctrl+G | Find / Replace / Go To |
| Ctrl+K | Hyperlink |
| Ctrl+Shift+8 | Show/Hide ¶ |
| Ctrl+Plus / Ctrl+Minus / Ctrl+0 | Zoom in / out / 100% |
| Shift+F3 | Change case |
| F7 | Go to the next spelling error |
| F5 / Shift+F5 | Go To / go back to the previous edit |
| Alt, then letters | KeyTips for the ribbon (section 2) |
| Alt+Q | The Search box |

Differences on Linux:

- GNOME keeps Ctrl+Alt+F1 to F12 (switches the session), Ctrl+Alt+T (opens a terminal),
  Alt+F7 and Alt+F8 (move and resize the window). Use Ctrl+O or Ctrl+F12 instead of
  Ctrl+Alt+F2, type `(tm)` for ™, and use F7 for spelling.
- Ctrl+NumMinus (the minus key on the number pad) inserts an en dash, and Ctrl+Minus
  zooms out. Ctrl+Alt+NumMinus (em dash) does not work: the Linux keyboard layout turns it
  into a "previous video mode" key that never reaches Axentra Word. Type `word--word` for
  an em dash (AutoFormat), `word - word` for an en dash, or use Insert > Symbol.
- Shift+Insert and Shift+Delete work as Paste and Cut, and Ctrl+Insert as Copy.
- KeyTips are not there yet for the items of an open drop-down menu: use the arrow keys
  and Enter there. Some KeyTip letters for less common commands differ from Word's.
- Tab and Shift+Tab go round an open drop-down menu, File (Backstage) or a dialog and never
  leave it for the title bar. In the Font dialog each list is one Tab stop (the arrow keys
  move inside it) and Enter applies the font the dialog shows. Dialogs underline their
  access keys while Alt is held, and tabbing into a box such as Find what selects its
  text.

## 8. Settings and data

| What | Where |
|---|---|
| Settings | `~/.config/axentra/word/settings.json` |
| Custom dictionary | `~/.config/axentra/word/custom.dic` |
| Recent files, AutoRecover, templates | `~/.local/share/axentra/word/` |
| Extra dictionaries | `~/.local/share/axentra/word/dictionaries/` |
| Cache | `~/.cache/axentra/word/` |

Uninstalling (`sudo apt remove axentra-word`) leaves these folders in place. Delete them to
remove your settings and custom dictionary. Axentra Word sends nothing over the network.

## 9. Troubleshooting

- **No red underlines at all.** Check the status bar language and that its dictionary is
  installed (`ls /usr/share/hunspell`). File > Options > Proofing > "Check spelling as you
  type" must be on.
- **A word I added is still underlined in another window.** That window reloads the custom
  dictionary when it next gets focus; switching to it is enough.
- **Line or page breaks differ from Word.** The document uses a font that is not installed.
  Install the font, or accept the metric-compatible substitute.
- **Printing finds no printer.** Add one in Settings > Printers, or use File > Export to
  create a PDF.
- **Print says "The print system did not answer".** The printing service (CUPS) or the
  print server named in its settings did not reply within 3 seconds; nothing was printed.
  Check that the printer's server is on the network, or export a PDF instead.
- **Logging out says Axentra Word has unsaved work.** A window has unsaved changes. Choose
  Cancel in GNOME's dialog, save or close the document, and log out again; if you log out
  anyway, the document is offered in Document Recovery the next time Axentra Word starts.
- **Save says the folder doesn't exist.** The folder was moved, renamed or deleted while
  the document was open. Use Save As (F12) to choose where to save it.
- **Document Recovery says a document "is already open in another window".** Another
  Axentra Word window opened that entry first; switch to that window. If it says the
  entry "could not be opened yet", another window is opening a recovered document right
  then: try again in a moment.
- **A document opens as "*name* (Recovered)".** A save of that file was cut off and the
  file has changed since. The recovered document is separate: compare it with the file,
  then save it under a new name or choose the file in Save As to replace it.

"Microsoft Word" and "Microsoft 365" are trademarks of Microsoft Corporation. Axentra Word is
not affiliated with or endorsed by Microsoft.
