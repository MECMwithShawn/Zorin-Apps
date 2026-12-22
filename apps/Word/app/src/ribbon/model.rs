//! The ribbon as data: tabs → groups → items → controls, each control carrying the
//! [`AppCommand`]s it issues. The renderer, the title-bar Search box and the tests all read
//! this one table (research/word-features.md §7: "build a data-driven ribbon").
//!
//! Contents follow Word's classic desktop ribbon (§1.2) for the P0 commands, plus the few
//! P1 entries Word users expect on the same tabs (Table of Contents, Footnotes, Comments,
//! Track Changes). A host hides what it does not implement via
//! [`crate::host::DocumentHost::supports`].

use aw_model::{Justify, SectionStart, UnderlineStyle};

use crate::command::{
    AppCommand as C, AutoFitKind, BorderChoice, BulletChoice, CaseChange, ChangeScope,
    ColumnPreset, HeaderFooterPreset, MarginPreset, MarkupView, MultilevelChoice, NumberStyle,
    NumberingChoice, Orientation, PageNumberAlign, PageNumberPlacement, PageNumberPosition,
    PaperSize, PasteMode, TableDeleteKind, TableSelectKind, TableStyleOption, TextEffect, TocStyle,
    ViewMode, ZoomCommand,
};

/// Ribbon tabs, including contextual ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabId {
    Home,
    Insert,
    Layout,
    References,
    Review,
    View,
    Help,
    TableDesign,
    TableLayout,
    HeaderFooter,
    PictureFormat,
}

impl TabId {
    /// Parse a CLI name (`home`, `table-design` ...).
    pub fn parse(s: &str) -> Option<Self> {
        Some(
            match s
                .to_ascii_lowercase()
                .replace(['-', '_', ' ', '&'], "")
                .as_str()
            {
                "home" => Self::Home,
                "insert" => Self::Insert,
                "layout" => Self::Layout,
                "references" => Self::References,
                "review" => Self::Review,
                "view" => Self::View,
                "help" => Self::Help,
                "tabledesign" => Self::TableDesign,
                "tablelayout" => Self::TableLayout,
                "headerfooter" => Self::HeaderFooter,
                "pictureformat" => Self::PictureFormat,
                _ => return None,
            },
        )
    }
}

/// Which selection a contextual tab belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextKind {
    Table,
    HeaderFooter,
    Picture,
}

/// A toggle or check state read from the host/view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StateKey {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Subscript,
    Superscript,
    Align(Justify),
    Bullets,
    Numbering,
    Multilevel,
    ShowMarks,
    FormatPainter,
    LineSpacing(f32),
    TrackChanges,
    MarkupView(MarkupView),
    ViewMode(ViewMode),
    Focus,
    Ruler,
    Gridlines,
    NavigationPane,
    Margins(MarginPreset),
    Orientation(Orientation),
    PaperSize(PaperSize),
    Columns(ColumnPreset),
    TableOption(TableStyleOption),
    RepeatHeaderRows,
    TableGridlines,
    DifferentFirstPage,
    DifferentOddEven,
    ShowDocumentText,
    LinkToPrevious,
}

/// Colour picker targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorTarget {
    FontColor,
    Highlight,
    Shading,
    TableShading,
    /// Home > Underline > Underline Color (a submenu picker, no split button).
    UnderlineColor,
}

impl ColorTarget {
    /// A representative command of this picker (consistency test, `supports` checks).
    pub fn sample_command(self) -> C {
        use crate::command::ColorChoice;
        match self {
            Self::FontColor => C::FontColor(ColorChoice::Automatic),
            Self::Highlight => C::Highlight(aw_model::Highlight::Yellow),
            Self::Shading => C::Shading(ColorChoice::NoColor),
            Self::TableShading => C::TableShading(ColorChoice::NoColor),
            Self::UnderlineColor => C::UnderlineColor(ColorChoice::Automatic),
        }
    }
}

/// Spin-box fields (Layout > Paragraph, table and picture sizes, header distances).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpinField {
    IndentLeft,
    IndentRight,
    SpaceBefore,
    SpaceAfter,
    HeaderDistance,
    FooterDistance,
    RowHeight,
    ColumnWidth,
    PictureHeight,
    PictureWidth,
}

impl SpinField {
    /// Whether the value is shown in the user's length unit (else points).
    pub fn is_length(self) -> bool {
        !matches!(self, Self::SpaceBefore | Self::SpaceAfter)
    }

    /// Step in points (0.1" for lengths, 6 pt for spacing).
    pub fn step_points(self) -> f32 {
        if self.is_length() { 7.2 } else { 6.0 }
    }

    /// Allowed range in points.
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::IndentLeft | Self::IndentRight => (-1584.0, 1584.0),
            Self::SpaceBefore | Self::SpaceAfter => (0.0, 1584.0),
            Self::HeaderDistance | Self::FooterDistance => (0.0, 1584.0),
            Self::RowHeight | Self::ColumnWidth => (0.0, 1584.0),
            Self::PictureHeight | Self::PictureWidth => (0.72, 1584.0),
        }
    }

    /// The command that sets the field.
    pub fn command(self, points: f32) -> C {
        match self {
            Self::IndentLeft => C::SetIndentLeft(points),
            Self::IndentRight => C::SetIndentRight(points),
            Self::SpaceBefore => C::SetSpaceBefore(points),
            Self::SpaceAfter => C::SetSpaceAfter(points),
            Self::HeaderDistance => C::SetHeaderDistance(points),
            Self::FooterDistance => C::SetFooterDistance(points),
            Self::RowHeight => C::SetRowHeight(points),
            Self::ColumnWidth => C::SetColumnWidth(points),
            Self::PictureHeight => C::SetPictureHeight(points),
            Self::PictureWidth => C::SetPictureWidth(points),
        }
    }
}

/// Galleries drawn by the renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GalleryKind {
    /// Home > Styles (quick styles from [`crate::host::RibbonState::styles`]).
    Styles,
    /// Table Design > Table Styles.
    TableStyles,
}

/// Table styles offered in the Table Design gallery: `(style id, name, header colour,
/// band colour, border colour)`.
pub const TABLE_STYLES: [(&str, &str, u32, u32, u32); 6] = [
    ("TableGrid", "Table Grid", 0xFFFFFF, 0xFFFFFF, 0x000000),
    ("PlainTable1", "Plain Table 1", 0xFFFFFF, 0xF2F2F2, 0xBFBFBF),
    (
        "GridTable1Light",
        "Grid Table 1 Light",
        0xFFFFFF,
        0xFFFFFF,
        0x999999,
    ),
    (
        "GridTable4-Accent1",
        "Grid Table 4 - Accent 1",
        0x156082,
        0xC1E4F5,
        0x45B0E1,
    ),
    (
        "GridTable5Dark-Accent1",
        "Grid Table 5 Dark - Accent 1",
        0x156082,
        0x83CAEB,
        0xFFFFFF,
    ),
    (
        "ListTable3-Accent2",
        "List Table 3 - Accent 2",
        0xE97132,
        0xFFFFFF,
        0xE97132,
    ),
];

/// A drop-down menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
}

impl Menu {
    /// A menu from items.
    pub fn new(items: Vec<MenuItem>) -> Self {
        Self { items }
    }
}

/// One entry of a drop-down.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    /// A command row.
    Command {
        label: &'static str,
        icon: Option<&'static str>,
        command: C,
        check: Option<StateKey>,
    },
    /// A row whose label depends on a state ("Add/Remove Space Before Paragraph").
    Toggle {
        on_label: &'static str,
        off_label: &'static str,
        command: C,
        state: ToggleLabelState,
    },
    /// Rich gallery row: icon, title and a detail line (Margins, Size, Orientation).
    Rich {
        label: &'static str,
        detail: String,
        icon: Option<&'static str>,
        command: C,
        check: Option<StateKey>,
    },
    /// Section heading ("Bullet Library").
    Header(&'static str),
    Separator,
    /// A nested menu ("Change List Level ▸").
    Submenu {
        label: &'static str,
        icon: Option<&'static str>,
        menu: Menu,
    },
    /// A row of icon buttons ("Paste Options:").
    IconRow(Vec<(&'static str, &'static str, C)>),
    /// Library tiles showing glyphs (bullets) or three-line samples (numbering).
    Tiles(Vec<Tile>),
    /// The Insert > Symbol recent grid (filled from settings by the renderer).
    SymbolGrid,
    /// A colour picker inside a menu: Automatic, the theme grid, Standard Colors and
    /// More Colors... (Underline > Underline Color ▸).
    ColorPicker(ColorTarget),
}

/// Which state flips a [`MenuItem::Toggle`] label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToggleLabelState {
    SpaceBefore,
    SpaceAfter,
}

/// A library tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub label: &'static str,
    /// Lines drawn in the tile (one glyph, or three list labels).
    pub lines: Vec<String>,
    pub command: C,
}

/// Control behaviour.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlKind {
    /// A push button.
    Button(C),
    /// A toggle button (Bold) or option (Align Left).
    Toggle(C, StateKey),
    /// Button plus ▾: the main part runs `command`, the arrow opens `menu`.
    Split {
        command: C,
        menu: Menu,
        state: Option<StateKey>,
    },
    /// A button that only opens a menu.
    Dropdown(Menu),
    /// Colour split button with a swatch bar (Font Color, Highlight, Shading).
    ColorSplit(ColorTarget),
    /// Borders split button; the face applies the last border used.
    BorderSplit { table: bool },
    /// Font name combo box.
    FontName,
    /// Font size combo box.
    FontSize,
    /// Check box with a label (View > Ruler).
    Check(C, StateKey),
    /// Spin box with label.
    Spin(SpinField),
    /// Static caption inside a group (Layout > Paragraph "Indent").
    Label,
    /// Insert > Table: grid picker plus menu.
    TableGrid(Menu),
    /// Table Layout > Alignment 3×3 grid.
    CellAlignGrid,
    /// Review > Display for Review combo.
    MarkupCombo,
}

/// One ribbon control.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// Unique id, `tab.group.name`.
    pub id: &'static str,
    /// Label (also the accessible name and tooltip title).
    pub label: &'static str,
    pub icon: Option<&'static str>,
    /// One-line ScreenTip description.
    pub tip: &'static str,
    pub kind: ControlKind,
    /// Small controls in `Rows` hide their label (icon-only), as Word does.
    pub show_label: bool,
}

impl Control {
    /// Every command this control can issue (for the consistency test and Search).
    pub fn commands(&self) -> Vec<C> {
        let mut out = Vec::new();
        match &self.kind {
            ControlKind::Button(c) | ControlKind::Toggle(c, _) | ControlKind::Check(c, _) => {
                out.push(c.clone())
            }
            ControlKind::Split { command, menu, .. } => {
                out.push(command.clone());
                collect_menu(menu, &mut out);
            }
            ControlKind::Dropdown(menu) | ControlKind::TableGrid(menu) => {
                collect_menu(menu, &mut out)
            }
            ControlKind::ColorSplit(target) => out.push(target.sample_command()),
            ControlKind::BorderSplit { table } => {
                for (b, _) in BorderChoice::MENU {
                    out.push(if *table {
                        C::TableBorders(b)
                    } else {
                        C::Borders(b)
                    });
                }
                out.push(C::BordersAndShading);
            }
            ControlKind::FontName => out.push(C::SetFont(String::new())),
            ControlKind::FontSize => out.push(C::SetFontSize(12.0)),
            ControlKind::Spin(field) => out.push(field.command(0.0)),
            ControlKind::Label => {}
            ControlKind::CellAlignGrid => out.push(C::CellAlignment {
                vertical: crate::command::CellVertical::Top,
                horizontal: Justify::Left,
            }),
            ControlKind::MarkupCombo => out.extend(MarkupView::ALL.map(C::DisplayForReview)),
        }
        if let ControlKind::TableGrid(_) = self.kind {
            out.push(C::InsertTable { rows: 1, cols: 1 });
        }
        out
    }

    /// Whether the icon's accent layer is drawn in the danger colour (Word's red ✕ on
    /// Close Header and Footer).
    pub fn danger_icon(&self) -> bool {
        self.id == "hf.close.close"
    }

    /// The command Search runs for this control, when there is a single obvious one.
    pub fn primary_command(&self) -> Option<C> {
        match &self.kind {
            ControlKind::Button(c) | ControlKind::Toggle(c, _) | ControlKind::Check(c, _) => {
                Some(c.clone())
            }
            ControlKind::Split { command, .. } => Some(command.clone()),
            _ => None,
        }
    }
}

fn collect_menu(menu: &Menu, out: &mut Vec<C>) {
    for item in &menu.items {
        match item {
            MenuItem::Command { command, .. }
            | MenuItem::Rich { command, .. }
            | MenuItem::Toggle { command, .. } => out.push(command.clone()),
            MenuItem::Submenu { menu, .. } => collect_menu(menu, out),
            MenuItem::IconRow(row) => out.extend(row.iter().map(|(_, _, c)| c.clone())),
            MenuItem::Tiles(tiles) => out.extend(tiles.iter().map(|t| t.command.clone())),
            MenuItem::SymbolGrid => out.push(C::InsertSymbol('€')),
            MenuItem::ColorPicker(target) => out.push(target.sample_command()),
            MenuItem::Header(_) | MenuItem::Separator => {}
        }
    }
}

/// How controls are arranged inside a group.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A large button (32 px icon over the label), full height.
    Large(Control),
    /// Up to three small controls stacked vertically, labels shown.
    Stack(Vec<Control>),
    /// Two or three rows of compact controls (combos, icon-only toggles).
    Rows(Vec<Vec<Control>>),
    /// A gallery.
    Gallery(GalleryKind),
}

impl Item {
    /// The controls in this item.
    pub fn controls(&self) -> Vec<&Control> {
        match self {
            Item::Large(c) => vec![c],
            Item::Stack(cs) => cs.iter().collect(),
            Item::Rows(rows) => rows.iter().flatten().collect(),
            Item::Gallery(_) => Vec::new(),
        }
    }
}

/// A ribbon group (captioned block).
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: &'static str,
    pub label: &'static str,
    /// Icon for the collapsed group button.
    pub icon: &'static str,
    /// Dialog launcher (↘) command and its tooltip.
    pub launcher: Option<(C, &'static str)>,
    pub items: Vec<Item>,
}

/// A ribbon tab.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: TabId,
    pub label: &'static str,
    /// Alt key tip letter.
    pub key_tip: &'static str,
    pub context: Option<ContextKind>,
    pub groups: Vec<Group>,
}

/// A Search box hit.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub label: String,
    /// "Home > Font".
    pub location: String,
    pub icon: Option<&'static str>,
    pub command: C,
    /// A colour button (Font Color, Text Highlight Color, Shading): running the hit
    /// applies the colour the button shows, the last one used, so `command` is only a
    /// sample of the kind of command it runs.
    pub color: Option<ColorTarget>,
}

/// The whole ribbon.
#[derive(Clone, Debug, PartialEq)]
pub struct RibbonModel {
    pub tabs: Vec<Tab>,
}

// ---------------------------------------------------------------------------------------
// Builders
// ---------------------------------------------------------------------------------------

fn button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    tip: &'static str,
    command: C,
) -> Control {
    Control {
        id,
        label,
        icon: Some(icon),
        tip,
        kind: ControlKind::Button(command),
        show_label: true,
    }
}

fn toggle(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    tip: &'static str,
    command: C,
    state: StateKey,
) -> Control {
    Control {
        id,
        label,
        icon: Some(icon),
        tip,
        kind: ControlKind::Toggle(command, state),
        show_label: true,
    }
}

fn split(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    tip: &'static str,
    command: C,
    menu: Vec<MenuItem>,
) -> Control {
    Control {
        id,
        label,
        icon: Some(icon),
        tip,
        kind: ControlKind::Split {
            command,
            menu: Menu::new(menu),
            state: None,
        },
        show_label: true,
    }
}

fn dropdown(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    tip: &'static str,
    menu: Vec<MenuItem>,
) -> Control {
    Control {
        id,
        label,
        icon: Some(icon),
        tip,
        kind: ControlKind::Dropdown(Menu::new(menu)),
        show_label: true,
    }
}

fn check(
    id: &'static str,
    label: &'static str,
    tip: &'static str,
    command: C,
    state: StateKey,
) -> Control {
    Control {
        id,
        label,
        icon: None,
        tip,
        kind: ControlKind::Check(command, state),
        show_label: true,
    }
}

fn spin(
    id: &'static str,
    label: &'static str,
    icon: Option<&'static str>,
    tip: &'static str,
    field: SpinField,
) -> Control {
    Control {
        id,
        label,
        icon,
        tip,
        kind: ControlKind::Spin(field),
        show_label: true,
    }
}

fn caption(id: &'static str, label: &'static str) -> Control {
    Control {
        id,
        label,
        icon: None,
        tip: "",
        kind: ControlKind::Label,
        show_label: true,
    }
}

fn icon_only(mut c: Control) -> Control {
    c.show_label = false;
    c
}

fn item(label: &'static str, command: C) -> MenuItem {
    MenuItem::Command {
        label,
        icon: None,
        command,
        check: None,
    }
}

fn item_icon(label: &'static str, icon: &'static str, command: C) -> MenuItem {
    MenuItem::Command {
        label,
        icon: Some(icon),
        command,
        check: None,
    }
}

fn item_check(label: &'static str, command: C, state: StateKey) -> MenuItem {
    MenuItem::Command {
        label,
        icon: None,
        command,
        check: Some(state),
    }
}

fn list_levels() -> MenuItem {
    const LEVELS: [&str; 9] = [
        "Level 1", "Level 2", "Level 3", "Level 4", "Level 5", "Level 6", "Level 7", "Level 8",
        "Level 9",
    ];
    MenuItem::Submenu {
        label: "Change List Level",
        icon: Some("text_indent_increase_ltr"),
        menu: Menu::new(
            LEVELS
                .iter()
                .enumerate()
                .map(|(i, l)| item(l, C::ChangeListLevel(i as u8)))
                .collect(),
        ),
    }
}

fn group(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    launcher: Option<(C, &'static str)>,
    items: Vec<Item>,
) -> Group {
    Group {
        id,
        label,
        icon,
        launcher,
        items,
    }
}

fn fmt_in(v: f32) -> String {
    let mut s = format!("{v:.2}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    format!("{s}\"")
}

fn margin_items() -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = MarginPreset::ALL
        .iter()
        .map(|&m| {
            let (t, b, l, r) = m.inches();
            let (ln, rn) = if m.mirrored() {
                ("Inside", "Outside")
            } else {
                ("Left", "Right")
            };
            MenuItem::Rich {
                label: m.label(),
                detail: format!(
                    "Top: {}  Bottom: {}\n{ln}: {}  {rn}: {}",
                    fmt_in(t),
                    fmt_in(b),
                    fmt_in(l),
                    fmt_in(r)
                ),
                icon: Some("document_margins"),
                command: C::Margins(m),
                check: Some(StateKey::Margins(m)),
            }
        })
        .collect();
    items.push(MenuItem::Separator);
    items.push(item("Custom Margins...", C::CustomMargins));
    items
}

fn size_items() -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = PaperSize::ALL
        .iter()
        .map(|&p| MenuItem::Rich {
            label: p.label(),
            detail: p.dimensions_label(),
            icon: Some("page_size"),
            command: C::PageSize(p),
            check: Some(StateKey::PaperSize(p)),
        })
        .collect();
    items.push(MenuItem::Separator);
    items.push(item("More Paper Sizes...", C::MorePaperSizes));
    items
}

fn page_number_menu() -> Vec<MenuItem> {
    let placements = |position: PageNumberPosition| {
        let mut items = Vec::new();
        for (align, label) in [
            (PageNumberAlign::Left, "Plain Number 1"),
            (PageNumberAlign::Center, "Plain Number 2"),
            (PageNumberAlign::Right, "Plain Number 3"),
        ] {
            items.push(item(
                label,
                C::InsertPageNumber(PageNumberPlacement {
                    position,
                    align,
                    page_x_of_y: false,
                }),
            ));
        }
        items.push(MenuItem::Header("Page X of Y"));
        for (align, label) in [
            (PageNumberAlign::Left, "Bold Numbers 1"),
            (PageNumberAlign::Center, "Bold Numbers 2"),
            (PageNumberAlign::Right, "Bold Numbers 3"),
        ] {
            items.push(item(
                label,
                C::InsertPageNumber(PageNumberPlacement {
                    position,
                    align,
                    page_x_of_y: true,
                }),
            ));
        }
        Menu::new(items)
    };
    vec![
        MenuItem::Submenu {
            label: "Top of Page",
            icon: Some("document_header"),
            menu: placements(PageNumberPosition::TopOfPage),
        },
        MenuItem::Submenu {
            label: "Bottom of Page",
            icon: Some("document_footer"),
            menu: placements(PageNumberPosition::BottomOfPage),
        },
        MenuItem::Submenu {
            label: "Current Position",
            icon: Some("document_page_number"),
            menu: placements(PageNumberPosition::CurrentPosition),
        },
        MenuItem::Separator,
        item("Format Page Numbers...", C::FormatPageNumbers),
        item_icon("Remove Page Numbers", "dismiss", C::RemovePageNumbers),
    ]
}

fn header_menu(footer: bool) -> Vec<MenuItem> {
    let (insert, edit, remove): (fn(HeaderFooterPreset) -> C, C, C) = if footer {
        (C::InsertFooter, C::EditFooter, C::RemoveFooter)
    } else {
        (C::InsertHeader, C::EditHeader, C::RemoveHeader)
    };
    vec![
        MenuItem::Header("Built-in"),
        item_icon(
            "Blank",
            if footer {
                "document_footer"
            } else {
                "document_header"
            },
            insert(HeaderFooterPreset::Blank),
        ),
        item_icon(
            "Blank (Three Columns)",
            "text_columns",
            insert(HeaderFooterPreset::BlankThreeColumns),
        ),
        MenuItem::Separator,
        item_icon(
            if footer { "Edit Footer" } else { "Edit Header" },
            "edit",
            edit,
        ),
        item_icon(
            if footer {
                "Remove Footer"
            } else {
                "Remove Header"
            },
            "dismiss",
            remove,
        ),
    ]
}

fn underline_menu() -> Vec<MenuItem> {
    vec![
        item("Underline", C::SetUnderline(UnderlineStyle::Single)),
        item("Double Underline", C::SetUnderline(UnderlineStyle::Double)),
        item("Thick Underline", C::SetUnderline(UnderlineStyle::Thick)),
        item("Dotted Underline", C::SetUnderline(UnderlineStyle::Dotted)),
        item("Dashed Underline", C::SetUnderline(UnderlineStyle::Dash)),
        item(
            "Dot-dash Underline",
            C::SetUnderline(UnderlineStyle::DotDash),
        ),
        item(
            "Dot-dot-dash Underline",
            C::SetUnderline(UnderlineStyle::DotDotDash),
        ),
        item("Wave Underline", C::SetUnderline(UnderlineStyle::Wave)),
        MenuItem::Separator,
        item("More Underlines...", C::FontDialog),
        MenuItem::Submenu {
            label: "Underline Color",
            icon: None,
            menu: Menu::new(vec![MenuItem::ColorPicker(ColorTarget::UnderlineColor)]),
        },
    ]
}

fn bullet_menu() -> Vec<MenuItem> {
    let glyph = |label: &'static str, g: char| Tile {
        label,
        lines: vec![g.to_string()],
        command: C::Bullets(BulletChoice::Glyph(g)),
    };
    vec![
        MenuItem::Header("Bullet Library"),
        MenuItem::Tiles(vec![
            Tile {
                label: "None",
                lines: vec!["None".into()],
                command: C::Bullets(BulletChoice::None),
            },
            glyph("Filled Round Bullet", '\u{2022}'),
            glyph("Hollow Round Bullet", '\u{25CB}'),
            glyph("Filled Square Bullet", '\u{25AA}'),
            glyph("Four Diamonds Bullet", '\u{2756}'),
            glyph("Arrow Bullet", '\u{27A2}'),
            glyph("Check Mark Bullet", '\u{2713}'),
        ]),
        MenuItem::Separator,
        list_levels(),
        item("Define New Bullet...", C::DefineList),
    ]
}

fn numbering_menu() -> Vec<MenuItem> {
    let mut tiles = vec![Tile {
        label: "None",
        lines: vec!["None".into()],
        command: C::Numbering(NumberingChoice::None),
    }];
    for style in NumberStyle::LIBRARY {
        tiles.push(Tile {
            label: style.sample()[0],
            lines: style.sample().iter().map(|s| (*s).to_owned()).collect(),
            command: C::Numbering(NumberingChoice::Style(style)),
        });
    }
    vec![
        MenuItem::Header("Numbering Library"),
        MenuItem::Tiles(tiles),
        MenuItem::Separator,
        list_levels(),
        item("Define New Number Format...", C::DefineList),
        item("Set Numbering Value...", C::SetNumberingValue),
    ]
}

fn multilevel_menu() -> Vec<MenuItem> {
    let tile = |label: &'static str, lines: [&str; 3], choice: MultilevelChoice| Tile {
        label,
        lines: lines.iter().map(|s| (*s).to_owned()).collect(),
        command: C::Multilevel(choice),
    };
    vec![
        MenuItem::Header("List Library"),
        MenuItem::Tiles(vec![
            tile("None", ["None", "", ""], MultilevelChoice::None),
            tile(
                "1. a. i.",
                ["1.", "  a.", "    i."],
                MultilevelChoice::NumberLetterRoman,
            ),
            tile(
                "1) a) i)",
                ["1)", "  a)", "    i)"],
                MultilevelChoice::ParenNumberLetterRoman,
            ),
            tile(
                "1 1.1 1.1.1",
                ["1", "  1.1", "    1.1.1"],
                MultilevelChoice::Legal,
            ),
            tile(
                "Bullets",
                ["\u{2022}", "  o", "    \u{25AA}"],
                MultilevelChoice::Bullets,
            ),
            tile(
                "Article I.",
                ["Article I.", "Section 1.01", "(a)"],
                MultilevelChoice::Articles,
            ),
            tile(
                "Headings",
                ["1 Heading 1", "1.1 Heading 2", "1.1.1 Heading 3"],
                MultilevelChoice::Headings,
            ),
        ]),
        MenuItem::Separator,
        list_levels(),
        item("Define New Multilevel List...", C::DefineList),
    ]
}

fn line_spacing_menu() -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = [
        (1.0, "1.0"),
        (1.15, "1.15"),
        (1.5, "1.5"),
        (2.0, "2.0"),
        (2.5, "2.5"),
        (3.0, "3.0"),
    ]
    .iter()
    .map(|&(m, label)| item_check(label, C::LineSpacing(m), StateKey::LineSpacing(m)))
    .collect();
    items.push(MenuItem::Separator);
    items.push(item("Line Spacing Options...", C::LineSpacingOptions));
    items.push(MenuItem::Toggle {
        on_label: "Remove Space Before Paragraph",
        off_label: "Add Space Before Paragraph",
        command: C::ToggleSpaceBefore,
        state: ToggleLabelState::SpaceBefore,
    });
    items.push(MenuItem::Toggle {
        on_label: "Remove Space After Paragraph",
        off_label: "Add Space After Paragraph",
        command: C::ToggleSpaceAfter,
        state: ToggleLabelState::SpaceAfter,
    });
    items
}

impl RibbonModel {
    /// Word's ribbon.
    pub fn word() -> Self {
        Self {
            tabs: vec![
                home_tab(),
                insert_tab(),
                layout_tab(),
                references_tab(),
                review_tab(),
                view_tab(),
                help_tab(),
                table_design_tab(),
                table_layout_tab(),
                header_footer_tab(),
                picture_format_tab(),
            ],
        }
    }

    /// A tab by id.
    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    /// Every control on every tab, with its tab and group.
    pub fn controls(&self) -> impl Iterator<Item = (&Tab, &Group, &Control)> {
        self.tabs.iter().flat_map(|t| {
            t.groups.iter().flat_map(move |g| {
                g.items
                    .iter()
                    .flat_map(move |i| i.controls().into_iter().map(move |c| (t, g, c)))
            })
        })
    }

    /// Command search for the title-bar Search box: controls and menu entries whose label
    /// contains every word of `query` (case-insensitive); word-prefix matches rank first.
    /// Contextual tabs are left out (see [`Self::search_in`]).
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        self.search_in(query, limit, &|_| false)
    }

    /// [`Self::search`] that also looks in the contextual tabs `active` says are showing
    /// (Word's Search finds Table Layout > View Gridlines while the caret is in a table).
    pub fn search_in(
        &self,
        query: &str,
        limit: usize,
        active: &dyn Fn(ContextKind) -> bool,
    ) -> Vec<SearchHit> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u32, SearchHit)> = Vec::new();
        let mut push = |entry: SearchEntry| {
            let lower = entry.label.to_lowercase();
            let score = if words.iter().all(|w| lower.contains(w.as_str())) {
                if lower.starts_with(words[0].as_str()) {
                    0
                } else if lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|part| part.starts_with(words[0].as_str()))
                {
                    1
                } else {
                    2
                }
            } else if entry.menu.is_some_and(|menu| {
                let in_menu = format!("{} {lower}", menu.to_lowercase());
                words.iter().all(|w| in_menu.contains(w.as_str()))
            }) {
                // A query that names the drop-down ("margins") finds what is in it
                // (Normal, Narrow, Wide ...), after the entries named so themselves.
                3
            } else {
                return;
            };
            let label = entry.label.trim_end_matches("...");
            if hits
                .iter()
                .any(|(_, h)| h.command == entry.command && h.label == label)
            {
                return;
            }
            hits.push((
                score,
                SearchHit {
                    label: label.to_owned(),
                    location: entry.location,
                    icon: entry.icon,
                    command: entry.command,
                    color: entry.color,
                },
            ));
        };
        for (tab, group, control) in self.controls() {
            if tab.context.is_some_and(|c| !active(c)) {
                continue;
            }
            // The table's Layout tab is named as Word's Search names it, apart from the
            // page Layout tab.
            let tab_label = match tab.id {
                TabId::TableLayout => "Table Layout",
                _ => tab.label,
            };
            let location = format!("{tab_label} > {}", group.label);
            if let Some(command) = control.primary_command() {
                push(SearchEntry::new(
                    control.label,
                    location.clone(),
                    control.icon,
                    command,
                ));
            }
            if let ControlKind::ColorSplit(target) = control.kind {
                // Font Color, Text Highlight Color, Shading: the button applies the
                // colour it shows.
                push(SearchEntry {
                    color: Some(target),
                    ..SearchEntry::new(
                        control.label,
                        location.clone(),
                        control.icon,
                        target.sample_command(),
                    )
                });
            }
            let menu = match &control.kind {
                ControlKind::Split { menu, .. }
                | ControlKind::Dropdown(menu)
                | ControlKind::TableGrid(menu) => Some(menu),
                _ => None,
            };
            if let Some(menu) = menu {
                let place = MenuPlace {
                    location: format!("{location} > {}", control.label),
                    control: control.label,
                    icon: control.icon,
                };
                search_menu(menu, &place, &mut push);
            }
            if let ControlKind::BorderSplit { table } = control.kind {
                // The Borders drop-down is drawn by the renderer, not kept as a menu.
                let location = format!("{location} > {}", control.label);
                let icon = control.icon;
                if !table {
                    for (b, label) in BorderChoice::MENU {
                        push(SearchEntry::new(
                            label,
                            location.clone(),
                            icon,
                            C::Borders(b),
                        ));
                    }
                }
                push(SearchEntry::new(
                    "View Gridlines",
                    location.clone(),
                    Some("gridlines"),
                    C::ToggleTableGridlines,
                ));
                push(SearchEntry::new(
                    "Borders and Shading...",
                    location,
                    icon,
                    C::BordersAndShading,
                ));
            }
        }
        hits.sort_by_key(|(score, _)| *score);
        hits.into_iter().take(limit).map(|(_, h)| h).collect()
    }
}

/// One thing the Search box can find.
struct SearchEntry<'a> {
    label: &'a str,
    location: String,
    icon: Option<&'static str>,
    command: C,
    /// The drop-down it is in ("Margins"): a query naming it finds the entry too.
    menu: Option<&'a str>,
    color: Option<ColorTarget>,
}

impl<'a> SearchEntry<'a> {
    fn new(label: &'a str, location: String, icon: Option<&'static str>, command: C) -> Self {
        Self {
            label,
            location,
            icon,
            command,
            menu: None,
            color: None,
        }
    }
}

/// Where a drop-down's entries are: "Layout > Page Setup > Margins", the control's
/// label, and its icon, which entries without one of their own are shown with.
struct MenuPlace<'a> {
    location: String,
    control: &'a str,
    icon: Option<&'static str>,
}

fn search_menu<'a>(menu: &'a Menu, place: &MenuPlace<'a>, push: &mut impl FnMut(SearchEntry<'a>)) {
    let entry = |label: &'a str, icon: Option<&'static str>, command: &C| SearchEntry {
        menu: Some(place.control),
        ..SearchEntry::new(
            label,
            place.location.clone(),
            icon.or(place.icon),
            command.clone(),
        )
    };
    for item in &menu.items {
        match item {
            MenuItem::Command {
                label,
                icon,
                command,
                ..
            }
            | MenuItem::Rich {
                label,
                icon,
                command,
                ..
            } => push(entry(label, *icon, command)),
            MenuItem::Toggle {
                off_label, command, ..
            } => push(entry(off_label, None, command)),
            MenuItem::Submenu { label, menu, .. } => search_menu(
                menu,
                &MenuPlace {
                    location: format!("{} > {label}", place.location),
                    control: label,
                    icon: place.icon,
                },
                push,
            ),
            MenuItem::IconRow(row) => {
                for (label, icon, command) in row {
                    push(entry(label, Some(icon), command));
                }
            }
            MenuItem::Tiles(_)
            | MenuItem::SymbolGrid
            | MenuItem::ColorPicker(_)
            | MenuItem::Header(_)
            | MenuItem::Separator => {}
        }
    }
}

// ---------------------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------------------

fn home_tab() -> Tab {
    let paste_options = MenuItem::IconRow(vec![
        (
            "Keep Source Formatting (K)",
            "clipboard_paste",
            C::Paste {
                mode: PasteMode::KeepSource,
                text: None,
            },
        ),
        (
            "Merge Formatting (M)",
            "paint_brush",
            C::Paste {
                mode: PasteMode::MergeFormatting,
                text: None,
            },
        ),
        (
            "Picture (U)",
            "image",
            C::Paste {
                mode: PasteMode::Picture,
                text: None,
            },
        ),
        (
            "Keep Text Only (T)",
            "text_font",
            C::Paste {
                mode: PasteMode::TextOnly,
                text: None,
            },
        ),
    ]);
    let paste = split(
        "home.clipboard.paste",
        "Paste",
        "clipboard_paste",
        "Add content on the Clipboard to your document.",
        C::Paste {
            mode: PasteMode::KeepSource,
            text: None,
        },
        vec![
            MenuItem::Header("Paste Options:"),
            paste_options,
            MenuItem::Separator,
            item("Paste Special...", C::PasteSpecial),
        ],
    );
    let undo = split(
        "home.undo.undo",
        "Undo",
        "arrow_undo",
        "Undo your last action.",
        C::Undo,
        vec![item("Undo", C::Undo)],
    );
    Tab {
        id: TabId::Home,
        label: "Home",
        key_tip: "H",
        context: None,
        groups: vec![
            group(
                "home.undo",
                "Undo",
                "arrow_undo",
                None,
                vec![Item::Stack(vec![
                    icon_only(undo),
                    icon_only(button(
                        "home.undo.redo",
                        "Redo",
                        "arrow_redo",
                        "Redo your last action.",
                        C::Redo,
                    )),
                ])],
            ),
            group(
                "home.clipboard",
                "Clipboard",
                "clipboard_paste",
                Some((C::ClipboardPane, "Show the Clipboard task pane.")),
                vec![
                    Item::Large(paste),
                    Item::Stack(vec![
                        button(
                            "home.clipboard.cut",
                            "Cut",
                            "cut",
                            "Remove the selection and put it on the Clipboard.",
                            C::Cut,
                        ),
                        button(
                            "home.clipboard.copy",
                            "Copy",
                            "copy",
                            "Put a copy of the selection on the Clipboard.",
                            C::Copy,
                        ),
                        toggle(
                            "home.clipboard.painter",
                            "Format Painter",
                            "paint_brush",
                            "Copy formatting from one place and apply it to another. Double-click to apply it in several places.",
                            C::FormatPainter { sticky: false },
                            StateKey::FormatPainter,
                        ),
                    ]),
                ],
            ),
            group(
                "home.font",
                "Font",
                "text_font",
                Some((C::FontDialog, "Customize your text with more font options.")),
                vec![Item::Rows(vec![
                    vec![
                        Control {
                            id: "home.font.name",
                            label: "Font",
                            icon: None,
                            tip: "Pick a new font for your text.",
                            kind: ControlKind::FontName,
                            show_label: false,
                        },
                        Control {
                            id: "home.font.size",
                            label: "Font Size",
                            icon: None,
                            tip: "Change the size of your text.",
                            kind: ControlKind::FontSize,
                            show_label: false,
                        },
                        icon_only(button(
                            "home.font.grow",
                            "Increase Font Size",
                            "font_increase",
                            "Make your text a bit bigger.",
                            C::GrowFont,
                        )),
                        icon_only(button(
                            "home.font.shrink",
                            "Decrease Font Size",
                            "font_decrease",
                            "Make your text a bit smaller.",
                            C::ShrinkFont,
                        )),
                        icon_only(dropdown(
                            "home.font.case",
                            "Change Case",
                            "text_case_title",
                            "Change the text to uppercase, lowercase, or other common capitalizations.",
                            vec![
                                item("Sentence case.", C::ChangeCase(CaseChange::Sentence)),
                                item("lowercase", C::ChangeCase(CaseChange::Lower)),
                                item("UPPERCASE", C::ChangeCase(CaseChange::Upper)),
                                item(
                                    "Capitalize Each Word",
                                    C::ChangeCase(CaseChange::CapitalizeEachWord),
                                ),
                                item("tOGGLE cASE", C::ChangeCase(CaseChange::Toggle)),
                            ],
                        )),
                        icon_only(button(
                            "home.font.clear",
                            "Clear All Formatting",
                            "text_clear_formatting",
                            "Remove all formatting from the selection, leaving only the normal, unformatted text.",
                            C::ClearFormatting,
                        )),
                    ],
                    vec![
                        icon_only(toggle(
                            "home.font.bold",
                            "Bold",
                            "text_bold",
                            "Make your text bold.",
                            C::Bold,
                            StateKey::Bold,
                        )),
                        icon_only(toggle(
                            "home.font.italic",
                            "Italic",
                            "text_italic",
                            "Italicize your text.",
                            C::Italic,
                            StateKey::Italic,
                        )),
                        icon_only(Control {
                            id: "home.font.underline",
                            label: "Underline",
                            icon: Some("text_underline"),
                            tip: "Underline your text.",
                            kind: ControlKind::Split {
                                command: C::Underline,
                                menu: Menu::new(underline_menu()),
                                state: Some(StateKey::Underline),
                            },
                            show_label: false,
                        }),
                        icon_only(toggle(
                            "home.font.strike",
                            "Strikethrough",
                            "text_strikethrough",
                            "Cross something out by drawing a line through it.",
                            C::Strikethrough,
                            StateKey::Strikethrough,
                        )),
                        icon_only(toggle(
                            "home.font.subscript",
                            "Subscript",
                            "text_subscript",
                            "Type very small letters just below the line of text.",
                            C::Subscript,
                            StateKey::Subscript,
                        )),
                        icon_only(toggle(
                            "home.font.superscript",
                            "Superscript",
                            "text_superscript",
                            "Type very small letters just above the line of text.",
                            C::Superscript,
                            StateKey::Superscript,
                        )),
                        icon_only(dropdown(
                            "home.font.effects",
                            "Text Effects and Typography",
                            "text_effects",
                            "Add some flair to your text by changing the fill, outline, or adding an effect.",
                            vec![
                                item("Outline", C::TextEffect(TextEffect::Outline)),
                                item("Shadow", C::TextEffect(TextEffect::Shadow)),
                                item("Reflection", C::TextEffect(TextEffect::Reflection)),
                                item("Glow", C::TextEffect(TextEffect::Glow)),
                            ],
                        )),
                        Control {
                            id: "home.font.highlight",
                            label: "Text Highlight Color",
                            icon: Some("highlight"),
                            tip: "Make text stand out by highlighting it in a bright color.",
                            kind: ControlKind::ColorSplit(ColorTarget::Highlight),
                            show_label: false,
                        },
                        Control {
                            id: "home.font.color",
                            label: "Font Color",
                            icon: Some("text_color"),
                            tip: "Change the color of your text.",
                            kind: ControlKind::ColorSplit(ColorTarget::FontColor),
                            show_label: false,
                        },
                    ],
                ])],
            ),
            group(
                "home.paragraph",
                "Paragraph",
                "text_paragraph",
                Some((
                    C::ParagraphDialog,
                    "Fine-tune the layout of the current paragraph.",
                )),
                vec![Item::Rows(vec![
                    vec![
                        icon_only(Control {
                            id: "home.paragraph.bullets",
                            label: "Bullets",
                            icon: Some("text_bullet_list_ltr"),
                            tip: "Create a bulleted list.",
                            kind: ControlKind::Split {
                                command: C::Bullets(BulletChoice::Toggle),
                                menu: Menu::new(bullet_menu()),
                                state: Some(StateKey::Bullets),
                            },
                            show_label: false,
                        }),
                        icon_only(Control {
                            id: "home.paragraph.numbering",
                            label: "Numbering",
                            icon: Some("text_number_list_ltr"),
                            tip: "Create a numbered list.",
                            kind: ControlKind::Split {
                                command: C::Numbering(NumberingChoice::Toggle),
                                menu: Menu::new(numbering_menu()),
                                state: Some(StateKey::Numbering),
                            },
                            show_label: false,
                        }),
                        icon_only(dropdown(
                            "home.paragraph.multilevel",
                            "Multilevel List",
                            "text_bullet_list_tree",
                            "Create a multilevel list to organize items or create an outline.",
                            multilevel_menu(),
                        )),
                        icon_only(button(
                            "home.paragraph.outdent",
                            "Decrease Indent",
                            "text_indent_decrease_ltr",
                            "Move your paragraph closer to the margin.",
                            C::DecreaseIndent,
                        )),
                        icon_only(button(
                            "home.paragraph.indent",
                            "Increase Indent",
                            "text_indent_increase_ltr",
                            "Move your paragraph farther away from the margin.",
                            C::IncreaseIndent,
                        )),
                        icon_only(button(
                            "home.paragraph.sort",
                            "Sort",
                            "text_sort_ascending",
                            "Alphabetize the current selection or sort numerical data.",
                            C::Sort,
                        )),
                        icon_only(toggle(
                            "home.paragraph.marks",
                            "Show/Hide ¶",
                            "text_paragraph",
                            "Show paragraph marks and other hidden formatting symbols.",
                            C::ShowMarks,
                            StateKey::ShowMarks,
                        )),
                    ],
                    vec![
                        icon_only(toggle(
                            "home.paragraph.left",
                            "Align Left",
                            "text_align_left",
                            "Align your content with the left margin.",
                            C::Align(Justify::Left),
                            StateKey::Align(Justify::Left),
                        )),
                        icon_only(toggle(
                            "home.paragraph.center",
                            "Center",
                            "text_align_center",
                            "Center your content on the page.",
                            C::Align(Justify::Center),
                            StateKey::Align(Justify::Center),
                        )),
                        icon_only(toggle(
                            "home.paragraph.right",
                            "Align Right",
                            "text_align_right",
                            "Align your content with the right margin.",
                            C::Align(Justify::Right),
                            StateKey::Align(Justify::Right),
                        )),
                        icon_only(toggle(
                            "home.paragraph.justify",
                            "Justify",
                            "text_align_justify",
                            "Distribute your text evenly between the margins.",
                            C::Align(Justify::Both),
                            StateKey::Align(Justify::Both),
                        )),
                        icon_only(dropdown(
                            "home.paragraph.spacing",
                            "Line and Paragraph Spacing",
                            "text_line_spacing",
                            "Choose how much space appears between lines of text or between paragraphs.",
                            line_spacing_menu(),
                        )),
                        Control {
                            id: "home.paragraph.shading",
                            label: "Shading",
                            icon: Some("color_background"),
                            tip: "Color the background behind the selected text or paragraph.",
                            kind: ControlKind::ColorSplit(ColorTarget::Shading),
                            show_label: false,
                        },
                        Control {
                            id: "home.paragraph.borders",
                            label: "Borders",
                            icon: Some("border_bottom"),
                            tip: "Add or remove borders from your selection.",
                            kind: ControlKind::BorderSplit { table: false },
                            show_label: false,
                        },
                    ],
                ])],
            ),
            group(
                "home.styles",
                "Styles",
                "text_font_size",
                Some((C::StylesPane, "Show the Styles pane.")),
                vec![Item::Gallery(GalleryKind::Styles)],
            ),
            group(
                "home.editing",
                "Editing",
                "search",
                None,
                vec![Item::Stack(vec![
                    split(
                        "home.editing.find",
                        "Find",
                        "search",
                        "Find text or other content in the document.",
                        C::Find,
                        vec![
                            item_icon("Find", "search", C::Find),
                            item("Advanced Find...", C::AdvancedFind),
                            item_icon("Go To...", "arrow_right", C::GoTo),
                        ],
                    ),
                    button(
                        "home.editing.replace",
                        "Replace",
                        "text_replace",
                        "Search for text you'd like to change and replace it with something else.",
                        C::Replace,
                    ),
                    dropdown(
                        "home.editing.select",
                        "Select",
                        "select_all_on",
                        "Select text or objects in your document.",
                        vec![
                            item_icon("Select All", "select_all_on", C::SelectAll),
                            item("Select Objects", C::SelectObjects),
                            item(
                                "Select All Text With Similar Formatting",
                                C::SelectSimilarFormatting,
                            ),
                        ],
                    ),
                ])],
            ),
            group(
                "home.editor",
                "Editor",
                "text_proofing",
                None,
                vec![Item::Large(button(
                    "home.editor.editor",
                    "Editor",
                    "text_proofing",
                    "Check spelling in the document.",
                    C::Spelling,
                ))],
            ),
        ],
    }
}

fn insert_tab() -> Tab {
    let table_menu = Menu::new(vec![
        item_icon("Insert Table...", "table", C::InsertTableDialog),
        item("Convert Text to Table...", C::ConvertTextToTable),
    ]);
    let mut symbol = dropdown(
        "insert.symbols.symbol",
        "Symbol",
        "symbol",
        "Add symbols that aren't on your keyboard.",
        vec![
            MenuItem::SymbolGrid,
            MenuItem::Separator,
            item_icon("More Symbols...", "symbol", C::SymbolDialog),
        ],
    );
    symbol.show_label = true;
    Tab {
        id: TabId::Insert,
        label: "Insert",
        key_tip: "N",
        context: None,
        groups: vec![
            group(
                "insert.pages",
                "Pages",
                "document_add",
                None,
                vec![Item::Stack(vec![
                    button(
                        "insert.pages.blank",
                        "Blank Page",
                        "document_add",
                        "Add a new blank page at the cursor.",
                        C::InsertBlankPage,
                    ),
                    button(
                        "insert.pages.break",
                        "Page Break",
                        "document_page_break",
                        "End the current page here and move to the next page (Ctrl+Enter).",
                        C::InsertPageBreak,
                    ),
                ])],
            ),
            group(
                "insert.tables",
                "Tables",
                "table",
                None,
                vec![Item::Large(Control {
                    id: "insert.tables.table",
                    label: "Table",
                    icon: Some("table"),
                    tip: "Add a table to organize information.",
                    kind: ControlKind::TableGrid(table_menu),
                    show_label: true,
                })],
            ),
            group(
                "insert.illustrations",
                "Illustrations",
                "image",
                None,
                vec![Item::Large(dropdown(
                    "insert.illustrations.pictures",
                    "Pictures",
                    "image",
                    "Insert pictures from your computer.",
                    vec![item_icon("This Device...", "folder_open", C::InsertPicture)],
                ))],
            ),
            group(
                "insert.links",
                "Links",
                "link",
                None,
                vec![
                    Item::Large(button(
                        "insert.links.link",
                        "Link",
                        "link",
                        "Create a link in your document for quick access to webpages and files (Ctrl+K).",
                        C::InsertLink,
                    )),
                    Item::Stack(vec![button(
                        "insert.links.bookmark",
                        "Bookmark",
                        "bookmark",
                        "Create a bookmark to assign a name to a specific point in the document.",
                        C::InsertBookmark,
                    )]),
                ],
            ),
            group(
                "insert.comments",
                "Comments",
                "comment_add",
                None,
                vec![Item::Large(button(
                    "insert.comments.comment",
                    "Comment",
                    "comment_add",
                    "Add a note about this part of the document.",
                    C::NewComment,
                ))],
            ),
            group(
                "insert.headerfooter",
                "Header & Footer",
                "document_header",
                None,
                vec![Item::Stack(vec![
                    dropdown(
                        "insert.hf.header",
                        "Header",
                        "document_header",
                        "Edit the header of the document. The content appears at the top of each page.",
                        header_menu(false),
                    ),
                    dropdown(
                        "insert.hf.footer",
                        "Footer",
                        "document_footer",
                        "Edit the footer of the document. The content appears at the bottom of each page.",
                        header_menu(true),
                    ),
                    dropdown(
                        "insert.hf.pagenumber",
                        "Page Number",
                        "document_page_number",
                        "Number the pages in your document.",
                        page_number_menu(),
                    ),
                ])],
            ),
            group(
                "insert.text",
                "Text",
                "text_box",
                None,
                vec![
                    Item::Large(button(
                        "insert.text.textbox",
                        "Text Box",
                        "text_box",
                        "Add a text box you can type in and move anywhere on the page.",
                        C::InsertTextBox,
                    )),
                    Item::Stack(vec![button(
                        "insert.text.datetime",
                        "Date & Time",
                        "calendar_clock",
                        "Insert the current date or time.",
                        C::InsertDateTime,
                    )]),
                ],
            ),
            group(
                "insert.symbols",
                "Symbols",
                "symbol",
                None,
                vec![Item::Large(symbol)],
            ),
        ],
    }
}

fn layout_tab() -> Tab {
    let orientation = dropdown(
        "layout.setup.orientation",
        "Orientation",
        "orientation",
        "Give your pages a portrait or landscape layout.",
        vec![
            MenuItem::Rich {
                label: "Portrait",
                detail: String::new(),
                icon: Some("document_one_page"),
                command: C::Orientation(Orientation::Portrait),
                check: Some(StateKey::Orientation(Orientation::Portrait)),
            },
            MenuItem::Rich {
                label: "Landscape",
                detail: String::new(),
                icon: Some("orientation"),
                command: C::Orientation(Orientation::Landscape),
                check: Some(StateKey::Orientation(Orientation::Landscape)),
            },
        ],
    );
    let columns = dropdown(
        "layout.setup.columns",
        "Columns",
        "text_columns",
        "Split your text into two or more columns.",
        vec![
            item_check(
                "One",
                C::Columns(ColumnPreset::One),
                StateKey::Columns(ColumnPreset::One),
            ),
            item_check(
                "Two",
                C::Columns(ColumnPreset::Two),
                StateKey::Columns(ColumnPreset::Two),
            ),
            item_check(
                "Three",
                C::Columns(ColumnPreset::Three),
                StateKey::Columns(ColumnPreset::Three),
            ),
            item_check(
                "Left",
                C::Columns(ColumnPreset::Left),
                StateKey::Columns(ColumnPreset::Left),
            ),
            item_check(
                "Right",
                C::Columns(ColumnPreset::Right),
                StateKey::Columns(ColumnPreset::Right),
            ),
            MenuItem::Separator,
            item("More Columns...", C::MoreColumns),
        ],
    );
    let breaks = dropdown(
        "layout.setup.breaks",
        "Breaks",
        "document_breaks",
        "Add page, section, or column breaks to your document.",
        vec![
            MenuItem::Header("Page Breaks"),
            MenuItem::Rich {
                label: "Page",
                detail: "Mark the point at which one page ends and the next page begins.".into(),
                icon: Some("document_page_break"),
                command: C::InsertPageBreak,
                check: None,
            },
            MenuItem::Rich {
                label: "Column",
                detail: "Indicate that the text following the column break will begin in the next column.".into(),
                icon: Some("text_columns"),
                command: C::InsertColumnBreak,
                check: None,
            },
            MenuItem::Rich {
                label: "Text Wrapping",
                detail: "Separate text around objects on webpages, such as caption text from body text.".into(),
                icon: Some("document_text"),
                command: C::InsertTextWrappingBreak,
                check: None,
            },
            MenuItem::Header("Section Breaks"),
            MenuItem::Rich {
                label: "Next Page",
                detail: "Insert a section break and start the new section on the next page.".into(),
                icon: Some("document_breaks"),
                command: C::InsertSectionBreak(SectionStart::NextPage),
                check: None,
            },
            MenuItem::Rich {
                label: "Continuous",
                detail: "Insert a section break and start the new section on the same page.".into(),
                icon: Some("document_breaks"),
                command: C::InsertSectionBreak(SectionStart::Continuous),
                check: None,
            },
            MenuItem::Rich {
                label: "Even Page",
                detail: "Insert a section break and start the new section on the next even-numbered page.".into(),
                icon: Some("document_breaks"),
                command: C::InsertSectionBreak(SectionStart::EvenPage),
                check: None,
            },
            MenuItem::Rich {
                label: "Odd Page",
                detail: "Insert a section break and start the new section on the next odd-numbered page.".into(),
                icon: Some("document_breaks"),
                command: C::InsertSectionBreak(SectionStart::OddPage),
                check: None,
            },
        ],
    );
    Tab {
        id: TabId::Layout,
        label: "Layout",
        key_tip: "P",
        context: None,
        groups: vec![
            group(
                "layout.setup",
                "Page Setup",
                "document_margins",
                Some((C::PageSetupDialog, "Show the Page Setup dialog box.")),
                vec![
                    Item::Large(dropdown(
                        "layout.setup.margins",
                        "Margins",
                        "document_margins",
                        "Set the margin sizes for the entire document or the current section.",
                        margin_items(),
                    )),
                    Item::Large(orientation),
                    Item::Large(dropdown(
                        "layout.setup.size",
                        "Size",
                        "page_size",
                        "Choose a paper size for your document.",
                        size_items(),
                    )),
                    Item::Large(columns),
                    Item::Stack(vec![breaks]),
                ],
            ),
            group(
                "layout.paragraph",
                "Paragraph",
                "indent_left",
                Some((
                    C::ParagraphDialog,
                    "Fine-tune the layout of the current paragraph.",
                )),
                vec![
                    Item::Rows(vec![
                        vec![caption("layout.paragraph.indent", "Indent")],
                        vec![spin(
                            "layout.paragraph.left",
                            "Left:",
                            Some("indent_left"),
                            "Choose how far to move the paragraph away from the left margin.",
                            SpinField::IndentLeft,
                        )],
                        vec![spin(
                            "layout.paragraph.right",
                            "Right:",
                            Some("indent_right"),
                            "Choose how far to move the paragraph away from the right margin.",
                            SpinField::IndentRight,
                        )],
                    ]),
                    Item::Rows(vec![
                        vec![caption("layout.paragraph.spacing", "Spacing")],
                        vec![spin(
                            "layout.paragraph.before",
                            "Before:",
                            Some("spacing_before"),
                            "Choose how much space appears above the selected paragraphs.",
                            SpinField::SpaceBefore,
                        )],
                        vec![spin(
                            "layout.paragraph.after",
                            "After:",
                            Some("spacing_after"),
                            "Choose how much space appears below the selected paragraphs.",
                            SpinField::SpaceAfter,
                        )],
                    ]),
                ],
            ),
        ],
    }
}

fn references_tab() -> Tab {
    Tab {
        id: TabId::References,
        label: "References",
        key_tip: "S",
        context: None,
        groups: vec![
            group(
                "references.toc",
                "Table of Contents",
                "document_toc",
                None,
                vec![
                    Item::Large(dropdown(
                        "references.toc.toc",
                        "Table of Contents",
                        "document_toc",
                        "Provide an overview of your document by adding a table of contents.",
                        vec![
                            MenuItem::Header("Built-In"),
                            MenuItem::Rich {
                                label: "Automatic Table 1",
                                detail: "Contents".into(),
                                icon: Some("document_toc"),
                                command: C::InsertTableOfContents(TocStyle::Automatic1),
                                check: None,
                            },
                            MenuItem::Rich {
                                label: "Automatic Table 2",
                                detail: "Table of Contents".into(),
                                icon: Some("document_toc"),
                                command: C::InsertTableOfContents(TocStyle::Automatic2),
                                check: None,
                            },
                            MenuItem::Rich {
                                label: "Manual Table",
                                detail: "Type your own entries".into(),
                                icon: Some("document_toc"),
                                command: C::InsertTableOfContents(TocStyle::Manual),
                                check: None,
                            },
                            MenuItem::Separator,
                            item_icon(
                                "Remove Table of Contents",
                                "dismiss",
                                C::RemoveTableOfContents,
                            ),
                        ],
                    )),
                    Item::Stack(vec![button(
                        "references.toc.update",
                        "Update Table",
                        "arrow_sync",
                        "Update the table of contents so all entries refer to the correct page numbers.",
                        C::UpdateTableOfContents,
                    )]),
                ],
            ),
            group(
                "references.footnotes",
                "Footnotes",
                "text_footnote",
                Some((C::ShowNotes, "Show the Footnote and Endnote dialog box.")),
                vec![
                    Item::Large(button(
                        "references.footnotes.insert",
                        "Insert Footnote",
                        "text_footnote",
                        "Add a note at the bottom of the page (Ctrl+Alt+F).",
                        C::InsertFootnote,
                    )),
                    Item::Stack(vec![
                        button(
                            "references.footnotes.endnote",
                            "Insert Endnote",
                            "text_endnote",
                            "Add a note at the end of the document (Ctrl+Alt+D).",
                            C::InsertEndnote,
                        ),
                        split(
                            "references.footnotes.next",
                            "Next Footnote",
                            "footnote_next",
                            "Go to the next footnote in the document.",
                            C::NextFootnote,
                            vec![
                                item("Next Footnote", C::NextFootnote),
                                item("Previous Footnote", C::PreviousFootnote),
                                item("Next Endnote", C::NextEndnote),
                                item("Previous Endnote", C::PreviousEndnote),
                            ],
                        ),
                        button(
                            "references.footnotes.show",
                            "Show Notes",
                            "document_text",
                            "Scroll the document to show where footnotes and endnotes are located.",
                            C::ShowNotes,
                        ),
                    ]),
                ],
            ),
        ],
    }
}

fn review_tab() -> Tab {
    let accept_menu = |accept: bool| -> Vec<MenuItem> {
        let f = if accept {
            C::AcceptChange
        } else {
            C::RejectChange
        };
        let labels: [(&'static str, ChangeScope); 4] = if accept {
            [
                ("Accept and Move to Next", ChangeScope::AndMoveToNext),
                ("Accept This Change", ChangeScope::This),
                ("Accept All Changes", ChangeScope::All),
                (
                    "Accept All Changes and Stop Tracking",
                    ChangeScope::AllAndStopTracking,
                ),
            ]
        } else {
            [
                ("Reject and Move to Next", ChangeScope::AndMoveToNext),
                ("Reject Change", ChangeScope::This),
                ("Reject All Changes", ChangeScope::All),
                (
                    "Reject All Changes and Stop Tracking",
                    ChangeScope::AllAndStopTracking,
                ),
            ]
        };
        labels.iter().map(|(l, s)| item(l, f(*s))).collect()
    };
    Tab {
        id: TabId::Review,
        label: "Review",
        key_tip: "R",
        context: None,
        groups: vec![
            group(
                "review.proofing",
                "Proofing",
                "text_proofing",
                None,
                vec![
                    Item::Large(button(
                        "review.proofing.spelling",
                        "Spelling & Grammar",
                        "text_proofing",
                        "Check the spelling in your document (F7).",
                        C::Spelling,
                    )),
                    Item::Stack(vec![
                        button(
                            "review.proofing.thesaurus",
                            "Thesaurus",
                            "book_open",
                            "Suggest other words with a similar meaning (Shift+F7).",
                            C::Thesaurus,
                        ),
                        button(
                            "review.proofing.wordcount",
                            "Word Count",
                            "text_word_count",
                            "Find out how many words, characters, lines, and paragraphs are in your document.",
                            C::WordCount,
                        ),
                    ]),
                ],
            ),
            group(
                "review.language",
                "Language",
                "translate",
                None,
                vec![Item::Large(dropdown(
                    "review.language.language",
                    "Language",
                    "translate",
                    "Choose the language for checking spelling.",
                    vec![item_icon(
                        "Set Proofing Language...",
                        "translate",
                        C::LanguageDialog,
                    )],
                ))],
            ),
            group(
                "review.comments",
                "Comments",
                "comment_add",
                None,
                vec![
                    Item::Large(button(
                        "review.comments.new",
                        "New Comment",
                        "comment_add",
                        "Add a note about this part of the document (Ctrl+Alt+M).",
                        C::NewComment,
                    )),
                    Item::Stack(vec![
                        split(
                            "review.comments.delete",
                            "Delete",
                            "comment_dismiss",
                            "Delete the selected comment.",
                            C::DeleteComment,
                            vec![
                                item("Delete", C::DeleteComment),
                                item("Delete All Comments in Document", C::DeleteAllComments),
                            ],
                        ),
                        button(
                            "review.comments.previous",
                            "Previous",
                            "comment_previous",
                            "Jump to the previous comment.",
                            C::PreviousComment,
                        ),
                        button(
                            "review.comments.next",
                            "Next",
                            "comment_next",
                            "Jump to the next comment.",
                            C::NextComment,
                        ),
                    ]),
                    Item::Large(button(
                        "review.comments.show",
                        "Show Comments",
                        "comment_multiple",
                        "See all the comments next to your document.",
                        C::ShowComments,
                    )),
                ],
            ),
            group(
                "review.tracking",
                "Tracking",
                "document_edit",
                None,
                vec![
                    Item::Large(toggle(
                        "review.tracking.track",
                        "Track Changes",
                        "document_edit",
                        "Keep track of changes made to this document (Ctrl+Shift+E).",
                        C::TrackChanges,
                        StateKey::TrackChanges,
                    )),
                    Item::Stack(vec![Control {
                        id: "review.tracking.display",
                        label: "Display for Review",
                        icon: None,
                        tip: "Choose how you'd like to see changes in this document.",
                        kind: ControlKind::MarkupCombo,
                        show_label: false,
                    }]),
                ],
            ),
            group(
                "review.changes",
                "Changes",
                "document_checkmark",
                None,
                vec![
                    Item::Large(split(
                        "review.changes.accept",
                        "Accept",
                        "document_checkmark",
                        "Keep this change and move to the next one.",
                        C::AcceptChange(ChangeScope::AndMoveToNext),
                        accept_menu(true),
                    )),
                    Item::Stack(vec![
                        split(
                            "review.changes.reject",
                            "Reject",
                            "document_dismiss",
                            "Undo this change and move to the next one.",
                            C::RejectChange(ChangeScope::AndMoveToNext),
                            accept_menu(false),
                        ),
                        button(
                            "review.changes.previous",
                            "Previous",
                            "arrow_left",
                            "Jump to the previous tracked change.",
                            C::PreviousChange,
                        ),
                        button(
                            "review.changes.next",
                            "Next",
                            "arrow_right",
                            "Jump to the next tracked change.",
                            C::NextChange,
                        ),
                    ]),
                ],
            ),
        ],
    }
}

fn view_tab() -> Tab {
    let view = |id, label, icon, tip, mode| {
        toggle(
            id,
            label,
            icon,
            tip,
            C::SetView(mode),
            StateKey::ViewMode(mode),
        )
    };
    Tab {
        id: TabId::View,
        label: "View",
        key_tip: "W",
        context: None,
        groups: vec![
            group(
                "view.views",
                "Views",
                "document_one_page",
                None,
                vec![
                    Item::Large(view(
                        "view.views.read",
                        "Read Mode",
                        "immersive_reader",
                        "The best way to read a document, including some tools designed for reading.",
                        ViewMode::ReadMode,
                    )),
                    Item::Large(view(
                        "view.views.print",
                        "Print Layout",
                        "document_one_page",
                        "Check out what your document will look like when it's printed.",
                        ViewMode::PrintLayout,
                    )),
                    Item::Large(view(
                        "view.views.web",
                        "Web Layout",
                        "globe",
                        "See what your document would look like as a webpage.",
                        ViewMode::WebLayout,
                    )),
                    Item::Stack(vec![
                        view(
                            "view.views.outline",
                            "Outline",
                            "list",
                            "View your document as an outline where content shows as bulleted points.",
                            ViewMode::Outline,
                        ),
                        view(
                            "view.views.draft",
                            "Draft",
                            "document_text",
                            "Switch to a view that shows just the text in your document.",
                            ViewMode::Draft,
                        ),
                    ]),
                ],
            ),
            group(
                "view.immersive",
                "Immersive",
                "focus_mode",
                None,
                vec![Item::Large(toggle(
                    "view.immersive.focus",
                    "Focus",
                    "focus_mode",
                    "Remove distractions and focus on your document.",
                    C::Focus,
                    StateKey::Focus,
                ))],
            ),
            group(
                "view.show",
                "Show",
                "eye",
                None,
                vec![Item::Stack(vec![
                    check(
                        "view.show.ruler",
                        "Ruler",
                        "Show rulers next to your document.",
                        C::ToggleRuler,
                        StateKey::Ruler,
                    ),
                    check(
                        "view.show.gridlines",
                        "Gridlines",
                        "Show gridlines behind your document.",
                        C::ToggleGridlines,
                        StateKey::Gridlines,
                    ),
                    check(
                        "view.show.navigation",
                        "Navigation Pane",
                        "Navigate through a long document by headings or pages, or search for text.",
                        C::ToggleNavigationPane,
                        StateKey::NavigationPane,
                    ),
                ])],
            ),
            group(
                "view.zoom",
                "Zoom",
                "zoom_in",
                None,
                vec![
                    Item::Large(button(
                        "view.zoom.zoom",
                        "Zoom",
                        "zoom_in",
                        "Zoom in or out to a level that's right for you.",
                        C::ZoomDialog,
                    )),
                    Item::Large(button(
                        "view.zoom.100",
                        "100%",
                        "zoom_100",
                        "Zoom the document to 100% (Ctrl+0).",
                        C::Zoom(ZoomCommand::Percent(100)),
                    )),
                    Item::Stack(vec![
                        button(
                            "view.zoom.onepage",
                            "One Page",
                            "document_one_page",
                            "Zoom the document so that an entire page fits in the window.",
                            C::Zoom(ZoomCommand::OnePage),
                        ),
                        button(
                            "view.zoom.multiple",
                            "Multiple Pages",
                            "document_multiple",
                            "Zoom the document so that multiple pages fit in the window.",
                            C::Zoom(ZoomCommand::MultiplePages),
                        ),
                        button(
                            "view.zoom.width",
                            "Page Width",
                            "page_width",
                            "Zoom the document so that the width of the page matches the width of the window.",
                            C::Zoom(ZoomCommand::PageWidth),
                        ),
                    ]),
                ],
            ),
            group(
                "view.window",
                "Window",
                "window_new",
                None,
                vec![Item::Large(button(
                    "view.window.new",
                    "New Window",
                    "window_new",
                    "Open a second window for your document so you can work in different places at the same time.",
                    C::NewWindow,
                ))],
            ),
        ],
    }
}

fn help_tab() -> Tab {
    Tab {
        id: TabId::Help,
        label: "Help",
        key_tip: "Y",
        context: None,
        groups: vec![group(
            "help.help",
            "Help & Support",
            "question_circle",
            None,
            vec![
                Item::Large(button(
                    "help.help.help",
                    "Help",
                    "question_circle",
                    "Get help using Axentra Word (F1).",
                    C::Help,
                )),
                Item::Large(button(
                    "help.help.shortcuts",
                    "Keyboard Shortcuts",
                    "keyboard",
                    "See the keyboard shortcuts Axentra Word supports.",
                    C::KeyboardShortcuts,
                )),
                Item::Large(button(
                    "help.help.feedback",
                    "Feedback",
                    "person_feedback",
                    "Tell us what you like or what we can improve.",
                    C::Feedback,
                )),
                Item::Large(button(
                    "help.help.about",
                    "About",
                    "info",
                    "Version, licences and credits.",
                    C::About,
                )),
            ],
        )],
    }
}

fn table_design_tab() -> Tab {
    let opt = |id, label, tip, o| {
        check(
            id,
            label,
            tip,
            C::ToggleTableStyleOption(o),
            StateKey::TableOption(o),
        )
    };
    Tab {
        id: TabId::TableDesign,
        label: "Table Design",
        key_tip: "JT",
        context: Some(ContextKind::Table),
        groups: vec![
            group(
                "tabledesign.options",
                "Table Style Options",
                "table_header",
                None,
                vec![
                    Item::Stack(vec![
                        opt(
                            "tabledesign.options.header",
                            "Header Row",
                            "Display special formatting for the first row of the table.",
                            TableStyleOption::HeaderRow,
                        ),
                        opt(
                            "tabledesign.options.total",
                            "Total Row",
                            "Display special formatting for the last row of the table.",
                            TableStyleOption::TotalRow,
                        ),
                        opt(
                            "tabledesign.options.banded",
                            "Banded Rows",
                            "Display banded rows, in which even rows are formatted differently from odd rows.",
                            TableStyleOption::BandedRows,
                        ),
                    ]),
                    Item::Stack(vec![
                        opt(
                            "tabledesign.options.first",
                            "First Column",
                            "Display special formatting for the first column of the table.",
                            TableStyleOption::FirstColumn,
                        ),
                        opt(
                            "tabledesign.options.last",
                            "Last Column",
                            "Display special formatting for the last column of the table.",
                            TableStyleOption::LastColumn,
                        ),
                        opt(
                            "tabledesign.options.bandedcols",
                            "Banded Columns",
                            "Display banded columns, in which even columns are formatted differently from odd columns.",
                            TableStyleOption::BandedColumns,
                        ),
                    ]),
                ],
            ),
            group(
                "tabledesign.styles",
                "Table Styles",
                "table",
                None,
                vec![
                    Item::Gallery(GalleryKind::TableStyles),
                    Item::Large(Control {
                        id: "tabledesign.styles.shading",
                        label: "Shading",
                        icon: Some("color_background"),
                        tip: "Color the background behind the selected cells.",
                        kind: ControlKind::ColorSplit(ColorTarget::TableShading),
                        show_label: true,
                    }),
                ],
            ),
            group(
                "tabledesign.borders",
                "Borders",
                "border_bottom",
                None,
                vec![Item::Large(Control {
                    id: "tabledesign.borders.borders",
                    label: "Borders",
                    icon: Some("border_bottom"),
                    tip: "Add or remove borders from the selected cells.",
                    kind: ControlKind::BorderSplit { table: true },
                    show_label: true,
                })],
            ),
        ],
    }
}

fn table_layout_tab() -> Tab {
    Tab {
        id: TabId::TableLayout,
        label: "Layout",
        key_tip: "JL",
        context: Some(ContextKind::Table),
        groups: vec![
            group(
                "tablelayout.table",
                "Table",
                "table",
                None,
                vec![Item::Stack(vec![
                    dropdown(
                        "tablelayout.table.select",
                        "Select",
                        "select_all_on",
                        "Select the current cell, row, column, or entire table.",
                        vec![
                            item("Select Cell", C::TableSelect(TableSelectKind::Cell)),
                            item("Select Column", C::TableSelect(TableSelectKind::Column)),
                            item("Select Row", C::TableSelect(TableSelectKind::Row)),
                            item("Select Table", C::TableSelect(TableSelectKind::Table)),
                        ],
                    ),
                    toggle(
                        "tablelayout.table.gridlines",
                        "View Gridlines",
                        "gridlines",
                        "Show or hide the gridlines within the table.",
                        C::ToggleTableGridlines,
                        StateKey::TableGridlines,
                    ),
                    button(
                        "tablelayout.table.properties",
                        "Properties",
                        "options",
                        "Show the Table Properties dialog box.",
                        C::TableProperties,
                    ),
                ])],
            ),
            group(
                "tablelayout.rowscols",
                "Rows & Columns",
                "table_insert_row_above",
                None,
                vec![
                    Item::Large(dropdown(
                        "tablelayout.rowscols.delete",
                        "Delete",
                        "table_delete",
                        "Delete rows, columns, cells, or the entire table.",
                        vec![
                            item("Delete Cells...", C::TableDelete(TableDeleteKind::Cells)),
                            item("Delete Columns", C::TableDelete(TableDeleteKind::Columns)),
                            item("Delete Rows", C::TableDelete(TableDeleteKind::Rows)),
                            item("Delete Table", C::TableDelete(TableDeleteKind::Table)),
                        ],
                    )),
                    Item::Large(button(
                        "tablelayout.rowscols.above",
                        "Insert Above",
                        "table_insert_row_above",
                        "Add a new row directly above the current row.",
                        C::InsertRowAbove,
                    )),
                    Item::Stack(vec![
                        button(
                            "tablelayout.rowscols.below",
                            "Insert Below",
                            "table_insert_row_below",
                            "Add a new row directly below the current row.",
                            C::InsertRowBelow,
                        ),
                        button(
                            "tablelayout.rowscols.left",
                            "Insert Left",
                            "table_insert_column_left",
                            "Add a new column directly to the left of the current column.",
                            C::InsertColumnLeft,
                        ),
                        button(
                            "tablelayout.rowscols.right",
                            "Insert Right",
                            "table_insert_column_right",
                            "Add a new column directly to the right of the current column.",
                            C::InsertColumnRight,
                        ),
                    ]),
                ],
            ),
            group(
                "tablelayout.merge",
                "Merge",
                "table_cells_merge",
                None,
                vec![Item::Stack(vec![
                    button(
                        "tablelayout.merge.merge",
                        "Merge Cells",
                        "table_cells_merge",
                        "Combine the selected cells into one cell.",
                        C::MergeCells,
                    ),
                    button(
                        "tablelayout.merge.split",
                        "Split Table",
                        "table_split",
                        "Split the table into two tables. The selected row becomes the first row of the new table.",
                        C::SplitTable,
                    ),
                ])],
            ),
            group(
                "tablelayout.cellsize",
                "Cell Size",
                "table_autofit",
                None,
                vec![
                    Item::Large(dropdown(
                        "tablelayout.cellsize.autofit",
                        "AutoFit",
                        "table_autofit",
                        "Automatically resize the column widths based on the size of the text or the window.",
                        vec![
                            item("AutoFit Contents", C::AutoFit(AutoFitKind::Contents)),
                            item("AutoFit Window", C::AutoFit(AutoFitKind::Window)),
                            item(
                                "Fixed Column Width",
                                C::AutoFit(AutoFitKind::FixedColumnWidth),
                            ),
                        ],
                    )),
                    Item::Rows(vec![
                        vec![spin(
                            "tablelayout.cellsize.height",
                            "Height:",
                            Some("arrow_up_down"),
                            "Set the height of the selected cells.",
                            SpinField::RowHeight,
                        )],
                        vec![spin(
                            "tablelayout.cellsize.width",
                            "Width:",
                            Some("arrow_left_right"),
                            "Set the width of the selected cells.",
                            SpinField::ColumnWidth,
                        )],
                    ]),
                    Item::Stack(vec![
                        button(
                            "tablelayout.cellsize.distrows",
                            "Distribute Rows",
                            "table_distribute_rows",
                            "Distribute the height of the selected rows equally between them.",
                            C::DistributeRows,
                        ),
                        button(
                            "tablelayout.cellsize.distcols",
                            "Distribute Columns",
                            "table_distribute_columns",
                            "Distribute the width of the selected columns equally between them.",
                            C::DistributeColumns,
                        ),
                    ]),
                ],
            ),
            group(
                "tablelayout.alignment",
                "Alignment",
                "text_align_center",
                None,
                vec![Item::Rows(vec![vec![Control {
                    id: "tablelayout.alignment.grid",
                    label: "Cell Alignment",
                    icon: None,
                    tip: "Align text inside the selected cells.",
                    kind: ControlKind::CellAlignGrid,
                    show_label: false,
                }]])],
            ),
            group(
                "tablelayout.data",
                "Data",
                "text_sort_ascending",
                None,
                vec![Item::Stack(vec![
                    button(
                        "tablelayout.data.sort",
                        "Sort",
                        "text_sort_ascending",
                        "Alphabetize the selected rows or sort numerical data.",
                        C::SortTable,
                    ),
                    toggle(
                        "tablelayout.data.repeat",
                        "Repeat Header Rows",
                        "table_header",
                        "Repeat the header rows on every page.",
                        C::RepeatHeaderRows,
                        StateKey::RepeatHeaderRows,
                    ),
                ])],
            ),
        ],
    }
}

fn header_footer_tab() -> Tab {
    Tab {
        id: TabId::HeaderFooter,
        label: "Header & Footer",
        key_tip: "JH",
        context: Some(ContextKind::HeaderFooter),
        groups: vec![
            group(
                "hf.hf",
                "Header & Footer",
                "document_header",
                None,
                vec![Item::Stack(vec![
                    dropdown(
                        "hf.hf.header",
                        "Header",
                        "document_header",
                        "Edit the header of the document.",
                        header_menu(false),
                    ),
                    dropdown(
                        "hf.hf.footer",
                        "Footer",
                        "document_footer",
                        "Edit the footer of the document.",
                        header_menu(true),
                    ),
                    dropdown(
                        "hf.hf.pagenumber",
                        "Page Number",
                        "document_page_number",
                        "Number the pages in your document.",
                        page_number_menu(),
                    ),
                ])],
            ),
            group(
                "hf.insert",
                "Insert",
                "calendar_clock",
                None,
                vec![
                    Item::Large(button(
                        "hf.insert.datetime",
                        "Date & Time",
                        "calendar_clock",
                        "Insert the current date or time.",
                        C::InsertDateTime,
                    )),
                    Item::Large(button(
                        "hf.insert.pictures",
                        "Pictures",
                        "image",
                        "Insert pictures from your computer.",
                        C::InsertPicture,
                    )),
                ],
            ),
            group(
                "hf.navigation",
                "Navigation",
                "arrow_up",
                None,
                vec![
                    Item::Large(button(
                        "hf.navigation.header",
                        "Go to Header",
                        "document_header",
                        "Activate the header on this page so that you can edit it.",
                        C::GoToHeader,
                    )),
                    Item::Large(button(
                        "hf.navigation.footer",
                        "Go to Footer",
                        "document_footer",
                        "Activate the footer on this page so that you can edit it.",
                        C::GoToFooter,
                    )),
                    Item::Stack(vec![
                        button(
                            "hf.navigation.previous",
                            "Previous",
                            "arrow_up",
                            "Jump to the previous header or footer.",
                            C::PreviousHeaderFooter,
                        ),
                        button(
                            "hf.navigation.next",
                            "Next",
                            "arrow_down",
                            "Jump to the next header or footer.",
                            C::NextHeaderFooter,
                        ),
                        toggle(
                            "hf.navigation.link",
                            "Link to Previous",
                            "link",
                            "Link to the previous section so the header and footer stay the same.",
                            C::LinkToPrevious,
                            StateKey::LinkToPrevious,
                        ),
                    ]),
                ],
            ),
            group(
                "hf.options",
                "Options",
                "options",
                None,
                vec![Item::Stack(vec![
                    check(
                        "hf.options.first",
                        "Different First Page",
                        "Use a different header and footer for the first page.",
                        C::DifferentFirstPage,
                        StateKey::DifferentFirstPage,
                    ),
                    check(
                        "hf.options.oddeven",
                        "Different Odd & Even Pages",
                        "Use different headers and footers on odd and even pages.",
                        C::DifferentOddEvenPages,
                        StateKey::DifferentOddEven,
                    ),
                    check(
                        "hf.options.showtext",
                        "Show Document Text",
                        "Show the document text while you edit the header and footer.",
                        C::ShowDocumentText,
                        StateKey::ShowDocumentText,
                    ),
                ])],
            ),
            group(
                "hf.position",
                "Position",
                "spacing_before",
                None,
                vec![Item::Rows(vec![
                    vec![spin(
                        "hf.position.header",
                        "Header from Top:",
                        Some("spacing_before"),
                        "Specify the distance between the top of the page and the header.",
                        SpinField::HeaderDistance,
                    )],
                    vec![spin(
                        "hf.position.footer",
                        "Footer from Bottom:",
                        Some("spacing_after"),
                        "Specify the distance between the bottom of the page and the footer.",
                        SpinField::FooterDistance,
                    )],
                    vec![button(
                        "hf.position.tab",
                        "Insert Alignment Tab",
                        "text_align_right",
                        "Insert a tab stop that aligns content in the header or footer.",
                        C::InsertAlignmentTab,
                    )],
                ])],
            ),
            group(
                "hf.close",
                "Close",
                "dismiss_square",
                None,
                vec![Item::Large(button(
                    "hf.close.close",
                    "Close Header and Footer",
                    "dismiss_square",
                    "Close the header and footer and go back to the body of the document (Esc).",
                    C::CloseHeaderFooter,
                ))],
            ),
        ],
    }
}

fn picture_format_tab() -> Tab {
    Tab {
        id: TabId::PictureFormat,
        label: "Picture Format",
        key_tip: "JP",
        context: Some(ContextKind::Picture),
        groups: vec![
            group(
                "picture.adjust",
                "Adjust",
                "image_reset",
                None,
                vec![Item::Large(button(
                    "picture.adjust.reset",
                    "Reset Picture",
                    "image_reset",
                    "Discard all the formatting changes you've made to this picture.",
                    C::ResetPicture,
                ))],
            ),
            group(
                "picture.accessibility",
                "Accessibility",
                "image_alt_text",
                None,
                vec![Item::Large(button(
                    "picture.accessibility.alt",
                    "Alt Text",
                    "image_alt_text",
                    "Describe the picture for people who use screen readers.",
                    C::PictureAltText,
                ))],
            ),
            group(
                "picture.size",
                "Size",
                "crop",
                None,
                vec![
                    Item::Large(button(
                        "picture.size.crop",
                        "Crop",
                        "crop",
                        "Crop the picture to remove unwanted areas.",
                        C::CropPicture,
                    )),
                    Item::Rows(vec![
                        vec![spin(
                            "picture.size.height",
                            "Height:",
                            Some("arrow_up_down"),
                            "Change the height of the picture.",
                            SpinField::PictureHeight,
                        )],
                        vec![spin(
                            "picture.size.width",
                            "Width:",
                            Some("arrow_left_right"),
                            "Change the width of the picture.",
                            SpinField::PictureWidth,
                        )],
                    ]),
                ],
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tabs_follow_word_order() {
        let m = RibbonModel::word();
        let main: Vec<&str> = m
            .tabs
            .iter()
            .filter(|t| t.context.is_none())
            .map(|t| t.label)
            .collect();
        assert_eq!(
            main,
            [
                "Home",
                "Insert",
                "Layout",
                "References",
                "Review",
                "View",
                "Help"
            ]
        );
        let home: Vec<&str> = m
            .tab(TabId::Home)
            .unwrap()
            .groups
            .iter()
            .map(|g| g.label)
            .collect();
        assert_eq!(
            home,
            [
                "Undo",
                "Clipboard",
                "Font",
                "Paragraph",
                "Styles",
                "Editing",
                "Editor"
            ]
        );
        let contextual: Vec<&str> = m
            .tabs
            .iter()
            .filter(|t| t.context.is_some())
            .map(|t| t.label)
            .collect();
        assert_eq!(
            contextual,
            [
                "Table Design",
                "Layout",
                "Header & Footer",
                "Picture Format"
            ]
        );
    }

    #[test]
    fn every_control_maps_to_a_command() {
        let m = RibbonModel::word();
        for (tab, group, control) in m.controls() {
            if control.kind == ControlKind::Label {
                continue;
            }
            assert!(
                !control.commands().is_empty(),
                "{} > {} > {} issues no command",
                tab.label,
                group.label,
                control.id
            );
            assert!(!control.label.is_empty(), "{} has a label", control.id);
            assert!(!control.tip.is_empty(), "{} has a ScreenTip", control.id);
            let menu = match &control.kind {
                ControlKind::Split { menu, .. } | ControlKind::Dropdown(menu) => Some(menu),
                _ => None,
            };
            if let Some(menu) = menu {
                assert!(!menu.items.is_empty(), "{} has an empty menu", control.id);
                assert_menu_commands(menu, control.id);
            }
        }
    }

    fn assert_menu_commands(menu: &Menu, id: &str) {
        for item in &menu.items {
            match item {
                MenuItem::Submenu { menu, label, .. } => {
                    assert!(!menu.items.is_empty(), "{id} > {label} is empty");
                    assert_menu_commands(menu, id);
                }
                MenuItem::Tiles(tiles) => assert!(!tiles.is_empty()),
                MenuItem::IconRow(row) => assert!(
                    row.iter()
                        .all(|(l, i, _)| !l.is_empty() && crate::icons::exists(i))
                ),
                _ => {}
            }
        }
    }

    #[test]
    fn ids_are_unique_and_icons_exist() {
        let m = RibbonModel::word();
        let mut ids = HashSet::new();
        for (_, group, control) in m.controls() {
            assert!(
                ids.insert(control.id),
                "duplicate control id {}",
                control.id
            );
            assert!(
                crate::icons::exists(group.icon),
                "group icon {} for {}",
                group.icon,
                group.id
            );
            if let Some(icon) = control.icon {
                assert!(crate::icons::exists(icon), "icon {icon} for {}", control.id);
            }
        }
        let mut group_ids = HashSet::new();
        for tab in &m.tabs {
            for g in &tab.groups {
                assert!(group_ids.insert(g.id), "duplicate group id {}", g.id);
                assert!(!g.items.is_empty());
            }
        }
    }

    #[test]
    fn launchers_exist_where_word_has_them() {
        let m = RibbonModel::word();
        let launcher = |tab: TabId, group: &str| {
            m.tab(tab)
                .unwrap()
                .groups
                .iter()
                .find(|g| g.label == group)
                .unwrap()
                .launcher
                .clone()
        };
        assert_eq!(
            launcher(TabId::Home, "Font").map(|l| l.0),
            Some(C::FontDialog)
        );
        assert_eq!(
            launcher(TabId::Home, "Paragraph").map(|l| l.0),
            Some(C::ParagraphDialog)
        );
        assert_eq!(
            launcher(TabId::Home, "Styles").map(|l| l.0),
            Some(C::StylesPane)
        );
        assert_eq!(
            launcher(TabId::Home, "Clipboard").map(|l| l.0),
            Some(C::ClipboardPane)
        );
        assert_eq!(
            launcher(TabId::Layout, "Page Setup").map(|l| l.0),
            Some(C::PageSetupDialog)
        );
        assert!(launcher(TabId::Home, "Editing").is_none());
    }

    #[test]
    fn rows_hold_at_most_three_rows_and_stacks_three_controls() {
        let m = RibbonModel::word();
        for tab in &m.tabs {
            for g in &tab.groups {
                for item in &g.items {
                    match item {
                        Item::Stack(cs) => assert!((1..=3).contains(&cs.len()), "{}", g.id),
                        Item::Rows(rows) => assert!((1..=3).contains(&rows.len()), "{}", g.id),
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn search_finds_commands_and_menu_entries() {
        let m = RibbonModel::word();
        let hits = m.search("bold", 10);
        assert_eq!(hits[0].command, C::Bold);
        assert_eq!(hits[0].location, "Home > Font");
        let hits = m.search("page break", 10);
        assert!(hits.iter().any(|h| h.command == C::InsertPageBreak));
        let hits = m.search("landscape", 10);
        assert_eq!(hits[0].command, C::Orientation(Orientation::Landscape));
        let hits = m.search("narrow", 10);
        assert_eq!(hits[0].command, C::Margins(MarginPreset::Narrow));
        assert!(m.search("   ", 10).is_empty());
        assert!(m.search("zzzz", 10).is_empty());
        // Home > Borders ▾ entries (drawn by the renderer) are found too.
        let hits: Vec<_> = m
            .search("gridl", 10)
            .into_iter()
            .filter(|h| h.command == C::ToggleTableGridlines)
            .collect();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].location, "Home > Paragraph > Borders");
        let hits = m.search("bottom border", 10);
        assert_eq!(hits[0].command, C::Borders(BorderChoice::Bottom));
        let shading = m.search("borders and shading", 10);
        assert_eq!(shading.len(), 1, "one entry: {shading:?}");
        assert_eq!(shading[0].label, "Borders and Shading");
        // Contextual tabs only while they show: Table Layout > View Gridlines in a table.
        assert!(
            !m.search("view", 20)
                .iter()
                .any(|h| h.location.starts_with("Table Layout"))
        );
        let in_table = m.search_in("view gridlines", 10, &|c| c == ContextKind::Table);
        assert_eq!(
            in_table
                .iter()
                .filter(|h| h.command == C::ToggleTableGridlines)
                .count(),
            1,
            "one entry for the command: {in_table:?}"
        );
        assert!(m.search("merge cells", 10).is_empty());
        let merge = m.search_in("merge cells", 10, &|c| c == ContextKind::Table);
        assert_eq!(merge[0].location, "Table Layout > Merge", "{merge:?}");
        let hf = m.search_in("close header", 10, &|c| c == ContextKind::HeaderFooter);
        assert!(hf.iter().any(|h| h.location.starts_with("Header & Footer")));
        assert!(m.search("close header", 10).is_empty());
        assert!(m.search("e", 3).len() <= 3);
    }

    #[test]
    fn search_finds_the_colour_buttons_and_what_a_drop_down_holds() {
        let m = RibbonModel::word();
        let font = m.search("font color", 10);
        assert_eq!(font[0].label, "Font Color", "{font:?}");
        assert_eq!(font[0].color, Some(ColorTarget::FontColor));
        assert_eq!(font[0].location, "Home > Font");
        let highlight = m.search("highlight", 10);
        assert!(
            highlight
                .iter()
                .any(|h| h.label == "Text Highlight Color"
                    && h.color == Some(ColorTarget::Highlight)),
            "{highlight:?}"
        );
        let shading = m.search("shading", 10);
        assert_eq!(shading[0].color, Some(ColorTarget::Shading), "{shading:?}");
        assert_eq!(shading[0].location, "Home > Paragraph");
        assert!(
            !shading
                .iter()
                .any(|h| h.color == Some(ColorTarget::TableShading))
        );
        let in_table = m.search_in("shading", 10, &|c| c == ContextKind::Table);
        assert!(
            in_table
                .iter()
                .any(|h| h.color == Some(ColorTarget::TableShading)
                    && h.location.starts_with("Table Design")),
            "{in_table:?}"
        );
        // "margins" finds the Margins presets as well as Custom Margins, all with the
        // Margins icon (no bare check box).
        let margins = m.search("margins", 20);
        for command in [
            C::CustomMargins,
            C::Margins(MarginPreset::Normal),
            C::Margins(MarginPreset::Narrow),
            C::Margins(MarginPreset::Wide),
        ] {
            let hit = margins
                .iter()
                .find(|h| h.command == command)
                .unwrap_or_else(|| panic!("{command:?} in {margins:?}"));
            assert!(hit.icon.is_some(), "{hit:?}");
        }
        assert_eq!(margins[0].command, C::CustomMargins, "its own name first");
        let narrow = m.search("narrow margins", 10);
        assert_eq!(narrow[0].command, C::Margins(MarginPreset::Narrow));
    }

    #[test]
    fn underline_menu_has_an_underline_color_picker() {
        let m = RibbonModel::word();
        let (_, _, underline) = m
            .controls()
            .find(|(_, _, c)| c.id == "home.font.underline")
            .expect("Underline control");
        let ControlKind::Split { menu, .. } = &underline.kind else {
            panic!("Underline is a split button");
        };
        let picker = menu.items.iter().find_map(|item| match item {
            MenuItem::Submenu { label, menu, .. } if *label == "Underline Color" => {
                menu.items.first()
            }
            _ => None,
        });
        assert_eq!(
            picker,
            Some(&MenuItem::ColorPicker(ColorTarget::UnderlineColor))
        );
        assert!(
            underline
                .commands()
                .contains(&C::UnderlineColor(crate::command::ColorChoice::Automatic)),
            "the picker's command is reachable (consistency test, supports())"
        );
        assert!(
            !underline.commands().contains(&C::MoreColors),
            "no dead-end 'Underline Color...' entry"
        );
    }

    #[test]
    fn margin_gallery_details_match_word() {
        let items = margin_items();
        match &items[1] {
            MenuItem::Rich { label, detail, .. } => {
                assert_eq!(*label, "Narrow");
                assert!(detail.contains("Top: 0.5\""), "{detail}");
            }
            other => panic!("{other:?}"),
        }
        match &items[4] {
            MenuItem::Rich { detail, .. } => assert!(detail.contains("Inside: 1.25\"")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn tab_names_parse() {
        assert_eq!(TabId::parse("Table-Design"), Some(TabId::TableDesign));
        assert_eq!(TabId::parse("header&footer"), Some(TabId::HeaderFooter));
        assert_eq!(TabId::parse("nope"), None);
    }

    #[test]
    fn spin_fields_issue_their_commands() {
        assert_eq!(SpinField::IndentLeft.command(36.0), C::SetIndentLeft(36.0));
        assert_eq!(SpinField::SpaceAfter.command(8.0), C::SetSpaceAfter(8.0));
        assert!(SpinField::IndentLeft.is_length());
        assert!(!SpinField::SpaceBefore.is_length());
    }
}
