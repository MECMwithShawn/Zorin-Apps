//! Units used by WordprocessingML and by layout.
//!
//! Model values keep the file's integer units so a load/save cycle is exact.
//! Layout works in `f32` points.

/// 1/20 of a point (1/1440 inch). Page geometry, indents, spacing, tab stops.
pub type Twips = i32;
/// 1/2 point. Font sizes (`w:sz`), `w:kern`, `w:position`.
pub type HalfPoints = u16;
/// English Metric Units: 914400 per inch, 12700 per point. Drawing extents.
pub type Emu = i64;

pub const TWIPS_PER_PT: f32 = 20.0;
pub const TWIPS_PER_INCH: Twips = 1440;
pub const EMU_PER_PT: f32 = 12700.0;
pub const EMU_PER_INCH: Emu = 914_400;

#[inline]
pub fn twips_to_pt(t: Twips) -> f32 {
    t as f32 / TWIPS_PER_PT
}

#[inline]
pub fn pt_to_twips(p: f32) -> Twips {
    (p * TWIPS_PER_PT).round() as Twips
}

#[inline]
pub fn hp_to_pt(hp: HalfPoints) -> f32 {
    hp as f32 / 2.0
}

#[inline]
pub fn pt_to_hp(p: f32) -> HalfPoints {
    (p * 2.0).round().clamp(1.0, 3276.0) as HalfPoints
}

#[inline]
pub fn emu_to_pt(e: Emu) -> f32 {
    e as f32 / EMU_PER_PT
}

#[inline]
pub fn pt_to_emu(p: f32) -> Emu {
    (p * EMU_PER_PT).round() as Emu
}

/// Eighths of a point, used by border widths (`w:sz` on borders).
#[inline]
pub fn eighths_to_pt(e: u16) -> f32 {
    e as f32 / 8.0
}
