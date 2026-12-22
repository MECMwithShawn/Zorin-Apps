# Axentra Excel

Spreadsheets for the Axentra suite: an Excel-style ribbon, formula bar and grid that open `.xlsx`, `.xlsm`, `.csv` and tab-delimited `.tsv`/`.txt` files and save `.xlsx`, `.csv` and tab-delimited `.tsv`/`.txt` files.

- **Grid**: a canvas grid of 1,048,576 rows by 16,384 columns. It has frozen panes, merged cells, hidden rows and columns, wrapped text, and text that overflows into empty neighbours. Numbers that don't fit show `####`, or fewer decimals for General.
- **Editing**: type to replace or press F2 to edit, and Alt+Enter adds a line. While typing a formula, click or arrow to cells to point at them, F4 cycles `$` references, and function names autocomplete with argument hints. Ctrl+Enter fills the selection.
- **Formulas**: 126 functions, covering math, statistics, conditional aggregates, lookups (VLOOKUP, INDEX/MATCH, XLOOKUP), text, dates, logic and finance. Other features:
  - Cycles show `#CIRC!`.
  - Formulas from a file that use functions or names the engine doesn't calculate keep the value Excel saved.
  - Copying, filling, sorting and inserting or deleting rows and columns adjust references the way Excel does. Renaming or deleting a sheet updates the references that point to it.
- **Formatting**: bold, italic, underline, strikethrough, font and size, text and fill colours, borders, alignment, wrap, merge and number formats (General, number, currency, accounting, percent, scientific, dates, times, text and custom codes). Format Painter copies formatting.
- **Data**: copy, cut and paste through the system clipboard (TSV, so pasting from other spreadsheets works). Paste values or formats, the fill handle with series (1, 2, 3…; Jan, Feb…; Item 1, Item 2…; dates), AutoSum, sort, and find and replace across a sheet or the whole workbook.
- **Sheets**: add, rename, duplicate, delete, and reorder by dragging the tabs.
- **Themes**: View → Theme switches the window and the grid together: Dark, Light, or Use system setting, which follows the desktop's dark or light preference while the app is open. In the dark theme, Light cells keeps white cells like Excel's Switch background.
- **Files**: native GTK Open and Save As dialogs, Recent files, drag and drop, and atomic saves. Workbooks with charts, images, pivot tables, macros or other parts Axentra Excel doesn't keep yet open normally, and Save offers *Save a copy* instead of silently dropping them. `.xlsm` workbooks open without their macros, and Save always goes to Save As, so the original is never overwritten. `.txt` files are read and written as tab-delimited text, like `.tsv`.

## Build and package

```sh
cargo test                                    # engine, files and request tests
cargo build --release --locked
python3 packaging/linux/package.py --output dist
sudo apt install ./dist/axentra-excel_<version>-1_amd64.deb
```

The package installs `/opt/axentra/excel/AxentraExcel`, `/usr/bin/axentra-excel`, the launcher (registered for .xlsx, .xlsm, .csv and .tsv; .txt files open from File → Open or by dropping them on the window) and suite icons. It also installs `/usr/share/axentra/command/apps/excel.json`, which puts the app on Axentra Command's board.

## Develop

```sh
cargo run -- path/to/book.xlsx                # open a window
cargo run -- --serve 8794                     # page + API on http://127.0.0.1:8794 (no dialogs; in-memory clipboard)
AXX_SAMPLES=dir cargo test samples -- --ignored --nocapture     # recalculate real workbooks against Excel's saved values and round-trip them
AXX_LO_DIR=dir cargo test lo_crosscheck -- --ignored            # formulas for a LibreOffice cross-check
```

The Rust side owns the workbook. `src/model.rs` holds the cells, styles and undo, and `src/formula.rs` parses formulas and rewrites references. `src/eval.rs` does the calculation and `src/format.rs` handles number formats, dates and typed input. File formats live in `src/xlsx.rs` and `src/files.rs`, and `src/api.rs` handles the page's requests. The page in `ui/` draws the grid and handles input, and every change goes to `/api`. User data, recent files and WebKit storage live in `~/.local/share/axentra/excel`.

The icon comes from the suite renderer in Axentra Command (`tools/suite-icons/src/suite.rs`, app id `excel`); `src/suite.rs` is a copy of it.

## Not yet

Charts, pictures, pivot tables, conditional formatting, data validation, comments, filters, defined names and dynamic-array spilling aren't supported yet. Printing and the Windows build aren't done either.
