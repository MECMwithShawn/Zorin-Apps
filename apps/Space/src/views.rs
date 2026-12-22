//! The space used by either table depends on visible rows, even for very large scans.

use crate::style::{DIM, INK, LINE, MUTED, SOFT, SURFACE_HOVER, regular, semibold};
use crate::{ACCENT, App, display_path, grouped, human};
use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2,
};
use std::path::Path;

const ROW_HEIGHT: f32 = 26.0;
const HEADER_HEIGHT: f32 = 24.0;
const HEADER_FILL: Color32 = Color32::from_rgb(23, 34, 47);
const SELECTED_FILL: Color32 = Color32::from_rgb(29, 57, 57);
const FOLDER: Color32 = Color32::from_rgb(127, 167, 181);

/// Widths include the space between adjacent columns. Keep the scroll bar clear
/// of the file count and align the header and body to the same right edge.
struct Columns {
    name: f32,
    share: f32,
    size: f32,
    files: Option<f32>,
}

impl Columns {
    fn new(row: Rect, tree: bool) -> Self {
        let right = row.right() - 13.0;
        let show_count = row.width() >= if tree { 355.0 } else { 300.0 };
        let files = show_count.then_some(right);
        let size = match files {
            Some(x) => x - (row.width() * 0.17).clamp(49.0, 77.0),
            None => right,
        };
        let share = size - (row.width() * 0.2).clamp(66.0, 89.0);
        let share_width = if tree {
            (row.width() * 0.25).clamp(63.0, 154.0)
        } else if show_count {
            (row.width() * 0.25).clamp(47.0, 97.0)
        } else {
            // Keep names readable while preserving exact percentages in a narrow pane.
            45.0
        };
        Self {
            name: share - share_width,
            share,
            size,
            files,
        }
    }
}

fn number_at(p: &Painter, x: f32, y: f32, text: impl ToString, font: FontId, color: Color32) {
    p.text(pos2(x, y), Align2::RIGHT_CENTER, text, font, color);
}

fn header(ui: &mut Ui, tree: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_HEIGHT), Sense::hover());
    let c = Columns::new(r, tree);
    let p = ui.painter();
    p.rect_filled(r, 3, HEADER_FILL);
    let y = r.center().y;
    p.text(
        pos2(r.left() + 9.0, y),
        Align2::LEFT_CENTER,
        if tree { "Name" } else { "Type" },
        semibold(11.0),
        DIM,
    );
    number_at(
        p,
        c.share,
        y,
        if tree { "Parent share" } else { "Share" },
        semibold(11.0),
        DIM,
    );
    number_at(p, c.size, y, "Size", semibold(11.0), DIM);
    if let Some(files) = c.files {
        number_at(p, files, y, "Files", semibold(11.0), DIM);
    }
}

fn truncated_name(p: &Painter, start: Pos2, end: f32, text: String, color: Color32) {
    if end <= start.x {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text, regular(12.5), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(end - start.x);
    let galley = p.layout_job(job);
    p.galley(
        pos2(start.x, start.y - galley.size().y / 2.0),
        galley,
        color,
    );
}

fn share(p: &Painter, c: &Columns, y: f32, fraction: f64, color: Color32) {
    let left = c.name + 6.0;
    let right = c.share - 46.0;
    if right - left >= 16.0 {
        let track = Rect::from_min_max(pos2(left, y - 2.0), pos2(right, y + 2.0));
        p.rect_filled(track, 2, LINE);
        if fraction > 0.0 {
            let mut fill = track;
            fill.set_width((track.width() * fraction as f32).clamp(1.0, track.width()));
            p.rect_filled(fill, 2, color);
        }
    }
    number_at(
        p,
        c.share,
        y,
        format!("{:.1}%", 100.0 * fraction),
        regular(11.5),
        SOFT,
    );
}

fn folder_icon(p: &Painter, center: Pos2) {
    p.rect_filled(
        Rect::from_min_size(center + vec2(-6.0, -5.0), vec2(5.5, 3.0)),
        1,
        FOLDER,
    );
    p.rect_filled(
        Rect::from_min_size(center + vec2(-6.0, -3.0), vec2(12.0, 8.0)),
        2,
        FOLDER,
    );
}

fn chevron(p: &Painter, x: f32, y: f32, open: bool) {
    let points = if open {
        [
            pos2(x - 3.0, y - 1.5),
            pos2(x, y + 1.5),
            pos2(x + 3.0, y - 1.5),
        ]
    } else {
        [
            pos2(x - 1.5, y - 3.0),
            pos2(x + 1.5, y),
            pos2(x - 1.5, y + 3.0),
        ]
    };
    p.add(egui::Shape::line(points.to_vec(), Stroke::new(1.4, SOFT)));
}

impl App {
    pub(super) fn tree_view(&mut self, ui: &mut Ui) {
        if self.rows_dirty {
            self.rebuild_rows();
        }
        let Some(tree) = &self.tree else { return };
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().scroll.floating = true;
        header(ui, true);

        let mut area = egui::ScrollArea::vertical()
            .id_salt("tree")
            .auto_shrink([false, false]);
        if self.scroll_to_selected {
            if let Some(index) = self
                .selected
                .and_then(|id| self.rows.iter().position(|r| r.0 == id))
            {
                let offset = (index as f32 + 0.5) * ROW_HEIGHT - ui.available_height() / 2.0;
                area = area.vertical_scroll_offset(offset.max(0.0));
            }
            self.scroll_to_selected = false;
        }
        let mut toggle = None;
        let mut pick = None;
        area.show_rows(ui, ROW_HEIGHT, self.rows.len(), |ui, range| {
            for &(id, depth) in &self.rows[range] {
                let node = &tree.nodes[id as usize];
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
                let c = Columns::new(r, true);
                let p = ui.painter();
                let selected = self.selected == Some(id);
                let name = display_path(Path::new(node.name.as_ref()));
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        selected,
                        &name,
                    )
                });
                if selected {
                    p.rect_filled(r, 3, SELECTED_FILL);
                    let mark =
                        Rect::from_min_size(r.min + vec2(0.0, 4.0), vec2(2.0, ROW_HEIGHT - 8.0));
                    p.rect_filled(mark, 1, ACCENT);
                } else if resp.hovered() || resp.has_focus() {
                    p.rect_filled(r, 3, SURFACE_HOVER);
                }

                let y = r.center().y;
                let indent = (depth as f32 * 14.0).min((c.name - r.left() - 88.0).max(0.0));
                let arrow = r.left() + 9.0 + indent;
                let icon = pos2(arrow + 15.0, y);
                let has_children = node.is_dir() && tree.children(id).next().is_some();
                if has_children {
                    chevron(p, arrow, y, self.expanded.contains(&id));
                }
                if node.is_dir() {
                    folder_icon(p, icon);
                } else {
                    let [red, green, blue] = tree.exts[node.ext as usize].color;
                    p.rect_filled(
                        Rect::from_center_size(icon, vec2(8.0, 10.0)),
                        2,
                        Color32::from_rgb(red, green, blue),
                    );
                }
                truncated_name(
                    p,
                    icon + vec2(12.0, 0.0),
                    c.name - 4.0,
                    name.into_owned(),
                    INK,
                );

                let parent_size = tree.nodes[node.parent as usize].size.max(1);
                share(p, &c, y, node.size as f64 / parent_size as f64, ACCENT);
                number_at(p, c.size, y, human(node.size), regular(12.0), INK);
                if let Some(files) = c.files {
                    number_at(p, files, y, grouped(node.files), regular(12.0), MUTED);
                }

                if resp.clicked() {
                    let arrow_hit = resp
                        .interact_pointer_pos()
                        .is_some_and(|q| (q.x - arrow).abs() < 9.0);
                    if has_children && (arrow_hit || resp.double_clicked()) {
                        toggle = Some(id);
                    } else {
                        pick = Some(id);
                    }
                }
                if resp.hovered() {
                    let path = tree.path(id);
                    let label = display_path(&path);
                    if c.files.is_some() {
                        resp.on_hover_text(label.into_owned());
                    } else {
                        resp.on_hover_text(format!("{} · {} files", label, grouped(node.files)));
                    }
                }
            }
        });
        if let Some(id) = toggle {
            if !self.expanded.remove(&id) {
                self.expanded.insert(id);
            }
            self.rows_dirty = true;
        }
        if let Some(id) = pick {
            self.selected = Some(id);
        }
    }

    pub(super) fn ext_view(&mut self, ui: &mut Ui) {
        let Some(tree) = &self.tree else { return };
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().scroll.floating = true;
        header(ui, false);
        if tree.ext_order.is_empty() {
            ui.add_space(9.0);
            ui.label(
                egui::RichText::new("No files in this scan.")
                    .font(regular(12.0))
                    .color(MUTED),
            );
            return;
        }
        let total = tree.nodes[0].size.max(1);
        egui::ScrollArea::vertical()
            .id_salt("exts")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, tree.ext_order.len(), |ui, range| {
                for &id in &tree.ext_order[range] {
                    let ext = &tree.exts[id];
                    let (r, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), ROW_HEIGHT),
                        Sense::hover(),
                    );
                    let c = Columns::new(r, false);
                    let p = ui.painter();
                    if resp.hovered() {
                        p.rect_filled(r, 3, SURFACE_HOVER);
                    }
                    let y = r.center().y;
                    let [red, green, blue] = ext.color;
                    let color = Color32::from_rgb(red, green, blue);
                    p.rect_filled(
                        Rect::from_center_size(pos2(r.left() + 12.0, y), vec2(9.0, 9.0)),
                        2,
                        color,
                    );
                    let name = if ext.name.is_empty() {
                        "No extension".to_owned()
                    } else {
                        format!(".{}", ext.name)
                    };
                    truncated_name(p, pos2(r.left() + 23.0, y), c.name - 3.0, name.clone(), INK);
                    share(p, &c, y, ext.bytes as f64 / total as f64, color);
                    number_at(p, c.size, y, human(ext.bytes), regular(12.0), INK);
                    if let Some(files) = c.files {
                        number_at(p, files, y, grouped(ext.count), regular(12.0), MUTED);
                    }
                    if resp.hovered() {
                        resp.on_hover_text(format!(
                            "{} · {} files · {}",
                            name,
                            grouped(ext.count),
                            human(ext.bytes)
                        ));
                    }
                }
            });
    }
}
