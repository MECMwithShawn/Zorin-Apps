# Ribbon and command icons

Two kinds of SVG live here; `build.rs` embeds every `*.svg` file and generates
`icon_svg(name)` / `ICON_NAMES`, so adding an icon means dropping a file in.

* **Fluent UI System Icons** (20 px Regular), MIT License, (c) Microsoft Corporation,
  <https://github.com/microsoft/fluentui-system-icons>. Copied unmodified from the
  suite's vendored set in Axentra Outlook (`crates/axentra-ui/icons/`). Licence text:
  `LICENSE-fluentui-system-icons.txt`. These files have one or more
  `<path fill="currentColor">` elements.
* **Axentra Word originals** (MIT, same licence as the app) for Word commands the
  vendored subset does not cover (header, footer, margins, orientation, breaks, table
  editing, footnotes, comments, ...). They are drawn on the same 20-unit grid with
  1-unit round-capped strokes so they sit next to the Fluent glyphs. Each file starts
  with an `Axentra Word original glyph` comment.

Renderer subset (see `src/icons.rs`): `<path>` elements only, with `d`, `fill`,
`stroke`, `stroke-width`, `stroke-linecap`, `stroke-linejoin`, `stroke-dasharray`,
`fill-rule` and `opacity`. Colour values: `currentColor` (painted with the control's
text colour) or the non-standard `accent` (painted with the theme accent). No Microsoft
product logos or Office artwork are used anywhere (suite rule, research/GAPS.md D6).
