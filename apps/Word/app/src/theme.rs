//! Light and dark theme tokens (research/suite-conventions.md §9: Axentra PDF's neutrals
//! with Word's cobalt accent) and their egui mapping.
//!
//! Ribbon controls paint their own hover/pressed/checked backgrounds from these tokens, as
//! the suite's Qt ribbon does, instead of relying on egui's default widget styling.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Theme};

use crate::host::CanvasColors;

/// `0xRRGGBB` to an opaque colour.
pub const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Every colour the chrome uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    /// Main window / dialogs.
    pub window: Color32,
    /// Title bar, tab row and ribbon background.
    pub ribbon: Color32,
    /// Rounded ribbon command area.
    pub panel: Color32,
    pub panel_border: Color32,
    /// Group separators, status bar top border.
    pub divider: Color32,
    pub text: Color32,
    /// Group titles, status bar, secondary text.
    pub muted: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    /// Toggle on (Bold, Align Left ...).
    pub checked: Color32,
    pub checked_border: Color32,
    pub disabled: Color32,
    pub field: Color32,
    pub field_border: Color32,
    pub menu: Color32,
    pub menu_border: Color32,
    pub menu_hover: Color32,
    pub scroll_handle: Color32,
    /// Behind the pages.
    pub canvas: Color32,
    pub status_bar: Color32,
    pub accent: Color32,
    pub accent_strong: Color32,
    pub accent_subtle: Color32,
    pub on_accent: Color32,
    /// Backstage left rail.
    pub backstage_nav: Color32,
    pub backstage_nav_checked: Color32,
    pub backstage_nav_hover: Color32,
    pub caption_close_hover: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
    /// The document sheet (white in both themes).
    pub page: Color32,
    pub page_shadow: Color32,
    pub crop_marks: Color32,
    /// Document selection (`#C6DBF4`; never `accent_subtle`, GAPS D5).
    pub doc_selection: Color32,
    /// Contextual tab labels (Table Design, Picture Format ...).
    pub contextual: Color32,
    pub find_bar: Color32,
    pub tooltip: Color32,
}

/// Light theme.
pub const LIGHT: Tokens = Tokens {
    dark: false,
    window: hex(0xF3F4F6),
    ribbon: hex(0xFFFFFF),
    panel: hex(0xF8F9FA),
    panel_border: hex(0xE5E7EB),
    divider: hex(0xE5E7EB),
    text: hex(0x1F2328),
    muted: hex(0x6B7280),
    hover: hex(0xECEEF1),
    pressed: hex(0xE1E4E8),
    checked: hex(0xE5E8EC),
    checked_border: hex(0xC9CED6),
    disabled: hex(0xA9B0B9),
    field: hex(0xFFFFFF),
    field_border: hex(0xD9DDE2),
    menu: hex(0xFFFFFF),
    menu_border: hex(0xD9DDE2),
    menu_hover: hex(0xECEEF1),
    scroll_handle: hex(0xC5CAD1),
    canvas: hex(0xE8EAED),
    status_bar: hex(0xFFFFFF),
    accent: hex(0x2E64E6),
    accent_strong: hex(0x2450BF),
    accent_subtle: hex(0xE8EEFD),
    on_accent: hex(0xFFFFFF),
    backstage_nav: hex(0x2E64E6),
    backstage_nav_checked: hex(0x2450BF),
    backstage_nav_hover: hex(0x3A6FEA),
    caption_close_hover: hex(0xC42B1C),
    danger: hex(0xB10E1C),
    success: hex(0x0E700E),
    warning: hex(0xBC4B09),
    page: hex(0xFFFFFF),
    page_shadow: Color32::from_black_alpha(46),
    crop_marks: hex(0xA6A6A6),
    doc_selection: hex(0xC6DBF4),
    contextual: hex(0x2450BF),
    find_bar: hex(0xFFFBEB),
    tooltip: hex(0xFFFFFF),
};

/// Dark theme.
pub const DARK: Tokens = Tokens {
    dark: true,
    window: hex(0x1B1D21),
    ribbon: hex(0x212328),
    panel: hex(0x282B31),
    panel_border: hex(0x33363C),
    divider: hex(0x33363C),
    text: hex(0xE4E6EA),
    muted: hex(0x9AA1AB),
    hover: hex(0x32363C),
    pressed: hex(0x3A3E45),
    checked: hex(0x373B42),
    checked_border: hex(0x4A4F57),
    disabled: hex(0x5E646D),
    field: hex(0x1D1F23),
    field_border: hex(0x3B3F46),
    menu: hex(0x24272C),
    menu_border: hex(0x3B3F46),
    menu_hover: hex(0x32363C),
    scroll_handle: hex(0x4A4F57),
    canvas: hex(0x16181B),
    status_bar: hex(0x212328),
    accent: hex(0x7FA3FF),
    accent_strong: hex(0xA9C1FF),
    accent_subtle: hex(0x1E2A47),
    on_accent: hex(0x0B1530),
    backstage_nav: hex(0x16304A),
    backstage_nav_checked: hex(0x1F4469),
    backstage_nav_hover: hex(0x1B3A5A),
    caption_close_hover: hex(0xC42B1C),
    danger: hex(0xDC626D),
    success: hex(0x54B054),
    warning: hex(0xFAA06B),
    page: hex(0xFFFFFF),
    page_shadow: Color32::from_black_alpha(120),
    crop_marks: hex(0xA6A6A6),
    doc_selection: hex(0xC6DBF4),
    contextual: hex(0xA9C1FF),
    find_bar: hex(0x2C2919),
    tooltip: hex(0x2B2E34),
};

impl Tokens {
    /// The token set for a resolved scheme.
    pub fn for_dark(dark: bool) -> &'static Tokens {
        if dark { &DARK } else { &LIGHT }
    }

    /// Canvas colours handed to the document host.
    pub fn canvas_colors(&self, focus_mode: bool) -> CanvasColors {
        CanvasColors {
            canvas: if focus_mode {
                hex(0x1F1F1F)
            } else {
                self.canvas
            },
            page: self.page,
            page_shadow: self.page_shadow,
            crop_marks: self.crop_marks,
            selection: self.doc_selection,
            caret: Color32::BLACK,
            accent: self.accent,
        }
    }
}

/// egui visuals for a token set (suite-conventions §9.2).
pub fn visuals(t: &Tokens) -> egui::Visuals {
    let mut v = if t.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = t.window;
    v.window_fill = t.menu;
    v.extreme_bg_color = t.field;
    v.text_edit_bg_color = Some(t.field);
    v.faint_bg_color = t.panel;
    v.code_bg_color = t.panel;
    v.override_text_color = Some(t.text);
    v.hyperlink_color = t.accent;
    v.selection.bg_fill = if t.dark { hex(0x2B4A8F) } else { hex(0xC6DBF4) };
    v.selection.stroke = Stroke::new(1.0, t.text);
    v.window_stroke = Stroke::new(1.0, t.menu_border);
    v.window_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(if t.dark { 110 } else { 40 }),
    };
    v.popup_shadow = egui::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(if t.dark { 110 } else { 36 }),
    };
    let r = CornerRadius::same(4);
    for (w, fill) in [
        (&mut v.widgets.inactive, t.field),
        (&mut v.widgets.hovered, t.hover),
        (&mut v.widgets.active, t.pressed),
        (&mut v.widgets.open, t.checked),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.corner_radius = r;
        w.bg_stroke = Stroke::new(1.0, t.field_border);
        w.fg_stroke = Stroke::new(1.0, t.text);
    }
    v.widgets.inactive.weak_bg_fill = t.ribbon;
    // `bg_fill` paints scroll-bar handles, slider rails and egui check boxes; buttons and
    // combo boxes use `weak_bg_fill`.
    v.widgets.inactive.bg_fill = t.scroll_handle;
    v.widgets.hovered.bg_fill = crate::ui_kit::blend(t.scroll_handle, t.muted, 0.5);
    v.widgets.active.bg_fill = t.muted;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, t.checked_border);
    v.widgets.active.bg_stroke = Stroke::new(1.0, t.accent);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.divider);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, t.text);
    v.widgets.noninteractive.bg_fill = t.window;
    v.widgets.noninteractive.weak_bg_fill = t.window;
    v.widgets.noninteractive.corner_radius = r;
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.striped = false;
    v.indent_has_left_vline = false;
    v
}

/// Install both visuals and select the resolved one.
pub fn install(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT));
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK));
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
        style.spacing.interact_size.y = 22.0;
        style.spacing.menu_margin = egui::Margin::same(4);
        // Word shows solid scroll bars and no fade at scroll edges.
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.spacing.scroll.bar_width = 10.0;
        style.spacing.scroll.fade.strength = 0.0;
        style.spacing.scroll.bar_inner_margin = 2.0;
        style.spacing.scroll.dormant_handle_opacity = 0.55;
        style.spacing.scroll.dormant_background_opacity = 0.0;
        style.interaction.tooltip_delay = 0.45;
        style.interaction.show_tooltips_only_when_still = true;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
    });
}

/// WCAG 2.x contrast ratio (for tests and asserts on token choices).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    fn lum(c: Color32) -> f32 {
        let ch = |v: u8| {
            let s = f32::from(v) / 255.0;
            if s <= 0.039_28 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }
    let (la, lb) = (lum(a), lum(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_match_the_identity() {
        assert_eq!(LIGHT.accent, hex(0x2E64E6));
        assert_eq!(DARK.accent, hex(0x7FA3FF));
        assert_eq!(LIGHT.page, Color32::WHITE);
        assert_eq!(
            DARK.page,
            Color32::WHITE,
            "the page stays white in dark mode"
        );
        assert_eq!(LIGHT.doc_selection, hex(0xC6DBF4));
    }

    #[test]
    fn text_contrast_meets_wcag_aa() {
        for t in [&LIGHT, &DARK] {
            assert!(contrast(t.text, t.ribbon) >= 7.0, "body text");
            assert!(
                contrast(t.muted, t.panel) >= 4.5,
                "muted text on the ribbon panel"
            );
            assert!(contrast(t.accent, t.ribbon) >= 4.5, "accent text");
            assert!(contrast(t.on_accent, t.accent) >= 4.5, "text on accent");
        }
    }

    #[test]
    fn hex_parses_channels() {
        let c = hex(0x123456);
        assert_eq!((c.r(), c.g(), c.b(), c.a()), (0x12, 0x34, 0x56, 0xFF));
    }
}
