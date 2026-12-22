//! Colours: explicit RGB, `auto`, theme references and highlight names.

/// 0xRRGGBB.
pub type Rgb = u32;

/// The `w:val` part of a colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorVal {
    /// `auto`: black on light backgrounds, white on dark shading (resolved at render time).
    #[default]
    Auto,
    Rgb(Rgb),
}

/// Theme colour slots (`ST_ThemeColor`). Order matches `Theme::colors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeColor {
    Dark1,
    Light1,
    Dark2,
    Light2,
    Accent1,
    Accent2,
    Accent3,
    Accent4,
    Accent5,
    Accent6,
    Hyperlink,
    FollowedHyperlink,
    /// `text1` / `background1` / `text2` / `background2` map through
    /// `w:clrSchemeMapping`; the default mapping is text1=dark1, background1=light1, ...
    Text1,
    Background1,
    Text2,
    Background2,
}

impl ThemeColor {
    pub fn from_ooxml(s: &str) -> Option<Self> {
        Some(match s {
            "dark1" => Self::Dark1,
            "light1" => Self::Light1,
            "dark2" => Self::Dark2,
            "light2" => Self::Light2,
            "accent1" => Self::Accent1,
            "accent2" => Self::Accent2,
            "accent3" => Self::Accent3,
            "accent4" => Self::Accent4,
            "accent5" => Self::Accent5,
            "accent6" => Self::Accent6,
            "hyperlink" => Self::Hyperlink,
            "followedHyperlink" => Self::FollowedHyperlink,
            "text1" => Self::Text1,
            "background1" => Self::Background1,
            "text2" => Self::Text2,
            "background2" => Self::Background2,
            _ => return None,
        })
    }

    pub fn as_ooxml(self) -> &'static str {
        match self {
            Self::Dark1 => "dark1",
            Self::Light1 => "light1",
            Self::Dark2 => "dark2",
            Self::Light2 => "light2",
            Self::Accent1 => "accent1",
            Self::Accent2 => "accent2",
            Self::Accent3 => "accent3",
            Self::Accent4 => "accent4",
            Self::Accent5 => "accent5",
            Self::Accent6 => "accent6",
            Self::Hyperlink => "hyperlink",
            Self::FollowedHyperlink => "followedHyperlink",
            Self::Text1 => "text1",
            Self::Background1 => "background1",
            Self::Text2 => "text2",
            Self::Background2 => "background2",
        }
    }
}

/// `w:themeColor` + `w:themeTint` / `w:themeShade` (0..=255).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThemeColorRef {
    pub color: ThemeColor,
    pub tint: Option<u8>,
    pub shade: Option<u8>,
}

/// A complete colour reference as written in `w:color` (also used for borders/shading).
///
/// When `theme` is set it wins when rendering; `val` is Word's cached value and is always
/// written back so other readers see the same colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorRef {
    pub val: ColorVal,
    pub theme: Option<ThemeColorRef>,
}

impl ColorRef {
    pub const AUTO: ColorRef = ColorRef {
        val: ColorVal::Auto,
        theme: None,
    };

    pub fn rgb(rgb: Rgb) -> Self {
        Self {
            val: ColorVal::Rgb(rgb),
            theme: None,
        }
    }
}

/// `w:highlight` values (ST_HighlightColor). Word's highlighter offers the first 15.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Highlight {
    Yellow,
    BrightGreen,
    Turquoise,
    Pink,
    Blue,
    Red,
    DarkBlue,
    Teal,
    Green,
    Violet,
    DarkRed,
    DarkYellow,
    DarkGray,
    LightGray,
    Black,
    White,
    /// `none`: explicitly no highlight (overrides a style).
    None,
}

impl Highlight {
    pub const PICKER: [Highlight; 15] = [
        Highlight::Yellow,
        Highlight::BrightGreen,
        Highlight::Turquoise,
        Highlight::Pink,
        Highlight::Blue,
        Highlight::Red,
        Highlight::DarkBlue,
        Highlight::Teal,
        Highlight::Green,
        Highlight::Violet,
        Highlight::DarkRed,
        Highlight::DarkYellow,
        Highlight::DarkGray,
        Highlight::LightGray,
        Highlight::Black,
    ];

    pub fn from_ooxml(s: &str) -> Option<Self> {
        Some(match s {
            "yellow" => Self::Yellow,
            "green" => Self::BrightGreen,
            "cyan" => Self::Turquoise,
            "magenta" => Self::Pink,
            "blue" => Self::Blue,
            "red" => Self::Red,
            "darkBlue" => Self::DarkBlue,
            "darkCyan" => Self::Teal,
            "darkGreen" => Self::Green,
            "darkMagenta" => Self::Violet,
            "darkRed" => Self::DarkRed,
            "darkYellow" => Self::DarkYellow,
            "darkGray" => Self::DarkGray,
            "lightGray" => Self::LightGray,
            "black" => Self::Black,
            "white" => Self::White,
            "none" => Self::None,
            _ => return None,
        })
    }

    pub fn as_ooxml(self) -> &'static str {
        match self {
            Self::Yellow => "yellow",
            Self::BrightGreen => "green",
            Self::Turquoise => "cyan",
            Self::Pink => "magenta",
            Self::Blue => "blue",
            Self::Red => "red",
            Self::DarkBlue => "darkBlue",
            Self::Teal => "darkCyan",
            Self::Green => "darkGreen",
            Self::Violet => "darkMagenta",
            Self::DarkRed => "darkRed",
            Self::DarkYellow => "darkYellow",
            Self::DarkGray => "darkGray",
            Self::LightGray => "lightGray",
            Self::Black => "black",
            Self::White => "white",
            Self::None => "none",
        }
    }

    /// Display name used in Word's highlighter menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::Yellow => "Yellow",
            Self::BrightGreen => "Bright Green",
            Self::Turquoise => "Turquoise",
            Self::Pink => "Pink",
            Self::Blue => "Blue",
            Self::Red => "Red",
            Self::DarkBlue => "Dark Blue",
            Self::Teal => "Teal",
            Self::Green => "Green",
            Self::Violet => "Violet",
            Self::DarkRed => "Dark Red",
            Self::DarkYellow => "Dark Yellow",
            Self::DarkGray => "Gray-50%",
            Self::LightGray => "Gray-25%",
            Self::Black => "Black",
            Self::White => "White",
            Self::None => "No Color",
        }
    }

    /// RGB used when painting; `None` for `Highlight::None`.
    pub fn rgb(self) -> Option<Rgb> {
        Some(match self {
            Self::Yellow => 0xFFFF00,
            Self::BrightGreen => 0x00FF00,
            Self::Turquoise => 0x00FFFF,
            Self::Pink => 0xFF00FF,
            Self::Blue => 0x0000FF,
            Self::Red => 0xFF0000,
            Self::DarkBlue => 0x000080,
            Self::Teal => 0x008080,
            Self::Green => 0x008000,
            Self::Violet => 0x800080,
            Self::DarkRed => 0x800000,
            Self::DarkYellow => 0x808000,
            Self::DarkGray => 0x808080,
            Self::LightGray => 0xC0C0C0,
            Self::Black => 0x000000,
            Self::White => 0xFFFFFF,
            Self::None => return None,
        })
    }
}

/// Apply Word's theme tint/shade to an RGB value (MS-OE376 HSL algorithm, channels
/// floored). `tint`/`shade` are the raw 0..=255 attribute values.
///
/// Implemented in `resolve.rs`'s companion code; see research/word-features.md and
/// research/docx-format.md for the verified algorithm and test vectors
/// (accent1 156082 + shade BF = 0F4761).
pub fn apply_tint_shade(rgb: Rgb, tint: Option<u8>, shade: Option<u8>) -> Rgb {
    crate::resolve::tint_shade_impl(rgb, tint, shade)
}
