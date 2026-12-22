//! A parsed face: font bytes, raw metrics, design class and the per-face shaping caches.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use harfrust::{Direction, Feature, Script, ShapePlan, ShaperData, Tag};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

use crate::FontData;
use crate::metrics::RawMetrics;
use crate::word_fonts::{FontClass, class_from_name};

/// Shape plans kept per face (direction x script x feature set combinations in use).
const MAX_PLANS_PER_FACE: usize = 32;

/// Why a face could not be loaded.
#[derive(Debug)]
pub(crate) enum FaceError {
    /// The bytes are not a font (or the collection index is out of range).
    Parse,
    /// The shaper panicked while building its tables (malformed font).
    Shaper,
}

/// Identity of a cached shape plan: all our features are global, so tag + value suffice.
#[derive(Clone, PartialEq, Eq)]
struct PlanKey {
    direction: Direction,
    script: Option<Script>,
    features: Vec<(u32, u32)>,
}

/// A loaded, immutable face shared by every `FaceId` that draws with it.
pub(crate) struct LoadedFace {
    pub(crate) data: FontData,
    pub(crate) index: u32,
    pub(crate) upm: u16,
    pub(crate) raw: RawMetrics,
    pub(crate) class: FontClass,
    /// Has colour glyph tables (CBDT/sbix/COLR): its glyphs cannot be drawn as outlines.
    pub(crate) color: bool,
    /// Has glyf/CFF/CFF2 outlines.
    pub(crate) has_outlines: bool,
    shaper_data: ShaperData,
    plans: Mutex<Vec<(PlanKey, Arc<ShapePlan>)>>,
}

impl LoadedFace {
    /// Parse face `index` of `data`. `family` and `monospaced` come from the font database
    /// and feed the design-class heuristic.
    pub(crate) fn parse(
        data: FontData,
        index: u32,
        family: &str,
        monospaced: bool,
    ) -> Result<Self, FaceError> {
        let font = FontRef::from_index(&data, index).map_err(|_| FaceError::Parse)?;
        // A face without a usable cmap or head is not a text font we can work with.
        font.head().map_err(|_| FaceError::Parse)?;
        let raw = RawMetrics::read(&font);
        let upm = raw.upm as u16;
        let class = classify(&font, family, monospaced);
        let color = [b"CBDT", b"sbix", b"COLR"]
            .iter()
            .any(|t| font.table_data(Tag::new(t)).is_some());
        let has_outlines = font.outline_glyphs().format().is_some();
        let shaper_data = catch_unwind(AssertUnwindSafe(|| ShaperData::new(&font)))
            .map_err(|_| FaceError::Shaper)?;
        Ok(Self {
            data: data.clone(),
            index,
            upm,
            raw,
            class,
            color,
            has_outlines,
            shaper_data,
            plans: Mutex::new(Vec::new()),
        })
    }

    /// A fresh `FontRef` over the shared bytes (cheap: reads the table directory).
    pub(crate) fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(&self.data, self.index).ok()
    }

    /// Nominal glyph for `ch` (0 = notdef).
    pub(crate) fn glyph_id(&self, ch: char) -> u16 {
        self.font_ref()
            .and_then(|f| f.charmap().map(ch))
            .and_then(|g| u16::try_from(g.to_u32()).ok())
            .unwrap_or(0)
    }

    /// The face has a drawable glyph for `ch`.
    pub(crate) fn covers(&self, ch: char) -> bool {
        !self.color && self.has_outlines && self.glyph_id(ch) != 0
    }

    pub(crate) fn shaper_data(&self) -> &ShaperData {
        &self.shaper_data
    }

    /// Cached shape plan for (direction, script, features), built by `build` on a miss.
    pub(crate) fn plan(
        &self,
        direction: Direction,
        script: Option<Script>,
        features: &[Feature],
        build: impl FnOnce() -> ShapePlan,
    ) -> Arc<ShapePlan> {
        let key = PlanKey {
            direction,
            script,
            features: features
                .iter()
                .map(|f| (u32::from_be_bytes(f.tag.to_be_bytes()), f.value))
                .collect(),
        };
        {
            let plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, plan)) = plans.iter().find(|(k, _)| *k == key) {
                return plan.clone();
            }
        }
        let plan = Arc::new(build());
        let mut plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
        if plans.len() >= MAX_PLANS_PER_FACE {
            plans.remove(0);
        }
        plans.push((key, plan.clone()));
        plan
    }
}

/// Sans / serif / mono from (in order) the database's fixed-pitch flag, the family name,
/// OS/2 sFamilyClass and PANOSE; sans when nothing is known.
fn classify(font: &FontRef<'_>, family: &str, monospaced: bool) -> FontClass {
    if monospaced {
        return FontClass::Mono;
    }
    if let Some(class) = class_from_name(family) {
        return class;
    }
    let Ok(os2) = font.os2() else {
        return FontClass::Sans;
    };
    match (os2.s_family_class() >> 8) & 0xFF {
        1..=5 | 7 => return FontClass::Serif,
        8 => return FontClass::Sans,
        _ => {}
    }
    let panose = os2.panose_10();
    if panose.len() == 10 && panose[0] == 2 {
        if panose[3] == 9 {
            return FontClass::Mono;
        }
        match panose[1] {
            2..=10 => return FontClass::Serif,
            11..=15 => return FontClass::Sans,
            _ => {}
        }
    }
    FontClass::Sans
}
