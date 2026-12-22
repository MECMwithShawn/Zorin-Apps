//! Window layout and commands. The two tables and the map each own a clipped viewport.
use super::*;
use egui::pos2;
use egui::{Align2, CursorIcon, Frame, Id, Rect, RichText, Ui, Vec2};

fn box_at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

fn header(ui: &Ui, rect: Rect, title: &str, icon: Glyph) {
    let y = rect.top() + 21.0;
    glyph(ui, icon, pos2(rect.left() + 21.0, y), ACCENT);
    text(ui, pos2(rect.left() + 38.0, y), title, semibold(15.0), INK);
}

fn title_hint(ui: &Ui, rect: Rect, hint: &str) {
    ui.painter().text(
        pos2(rect.right() - 15.0, rect.top() + 21.0),
        Align2::RIGHT_CENTER,
        hint,
        regular(11.0),
        MUTED,
    );
}

impl App {
    fn overview(&mut self, ui: &mut Ui, r: Rect) {
        let gap = 10.0;
        let compact = r.width() < 820.0;
        let volume_w = (r.width() * 0.29).clamp(192.0, 440.0);
        let total_w = (r.width() * 0.20).clamp(122.0, 290.0);
        let volume = box_at(r.right() - volume_w, r.top(), volume_w, r.height());
        let total = box_at(volume.left() - gap - total_w, r.top(), total_w, r.height());
        let scan = Rect::from_min_max(r.min, pos2(total.left() - gap, r.bottom()));
        for card in [scan, total, volume] {
            panel(ui, card);
        }
        let pad = if compact { 10.0 } else { 15.0 };
        let y = r.top() + 22.0;
        let p = ui.painter().clone();
        glyph(ui, Glyph::Folder, pos2(scan.left() + pad + 7.0, y), ACCENT);
        text(
            ui,
            pos2(scan.left() + pad + 22.0, y),
            "Scan target",
            semibold(13.0),
            SOFT,
        );
        let root = box_at(scan.right() - pad - 40.0, y - 10.0, 40.0, 21.0);
        let home = root
            .translate(vec2(-50.0, 0.0))
            .with_max_x(root.left() - 5.0);
        if button(ui, home, "Home", Skin::Plain, true)
            .on_hover_text("Scan your home folder")
            .clicked()
        {
            self.start_scan(home_dir());
        }
        if button(ui, root, "Root", Skin::Plain, true)
            .on_hover_text("Scan the root filesystem (/)")
            .clicked()
        {
            self.start_scan("/".into());
        }
        let input_y = r.top() + 42.0;
        let command = box_at(scan.right() - pad - 56.0, input_y, 56.0, 31.0);
        let field = box_at(
            scan.left() + pad,
            input_y,
            command.left() - 8.0 - scan.left() - pad,
            31.0,
        );
        p.rect(field, 5, CANVAS, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let edit = ui.place(
            field.shrink2(vec2(6.0, 0.0)),
            egui::TextEdit::singleline(&mut self.path_text)
                .id_salt("scan-target")
                .hint_text("Folder path")
                .font(regular(14.0))
                .vertical_align(egui::Align::Center)
                .min_size(vec2(0.0, field.height()))
                .desired_width(f32::INFINITY)
                .frame(Frame::NONE),
        );
        edit.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Scan target")
        });
        if edit.has_focus() {
            p.rect_stroke(field, 5, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if let Some(s) = &self.scanning {
            let stopped = s.progress.cancel.load(Relaxed);
            if button(ui, command, "Stop", Skin::Plain, !stopped).clicked() {
                s.progress.cancel.store(true, Relaxed);
            }
            if enter {
                self.scan_field();
            }
        } else if button(
            ui,
            command,
            "Scan",
            Skin::Accent,
            !self.path_text.is_empty(),
        )
        .clicked()
            || (enter && !self.path_text.is_empty())
        {
            self.scan_field();
        }

        let left = total.left() + pad;
        text(ui, pos2(left, y), "Allocated size", semibold(12.0), SOFT);
        let usage = self
            .tree
            .as_ref()
            .map(|t| (t.nodes[0].size, t.nodes[0].files))
            .or_else(|| {
                self.scanning.as_ref().map(|s| {
                    (
                        s.progress.bytes.load(Relaxed),
                        s.progress.files.load(Relaxed),
                    )
                })
            });
        let size = usage.map_or_else(|| "—".into(), |(b, _)| human(b));
        text(
            ui,
            pos2(left, r.top() + 49.0),
            size,
            semibold(if compact { 22.0 } else { 27.0 }),
            INK,
        );
        if let Some((_, count)) = usage {
            text(
                ui,
                pos2(left, r.top() + 73.0),
                format!(
                    "{} {}",
                    grouped(count),
                    if count == 1 { "file" } else { "files" }
                ),
                regular(11.0),
                MUTED,
            );
        }

        let left = volume.left() + pad;
        glyph(ui, Glyph::Drive, pos2(left + 7.0, y), ACCENT);
        text(
            ui,
            pos2(left + 22.0, y),
            "Filesystem capacity",
            semibold(12.0),
            SOFT,
        );
        if let Some(c) = &self.capacity {
            let frac = (c.used as f64 / c.total as f64).clamp(0.0, 1.0) as f32;
            text(
                ui,
                pos2(left, r.top() + 45.0),
                format!("{:.0}% used", frac * 100.0),
                semibold(if compact { 16.0 } else { 19.0 }),
                INK,
            );
            let track = box_at(left, r.top() + 59.0, volume.width() - 2.0 * pad, 4.0);
            p.rect_filled(track, 2, LINE);
            if frac > 0.0 {
                p.rect_filled(track.with_max_x(left + track.width() * frac), 2, ACCENT);
            }
            label(
                ui,
                box_at(left, r.top() + 65.0, track.width(), 18.0),
                &format!("{} available of {}", human(c.available), human(c.total)),
                regular(11.0),
                MUTED,
            );
            ui.interact(volume, Id::new("volume-details"), Sense::hover())
                .on_hover_text(format!(
                    "{} used · {} available to you\n{}",
                    human(c.used),
                    human(c.available),
                    display_path(&self.target)
                ));
        } else {
            text(
                ui,
                pos2(left, r.top() + 52.0),
                if self.scanning.is_some() {
                    "Reading filesystem…"
                } else {
                    "Unavailable"
                },
                regular(13.0),
                MUTED,
            );
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui, r: Rect) {
        let mut x = r.left();
        for (tab, name) in [(Tab::Overview, "Overview"), (Tab::Cleanup, "Cleanup")] {
            let w = 104.0;
            let rect = box_at(x, r.top(), w, r.height());
            let on = self.tab == tab;
            if button(ui, rect, name, if on { Skin::Accent } else { Skin::Plain }, true).clicked() {
                self.tab = tab;
            }
            x += w + 6.0;
        }
    }

    fn split_layout(&mut self, ui: &mut Ui, body: Rect) -> (Rect, Rect, Rect) {
        let gap = 10.0;
        let h = body.height() - gap;
        let w = body.width() - gap;
        let table_min = 100.0f32.min(h * 0.5);
        let table_max = (h - 104.0).max(table_min);
        let mut table_h = (h * self.table_fraction).clamp(table_min, table_max);
        let y = body.top() + table_h;
        let track = box_at(body.left(), y, body.width(), gap);
        let resp = ui
            .interact(track, Id::new("split-treemap"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeVertical);
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
        {
            table_h = (p.y - body.top() - gap * 0.5).clamp(table_min, table_max);
            self.table_fraction = table_h / h;
        }
        let y = body.top() + table_h;
        let center = pos2(body.center().x, y + gap * 0.5);
        ui.painter().rect_filled(
            Rect::from_center_size(center, vec2(28.0, 2.0)),
            1,
            if resp.hovered() || resp.dragged() {
                ACCENT
            } else {
                LINE
            },
        );
        let tree_min = (w * 0.54).min(340.0);
        let tree_max = w - (w * 0.35).min(226.0);
        let mut tree_w = (w * self.folder_fraction).clamp(tree_min, tree_max);
        let handle = box_at(body.left() + tree_w, body.top(), gap, table_h);
        let resp = ui
            .interact(handle, Id::new("split-types"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
        {
            tree_w = (p.x - body.left() - gap * 0.5).clamp(tree_min, tree_max);
            self.folder_fraction = tree_w / w;
        }
        let tree = box_at(body.left(), body.top(), tree_w, table_h);
        let types = Rect::from_min_max(pos2(tree.right() + gap, body.top()), pos2(body.right(), y));
        let map = Rect::from_min_max(pos2(body.left(), y + gap), body.max);
        (tree, types, map)
    }

    fn tables(&mut self, ui: &mut Ui, tree: Rect, types: Rect) {
        panel(ui, tree);
        header(ui, tree, "Folder tree", Glyph::Folder);
        // The path refers to the completed scan even while the editable field is changed.
        let root = self.tree.as_ref().unwrap().path(0);
        let hint = display_path(&root);
        let free_width = tree.width() - 150.0;
        let measured = ui
            .painter()
            .layout_no_wrap(hint.to_string(), regular(11.0), MUTED)
            .size()
            .x;
        let width = measured.min(free_width).max(1.0);
        label(
            ui,
            box_at(tree.right() - 15.0 - width, tree.top() + 8.0, width, 26.0),
            &hint,
            regular(11.0),
            MUTED,
        );
        panel(ui, types);
        header(ui, types, "File types", Glyph::Types);
        let count = self.tree.as_ref().unwrap().ext_order.len();
        title_hint(
            ui,
            types,
            &format!(
                "{} {}",
                grouped(count as u64),
                if count == 1 { "type" } else { "types" }
            ),
        );
        let content = |r: Rect| Rect::from_min_max(r.min + vec2(7.0, 41.0), r.max - vec2(7.0, 5.0));
        self.tree_view(&mut child(ui, "folders", content(tree)));
        self.ext_view(&mut child(ui, "types", content(types)));
    }

    fn map_card(&mut self, ui: &mut Ui, map: Rect) {
        panel(ui, map);
        header(ui, map, "Treemap", Glyph::Blocks);
        let has = self.selected.is_some();
        let mut right = map.right() - 10.0;
        for (name, width, skin) in [
            ("Move to Trash…", 109.0, Skin::Danger),
            ("Copy path", 78.0, Skin::Plain),
            ("Show folder", 88.0, Skin::Plain),
            ("Open", 52.0, Skin::Plain),
        ] {
            let rect = box_at(right - width, map.top() + 8.0, width, 26.0);
            right = rect.left() - 5.0;
            let enabled = has && (name != "Move to Trash…" || self.selected != Some(0));
            let resp = button(ui, rect, name, skin, enabled);
            if resp.clicked()
                && let (Some(i), Some(t)) = (self.selected, &self.tree)
            {
                let path = t.path(i);
                match name {
                    "Copy path" => {
                        ui.ctx().copy_text(display_path(&path).into_owned());
                        self.toast = Some(("Path copied".into(), Instant::now()));
                    }
                    "Move to Trash…" => self.confirm_trash = Some((i, path)),
                    _ => {
                        let folder = name == "Show folder" && !t.nodes[i as usize].is_dir();
                        let to_open = if folder {
                            path.parent().unwrap_or(&path)
                        } else {
                            &path
                        };
                        // Absolute arguments also keep a relative name beginning with '-' unambiguous.
                        let result = std::path::absolute(to_open)
                            .and_then(|p| std::process::Command::new("xdg-open").arg(p).spawn());
                        if let Err(e) = result {
                            self.error =
                                Some(format!("Could not open {} — {e}", display_path(to_open)));
                        }
                    }
                }
            }
        }
        let crumbs = box_at(
            map.left() + 118.0,
            map.top() + 6.0,
            (right - map.left() - 124.0).max(1.0),
            30.0,
        );
        self.breadcrumbs(ui, crumbs);
        let plot = Rect::from_min_max(map.min + vec2(9.0, 42.0), map.max - vec2(9.0, 9.0));
        self.map_view(&mut child(ui, "map", plot));
    }

    fn breadcrumbs(&mut self, ui: &mut Ui, r: Rect) {
        let Some(t) = &self.tree else { return };
        let current = self.selected.unwrap_or(0);
        let mut ancestors = vec![current];
        while *ancestors.last().unwrap() != 0 {
            ancestors.push(t.nodes[*ancestors.last().unwrap() as usize].parent);
        }
        ancestors.reverse();
        let p = ui.painter().clone();
        let mut left = r.left();
        let mut pick = None;
        // Keep the selected basename readable; every shortened crumb exposes its full path.
        let max_parts = if r.width() < 170.0 {
            1
        } else if r.width() < 340.0 {
            2
        } else {
            4
        };
        let n = ancestors.len();
        for (j, &i) in ancestors
            .iter()
            .enumerate()
            .skip(n.saturating_sub(max_parts))
        {
            if j > 0 {
                let tip = pos2(left + 4.0, r.center().y);
                p.add(egui::Shape::line(
                    vec![
                        tip + vec2(-2.0, -3.0),
                        tip + vec2(1.0, 0.0),
                        tip + vec2(-2.0, 3.0),
                    ],
                    Stroke::new(1.0, DIM),
                ));
                left += 13.0;
            }
            let name = display_path(Path::new(&t.nodes[i as usize].name));
            let width = p
                .layout_no_wrap(name.to_string(), regular(12.0), SOFT)
                .size()
                .x
                .min(((r.right() - left - 13.0 * (n - j - 1) as f32) / (n - j) as f32).max(1.0));
            let rect = box_at(left, r.top(), width, r.height());
            let resp = ui
                .interact(rect, Id::new(("crumb", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            label(
                ui,
                rect,
                &name,
                regular(12.0),
                if resp.hovered() { ACCENT } else { MUTED },
            );
            if resp.hovered() {
                resp.clone()
                    .on_hover_text(display_path(&t.path(i)).to_string());
            }
            if resp.clicked() {
                pick = Some(i);
            }
            left = rect.right() + 4.0;
        }
        if let Some(i) = pick {
            self.select(i);
        }
    }

    fn footer(&self, ui: &mut Ui, r: Rect) {
        let (color, text) = if let Some(e) = &self.error {
            (RED, Cow::Borrowed(e.as_str()))
        } else if let Some(s) = &self.scanning {
            (
                ACCENT,
                Cow::Borrowed(if s.progress.cancel.load(Relaxed) {
                    "Stopping scan…"
                } else {
                    "Scanning…"
                }),
            )
        } else {
            (ACCENT, Cow::Borrowed(self.status.as_str()))
        };
        ui.painter()
            .circle_filled(pos2(r.left() + 4.0, r.center().y), 3.0, color);
        let rect = r.with_min_x(r.left() + 15.0).with_max_x(r.right() - 140.0);
        label(
            ui,
            rect,
            &text,
            regular(11.0),
            if self.error.is_some() { RED } else { MUTED },
        );
        ui.interact(rect, Id::new("scan-status"), Sense::hover())
            .on_hover_text(text.as_ref());
        ui.painter().text(
            pos2(r.right(), r.center().y),
            Align2::RIGHT_CENTER,
            "Single-filesystem scan",
            regular(11.0),
            DIM,
        );
    }

    fn placeholder(&self, ui: &mut Ui, r: Rect) {
        panel(ui, r);
        let c = r.center();
        if let Some(s) = &self.scanning {
            ui.place(
                Rect::from_center_size(c - vec2(0.0, 36.0), Vec2::splat(22.0)),
                egui::Spinner::new().color(ACCENT),
            );
            ui.painter().text(
                c,
                Align2::CENTER_CENTER,
                "Scanning files",
                semibold(19.0),
                INK,
            );
            ui.painter().text(
                c + vec2(0.0, 25.0),
                Align2::CENTER_CENTER,
                format!(
                    "{} files  ·  {}",
                    grouped(s.progress.files.load(Relaxed)),
                    human(s.progress.bytes.load(Relaxed))
                ),
                regular(13.0),
                MUTED,
            );
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else {
            glyph(ui, Glyph::Folder, c - vec2(0.0, 33.0), MUTED);
            ui.painter().text(
                c,
                Align2::CENTER_CENTER,
                "No scan results",
                semibold(19.0),
                INK,
            );
            ui.painter().text(
                c + vec2(0.0, 25.0),
                Align2::CENTER_CENTER,
                "Enter a readable path and select Scan.",
                regular(13.0),
                MUTED,
            );
        }
    }

    fn overlays(&mut self, ui: &mut Ui) {
        if let Some((_, path)) = &self.confirm_trash {
            let mut confirm = false;
            let dialog = egui::Modal::new(Id::new("trash-confirm"))
                .frame(
                    Frame::new()
                        .fill(SURFACE)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(10)
                        .inner_margin(20),
                )
                .show(ui.ctx(), |ui| {
                    ui.set_width(374.0);
                    ui.label(
                        RichText::new("Move to Trash?")
                            .font(semibold(20.0))
                            .color(INK),
                    );
                    ui.add_space(12.0);
                    let full_path = display_path(path);
                    egui::ScrollArea::vertical()
                        .max_height(112.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&*full_path).font(regular(14.0)).color(INK),
                                )
                                .wrap(),
                            );
                        });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("You can restore this item from the Trash.").color(MUTED),
                    );
                    ui.add_space(18.0);
                    let (row, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
                    let yes = row.with_min_x(row.right() - 109.0);
                    let cancel = box_at(yes.left() - 78.0, row.top(), 70.0, row.height());
                    if button(ui, cancel, "Cancel", Skin::Plain, true).clicked() {
                        ui.close();
                    }
                    confirm = button(ui, yes, "Move to Trash", Skin::Danger, true).clicked();
                });
            if confirm {
                if let Some((i, path)) = self.confirm_trash.take() {
                    self.trash(i, &path);
                }
            } else if dialog.should_close() {
                self.confirm_trash = None;
            }
        } else if let Some((message, shown)) = &self.toast {
            let Some(left) = Duration::from_secs(3).checked_sub(shown.elapsed()) else {
                self.toast = None;
                return;
            };
            ui.ctx().request_repaint_after(left);
            egui::Area::new(Id::new("toast"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -34.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    Frame::new()
                        .fill(TINT)
                        .stroke(Stroke::new(1.0, ACCENT))
                        .corner_radius(6)
                        .inner_margin(egui::Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.set_max_width((ui.ctx().content_rect().width() - 80.0).max(120.0));
                            ui.add(egui::Label::new(RichText::new(message).color(INK)).truncate());
                        })
                });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll_scan();
        self.poll_cleanup();
        let window = ui.max_rect();
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.painter().rect_filled(window, 0, CANVAS);
        title_bar(ui, &self.mark, maximized);
        let top = ui.cursor().min.y + 12.0;
        let margin = if window.width() < 820.0 { 10.0 } else { 16.0 };
        let summary = box_at(
            window.left() + margin,
            top,
            window.width() - 2.0 * margin,
            88.0,
        );
        self.overview(ui, summary);
        let status = box_at(
            summary.left(),
            window.bottom() - 26.0,
            summary.width(),
            24.0,
        );
        self.footer(ui, status);
        let body = Rect::from_min_max(
            pos2(summary.left(), summary.bottom() + 10.0),
            pos2(summary.right(), status.top() - 2.0),
        );
        if self.tree.is_some() {
            let tabs = box_at(body.left(), body.top(), body.width(), 30.0);
            self.tab_bar(ui, tabs);
            let body = Rect::from_min_max(pos2(body.left(), tabs.bottom() + 8.0), body.max);
            if self.tab == Tab::Cleanup {
                self.cleanup_view(ui, body);
            } else {
                let (folders, types, map) = self.split_layout(ui, body);
                self.tables(ui, folders, types);
                self.map_card(ui, map);
            }
        } else {
            self.placeholder(ui, body);
        }
        if !maximized && self.confirm_trash.is_none() && !self.cleanup.confirm {
            window_frame(ui.ctx(), window);
        }
        self.overlays(ui);
        self.cleanup_confirm(ui);
    }
}
