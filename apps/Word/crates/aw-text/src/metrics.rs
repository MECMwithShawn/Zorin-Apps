//! Vertical font metrics and Word's "single" line height (research/GAPS.md §2.1).
//!
//! ```text
//! single(face, requested_family, size_pt):
//!   if let Some(em) = WORD_LINE_EM.get(requested_family) { em * size_pt }
//!   else if USE_TYPO_METRICS { (typoAsc - typoDesc + typoLineGap) / upm * size_pt }
//!   else { (winAscent + winDescent + max(0, hhea extent - win extent)) / upm * size_pt }
//! ascent = the same metric set's ascender share of `single`
//! ```
//!
//! For an override the "metric set" is whichever of the face's two sets (typo, GDI) has the
//! extent closest to Word's value, so a substitute with matching metrics places its baseline
//! exactly where its own metrics put it. Line gap / external leading goes below the baseline.

use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

use crate::LineMetrics;

/// One ascender/descender/gap triple in font units; `desc` is positive (below baseline).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VerticalSet {
    pub(crate) asc: f32,
    pub(crate) desc: f32,
    pub(crate) gap: f32,
}

impl VerticalSet {
    fn total(&self) -> f32 {
        self.asc + self.desc + self.gap
    }

    fn is_sane(&self) -> bool {
        self.asc.is_finite()
            && self.desc.is_finite()
            && self.gap.is_finite()
            && self.asc + self.desc > 0.0
    }
}

/// Raw vertical metrics of a face in font units (y up, as stored in the font).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RawMetrics {
    pub(crate) upm: f32,
    /// OS/2 typo ascender / descender / line gap.
    pub(crate) typo: VerticalSet,
    /// GDI TEXTMETRIC: win ascent / win descent / external leading
    /// (`max(0, hhea extent - win extent)`).
    pub(crate) gdi: VerticalSet,
    /// OS/2 fsSelection bit 7.
    pub(crate) use_typo: bool,
    /// post.underlinePosition: top of the underline stroke, y up (negative = below).
    pub(crate) underline_position: f32,
    pub(crate) underline_thickness: f32,
    /// OS/2 yStrikeoutPosition: top of the strikeout stroke, y up.
    pub(crate) strikeout_position: f32,
    pub(crate) strikeout_thickness: f32,
    pub(crate) cap_height: f32,
    pub(crate) x_height: f32,
}

impl RawMetrics {
    /// Metrics used for the built-in empty face (no fonts installed): a 1000-unit em with an
    /// 800/200 split.
    pub(crate) fn fallback() -> Self {
        let set = VerticalSet {
            asc: 800.0,
            desc: 200.0,
            gap: 0.0,
        };
        Self {
            upm: 1000.0,
            typo: set,
            gdi: set,
            use_typo: false,
            underline_position: -100.0,
            underline_thickness: 50.0,
            strikeout_position: 300.0,
            strikeout_thickness: 50.0,
            cap_height: 700.0,
            x_height: 500.0,
        }
    }

    /// Read head/hhea/OS2/post. Missing or nonsensical tables fall back to derived values;
    /// this never fails.
    pub(crate) fn read(font: &FontRef<'_>) -> Self {
        let upm = font
            .head()
            .map(|h| h.units_per_em())
            .ok()
            .filter(|u| (16..=16384).contains(u))
            .map(f32::from)
            .unwrap_or(1000.0);
        let em = |f: f32| f * upm;

        let hhea = font
            .hhea()
            .ok()
            .map(|h| VerticalSet {
                asc: f32::from(h.ascender().to_i16()),
                desc: f32::from(h.descender().to_i16()).abs(),
                gap: f32::from(h.line_gap().to_i16()).max(0.0),
            })
            .filter(VerticalSet::is_sane)
            .or_else(|| {
                font.head().ok().map(|h| VerticalSet {
                    asc: f32::from(h.y_max()),
                    desc: f32::from(h.y_min()).abs(),
                    gap: 0.0,
                })
            })
            .filter(VerticalSet::is_sane)
            .unwrap_or(VerticalSet {
                asc: em(0.8),
                desc: em(0.2),
                gap: 0.0,
            });

        let os2 = font.os2().ok();
        let typo = os2
            .as_ref()
            .map(|o| VerticalSet {
                asc: f32::from(o.s_typo_ascender()),
                desc: f32::from(o.s_typo_descender()).abs(),
                gap: f32::from(o.s_typo_line_gap()).max(0.0),
            })
            .filter(VerticalSet::is_sane)
            .unwrap_or(hhea);
        let (win_asc, win_desc) = os2
            .as_ref()
            .map(|o| (f32::from(o.us_win_ascent()), f32::from(o.us_win_descent())))
            .filter(|(a, d)| a + d > 0.0)
            .unwrap_or((hhea.asc, hhea.desc));
        let external_leading = (hhea.total() - (win_asc + win_desc)).max(0.0);
        let gdi = VerticalSet {
            asc: win_asc,
            desc: win_desc,
            gap: external_leading,
        };
        let use_typo = os2
            .as_ref()
            .is_some_and(|o| o.fs_selection().bits() & (1 << 7) != 0);

        let glyph_top = |ch: char| -> Option<f32> {
            let gid = font.charmap().map(ch)?;
            let gm = font.glyph_metrics(
                skrifa::instance::Size::unscaled(),
                skrifa::instance::LocationRef::default(),
            );
            gm.bounds(gid).map(|b| b.y_max).filter(|y| *y > 0.0)
        };
        let cap_height = os2
            .as_ref()
            .and_then(|o| o.s_cap_height())
            .map(f32::from)
            .filter(|v| *v > 0.0)
            .or_else(|| glyph_top('H'))
            .unwrap_or(em(0.7));
        let x_height = os2
            .as_ref()
            .and_then(|o| o.sx_height())
            .map(f32::from)
            .filter(|v| *v > 0.0)
            .or_else(|| glyph_top('x'))
            .unwrap_or(em(0.5));

        let (mut underline_position, mut underline_thickness) = font
            .post()
            .ok()
            .map(|p| {
                (
                    f32::from(p.underline_position().to_i16()),
                    f32::from(p.underline_thickness().to_i16()),
                )
            })
            .unwrap_or((0.0, 0.0));
        if underline_thickness <= 0.0 {
            underline_thickness = em(0.05);
        }
        if underline_position == 0.0 {
            underline_position = -em(0.1);
        }
        let (mut strikeout_position, mut strikeout_thickness) = os2
            .as_ref()
            .map(|o| {
                (
                    f32::from(o.y_strikeout_position()),
                    f32::from(o.y_strikeout_size()),
                )
            })
            .unwrap_or((0.0, 0.0));
        if strikeout_thickness <= 0.0 {
            strikeout_thickness = underline_thickness;
        }
        if strikeout_position <= 0.0 {
            strikeout_position = x_height * 0.5 + strikeout_thickness * 0.5;
        }

        Self {
            upm,
            typo,
            gdi,
            use_typo,
            underline_position,
            underline_thickness,
            strikeout_position,
            strikeout_thickness,
            cap_height,
            x_height,
        }
    }

    /// Line metrics in points at `size_pt`, with Word's em override when known.
    pub(crate) fn line_metrics(&self, size_pt: f32, override_em: Option<f32>) -> LineMetrics {
        let size = if size_pt.is_finite() && size_pt > 0.0 {
            size_pt
        } else {
            0.0
        };
        let scale = size / self.upm;
        let (natural, other) = if self.use_typo {
            (self.typo, self.gdi)
        } else {
            (self.gdi, self.typo)
        };
        let (set, extent) = match override_em.filter(|em| em.is_finite() && *em > 0.0) {
            Some(em) => {
                let target = em * self.upm;
                let set = if (other.total() - target).abs() < (natural.total() - target).abs() {
                    other
                } else {
                    natural
                };
                (set, target)
            }
            None => (natural, natural.total()),
        };
        let single = extent * scale;
        let share = if set.total() > 0.0 {
            set.asc / set.total()
        } else {
            0.8
        };
        let ascent = single * share;
        LineMetrics {
            ascent,
            descent: single - ascent,
            single,
            underline_position: -self.underline_position * scale,
            underline_thickness: self.underline_thickness * scale,
            strikeout_position: -self.strikeout_position * scale,
            strikeout_thickness: self.strikeout_thickness * scale,
            cap_height: self.cap_height * scale,
            x_height: self.x_height * scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(asc: f32, desc: f32, gap: f32) -> VerticalSet {
        VerticalSet { asc, desc, gap }
    }

    /// Carlito's measured tables (rust-stack §4.2).
    fn carlito() -> RawMetrics {
        RawMetrics {
            upm: 2048.0,
            typo: set(1536.0, 512.0, 452.0),
            gdi: set(1950.0, 550.0, 0.0),
            use_typo: false,
            underline_position: -103.0,
            underline_thickness: 194.0,
            strikeout_position: 512.0,
            strikeout_thickness: 134.0,
            cap_height: 1314.0,
            x_height: 978.0,
        }
    }

    /// Intos (Aptos substitute): typo metrics flagged.
    fn intos() -> RawMetrics {
        RawMetrics {
            upm: 2048.0,
            typo: set(1923.0, 577.0, 0.0),
            gdi: set(2068.0, 563.0, 0.0),
            use_typo: true,
            ..carlito()
        }
    }

    #[test]
    fn gdi_rule() {
        let m = carlito().line_metrics(11.0, None);
        assert!((m.single - 13.4277).abs() < 1e-3, "{}", m.single);
        assert!((m.ascent - 1950.0 / 2048.0 * 11.0).abs() < 1e-4);
        assert!((m.ascent + m.descent - m.single).abs() < 1e-5);
    }

    #[test]
    fn typo_rule() {
        let m = intos().line_metrics(12.0, None);
        assert!((m.single - 14.6484).abs() < 1e-3, "{}", m.single);
        assert!((m.ascent - 1923.0 / 2048.0 * 12.0).abs() < 1e-4);
    }

    #[test]
    fn override_picks_closest_set() {
        // Word's Aptos value equals Intos's typo extent: ascent is the typo ascender.
        let m = intos().line_metrics(12.0, Some(2500.0 / 2048.0));
        assert!((m.single - 14.6484).abs() < 1e-3);
        assert!((m.ascent - 1923.0 / 2048.0 * 12.0).abs() < 1e-4);
        // A Cambria-like override equal to the GDI extent uses the win ascent share.
        let caladea = RawMetrics {
            upm: 1000.0,
            typo: set(900.0, 250.0, 0.0),
            gdi: set(1050.0, 250.0, 0.0),
            use_typo: true,
            ..carlito()
        };
        let m = caladea.line_metrics(11.0, Some(1.3));
        assert!((m.single - 14.3).abs() < 1e-4);
        assert!((m.ascent - 1.05 * 11.0).abs() < 1e-4);
        // Without the override the typo rule applies.
        assert!((caladea.line_metrics(11.0, None).single - 12.65).abs() < 1e-4);
    }

    #[test]
    fn decorations_are_y_down() {
        let m = carlito().line_metrics(2048.0, None);
        assert!((m.underline_position - 103.0).abs() < 1e-3); // below the baseline
        assert!((m.underline_thickness - 194.0).abs() < 1e-3);
        assert!((m.strikeout_position + 512.0).abs() < 1e-3); // above the baseline
        assert!((m.cap_height - 1314.0).abs() < 1e-3);
        assert!((m.x_height - 978.0).abs() < 1e-3);
    }

    #[test]
    fn bad_sizes_give_zero() {
        for s in [f32::NAN, -3.0, 0.0, f32::INFINITY] {
            let m = carlito().line_metrics(s, None);
            assert_eq!(m.single, 0.0);
            assert_eq!(m.ascent, 0.0);
        }
        let m = carlito().line_metrics(10.0, Some(f32::NAN));
        assert!((m.single - 2500.0 / 2048.0 * 10.0).abs() < 1e-4);
    }

    #[test]
    fn fallback_metrics_are_sane() {
        let m = RawMetrics::fallback().line_metrics(10.0, None);
        assert!((m.single - 10.0).abs() < 1e-5);
        assert!((m.ascent - 8.0).abs() < 1e-5);
        assert!(m.underline_position > 0.0);
        assert!(m.strikeout_position < 0.0);
    }
}
