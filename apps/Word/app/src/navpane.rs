//! The Navigation pane (research/word-features.md §1.5): a "Search document" box with a
//! result counter and ▲▼ stepping, and Headings / Pages / Results tabs. The document host
//! provides the headings and runs the search; this module only draws the pane.

use eframe::egui::{self, Align2, Id, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::command::{AppCommand, FindQuery, GoToKind, GoToTarget};
use crate::fonts;
use crate::host::{OutlineEntry, SearchResultEntry, SearchStatus};
use crate::icons::IconCache;
use crate::theme::Tokens;
use crate::ui_kit::{self, Dir, a11y_button, chevron, paint_state};

/// Default pane width.
pub const DEFAULT_WIDTH: f32 = 280.0;
/// The egui id of the pane's side panel.
pub const PANEL_ID: &str = "navpane";
/// Id of the search box (Ctrl+F focuses it).
pub const SEARCH_ID: &str = "navpane.search";

/// Pane state.
#[derive(Default)]
pub struct NavPane {
    search: String,
    tab: usize,
    focus: bool,
    /// The search box was filled from the selection: search on the next frame.
    search_pending: bool,
    selected_heading: Option<usize>,
}

/// Most search results listed in the Results tab.
pub const MAX_RESULTS: usize = 500;

/// What the pane reads in one frame.
pub struct NavCx<'a> {
    pub tokens: &'a Tokens,
    pub icons: &'a mut IconCache,
    pub outline: Vec<OutlineEntry>,
    pub search: Option<SearchStatus>,
    /// Matches with context (Results tab).
    pub results: Vec<SearchResultEntry>,
    /// Page sizes in points (Pages tab).
    pub pages: Vec<(f32, f32)>,
    /// 0-based page of the caret.
    pub current_page: usize,
    /// Thumbnails to paint after the pane: (page, rect, clip).
    pub thumbs: &'a mut Vec<(usize, Rect, Rect)>,
    pub out: &'a mut Vec<AppCommand>,
}

impl NavPane {
    /// Focus the search box on the next frame, its text selected so typing starts a new
    /// search (Ctrl+F). With `seed` (the selected text, as Find and Replace takes it) the
    /// box gets that text and the document is searched for it at once, as in Word.
    pub fn focus_search(&mut self, seed: Option<String>) {
        self.focus = true;
        if let Some(text) = seed.filter(|s| !s.is_empty()) {
            self.search = text;
            self.search_pending = true;
        }
    }

    /// The search box text.
    pub fn search_text(&self) -> &str {
        &self.search
    }

    /// Paint the pane into `ui`. Returns false when the ✕ was clicked.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut NavCx) -> bool {
        let t = cx.tokens;
        let mut keep = true;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, t.ribbon);
        ui.painter().vline(
            rect.right() - 0.5,
            rect.y_range(),
            Stroke::new(1.0, t.divider),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(
                RichText::new("Navigation")
                    .font(fonts::semibold(15.0))
                    .color(t.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                let resp = ui_kit::icon_button(
                    ui,
                    cx.icons,
                    t,
                    Id::new("navpane.close"),
                    r,
                    "dismiss",
                    14.0,
                    "Close Navigation pane",
                    false,
                    true,
                );
                if resp.on_hover_text("Close").clicked() {
                    keep = false;
                }
            });
        });
        ui.add_space(6.0);
        // Search box.
        let (r, _) = ui.allocate_exact_size(vec2(rect.width() - 24.0, 30.0), Sense::hover());
        let r = r.translate(vec2(12.0, 0.0));
        let id = Id::new(SEARCH_ID);
        let focused = ui.memory(|m| m.has_focus(id));
        ui_kit::field_frame(ui, r, focused, false, t);
        cx.icons.paint(
            ui,
            Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(16.0, 16.0)),
            "search",
            16.0,
            t.muted,
            t.accent,
        );
        let edit = egui::TextEdit::singleline(&mut self.search)
            .id(id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 6)))
            .hint_text(RichText::new("Search document").color(t.muted))
            .font(fonts::ui(12.5))
            .desired_width(r.width() - 30.0);
        let resp = ui.put(
            Rect::from_min_max(r.min, pos2(r.right() - 28.0, r.bottom())),
            edit,
        );
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search document")
        });
        if self.focus {
            // Its text is selected, so typing starts a new search (Word).
            resp.request_focus();
            ui_kit::select_all_text(ui.ctx(), id, &self.search);
            self.focus = false;
        }
        if std::mem::take(&mut self.search_pending) || resp.changed() {
            if self.search.is_empty() {
                cx.out.push(AppCommand::ClearSearch);
            } else {
                cx.out.push(AppCommand::SearchDocument(FindQuery {
                    text: self.search.clone(),
                    ..FindQuery::default()
                }));
                self.tab = 2;
            }
        }
        if resp.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && !self.search.is_empty()
        {
            cx.out.push(AppCommand::FindNext);
            resp.request_focus();
        }
        // Result counter and stepping.
        if !self.search.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                let text = match cx.search {
                    Some(SearchStatus {
                        current: Some(c),
                        total,
                    }) => format!("Result {c} of {total}"),
                    Some(SearchStatus { total, .. }) => {
                        format!("{total} result{}", if total == 1 { "" } else { "s" })
                    }
                    None => "Searching...".into(),
                };
                ui.label(RichText::new(text).font(fonts::ui(12.0)).color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    for (dir, label, command) in [
                        (Dir::Down, "Next result", AppCommand::FindNext),
                        (Dir::Up, "Previous result", AppCommand::FindPrevious),
                    ] {
                        let (r, resp) = ui.allocate_exact_size(vec2(24.0, 22.0), Sense::click());
                        paint_state(ui, r, &resp, false, true, t);
                        chevron(ui.painter(), r.center(), 8.0, dir, t.text);
                        a11y_button(&resp, label, true);
                        if resp.on_hover_text(label).clicked() {
                            cx.out.push(command);
                        }
                    }
                });
            });
        }
        ui.add_space(8.0);
        // Tabs.
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            for (i, label) in ["Headings", "Pages", "Results"].iter().enumerate() {
                let selected = self.tab == i;
                let font = if selected {
                    fonts::semibold(12.5)
                } else {
                    fonts::ui(12.5)
                };
                let w = ui_kit::text_width(ui, label, font.clone()) + 14.0;
                let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
                ui_kit::focus_ring_if(ui, &resp, r.shrink(2.0), t);
                ui.painter()
                    .text(r.center(), Align2::CENTER_CENTER, *label, font, t.text);
                if selected {
                    ui.painter().rect_filled(
                        Rect::from_center_size(
                            pos2(r.center().x, r.bottom() - 1.5),
                            vec2(w - 10.0, 3.0),
                        ),
                        1.5,
                        t.accent,
                    );
                }
                ui_kit::a11y_toggle(&resp, label, true, selected, false);
                if resp.clicked() {
                    self.tab = i;
                }
            }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical().id_salt("navpane.list").auto_shrink(false).show(ui, |ui| {
            ui.add_space(2.0);
            match self.tab {
                0 if cx.outline.is_empty() => {
                    hint(ui, t, "Headings you mark with the Heading styles on the Home tab appear here, so you can see where you are and jump to any part of the document.");
                }
                0 => {
                    for (i, h) in cx.outline.iter().enumerate() {
                        let w = ui.available_width() - 12.0;
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
                        let r = r.translate(vec2(6.0, 0.0));
                        let selected = self.selected_heading == Some(i);
                        if selected {
                            ui.painter().rect_filled(r, 4.0, t.accent_subtle);
                            ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 5.0), vec2(3.0, 16.0)), 1.5, t.accent);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 4.0, t.hover);
                        }
                        ui_kit::focus_ring_if(ui, &resp, r.shrink(2.0), t);
                        let indent = 12.0 + f32::from(h.level.min(8)) * 14.0;
                        let font = if h.level == 0 { fonts::semibold(12.5) } else { fonts::ui(12.5) };
                        ui.painter().with_clip_rect(r).text(pos2(r.left() + indent, r.center().y), Align2::LEFT_CENTER, &h.text, font, t.text);
                        a11y_button(&resp, &h.text, true);
                        if resp.clicked() {
                            self.selected_heading = Some(i);
                            cx.out.push(AppCommand::GoToHeading(i));
                        }
                    }
                }
                1 => self.pages_tab(ui, cx),
                _ if self.search.is_empty() => hint(ui, t, "Type in the search box to find text in the document."),
                _ => self.results_tab(ui, cx),
            }
        });
        keep
    }
}

impl NavPane {
    /// Page thumbnails, two to a row when the pane is wide, with the page number below.
    fn pages_tab(&mut self, ui: &mut Ui, cx: &mut NavCx) {
        let t = cx.tokens;
        if cx.pages.is_empty() {
            hint(
                ui,
                t,
                "The pages appear here once the document is laid out.",
            );
            return;
        }
        let avail = ui.available_width();
        let per_row = if avail >= 300.0 { 2 } else { 1 };
        let cell_w = ((avail - 24.0) / per_row as f32).max(60.0);
        let thumb_w = (cell_w - 24.0).clamp(40.0, 150.0);
        let clip = ui.clip_rect();
        for row in cx.pages.chunks(per_row).enumerate() {
            let (ri, sizes) = row;
            let row_h = sizes
                .iter()
                .map(|(w, h)| thumb_w * h / w.max(1.0))
                .fold(0.0_f32, f32::max)
                + 30.0;
            let (row_rect, _) = ui.allocate_exact_size(vec2(avail, row_h), Sense::hover());
            for (ci, (w, h)) in sizes.iter().enumerate() {
                let index = ri * per_row + ci;
                let th = thumb_w * h / w.max(1.0);
                let x = row_rect.left() + 12.0 + ci as f32 * cell_w + (cell_w - thumb_w) / 2.0;
                let r = Rect::from_min_size(pos2(x, row_rect.top() + 6.0), vec2(thumb_w, th));
                let id = ui.id().with(("navpage", index));
                let resp = ui.interact(r.expand(4.0), id, Sense::click());
                let current = index == cx.current_page;
                if current {
                    ui.painter().rect_stroke(
                        r.expand(3.0),
                        2.0,
                        Stroke::new(2.0, t.accent),
                        egui::StrokeKind::Outside,
                    );
                } else if resp.hovered() {
                    ui.painter().rect_stroke(
                        r.expand(3.0),
                        2.0,
                        Stroke::new(1.0, t.divider),
                        egui::StrokeKind::Outside,
                    );
                }
                ui.painter().text(
                    pos2(r.center().x, r.bottom() + 12.0),
                    Align2::CENTER_CENTER,
                    (index + 1).to_string(),
                    fonts::ui(11.5),
                    t.muted,
                );
                ui_kit::focus_ring_if(ui, &resp, r.expand(4.0), t);
                let label = format!("Page {}", index + 1);
                a11y_button(&resp, &label, true);
                if resp.on_hover_text(&label).clicked() {
                    cx.out.push(AppCommand::GoToTarget(GoToTarget {
                        kind: GoToKind::Page,
                        value: (index + 1).to_string(),
                    }));
                }
                if r.intersects(clip) {
                    cx.thumbs.push((index, r, clip));
                }
            }
        }
    }

    /// Each match with some text around it; a click selects it in the document.
    fn results_tab(&mut self, ui: &mut Ui, cx: &mut NavCx) {
        let t = cx.tokens;
        let total = cx.search.map_or(0, |s| s.total);
        if total == 0 || cx.results.is_empty() {
            hint(
                ui,
                t,
                &format!("No results for \u{201C}{}\u{201D}.", self.search),
            );
            return;
        }
        let w = ui.available_width() - 12.0;
        for (i, r) in cx.results.iter().enumerate() {
            let mut job = egui::text::LayoutJob::default();
            let fmt = |font, color| egui::TextFormat {
                font_id: font,
                color,
                ..Default::default()
            };
            job.append(&r.before, 0.0, fmt(fonts::ui(12.0), t.text));
            job.append(&r.hit, 0.0, fmt(fonts::bold(12.0), t.text));
            job.append(&r.after, 0.0, fmt(fonts::ui(12.0), t.text));
            job.wrap.max_width = w - 24.0;
            job.wrap.max_rows = 3;
            let galley = ui.painter().layout_job(job);
            let (rect, resp) =
                ui.allocate_exact_size(vec2(w, galley.size().y + 14.0), Sense::click());
            let rect = rect.translate(vec2(6.0, 0.0));
            if r.current {
                ui.painter().rect_filled(rect, 4.0, t.accent_subtle);
                ui.painter().rect_filled(
                    Rect::from_min_size(rect.min + vec2(0.0, 5.0), vec2(3.0, rect.height() - 10.0)),
                    1.5,
                    t.accent,
                );
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, 4.0, t.hover);
            }
            ui_kit::focus_ring_if(ui, &resp, rect.shrink(2.0), t);
            ui.painter()
                .galley(pos2(rect.left() + 12.0, rect.top() + 7.0), galley, t.text);
            a11y_button(&resp, &format!("{}{}{}", r.before, r.hit, r.after), true);
            if resp.clicked() {
                cx.out.push(AppCommand::GoToSearchResult(i));
            }
        }
        if total > cx.results.len() {
            hint(
                ui,
                t,
                &format!("Showing the first {} of {total} results.", cx.results.len()),
            );
        }
    }
}

fn hint(ui: &mut Ui, t: &Tokens, text: &str) {
    let w = ui.available_width() - 28.0;
    let galley = ui
        .painter()
        .layout(text.to_owned(), fonts::ui(12.0), t.muted, w);
    let (r, _) = ui.allocate_exact_size(vec2(w + 28.0, galley.size().y + 12.0), Sense::hover());
    ui.painter()
        .galley(pos2(r.left() + 14.0, r.top() + 6.0), galley, t.muted);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, pane: &mut NavPane, events: Vec<egui::Event>) -> Vec<AppCommand> {
        let mut icons = IconCache::default();
        let mut thumbs = Vec::new();
        let mut out = Vec::new();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut full = ctx.run_ui(raw, |ui| {
            let mut cx = NavCx {
                tokens: Tokens::for_dark(false),
                icons: &mut icons,
                outline: Vec::new(),
                search: None,
                results: Vec::new(),
                pages: Vec::new(),
                current_page: 0,
                thumbs: &mut thumbs,
                out: &mut out,
            };
            pane.show(ui, &mut cx);
        });
        full.textures_delta.clear();
        out
    }

    fn searches(out: &[AppCommand]) -> Vec<String> {
        out.iter()
            .filter_map(|c| match c {
                AppCommand::SearchDocument(q) => Some(q.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ctrl_f_with_a_selection_searches_for_it() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut pane = NavPane::default();
        // A selected word: the box takes it, the search runs at once (once), and the box
        // has the keyboard with its text selected.
        pane.focus_search(Some("brown".into()));
        let out = frame(&ctx, &mut pane, vec![]);
        assert_eq!(searches(&out), ["brown"]);
        assert_eq!(pane.search_text(), "brown");
        assert_eq!(pane.tab, 2, "Results");
        assert!(searches(&frame(&ctx, &mut pane, vec![])).is_empty());
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new(SEARCH_ID)));
        let out = frame(&ctx, &mut pane, vec![egui::Event::Text("fox".into())]);
        assert_eq!(searches(&out), ["fox"], "typing replaced the selected text");
        // No selection: the last search stays (selected), nothing new is searched.
        pane.focus_search(None);
        assert!(searches(&frame(&ctx, &mut pane, vec![])).is_empty());
        assert_eq!(pane.search_text(), "fox");
        let out = frame(&ctx, &mut pane, vec![egui::Event::Text("dog".into())]);
        assert_eq!(searches(&out), ["dog"]);
    }
}
