//! harfrust shaping of single-face, single-direction runs, in font units.

use std::panic::{AssertUnwindSafe, catch_unwind};

use harfrust::{Direction, Feature, Script, ShapeOptions, ShapePlan, Tag, UnicodeBuffer, script};

use crate::ShapeFeatures;
use crate::face::LoadedFace;

/// A shaped glyph in font units (scaled to points by the caller).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnitGlyph {
    pub(crate) gid: u16,
    pub(crate) cluster: u32,
    pub(crate) x_advance: i32,
    pub(crate) x_offset: i32,
    pub(crate) y_offset: i32,
}

/// Scripts whose shaping does not depend on `liga`/`clig`/`calt`/`kern`, so Word's
/// "typography off" defaults can be applied by switching those features off. Complex
/// scripts (Arabic, Hebrew, Indic, Southeast Asian...) keep HarfBuzz's defaults: fonts put
/// required joining and conjunct forms in those lookups, and Word itself never disables
/// them there.
fn is_simple_script(script: Option<Script>) -> bool {
    match script {
        None => true,
        Some(s) => [
            script::LATIN,
            script::GREEK,
            script::CYRILLIC,
            script::ARMENIAN,
            script::GEORGIAN,
            script::HAN,
            script::HIRAGANA,
            script::KATAKANA,
            script::HANGUL,
            script::BOPOMOFO,
            script::COMMON,
            script::INHERITED,
            script::UNKNOWN,
        ]
        .contains(&s),
    }
}

/// The harfrust feature list for `f`.
///
/// `kern`, `liga`, `clig` and `calt` are always stated explicitly for simple scripts
/// (HarfBuzz enables all four by default; GAPS.md §1.3 C6). For complex scripts only the
/// features that are requested on are added. `hlig`/`dlig` are added when on, then `extra`
/// in order (a later entry overrides an earlier one for the same tag).
pub(crate) fn build_features(f: &ShapeFeatures, simple_script: bool) -> Vec<Feature> {
    let mut out = Vec::with_capacity(6 + f.extra.len());
    let mut push = |tag: &[u8; 4], on: bool| {
        if on || simple_script {
            out.push(Feature::new(Tag::new(tag), u32::from(on), ..));
        }
    };
    push(b"kern", f.kern);
    push(b"liga", f.liga);
    push(b"clig", f.clig);
    push(b"calt", f.calt);
    if f.hlig {
        out.push(Feature::new(Tag::new(b"hlig"), 1, ..));
    }
    if f.dlig {
        out.push(Feature::new(Tag::new(b"dlig"), 1, ..));
    }
    for (tag, value) in &f.extra {
        out.push(Feature::new(Tag::new(tag), *value, ..));
    }
    out
}

/// One `.notdef` per char, half an em wide: used when a face cannot shape at all.
pub(crate) fn notdef_run(text: &str, upm: u16) -> Vec<UnitGlyph> {
    text.char_indices()
        .map(|(i, _)| UnitGlyph {
            gid: 0,
            cluster: u32::try_from(i).unwrap_or(u32::MAX),
            x_advance: i32::from(upm / 2),
            x_offset: 0,
            y_offset: 0,
        })
        .collect()
}

/// Shape `text` with `face`. Glyphs come back in visual order (reversed for RTL), clusters
/// are byte offsets into `text`, positions are font units with y up.
pub(crate) fn shape_units(
    face: &LoadedFace,
    text: &str,
    features: &ShapeFeatures,
) -> Vec<UnitGlyph> {
    if text.is_empty() {
        return Vec::new();
    }
    let result = catch_unwind(AssertUnwindSafe(|| shape_inner(face, text, features)));
    match result {
        Ok(Some(glyphs)) => glyphs,
        Ok(None) | Err(_) => {
            log::warn!(
                "aw-text: shaping failed; drawing .notdef for {} chars",
                text.chars().count()
            );
            notdef_run(text, face.upm)
        }
    }
}

fn shape_inner(face: &LoadedFace, text: &str, features: &ShapeFeatures) -> Option<Vec<UnitGlyph>> {
    let font = face.font_ref()?;
    let shaper = face.shaper_data().shaper(&font).build();
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    let direction = if features.rtl {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    };
    buffer.set_direction(direction);
    buffer.guess_segment_properties();
    let guessed = buffer.script();
    let script = (guessed != script::UNKNOWN).then_some(guessed);
    let feats = build_features(features, is_simple_script(script));
    let plan = face.plan(direction, script, &feats, || {
        ShapePlan::new(&shaper, direction, script, None, &feats)
    });
    let out = shaper.shape(
        buffer,
        ShapeOptions::new().plan(Some(&plan)).features(&feats),
    );
    Some(
        out.glyph_infos()
            .iter()
            .zip(out.glyph_positions())
            .map(|(info, pos)| UnitGlyph {
                gid: u16::try_from(info.glyph_id).unwrap_or(0),
                cluster: info.cluster,
                x_advance: pos.x_advance,
                x_offset: pos.x_offset,
                y_offset: pos.y_offset,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(v: &[Feature]) -> Vec<(String, u32)> {
        v.iter()
            .map(|f| {
                (
                    String::from_utf8_lossy(&f.tag.to_be_bytes()).into_owned(),
                    f.value,
                )
            })
            .collect()
    }

    #[test]
    fn defaults_turn_typography_off() {
        let f = build_features(&ShapeFeatures::default(), true);
        assert_eq!(
            tags(&f),
            vec![
                ("kern".into(), 0),
                ("liga".into(), 0),
                ("clig".into(), 0),
                ("calt".into(), 0)
            ]
        );
    }

    #[test]
    fn requested_features_on() {
        let sf = ShapeFeatures {
            kern: true,
            liga: true,
            dlig: true,
            extra: vec![(*b"ss01", 1), (*b"tnum", 1)],
            ..ShapeFeatures::default()
        };
        let f = build_features(&sf, true);
        assert_eq!(
            tags(&f),
            vec![
                ("kern".into(), 1),
                ("liga".into(), 1),
                ("clig".into(), 0),
                ("calt".into(), 0),
                ("dlig".into(), 1),
                ("ss01".into(), 1),
                ("tnum".into(), 1),
            ]
        );
    }

    #[test]
    fn complex_scripts_keep_defaults() {
        let f = build_features(&ShapeFeatures::default(), false);
        assert!(f.is_empty());
        let sf = ShapeFeatures {
            kern: true,
            ..ShapeFeatures::default()
        };
        assert_eq!(tags(&build_features(&sf, false)), vec![("kern".into(), 1)]);
    }

    #[test]
    fn simple_scripts() {
        assert!(is_simple_script(None));
        assert!(is_simple_script(Some(script::LATIN)));
        assert!(is_simple_script(Some(script::HAN)));
        assert!(!is_simple_script(Some(script::ARABIC)));
        assert!(!is_simple_script(Some(script::HEBREW)));
        assert!(!is_simple_script(Some(script::DEVANAGARI)));
    }

    #[test]
    fn notdef_run_clusters() {
        let run = notdef_run("aé中", 1000);
        assert_eq!(
            run.iter().map(|g| g.cluster).collect::<Vec<_>>(),
            vec![0, 1, 3]
        );
        assert!(run.iter().all(|g| g.gid == 0 && g.x_advance == 500));
    }
}
