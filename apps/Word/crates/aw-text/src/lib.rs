//! Fonts for Axentra Word: discovery, Word-font substitution, metrics, shaping and glyph
//! rasterisation. GUI-independent (no egui types) so layout and PDF can use it headless.
//!
//! CONTRACT (implemented by the text agent; public signatures are fixed — add, don't change):
//! * `FontSystem` is `Send + Sync`; all methods take `&self` (internal caches use locks).
//! * `resolve` never fails: unknown families go through the alias table
//!   (research/rust-stack.md §3, GAPS.md §2.5: Aptos->Intos, Aptos Display->Intos Display,
//!   Calibri->Carlito, Calibri Light->Carlito26 Light, Cambria->Caladea, Arial->Liberation
//!   Sans, Times New Roman->Liberation Serif, Courier New->Liberation Mono, Georgia->Gelasio,
//!   Verdana->Fauxdana, Segoe UI->Selawik, Symbol/Wingdings->DejaVu Sans / Noto Sans Symbols2)
//!   then fontconfig-like generic fallback (sans).
//! * Bold/italic: pick the real face when present, else flag synthetic emboldening/oblique.
//! * `line_metrics` implements GAPS.md §2.1 (WORD_LINE_EM override keyed by the *requested*
//!   family, else USE_TYPO_METRICS typo extent, else the GDI win rule) and returns ascent so
//!   baselines are placed exactly like Word.
//! * `shape` uses harfrust with the requested features (kern/liga/clig/calt default OFF unless
//!   asked), returns advances in points at `size_pt`, clusters as byte offsets into `text`.
//! * `rasterize` renders an unhinted outline via skrifa + vello_cpu into an 8-bit coverage
//!   mask; `subpixel_x` in [0,1) shifts the outline horizontally.
//! * `map_symbol_char` recodes Symbol/Wingdings private-use bullets (U+F0B7 -> U+2022,
//!   U+F0A7 -> U+25AA, 'o' in Courier New stays 'o', ...) for display.
//!
//! Implementation notes:
//! * Resolution order: the requested family, its aliases ([`word_fonts::ALIASES`]), the
//!   family with a legacy weight suffix split off ("Carlito26 Light" -> Carlito26 at weight
//!   300; such names select one weight and make bold synthetic, as GDI does), the serif or
//!   mono generic chain when the unknown name says "Serif"/"Mono"/..., the generic chain
//!   ([`word_fonts::GENERIC_CHAIN`]) and finally any installed face. Bitmap-only faces
//!   (Noto Color Emoji) are never chosen: they cannot be drawn as outlines. `FaceId(0)` is a
//!   built-in empty face, returned only when no font at all can be loaded.
//! * Within a family: normal width, then the regular/bold side of weight 600, then slope,
//!   then nearest weight (GDI-like: a missing italic is synthesised rather than borrowing
//!   the bold italic face).
//! * A `FaceId` is stable for the lifetime of the `FontSystem` and identifies
//!   (font file, collection index, synthetic bold, synthetic italic).
//! * Caches: resolution and fallback results, shape plans per face, an LRU of shaped runs
//!   (20k entries / 32 MB, in font units, so one entry serves every size; runs over 1 MB
//!   are not cached) and an LRU of glyph masks (32 MB). Faces are loaded lazily on first
//!   resolution.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
};

mod face;
mod lru;
mod metrics;
mod raster;
mod shaping;
mod symbol;
pub mod word_fonts;

pub use lru::LruStats;
pub use word_fonts::FontClass;

use face::LoadedFace;
use lru::Lru;
use metrics::RawMetrics;
use shaping::UnitGlyph;
use skrifa::MetadataProvider;
use word_fonts::WeightSuffix;

/// Opaque handle to a loaded face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub u32);

/// Description of a resolved face.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceInfo {
    /// Family actually used (e.g. "Carlito").
    pub family: String,
    /// Family the document asked for (e.g. "Calibri"). A face shared by several requests
    /// (Calibri and Carlito both draw with Carlito) reports the first request.
    pub requested: String,
    /// The face is drawn bold (a bold face, weight >= 600, or synthetic emboldening).
    pub bold: bool,
    /// The face is drawn slanted (an italic/oblique face or a synthetic oblique).
    pub italic: bool,
    /// The face is regular but bold was requested: embolden when drawing/PDF.
    pub synthetic_bold: bool,
    /// The face is upright but italic was requested: apply ~12° oblique.
    pub synthetic_italic: bool,
    /// Font file (None for fonts loaded from memory).
    pub path: Option<PathBuf>,
    /// Face index within a collection (.ttc).
    pub index: u32,
    /// Font units per em (head table); shaping and metrics are scaled by `size / upm`.
    pub units_per_em: u16,
    /// PostScript name (for PDF).
    pub postscript_name: Option<String>,
}

/// Vertical metrics in points at a given size.
///
/// Decoration positions are offsets of the *top edge* of the stroke from the baseline,
/// y down (as in layout): `underline_position > 0` is below the baseline,
/// `strikeout_position < 0` above it. Draw a stroke as the rectangle
/// `baseline + position .. baseline + position + thickness`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMetrics {
    /// Distance from line top to baseline for a "single" line.
    pub ascent: f32,
    /// Distance from baseline to line bottom for a "single" line.
    pub descent: f32,
    /// Word's "single" line height (ascent + descent [+ gap per the chosen rule]).
    pub single: f32,
    /// Top of the underline stroke relative to the baseline, y down (positive = below).
    pub underline_position: f32,
    /// Underline stroke thickness (post table).
    pub underline_thickness: f32,
    /// Top of the strikeout stroke relative to the baseline, y down (negative = above).
    pub strikeout_position: f32,
    /// Strikeout stroke thickness (OS/2 table).
    pub strikeout_thickness: f32,
    /// Cap height (for small caps / super/subscript placement).
    pub cap_height: f32,
    /// x-height (for small caps / super/subscript placement).
    pub x_height: f32,
}

/// OpenType features for one run (GAPS.md §2.2 maps Word properties onto these).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ShapeFeatures {
    /// Pair kerning (`kern`): Word's `w:kern` when the run is at least that size.
    pub kern: bool,
    /// Standard ligatures (`liga`): `w14:ligatures` standard.
    pub liga: bool,
    /// Contextual ligatures (`clig`): `w14:ligatures` contextual.
    pub clig: bool,
    /// Contextual alternates (`calt`): `w14:cntxtAlts`.
    pub calt: bool,
    /// Historical ligatures (`hlig`): `w14:ligatures` historical.
    pub hlig: bool,
    /// Discretionary ligatures (`dlig`): `w14:ligatures` discretional.
    pub dlig: bool,
    /// Extra OpenType features (tag, value).
    pub extra: Vec<([u8; 4], u32)>,
    /// Shape right-to-left (the run's bidi level is odd).
    pub rtl: bool,
}

/// One shaped glyph. Glyphs are in visual order (an RTL run comes back reversed, as from
/// HarfBuzz).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// Glyph id in the shaped face (0 = `.notdef`).
    pub gid: u16,
    /// Byte offset into the shaped text of the first char of this glyph's cluster.
    pub cluster: u32,
    /// Points.
    pub x_advance: f32,
    /// Points, positive = right.
    pub x_offset: f32,
    /// Points, y up as in OpenType (positive = raised; subtract from a y-down baseline).
    pub y_offset: f32,
}

/// 8-bit coverage mask. `left`/`top` are the offset of the bitmap's top-left corner from
/// the glyph origin (baseline), in pixels, y up (top > 0 means above the baseline).
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphBitmap {
    /// Bitmap width in pixels.
    pub width: u32,
    /// Bitmap height in pixels.
    pub height: u32,
    /// Pixels from the glyph origin to the bitmap's left edge (positive = right).
    pub left: i32,
    /// Pixels from the baseline up to the bitmap's top edge (positive = above).
    pub top: i32,
    /// `width * height` coverage values, row-major from the top row.
    pub alpha: Vec<u8>,
}

/// Raw font bytes shared with PDF export / other consumers.
pub type FontData = Arc<Vec<u8>>;

/// Horizontal shear used for synthetic italic: `x += SYNTHETIC_ITALIC_SKEW * height above
/// the baseline` (about tan 12°). PDF export should apply the same skew.
pub const SYNTHETIC_ITALIC_SKEW: f32 = 0.21;

/// Synthetic bold: the outline is filled and also stroked with a line this wide (in em,
/// FreeType's emboldening strength), so each side grows by half of it. Advances are not
/// changed. PDF export should stroke with the same width.
pub const SYNTHETIC_BOLD_STROKE_EM: f32 = 1.0 / 24.0;

/// Occupancy and hit rates of the internal caches (diagnostics and tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Shaped-run cache.
    pub shape: LruStats,
    /// Glyph-mask cache.
    pub raster: LruStats,
    /// Face handles issued (including the built-in empty face).
    pub faces: usize,
}

const SHAPE_CACHE_ENTRIES: usize = 20_000;
const SHAPE_CACHE_BYTES: usize = 32 << 20;
/// Shaped runs heavier than this (about 50k glyphs) are returned but not cached.
const SHAPE_CACHE_MAX_ENTRY_BYTES: usize = SHAPE_CACHE_BYTES / 32;
const RASTER_CACHE_ENTRIES: usize = 16_384;
const RASTER_CACHE_BYTES: usize = 32 << 20;
/// Resolution / fallback maps are cleared when they grow past this (pathological input).
const MAP_CACHE_LIMIT: usize = 65_536;
/// Largest ppem rasterised, in quarter pixels (4096 px per em).
const MAX_PPEM_Q: f32 = 16_384.0;

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

/// Where a face's bytes come from; faces of one collection share the key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum SourceKey {
    File(PathBuf),
    /// Fonts loaded from memory, keyed by the address of their shared buffer (kept alive by
    /// the database for the lifetime of the `FontSystem`).
    Memory(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SlotKey {
    source: SourceKey,
    index: u32,
    synthetic_bold: bool,
    synthetic_italic: bool,
}

/// One issued `FaceId`.
struct FaceSlot {
    info: FaceInfo,
    /// None only for the built-in empty face.
    face: Option<Arc<LoadedFace>>,
}

struct Registry {
    slots: Vec<Arc<FaceSlot>>,
    by_key: HashMap<SlotKey, FaceId>,
}

/// A family's representative (most regular) face, for the exhaustive fallback scan.
struct ScanEntry {
    key: String,
    family: String,
    rep: fontdb::ID,
    monospaced: bool,
}

/// Drawable-character coverage of one family's representative face, as sorted, merged,
/// inclusive code point ranges.
struct Coverage {
    ranges: Vec<(u32, u32)>,
    class: FontClass,
}

impl Coverage {
    /// Coverage of an outline (non-colour) face; `None` for faces fallback must not use.
    fn read(data: &[u8], index: u32, family: &str, monospaced: bool) -> Option<Self> {
        let font = skrifa::FontRef::from_index(data, index).ok()?;
        if font.outline_glyphs().format().is_none()
            || [b"CBDT", b"sbix", b"COLR"]
                .iter()
                .any(|t| font.table_data(skrifa::Tag::new(t)).is_some())
        {
            return None;
        }
        let mut cps: Vec<u32> = font
            .charmap()
            .mappings()
            .filter(|(_, gid)| gid.to_u32() != 0)
            .map(|(cp, _)| cp)
            .collect();
        cps.sort_unstable();
        cps.dedup();
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for cp in cps {
            match ranges.last_mut() {
                Some((_, hi)) if hi.checked_add(1) == Some(cp) => *hi = cp,
                _ => ranges.push((cp, cp)),
            }
        }
        let class = if monospaced {
            FontClass::Mono
        } else {
            word_fonts::class_from_name(family).unwrap_or(FontClass::Sans)
        };
        Some(Self { ranges, class })
    }

    fn contains(&self, ch: char) -> bool {
        let c = ch as u32;
        let i = self.ranges.partition_point(|&(_, hi)| hi < c);
        self.ranges.get(i).is_some_and(|&(lo, _)| lo <= c)
    }
}

struct FamilyIndex {
    /// Lower-cased family name (every language the font lists) -> faces.
    by_name: HashMap<String, Vec<fontdb::ID>>,
    /// Font picker list.
    visible: Vec<String>,
    /// Visible families in picker order.
    scan: Vec<ScanEntry>,
    /// Per `scan` entry, built on the first fallback that needs the exhaustive search.
    coverage: OnceLock<Vec<Option<Coverage>>>,
}

struct DbState {
    db: fontdb::Database,
    index: FamilyIndex,
}

struct ShapeEntry {
    face: FaceId,
    text: Box<str>,
    features: ShapeFeatures,
    glyphs: Arc<[UnitGlyph]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RasterKey {
    face: FaceId,
    gid: u16,
    ppem_q: u32,
    bin: u8,
}

/// Parsed faces per (source, collection index); `None` records a face that failed to load.
type LoadedCache = HashMap<(SourceKey, u32), Option<Arc<LoadedFace>>>;

/// Font discovery, substitution, metrics, shaping and rasterisation for the whole app.
/// Cheap to share (`Arc<FontSystem>`); every method takes `&self`.
pub struct FontSystem {
    db: RwLock<DbState>,
    faces: RwLock<Registry>,
    null: Arc<FaceSlot>,
    empty: FontData,
    loaded: Mutex<LoadedCache>,
    files: Mutex<HashMap<SourceKey, FontData>>,
    resolved: RwLock<HashMap<Box<str>, [Option<FaceId>; 4]>>,
    fallbacks: RwLock<HashMap<(char, FaceId), Option<FaceId>>>,
    shape_cache: Mutex<Lru<u64, ShapeEntry>>,
    raster_cache: Mutex<Lru<RasterKey, Option<GlyphBitmap>>>,
}

// Layout runs on a background thread; the UI shares the same instance.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<FontSystem>();
};

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

fn lock<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lookup key of a family name.
fn family_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// A requested family name without surrounding whitespace or quotes, and without the `@`
/// Windows prefixes to East Asian names for vertical text ("@ＭＳ 明朝"; we draw it upright).
fn clean_family(name: &str) -> &str {
    let name = name.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    match name.strip_prefix('@') {
        Some(rest) if !rest.trim().is_empty() => rest.trim(),
        _ => name,
    }
}

fn primary_family(face: &fontdb::FaceInfo) -> &str {
    face.families.first().map(|(n, _)| n.as_str()).unwrap_or("")
}

fn source_key(source: &fontdb::Source) -> SourceKey {
    match source {
        fontdb::Source::File(p) => SourceKey::File(p.clone()),
        fontdb::Source::SharedFile(p, _) => SourceKey::File(p.clone()),
        fontdb::Source::Binary(data) => SourceKey::Memory(Arc::as_ptr(data) as *const u8 as usize),
    }
}

fn source_path(source: &fontdb::Source) -> Option<PathBuf> {
    match source {
        fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) => Some(p.clone()),
        fontdb::Source::Binary(_) => None,
    }
}

/// Sort key for faces of one family: normal width first, then a face on the right side of
/// the regular/bold divide (weight 600), then the wanted slope, then (for legacy
/// weight-suffixed names) the face whose PostScript style part is that suffix, then the
/// nearest weight (ties go heavier for bold-ish targets, lighter otherwise).
///
/// The bold divide outranks the slope as in GDI's font mapper, whose weight penalty dwarfs
/// its italic penalty: in a family with Regular, Bold and Bold Italic only, an italic
/// request draws Regular with a synthetic oblique rather than turning the text bold.
fn face_rank(
    face: &fontdb::FaceInfo,
    target_weight: u16,
    italic: bool,
    style_name: Option<&str>,
) -> (u16, u8, u8, u8, u16, u8) {
    let stretch = (i32::from(face.stretch.to_number()) - 5).unsigned_abs() as u16;
    let weight_class = u8::from((face.weight.0 >= 600) != (target_weight >= 600));
    let style = match (italic, face.style) {
        (true, fontdb::Style::Italic) | (false, fontdb::Style::Normal) => 0,
        (_, fontdb::Style::Oblique) => 1,
        _ => 2,
    };
    let name_mismatch = match style_name {
        Some(wanted) => {
            let ps = face.post_script_name.as_str();
            let part = ps.rsplit_once('-').map_or(ps, |(_, s)| s);
            let part: String = part
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            // "SemilightItalic" still names the Semilight weight.
            u8::from(
                !(part == wanted
                    || part.strip_suffix("italic").or(part.strip_suffix("oblique"))
                        == Some(wanted)),
            )
        }
        None => 0,
    };
    let w = face.weight.0;
    let bias = if target_weight >= 500 {
        u8::from(w < target_weight)
    } else {
        u8::from(w > target_weight)
    };
    (
        stretch,
        weight_class,
        style,
        name_mismatch,
        w.abs_diff(target_weight),
        bias,
    )
}

impl FamilyIndex {
    fn build(db: &fontdb::Database) -> Self {
        let mut by_name: HashMap<String, Vec<fontdb::ID>> = HashMap::new();
        let mut display: HashMap<String, String> = HashMap::new();
        for face in db.faces() {
            for (name, _) in &face.families {
                let key = family_key(name);
                if key.is_empty() {
                    continue;
                }
                let ids = by_name.entry(key).or_default();
                if !ids.contains(&face.id) {
                    ids.push(face.id);
                }
            }
            let name = primary_family(face).trim();
            if !name.is_empty() && !name.starts_with('.') {
                display
                    .entry(family_key(name))
                    .or_insert_with(|| name.to_string());
            }
        }
        let mut visible: Vec<(String, String)> = display.into_iter().collect();
        visible.sort();
        let scan = visible
            .iter()
            .filter_map(|(key, family)| {
                let rep = by_name
                    .get(key)?
                    .iter()
                    .filter_map(|id| db.face(*id))
                    .min_by_key(|f| face_rank(f, 400, false, None))?;
                Some(ScanEntry {
                    key: key.clone(),
                    family: family.clone(),
                    rep: rep.id,
                    monospaced: rep.monospaced,
                })
            })
            .collect();
        Self {
            by_name,
            visible: visible.into_iter().map(|(_, name)| name).collect(),
            scan,
            coverage: OnceLock::new(),
        }
    }

    /// Coverage of every scan family (memory-mapped cmap reads; no faces are loaded).
    fn coverage(&self, db: &fontdb::Database) -> &[Option<Coverage>] {
        self.coverage.get_or_init(|| {
            self.scan
                .iter()
                .map(|entry| {
                    catch_unwind(AssertUnwindSafe(|| {
                        db.with_face_data(entry.rep, |data, index| {
                            Coverage::read(data, index, &entry.family, entry.monospaced)
                        })
                        .flatten()
                    }))
                    .ok()
                    .flatten()
                })
                .collect()
        })
    }
}

/// Candidate (family, forced legacy weight) list for a request, best first. Aliases of a
/// weight-suffixed request inherit its weight unless they carry their own suffix.
fn candidates(requested: &str) -> Vec<(&str, Option<WeightSuffix<'_>>)> {
    let suffix = word_fonts::weight_suffix(requested);
    let own_weight = |name: &str| {
        if word_fonts::weight_suffix(name).is_some() {
            None
        } else {
            suffix
        }
    };
    let mut out: Vec<(&str, Option<WeightSuffix<'_>>)> = Vec::with_capacity(12);
    if !requested.is_empty() {
        out.push((requested, None));
    }
    out.extend(
        word_fonts::aliases(requested)
            .iter()
            .map(|a| (*a, own_weight(a))),
    );
    if let Some(ws) = suffix {
        out.push((ws.base, Some(ws)));
        out.extend(
            word_fonts::aliases(ws.base)
                .iter()
                .map(|a| (*a, own_weight(a).or(Some(ws)))),
        );
    }
    // An unknown serif or monospaced family should not fall straight to a sans face.
    if let Some(class @ (FontClass::Serif | FontClass::Mono)) =
        word_fonts::class_from_name(requested)
    {
        out.extend(
            word_fonts::generic_chain(class)
                .iter()
                .map(|g| (*g, suffix)),
        );
    }
    out.extend(word_fonts::GENERIC_CHAIN.iter().map(|g| (*g, suffix)));
    out
}

fn shape_key(face: FaceId, text: &str, features: &ShapeFeatures) -> u64 {
    let mut h = DefaultHasher::new();
    face.hash(&mut h);
    text.hash(&mut h);
    features.hash(&mut h);
    h.finish()
}

fn sanitize_size(size: f32) -> f32 {
    if size.is_finite() && size > 0.0 {
        size
    } else {
        0.0
    }
}

impl FontSystem {
    /// Load system fonts (fontdb system dirs) and the built-in alias table.
    pub fn new() -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Self::from_database(db)
    }

    /// Only fonts in `dirs` (tests, reproducible layout).
    pub fn with_font_dirs(dirs: &[PathBuf]) -> Self {
        let mut db = fontdb::Database::new();
        for dir in dirs {
            db.load_fonts_dir(dir);
        }
        Self::from_database(db)
    }

    fn from_database(db: fontdb::Database) -> Self {
        let index = FamilyIndex::build(&db);
        let null = Arc::new(FaceSlot {
            info: FaceInfo {
                family: String::new(),
                requested: String::new(),
                bold: false,
                italic: false,
                synthetic_bold: false,
                synthetic_italic: false,
                path: None,
                index: 0,
                units_per_em: 1000,
                postscript_name: None,
            },
            face: None,
        });
        Self {
            db: RwLock::new(DbState { db, index }),
            faces: RwLock::new(Registry {
                slots: vec![null.clone()],
                by_key: HashMap::new(),
            }),
            null,
            empty: Arc::new(Vec::new()),
            loaded: Mutex::new(HashMap::new()),
            files: Mutex::new(HashMap::new()),
            resolved: RwLock::new(HashMap::new()),
            fallbacks: RwLock::new(HashMap::new()),
            shape_cache: Mutex::new(Lru::new(SHAPE_CACHE_ENTRIES, SHAPE_CACHE_BYTES)),
            raster_cache: Mutex::new(Lru::new(RASTER_CACHE_ENTRIES, RASTER_CACHE_BYTES)),
        }
    }

    /// Best face for a requested family and style. Never fails.
    pub fn resolve(&self, family: &str, bold: bool, italic: bool) -> FaceId {
        let style = usize::from(bold) | (usize::from(italic) << 1);
        if let Some(Some(id)) = read(&self.resolved).get(family).map(|ids| ids[style]) {
            return id;
        }
        // The result is stored while the database read lock is held, so a concurrent
        // `add_font_*` (which clears this map under the write lock) cannot be overtaken by a
        // stale entry.
        let state = read(&self.db);
        let id = self.resolve_uncached(&state, family, bold, italic);
        let mut map = write(&self.resolved);
        if map.len() >= MAP_CACHE_LIMIT {
            map.clear();
        }
        map.entry(family.into()).or_insert([None; 4])[style] = Some(id);
        id
    }

    fn resolve_uncached(&self, state: &DbState, family: &str, bold: bool, italic: bool) -> FaceId {
        let requested = clean_family(family);
        for (name, weight) in candidates(requested) {
            if let Some(id) = self.try_family(state, name, weight, bold, italic, requested, None) {
                return id;
            }
        }
        // Any installed face, preferring one that can set Latin text.
        for need in [Some('a'), None] {
            for entry in state.index.scan.iter().take(64) {
                if let Some(id) =
                    self.try_family(state, &entry.key, None, bold, italic, requested, need)
                {
                    return id;
                }
            }
        }
        FaceId(0)
    }

    /// Faces of family `name` (or of its weight-suffix base), best match first; registers
    /// and returns the first that loads (and covers `need`, if given).
    #[allow(clippy::too_many_arguments)]
    fn try_family(
        &self,
        state: &DbState,
        name: &str,
        weight: Option<WeightSuffix<'_>>,
        bold: bool,
        italic: bool,
        requested: &str,
        need: Option<char>,
    ) -> Option<FaceId> {
        if let Some(ids) = state.index.by_name.get(&family_key(name)) {
            return self.pick_face(state, ids, weight, bold, italic, requested, need);
        }
        if weight.is_none()
            && let Some(ws) = word_fonts::weight_suffix(name)
            && let Some(ids) = state.index.by_name.get(&family_key(ws.base))
        {
            return self.pick_face(state, ids, Some(ws), bold, italic, requested, need);
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_face(
        &self,
        state: &DbState,
        ids: &[fontdb::ID],
        weight: Option<WeightSuffix<'_>>,
        bold: bool,
        italic: bool,
        requested: &str,
        need: Option<char>,
    ) -> Option<FaceId> {
        // A legacy weight-suffixed family (GDI) has one weight: bold is always synthetic.
        let suffix_mode = weight.is_some();
        let target = weight.map_or(if bold { 700 } else { 400 }, |w| w.weight);
        let style_name = weight.map(|w| w.compact());
        let mut faces: Vec<&fontdb::FaceInfo> =
            ids.iter().filter_map(|id| state.db.face(*id)).collect();
        faces.sort_by_key(|f| face_rank(f, target, italic, style_name.as_deref()));
        if need.is_some() {
            // Coverage rarely differs between the styles of a family: probe the best style
            // match and the family's most regular face only, so a miss does not load every
            // width and weight of a large family.
            let regular = faces
                .iter()
                .copied()
                .min_by_key(|f| face_rank(f, 400, false, None));
            faces.truncate(1);
            if let Some(regular) = regular
                && faces.first().is_none_or(|first| first.id != regular.id)
            {
                faces.push(regular);
            }
        }
        for face in faces {
            let Some(loaded) = self.load_face(face) else {
                continue;
            };
            // Bitmap-only faces (Noto Color Emoji's CBDT, .otb bitmap fonts) cannot be drawn
            // as outlines on screen or in PDF: treat them as not installed.
            if !loaded.has_outlines {
                continue;
            }
            if need.is_some_and(|ch| !loaded.covers(ch)) {
                continue;
            }
            let synthetic_italic = italic && face.style == fontdb::Style::Normal;
            let synthetic_bold = bold && (suffix_mode || face.weight.0 < 600);
            return Some(self.register(face, loaded, synthetic_bold, synthetic_italic, requested));
        }
        None
    }

    /// Parsed face for a database entry (cached per file + index, including failures).
    fn load_face(&self, face: &fontdb::FaceInfo) -> Option<Arc<LoadedFace>> {
        let source = source_key(&face.source);
        let key = (source.clone(), face.index);
        if let Some(entry) = lock(&self.loaded).get(&key) {
            return entry.clone();
        }
        let result =
            self.face_bytes(&face.source, &source).and_then(|data| {
                match LoadedFace::parse(data, face.index, primary_family(face), face.monospaced) {
                    Ok(loaded) => Some(Arc::new(loaded)),
                    Err(err) => {
                        log::warn!(
                            "aw-text: cannot use font {:?} #{}: {err:?}",
                            face.source,
                            face.index
                        );
                        None
                    }
                }
            });
        lock(&self.loaded).entry(key).or_insert(result).clone()
    }

    /// Bytes of a font source, shared between the faces of a collection.
    fn face_bytes(&self, source: &fontdb::Source, key: &SourceKey) -> Option<FontData> {
        if let Some(data) = lock(&self.files).get(key) {
            return Some(data.clone());
        }
        let bytes = match source {
            fontdb::Source::File(path) => match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    log::warn!("aw-text: cannot read font {}: {err}", path.display());
                    return None;
                }
            },
            fontdb::Source::SharedFile(_, data) | fontdb::Source::Binary(data) => {
                AsRef::<[u8]>::as_ref(&**data).to_vec()
            }
        };
        let data = Arc::new(bytes);
        Some(lock(&self.files).entry(key.clone()).or_insert(data).clone())
    }

    fn register(
        &self,
        face: &fontdb::FaceInfo,
        loaded: Arc<LoadedFace>,
        synthetic_bold: bool,
        synthetic_italic: bool,
        requested: &str,
    ) -> FaceId {
        let key = SlotKey {
            source: source_key(&face.source),
            index: face.index,
            synthetic_bold,
            synthetic_italic,
        };
        if let Some(id) = read(&self.faces).by_key.get(&key) {
            return *id;
        }
        let info = FaceInfo {
            family: primary_family(face).to_string(),
            requested: requested.to_string(),
            bold: synthetic_bold || face.weight.0 >= 600,
            italic: synthetic_italic || face.style != fontdb::Style::Normal,
            synthetic_bold,
            synthetic_italic,
            path: source_path(&face.source),
            index: face.index,
            units_per_em: loaded.upm,
            postscript_name: Some(face.post_script_name.clone()).filter(|s| !s.is_empty()),
        };
        let mut registry = write(&self.faces);
        if let Some(id) = registry.by_key.get(&key) {
            return *id;
        }
        let id = FaceId(u32::try_from(registry.slots.len()).unwrap_or(u32::MAX));
        registry.slots.push(Arc::new(FaceSlot {
            info,
            face: Some(loaded),
        }));
        registry.by_key.insert(key, id);
        id
    }

    fn slot(&self, face: FaceId) -> Arc<FaceSlot> {
        read(&self.faces)
            .slots
            .get(face.0 as usize)
            .cloned()
            .unwrap_or_else(|| self.null.clone())
    }

    /// Description of a face. Unknown ids describe the built-in empty face.
    pub fn face_info(&self, face: FaceId) -> FaceInfo {
        self.slot(face).info.clone()
    }

    /// Font file bytes and collection index (for PDF embedding).
    pub fn face_data(&self, face: FaceId) -> (FontData, u32) {
        match &self.slot(face).face {
            Some(loaded) => (loaded.data.clone(), loaded.index),
            None => (self.empty.clone(), 0),
        }
    }

    /// Sans / serif / mono class of a face (sans for the empty face).
    pub fn face_class(&self, face: FaceId) -> FontClass {
        self.slot(face)
            .face
            .as_ref()
            .map_or(FontClass::Sans, |f| f.class)
    }

    /// Word-compatible vertical metrics. `requested_family` is the document's family name
    /// (drives the WORD_LINE_EM override table).
    pub fn line_metrics(&self, face: FaceId, size_pt: f32, requested_family: &str) -> LineMetrics {
        let override_em = word_fonts::word_line_em(clean_family(requested_family));
        match &self.slot(face).face {
            Some(loaded) => loaded.raw.line_metrics(size_pt, override_em),
            None => RawMetrics::fallback().line_metrics(size_pt, override_em),
        }
    }

    /// The face maps `ch` to a real glyph (not `.notdef`).
    pub fn has_glyph(&self, face: FaceId, ch: char) -> bool {
        self.glyph_id(face, ch) != 0
    }

    /// A face that has `ch`, preferring one stylistically close to `base` (same
    /// bold/italic). None if no installed font covers it.
    ///
    /// Returns `base` itself when it has the glyph. Colour-only emoji fonts are never chosen
    /// (outlines only); monochrome emoji come from Noto Emoji, Symbola or DejaVu Sans.
    pub fn fallback(&self, ch: char, base: FaceId) -> Option<FaceId> {
        if let Some(result) = read(&self.fallbacks).get(&(ch, base)) {
            return *result;
        }
        // Stored under the database read lock, as in `resolve`.
        let state = read(&self.db);
        let result = self.fallback_uncached(&state, ch, base);
        let mut map = write(&self.fallbacks);
        if map.len() >= MAP_CACHE_LIMIT {
            map.clear();
        }
        map.insert((ch, base), result);
        result
    }

    fn fallback_uncached(&self, state: &DbState, ch: char, base: FaceId) -> Option<FaceId> {
        let base_slot = self.slot(base);
        if let Some(loaded) = &base_slot.face
            && loaded.glyph_id(ch) != 0
        {
            return Some(base);
        }
        if ch.is_control() {
            return None;
        }
        let bold = base_slot.info.bold;
        let italic = base_slot.info.italic;
        let class = base_slot.face.as_ref().map_or(FontClass::Sans, |f| f.class);
        for family in word_fonts::fallback_families(ch, class) {
            if let Some(id) = self.try_family(state, family, None, bold, italic, family, Some(ch)) {
                return Some(id);
            }
        }
        let entry = &state.index.scan[self.scan_for(state, ch, class)?];
        self.try_family(
            state,
            &entry.key,
            None,
            bold,
            italic,
            &entry.family,
            Some(ch),
        )
    }

    /// Exhaustive search of every visible family's regular face for `ch`, preferring the
    /// base's class and Noto families. Uses the lazily built coverage index.
    fn scan_for(&self, state: &DbState, ch: char, class: FontClass) -> Option<usize> {
        let coverage = state.index.coverage(&state.db);
        let mut best: Option<(u8, usize)> = None;
        for (i, (entry, cov)) in state.index.scan.iter().zip(coverage).enumerate() {
            let Some(cov) = cov.as_ref().filter(|c| c.contains(ch)) else {
                continue;
            };
            let score = 2 * u8::from(cov.class == class) + u8::from(entry.key.starts_with("noto "));
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, i));
                if score == 3 {
                    break;
                }
            }
        }
        best.map(|(_, i)| i)
    }

    /// Shape a single-face, single-direction run.
    ///
    /// Clusters are byte offsets into `text`; glyphs are in visual order. Results are cached
    /// (font units, keyed by face, text and features) so repeated words cost a hash lookup.
    /// The built-in empty face returns one half-em `.notdef` per char.
    pub fn shape(
        &self,
        face: FaceId,
        size_pt: f32,
        text: &str,
        features: &ShapeFeatures,
    ) -> Vec<ShapedGlyph> {
        if text.is_empty() {
            return Vec::new();
        }
        let slot = self.slot(face);
        let (upm, units): (u16, Arc<[UnitGlyph]>) = match &slot.face {
            Some(loaded) => (loaded.upm, self.shape_cached(face, loaded, text, features)),
            None => (1000, shaping::notdef_run(text, 1000).into()),
        };
        let scale = sanitize_size(size_pt) / f32::from(upm.max(1));
        units
            .iter()
            .map(|g| ShapedGlyph {
                gid: g.gid,
                cluster: g.cluster,
                x_advance: g.x_advance as f32 * scale,
                x_offset: g.x_offset as f32 * scale,
                y_offset: g.y_offset as f32 * scale,
            })
            .collect()
    }

    fn shape_cached(
        &self,
        id: FaceId,
        loaded: &LoadedFace,
        text: &str,
        features: &ShapeFeatures,
    ) -> Arc<[UnitGlyph]> {
        let key = shape_key(id, text, features);
        {
            let mut cache = lock(&self.shape_cache);
            if let Some(entry) = cache.get(&key)
                && entry.face == id
                && &*entry.text == text
                && entry.features == *features
            {
                return entry.glyphs.clone();
            }
        }
        let glyphs: Arc<[UnitGlyph]> = shaping::shape_units(loaded, text, features).into();
        let weight = 64 + text.len() + glyphs.len() * std::mem::size_of::<UnitGlyph>();
        if weight > SHAPE_CACHE_MAX_ENTRY_BYTES {
            // A giant run (a whole unbroken paragraph) would evict thousands of words for an
            // entry that is rarely reused.
            return glyphs;
        }
        let entry = ShapeEntry {
            face: id,
            text: text.into(),
            features: features.clone(),
            glyphs: glyphs.clone(),
        };
        lock(&self.shape_cache).insert(key, entry, weight);
        glyphs
    }

    /// Glyph id for a char without shaping (0 = notdef).
    pub fn glyph_id(&self, face: FaceId, ch: char) -> u16 {
        self.slot(face).face.as_ref().map_or(0, |f| f.glyph_id(ch))
    }

    /// Rasterise one glyph at `ppem` pixels per em. Applies synthetic bold/italic from
    /// `FaceInfo`. None for empty glyphs (space).
    ///
    /// `ppem` is quantised to quarter pixels and `subpixel_x` to quarters of a pixel (a value
    /// that rounds up to 1.0 shifts `left` by one pixel instead); results are cached on
    /// that key. Place the bitmap at `(floor(pen_x) + left, baseline_y - top)` in pixels with
    /// `subpixel_x = fract(pen_x)`.
    pub fn rasterize(
        &self,
        face: FaceId,
        gid: u16,
        ppem: f32,
        subpixel_x: f32,
    ) -> Option<GlyphBitmap> {
        if !(ppem.is_finite() && ppem > 0.0) {
            return None;
        }
        let ppem_q = (ppem * 4.0).round();
        if !(1.0..=MAX_PPEM_Q).contains(&ppem_q) {
            return None;
        }
        let frac = if subpixel_x.is_finite() {
            subpixel_x - subpixel_x.floor()
        } else {
            0.0
        };
        let raw_bin = (frac * 4.0).round() as u8;
        let (bin, carry) = if raw_bin >= 4 { (0, 1) } else { (raw_bin, 0) };
        let key = RasterKey {
            face,
            gid,
            ppem_q: ppem_q as u32,
            bin,
        };
        let cached = lock(&self.raster_cache).get(&key).cloned();
        let bitmap = match cached {
            Some(bitmap) => bitmap,
            None => {
                let slot = self.slot(face);
                let bitmap = slot.face.as_ref().and_then(|loaded| {
                    raster::rasterize(
                        loaded,
                        gid,
                        ppem_q / 4.0,
                        f32::from(bin) / 4.0,
                        slot.info.synthetic_bold,
                        slot.info.synthetic_italic,
                    )
                });
                let weight = 64 + bitmap.as_ref().map_or(0, |b| b.alpha.len());
                lock(&self.raster_cache).insert(key, bitmap.clone(), weight);
                bitmap
            }
        };
        bitmap.map(|mut b| {
            b.left += carry;
            b
        })
    }

    /// Installed families for the font picker (sorted, de-duplicated, user-visible names).
    pub fn families(&self) -> Vec<String> {
        read(&self.db).index.visible.clone()
    }

    /// The family `requested` maps to on this machine (for the "font substituted" hint).
    pub fn substitute_name(&self, requested: &str) -> String {
        let slot = self.slot(self.resolve(requested, false, false));
        if slot.face.is_some() {
            slot.info.family.clone()
        } else {
            clean_family(requested).to_string()
        }
    }

    /// Face and character to draw `ch` set in symbol font `font` (Symbol, Wingdings...):
    /// recodes with [`map_symbol_char`], resolves the display family and falls back by
    /// coverage when that family lacks the glyph. Non-symbol fonts resolve normally.
    pub fn resolve_symbol(&self, font: &str, ch: char, bold: bool, italic: bool) -> (FaceId, char) {
        let (family, mapped) = map_symbol_char(font, ch);
        let face = self.resolve(&family, bold, italic);
        if self.has_glyph(face, mapped) {
            return (face, mapped);
        }
        (self.fallback(mapped, face).unwrap_or(face), mapped)
    }

    /// Add one font file (e.g. a bundled font). Returns the families it added.
    pub fn add_font_file(&self, path: &Path) -> std::io::Result<Vec<String>> {
        std::fs::metadata(path)?;
        let mut state = write(&self.db);
        let ids: Vec<fontdb::ID> = state
            .db
            .load_font_source(fontdb::Source::File(path.to_path_buf()))
            .into_iter()
            .collect();
        Ok(self.after_load(&mut state, &ids))
    }

    /// Add a font from memory (e.g. a de-obfuscated font embedded in a .docx). Returns the
    /// families it added (empty if the bytes are not a font).
    pub fn add_font_data(&self, data: Vec<u8>) -> Vec<String> {
        let mut state = write(&self.db);
        let ids: Vec<fontdb::ID> = state
            .db
            .load_font_source(fontdb::Source::Binary(Arc::new(data)))
            .into_iter()
            .collect();
        self.after_load(&mut state, &ids)
    }

    /// Add every font under `dir` (recursively). Returns the number of faces added.
    pub fn add_font_dir(&self, dir: &Path) -> usize {
        let mut state = write(&self.db);
        let before: std::collections::HashSet<fontdb::ID> =
            state.db.faces().map(|f| f.id).collect();
        state.db.load_fonts_dir(dir);
        let ids: Vec<fontdb::ID> = state
            .db
            .faces()
            .map(|f| f.id)
            .filter(|id| !before.contains(id))
            .collect();
        self.after_load(&mut state, &ids);
        ids.len()
    }

    /// Re-index after the database changed and drop name-based caches. Issued `FaceId`s stay
    /// valid; later resolutions may pick the new fonts.
    fn after_load(&self, state: &mut DbState, ids: &[fontdb::ID]) -> Vec<String> {
        let mut families: Vec<String> = Vec::new();
        for id in ids {
            if let Some(face) = state.db.face(*id) {
                let name = primary_family(face).to_string();
                if !name.is_empty() && !families.contains(&name) {
                    families.push(name);
                }
            }
        }
        if !ids.is_empty() {
            state.index = FamilyIndex::build(&state.db);
            write(&self.resolved).clear();
            write(&self.fallbacks).clear();
        }
        families
    }

    /// Cache occupancy and hit counters.
    pub fn cache_stats(&self) -> CacheStats {
        CacheStats {
            shape: lock(&self.shape_cache).stats(),
            raster: lock(&self.raster_cache).stats(),
            faces: read(&self.faces).slots.len(),
        }
    }

    /// Drop shaped runs and glyph masks (e.g. on memory pressure). Faces stay loaded.
    pub fn clear_caches(&self) {
        lock(&self.shape_cache).clear();
        lock(&self.raster_cache).clear();
    }
}

impl Default for FontSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FontSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = read(&self.db);
        f.debug_struct("FontSystem")
            .field("db_faces", &state.db.len())
            .field("families", &state.index.visible.len())
            .field("faces_issued", &read(&self.faces).slots.len())
            .field("shape_cache", &lock(&self.shape_cache).len())
            .field("raster_cache", &lock(&self.raster_cache).len())
            .finish()
    }
}

/// Recode a character from a symbol font for display: returns (family to draw with,
/// replacement char). Non-symbol fonts return the input unchanged.
///
/// Handles Symbol, Wingdings and the Wingdings 2 check marks, in both the private-use form
/// Word writes for `w:sym` (U+F020-U+F0FF) and the 8-bit form (U+0020-U+00FF). The family
/// returned is DejaVu Sans or Noto Sans Symbols2; [`FontSystem::resolve_symbol`] also checks
/// coverage on this machine.
pub fn map_symbol_char(font: &str, ch: char) -> (String, char) {
    symbol::map_symbol_char(font, ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_order() {
        let simple = |name: &str| -> Vec<(String, Option<u16>)> {
            candidates(name)
                .into_iter()
                .map(|(n, w)| (n.to_string(), w.map(|w| w.weight)))
                .collect()
        };
        let s = |n: &str, w: Option<u16>| (n.to_string(), w);
        let c = simple("Calibri");
        assert_eq!(c[0], s("Calibri", None));
        assert_eq!(c[1], s("Carlito", None));
        assert_eq!(
            &c[2..],
            &[
                s("Noto Sans", None),
                s("DejaVu Sans", None),
                s("Liberation Sans", None)
            ]
        );

        // Legacy weight names: own-suffix aliases keep theirs, plain ones inherit 300.
        let c = simple("Calibri Light");
        assert_eq!(c[0], s("Calibri Light", None));
        assert_eq!(c[1], s("Carlito26 Light", None));
        assert_eq!(c[2], s("Carlito", Some(300)));
        assert_eq!(c[3], s("Calibri", Some(300)));
        assert!(c.contains(&s("Noto Sans", Some(300))));

        assert!(simple("Aptos SemiBold").contains(&s("Intos", Some(600))));
        assert!(candidates("").iter().all(|(n, _)| !n.is_empty()));
        let ws = candidates("Segoe UI Semi Light")[1]
            .1
            .expect("inherited suffix");
        assert_eq!(ws.compact(), "semilight");
    }

    fn face(ps: &str, weight: u16, style: fontdb::Style) -> fontdb::FaceInfo {
        fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::Binary(Arc::new(Vec::<u8>::new())),
            index: 0,
            families: vec![("Test".to_string(), fontdb::Language::English_UnitedStates)],
            post_script_name: ps.to_string(),
            style,
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            monospaced: false,
        }
    }

    fn best<'a>(
        faces: &'a [fontdb::FaceInfo],
        weight: u16,
        italic: bool,
        style_name: Option<&str>,
    ) -> &'a str {
        faces
            .iter()
            .min_by_key(|f| face_rank(f, weight, italic, style_name))
            .map_or("", |f| f.post_script_name.as_str())
    }

    #[test]
    fn face_ranking_prefers_weight_class_over_slope() {
        use fontdb::Style::{Italic, Normal, Oblique};
        let full = [
            face("T-Regular", 400, Normal),
            face("T-Italic", 400, Italic),
            face("T-Bold", 700, Normal),
            face("T-BoldItalic", 700, Italic),
        ];
        assert_eq!(best(&full, 400, false, None), "T-Regular");
        assert_eq!(best(&full, 400, true, None), "T-Italic");
        assert_eq!(best(&full, 700, false, None), "T-Bold");
        assert_eq!(best(&full, 700, true, None), "T-BoldItalic");

        // No regular italic: an italic request must not turn the text bold (GDI keeps the
        // weight and synthesises the slope).
        let no_italic = [
            face("T-Regular", 400, Normal),
            face("T-Bold", 700, Normal),
            face("T-BoldItalic", 700, Italic),
        ];
        assert_eq!(best(&no_italic, 400, true, None), "T-Regular");
        assert_eq!(best(&no_italic, 700, true, None), "T-BoldItalic");
        // No bold italic: bold + italic keeps the bold face and synthesises the slope.
        let no_bold_italic = [
            face("T-Regular", 400, Normal),
            face("T-Italic", 400, Italic),
            face("T-Bold", 700, Normal),
        ];
        assert_eq!(best(&no_bold_italic, 700, true, None), "T-Bold");
        // Oblique is the next best slope.
        let oblique = [
            face("T-Regular", 400, Normal),
            face("T-Oblique", 400, Oblique),
        ];
        assert_eq!(best(&oblique, 400, true, None), "T-Oblique");

        // Legacy weight names pick their face by PostScript style part, then slope.
        let selawik = [
            face("S-Regular", 400, Normal),
            face("S-Light", 300, Normal),
            face("S-Semilight", 350, Normal),
            face("S-Semibold", 600, Normal),
            face("S-Bold", 700, Normal),
        ];
        assert_eq!(best(&selawik, 350, false, Some("semilight")), "S-Semilight");
        assert_eq!(best(&selawik, 600, false, Some("semibold")), "S-Semibold");
        assert_eq!(best(&selawik, 300, true, Some("light")), "S-Light");
    }

    #[test]
    fn unknown_serif_and_mono_names_try_their_class_first() {
        let names = |req: &str| -> Vec<String> {
            candidates(req)
                .into_iter()
                .map(|(n, _)| n.to_string())
                .collect()
        };
        let pos = |list: &[String], name: &str| list.iter().position(|n| n == name);
        let serif = names("Minion Serif Display");
        assert!(
            pos(&serif, "Noto Serif") < pos(&serif, "Noto Sans"),
            "{serif:?}"
        );
        let mono = names("Source Code Pro");
        assert!(
            pos(&mono, "DejaVu Sans Mono") < pos(&mono, "Noto Sans"),
            "{mono:?}"
        );
        // Unclassifiable names keep the plain sans chain.
        let plain = names("Frutiger");
        assert_eq!(
            &plain[1..],
            &["Noto Sans", "DejaVu Sans", "Liberation Sans"]
        );
        // Legacy weights carry over to the class chain.
        let light = candidates("Minion Serif Light");
        assert!(
            light
                .iter()
                .any(|(n, w)| *n == "Noto Serif" && w.map(|w| w.weight) == Some(300))
        );
    }

    #[test]
    fn coverage_ranges() {
        let cov = Coverage {
            ranges: vec![(0x41, 0x5A), (0x4E2D, 0x4E2D), (0x1F600, 0x1F64F)],
            class: FontClass::Sans,
        };
        assert!(cov.contains('A') && cov.contains('Z') && cov.contains('中') && cov.contains('😀'));
        assert!(
            !cov.contains('@')
                && !cov.contains('[')
                && !cov.contains('a')
                && !cov.contains('\u{10FFFF}')
        );
        let empty = Coverage {
            ranges: Vec::new(),
            class: FontClass::Serif,
        };
        assert!(!empty.contains('a'));
    }

    #[test]
    fn clean_names() {
        assert_eq!(clean_family("  \"Times New Roman\" "), "Times New Roman");
        assert_eq!(clean_family("'Arial'"), "Arial");
        assert_eq!(clean_family(""), "");
        assert_eq!(clean_family("@ＭＳ 明朝"), "ＭＳ 明朝");
        assert_eq!(clean_family(" '@SimSun' "), "SimSun");
        assert_eq!(clean_family("@"), "@");
    }

    #[test]
    fn empty_system_never_fails() {
        let fonts = FontSystem::with_font_dirs(&[]);
        let id = fonts.resolve("Calibri", true, false);
        assert_eq!(id, FaceId(0));
        assert_eq!(fonts.face_info(id).units_per_em, 1000);
        assert!(!fonts.has_glyph(id, 'a'));
        assert_eq!(fonts.fallback('a', id), None);
        let glyphs = fonts.shape(id, 10.0, "ab", &ShapeFeatures::default());
        assert_eq!(glyphs.len(), 2);
        assert!((glyphs[0].x_advance - 5.0).abs() < 1e-5);
        assert_eq!(glyphs[1].cluster, 1);
        assert!(fonts.rasterize(id, 0, 12.0, 0.0).is_none());
        let m = fonts.line_metrics(id, 11.0, "Calibri");
        assert!((m.single - 2500.0 / 2048.0 * 11.0).abs() < 1e-4);
        assert!(fonts.families().is_empty());
        assert_eq!(fonts.substitute_name("Calibri"), "Calibri");
        assert!(fonts.face_data(id).0.is_empty());
        // Ids that were never issued describe the empty face instead of panicking.
        assert_eq!(fonts.face_info(FaceId(9999)).family, "");
        assert!(fonts.add_font_data(b"not a font".to_vec()).is_empty());
        assert!(
            fonts
                .add_font_file(Path::new("/nonexistent/font.ttf"))
                .is_err()
        );
    }
}
