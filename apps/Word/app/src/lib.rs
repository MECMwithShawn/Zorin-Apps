//! Axentra Word application shell: window chrome, ribbon, Backstage, dialogs and status
//! bar around a [`host::DocumentHost`] that owns the document.
//!
//! The binary (`main.rs`) is a thin wrapper; everything lives in this library so tests can
//! drive it without a window. Later waves plug the document engine in by implementing
//! [`host::DocumentHost`] and passing it to [`app::WordApp`] through [`app::Startup`].

// Output goes through `stdio`'s writers, which cannot panic on a closed stdout or stderr.
#![cfg_attr(not(test), deny(clippy::print_stdout, clippy::print_stderr))]

pub mod app;
pub mod backstage;
pub mod chrome;
pub mod cli;
pub mod command;
pub mod desktop;
pub mod dialogs;
pub mod engine;
pub mod font_catalog;
pub mod fonts;
pub mod host;
pub mod icons;
pub mod identity;
pub mod instance;
pub mod keymap;
pub mod navpane;
pub mod paths;
pub mod programs;
pub mod recent;
pub mod recovery;
pub mod ribbon;
pub mod session_end;
pub mod settings;
pub mod statusbar;
pub mod stdio;
pub mod theme;
pub mod ui_kit;
pub mod window_chrome;

#[cfg(test)]
mod test_support;

use eframe::egui;

include!(concat!(env!("OUT_DIR"), "/window_icon.rs"));

/// The window icon as RGBA pixels: the bundled PNG, or a generated page-on-tile glyph if
/// the PNG is missing or does not decode.
pub fn window_icon_rgba() -> (Vec<u8>, u32, u32) {
    if let Some(bytes) = WINDOW_ICON_PNG
        && let Ok(img) = image::load_from_memory(bytes)
    {
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        return (rgba.into_raw(), w, h);
    }
    generated_icon(128)
}

/// The window icon for `ViewportBuilder::with_icon` (sets `_NET_WM_ICON`).
pub fn window_icon_data() -> egui::IconData {
    let (rgba, width, height) = window_icon_rgba();
    egui::IconData {
        rgba,
        width,
        height,
    }
}

/// The window icon as an egui image (title bar, Backstage).
pub fn window_icon_image() -> Option<egui::ColorImage> {
    let (rgba, w, h) = window_icon_rgba();
    (w > 0 && h > 0)
        .then(|| egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba))
}

/// Draw the fallback icon: the suite's dark tile with a cobalt page outline and text lines.
pub fn generated_icon(size: u16) -> (Vec<u8>, u32, u32) {
    use vello_cpu::color::{AlphaColor, Srgb};
    use vello_cpu::kurbo::{Affine, BezPath, Cap, Join, RoundedRect, Shape as _, Stroke};
    let mut ctx = vello_cpu::RenderContext::new(size, size);
    ctx.set_transform(Affine::scale(f64::from(size) / 64.0));
    let tile = RoundedRect::new(3.0, 3.0, 61.0, 61.0, 10.0).to_path(0.1);
    ctx.set_paint(AlphaColor::<Srgb>::new([0.063, 0.071, 0.118, 1.0]));
    ctx.fill_path(&tile);
    ctx.set_paint(AlphaColor::<Srgb>::new([0.34, 0.47, 0.85, 1.0]));
    ctx.set_stroke(Stroke::new(1.4));
    ctx.stroke_path(&tile);
    let page = BezPath::from_svg(
        "M20 12h15.5L44 20.5V48a3 3 0 0 1-3 3H20a3 3 0 0 1-3-3V15a3 3 0 0 1 3-3Z",
    )
    .unwrap_or_default();
    let lines =
        BezPath::from_svg("M22.5 25h11M22.5 30.5h16M22.5 36h13M22.5 41.5h6.5").unwrap_or_default();
    ctx.set_paint(AlphaColor::<Srgb>::new([0.68, 0.76, 1.0, 1.0]));
    ctx.set_stroke(
        Stroke::new(1.9)
            .with_caps(Cap::Round)
            .with_join(Join::Round),
    );
    ctx.stroke_path(&page);
    ctx.stroke_path(&lines);
    let mut pixmap = vello_cpu::Pixmap::new(size, size);
    ctx.render(&mut pixmap, &mut vello_cpu::Resources::new());
    // vello_cpu pixmaps are premultiplied; un-premultiply for IconData.
    let mut rgba = pixmap.data_as_u8_slice().to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            }
        }
    }
    (rgba, u32::from(size), u32::from(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_is_available() {
        let (rgba, w, h) = window_icon_rgba();
        assert!(w >= 64 && h >= 64);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert!(
            rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255),
            "icon has opaque pixels"
        );
    }

    #[test]
    fn generated_icon_draws_a_tile() {
        let (rgba, w, _) = generated_icon(64);
        let centre = ((32 * w + 32) * 4) as usize;
        assert_eq!(rgba[centre + 3], 255);
        assert_eq!(rgba[3], 0, "corners stay transparent");
    }
}
