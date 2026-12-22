# Axentra Word app icon

Original artwork for Axentra Word, MIT licensed with the project. Since package 0.1.0-4 it
is the "word" entry of the suite's Axentra Glass + Precision renderer, the same product
finish as Axentra Excel and Axentra Notepad: a dark glass tile with a cobalt glass rim, a
page with a folded corner and lines of text in fine outlines, and one solid element, a
pen nib over the page's lower right corner, cut by a dark slit and breather hole. It
contains no letters and nothing from Microsoft's Word or Office artwork.

| File | Use |
|---|---|
| `hicolor/<n>x<n>/apps/axentra-word.png` | 16, 22, 24, 32, 48, 64, 96, 128, 192, 256, 512 px; installed to `/usr/share/icons/hicolor` |
| `legacy/axentra-word.svg`, `legacy/axentra-word-symbolic-small.svg` | The retired outline artwork used up to package 0.1.0-3; kept for reference, not installed |

Accent (renderer, Command card and UI): `#2E64E6` (light), `#7FA3FF` (dark UI accent).

Uses: window icon (`with_icon`) 256 px, Backstage/About logo 128 px, Command card 256 px.

## Regenerating

The source of truth is `word_glyph` / `word_sample` in Axentra Command's
`tools/suite-icons/src/suite.rs` (canonical repo; the can-x20 mirror carries the same file).

    python3 packaging/linux/render_icons.py          # write the PNGs
    python3 packaging/linux/render_icons.py --check  # verify the committed PNGs

The script builds a tiny private program that includes that `suite.rs`, renders each size
at its own resolution (sizes under 32 px use the renderer's simplified micro glyph) and
re-encodes the PNGs losslessly with zlib level 9. The renderer is std-only Rust, so the
output is byte-identical on any machine; `--suite-rs PATH` selects another copy.
