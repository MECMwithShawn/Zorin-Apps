//! Word's colour pickers: the Office 2023+ theme grid (10 columns × 6 rows), the Standard
//! Colors row and the highlighter palette (research/word-features.md §3.3–§3.4).
//!
//! The grid values are precomputed with Word's tint/shade algorithm (MS-OE376: HSL, floor)
//! so the picker never depends on the document engine; a unit test re-derives every swatch
//! from its base colour to guard against typos.

use aw_model::{Highlight, ThemeColor};

use crate::command::ColorChoice;

/// One swatch of the theme grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSwatch {
    pub slot: ThemeColor,
    /// `w:themeTint` (lighter variants).
    pub tint: Option<u8>,
    /// `w:themeShade` (darker variants).
    pub shade: Option<u8>,
    /// Word's cached `w:val`.
    pub rgb: u32,
    /// Tooltip variant text ("Lighter 80%"); empty for the base row.
    pub variant: &'static str,
}

impl ThemeSwatch {
    /// The choice this swatch applies.
    pub fn choice(&self) -> ColorChoice {
        ColorChoice::Theme {
            color: self.slot,
            tint: self.tint,
            shade: self.shade,
            rgb: self.rgb,
        }
    }
}

/// A column of the theme grid: the base colour and its five variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeColumn {
    /// Tooltip name ("Blue, Accent 1").
    pub name: &'static str,
    pub base: ThemeSwatch,
    pub variants: [ThemeSwatch; 5],
}

impl ThemeColumn {
    /// Tooltip for a swatch: "Blue, Accent 1, Lighter 80%".
    pub fn tooltip(&self, swatch: &ThemeSwatch) -> String {
        if swatch.variant.is_empty() {
            self.name.to_owned()
        } else {
            format!("{}, {}", self.name, swatch.variant)
        }
    }
}

const fn base(slot: ThemeColor, rgb: u32) -> ThemeSwatch {
    ThemeSwatch {
        slot,
        tint: None,
        shade: None,
        rgb,
        variant: "",
    }
}

const fn tint(slot: ThemeColor, t: u8, rgb: u32, variant: &'static str) -> ThemeSwatch {
    ThemeSwatch {
        slot,
        tint: Some(t),
        shade: None,
        rgb,
        variant,
    }
}

const fn shade(slot: ThemeColor, s: u8, rgb: u32, variant: &'static str) -> ThemeSwatch {
    ThemeSwatch {
        slot,
        tint: None,
        shade: Some(s),
        rgb,
        variant,
    }
}

const fn accent(slot: ThemeColor, name: &'static str, b: u32, v: [u32; 5]) -> ThemeColumn {
    ThemeColumn {
        name,
        base: base(slot, b),
        variants: [
            tint(slot, 0x33, v[0], "Lighter 80%"),
            tint(slot, 0x66, v[1], "Lighter 60%"),
            tint(slot, 0x99, v[2], "Lighter 40%"),
            shade(slot, 0xBF, v[3], "Darker 25%"),
            shade(slot, 0x80, v[4], "Darker 50%"),
        ],
    }
}

/// The Office 2023+ theme grid, column by column (word-features §3.3).
pub const THEME_GRID: [ThemeColumn; 10] = {
    use ThemeColor as T;
    [
        ThemeColumn {
            name: "White, Background 1",
            base: base(T::Background1, 0xFFFFFF),
            variants: [
                shade(T::Background1, 0xF2, 0xF2F2F2, "Darker 5%"),
                shade(T::Background1, 0xD9, 0xD9D9D9, "Darker 15%"),
                shade(T::Background1, 0xBF, 0xBFBFBF, "Darker 25%"),
                shade(T::Background1, 0xA6, 0xA6A6A6, "Darker 35%"),
                shade(T::Background1, 0x80, 0x808080, "Darker 50%"),
            ],
        },
        ThemeColumn {
            name: "Black, Text 1",
            base: base(T::Text1, 0x000000),
            variants: [
                tint(T::Text1, 0x80, 0x7F7F7F, "Lighter 50%"),
                tint(T::Text1, 0xA6, 0x595959, "Lighter 35%"),
                tint(T::Text1, 0xBF, 0x404040, "Lighter 25%"),
                tint(T::Text1, 0xD9, 0x262626, "Lighter 15%"),
                tint(T::Text1, 0xF2, 0x0D0D0D, "Lighter 5%"),
            ],
        },
        ThemeColumn {
            name: "Light Gray, Background 2",
            base: base(T::Background2, 0xE8E8E8),
            variants: [
                shade(T::Background2, 0xE6, 0xD1D1D1, "Darker 10%"),
                shade(T::Background2, 0xBF, 0xADADAD, "Darker 25%"),
                shade(T::Background2, 0x80, 0x747474, "Darker 50%"),
                shade(T::Background2, 0x40, 0x3A3A3A, "Darker 75%"),
                shade(T::Background2, 0x1A, 0x171717, "Darker 90%"),
            ],
        },
        ThemeColumn {
            name: "Dark Blue, Text 2",
            base: base(T::Text2, 0x0E2841),
            variants: [
                tint(T::Text2, 0x1A, 0xDAE9F7, "Lighter 90%"),
                tint(T::Text2, 0x40, 0xA5C9EB, "Lighter 75%"),
                tint(T::Text2, 0x80, 0x4C94D8, "Lighter 50%"),
                tint(T::Text2, 0xBF, 0x215E9A, "Lighter 25%"),
                tint(T::Text2, 0xE6, 0x153D63, "Lighter 10%"),
            ],
        },
        accent(
            T::Accent1,
            "Blue, Accent 1",
            0x156082,
            [0xC1E4F5, 0x83CAEB, 0x45B0E1, 0x0F4761, 0x0A3041],
        ),
        accent(
            T::Accent2,
            "Orange, Accent 2",
            0xE97132,
            [0xFAE2D6, 0xF6C6AD, 0xF1A984, 0xBF4F14, 0x80350D],
        ),
        accent(
            T::Accent3,
            "Green, Accent 3",
            0x196B24,
            [0xC1F0C8, 0x84E291, 0x47D45A, 0x12501A, 0x0C3512],
        ),
        accent(
            T::Accent4,
            "Blue, Accent 4",
            0x0F9ED5,
            [0xCAEDFB, 0x95DCF7, 0x60CBF3, 0x0B769F, 0x074F6A],
        ),
        accent(
            T::Accent5,
            "Purple, Accent 5",
            0xA02B93,
            [0xF1CEEE, 0xE49EDD, 0xD76DCC, 0x77206E, 0x501549],
        ),
        accent(
            T::Accent6,
            "Green, Accent 6",
            0x4EA72E,
            [0xD9F2D0, 0xB3E5A1, 0x8ED873, 0x3A7D22, 0x275317],
        ),
    ]
};

/// The Standard Colors row.
pub const STANDARD_COLORS: [(u32, &str); 10] = [
    (0xC00000, "Dark Red"),
    (0xFF0000, "Red"),
    (0xFFC000, "Orange"),
    (0xFFFF00, "Yellow"),
    (0x92D050, "Light Green"),
    (0x00B050, "Green"),
    (0x00B0F0, "Light Blue"),
    (0x0070C0, "Blue"),
    (0x002060, "Dark Blue"),
    (0x7030A0, "Purple"),
];

/// The highlighter grid: 5 columns × 3 rows, in Word's order.
pub fn highlight_grid() -> [[Highlight; 5]; 3] {
    let p = Highlight::PICKER;
    [
        [p[0], p[1], p[2], p[3], p[4]],
        [p[5], p[6], p[7], p[8], p[9]],
        [p[10], p[11], p[12], p[13], p[14]],
    ]
}

/// Parse a highlight name stored in settings (`w:highlight` values), defaulting to yellow.
pub fn highlight_from_name(name: &str) -> Highlight {
    Highlight::from_ooxml(name)
        .filter(|h| *h != Highlight::None)
        .unwrap_or(Highlight::Yellow)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MS-OE376 tint/shade: HSL, `L' = L*s/255` (shade), `L' = L*t/255 + (1 - t/255)` (tint),
    /// channels floored. Implemented here independently of the engine.
    fn tint_shade(rgb: u32, t: Option<u8>, s: Option<u8>) -> u32 {
        let (r, g, b) = (
            ((rgb >> 16) & 0xFF) as f64 / 255.0,
            ((rgb >> 8) & 0xFF) as f64 / 255.0,
            (rgb & 0xFF) as f64 / 255.0,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) / 2.0;
        let d = max - min;
        let (h, sat) = if d == 0.0 {
            (0.0, 0.0)
        } else {
            let sat = if l > 0.5 {
                d / (2.0 - max - min)
            } else {
                d / (max + min)
            };
            let h = if max == r {
                ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
            } else if max == g {
                ((b - r) / d + 2.0) / 6.0
            } else {
                ((r - g) / d + 4.0) / 6.0
            };
            (h, sat)
        };
        let l = match (t, s) {
            (Some(t), _) => l * f64::from(t) / 255.0 + (1.0 - f64::from(t) / 255.0),
            (None, Some(s)) => l * f64::from(s) / 255.0,
            (None, None) => l,
        };
        let hue = |p: f64, q: f64, mut t: f64| {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        let (r, g, b) = if sat == 0.0 {
            (l, l, l)
        } else {
            let q = if l < 0.5 {
                l * (1.0 + sat)
            } else {
                l + sat - l * sat
            };
            let p = 2.0 * l - q;
            (
                hue(p, q, h + 1.0 / 3.0),
                hue(p, q, h),
                hue(p, q, h - 1.0 / 3.0),
            )
        };
        let ch = |v: f64| ((v * 255.0) + 1e-9).floor().clamp(0.0, 255.0) as u32;
        (ch(r) << 16) | (ch(g) << 8) | ch(b)
    }

    fn close(a: u32, b: u32) -> bool {
        let d = |s: u32| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs();
        d(16) <= 1 && d(8) <= 1 && d(0) <= 1
    }

    #[test]
    fn known_word_values() {
        assert_eq!(tint_shade(0x156082, None, Some(0xBF)), 0x0F4761);
        assert_eq!(tint_shade(0x000000, Some(0xA6), None), 0x595959);
        assert_eq!(tint_shade(0x000000, Some(0xBF), None), 0x404040);
    }

    #[test]
    fn every_swatch_matches_its_base_colour() {
        for column in &THEME_GRID {
            for v in &column.variants {
                assert_eq!(v.slot, column.base.slot);
                let derived = tint_shade(column.base.rgb, v.tint, v.shade);
                assert!(
                    close(derived, v.rgb),
                    "{} {}: table {:06X}, derived {derived:06X}",
                    column.name,
                    v.variant,
                    v.rgb
                );
            }
        }
    }

    #[test]
    fn grid_shape_and_tooltips() {
        assert_eq!(THEME_GRID.len(), 10);
        assert_eq!(
            THEME_GRID[4].tooltip(&THEME_GRID[4].variants[0]),
            "Blue, Accent 1, Lighter 80%"
        );
        assert_eq!(THEME_GRID[4].tooltip(&THEME_GRID[4].base), "Blue, Accent 1");
        let flat: Vec<_> = highlight_grid().iter().flatten().copied().collect();
        assert_eq!(flat.len(), 15);
        assert_eq!(flat[0], Highlight::Yellow);
        assert_eq!(highlight_from_name("darkCyan"), Highlight::Teal);
        assert_eq!(highlight_from_name("none"), Highlight::Yellow);
        assert_eq!(highlight_from_name("garbage"), Highlight::Yellow);
    }
}
