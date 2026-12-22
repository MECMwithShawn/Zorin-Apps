//! Axentra Space, the Axentra suite's native disk usage viewer.
mod cleanup;
mod dashboard;
mod scan;
mod style;
mod system;
mod treemap;
mod views;

use eframe::egui::{self, Color32, Sense, Stroke, StrokeKind, TextureHandle, vec2};
use scan::{Progress, Tree};
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use style::*;

const ACCENT: Color32 = Color32::from_rgb(0x4F, 0xC3, 0xA1);
const DIR_COLOR: [u8; 3] = [106, 127, 145];

fn human(b: u64) -> String {
    const U: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < U.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[u])
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut result = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

fn display_path(path: &Path) -> Cow<'_, str> {
    match path.to_str() {
        Some(s) if !s.chars().any(char::is_control) => Cow::Borrowed(s),
        _ => Cow::Owned(format!("{path:?}")),
    }
}

struct Capacity {
    total: u64,
    used: u64,
    available: u64,
}

impl Capacity {
    fn read(path: &Path) -> Option<Self> {
        let fs = rustix::fs::statvfs(path).ok()?;
        let unit = if fs.f_frsize == 0 {
            fs.f_bsize
        } else {
            fs.f_frsize
        };
        let total = fs.f_blocks.saturating_mul(unit);
        (total > 0).then(|| Self {
            total,
            used: fs.f_blocks.saturating_sub(fs.f_bfree).saturating_mul(unit),
            available: fs.f_bavail.saturating_mul(unit),
        })
    }
}

struct ScanResult {
    tree: Tree,
    capacity: Option<Capacity>,
}
struct Scanning {
    progress: Arc<Progress>,
    rx: mpsc::Receiver<std::io::Result<ScanResult>>,
    started: Instant,
}

struct Map {
    rects: Vec<treemap::R>,
    hit_ids: Vec<u32>,
    tex: TextureHandle,
    px_size: [usize; 2],
}

struct App {
    mark: TextureHandle,
    path_text: String,
    target: PathBuf,
    scanning: Option<Scanning>,
    tree: Option<Tree>,
    capacity: Option<Capacity>,
    error: Option<String>,
    expanded: HashSet<u32>,
    selected: Option<u32>,
    scroll_to_selected: bool,
    map: Option<Map>,
    map_dirty: bool,
    pending_size: Option<([usize; 2], Instant)>,
    confirm_trash: Option<(u32, PathBuf)>,
    status: String,
    toast: Option<(String, Instant)>,
    rows: Vec<(u32, u16)>,
    rows_dirty: bool,
    table_fraction: f32,
    folder_fraction: f32,
    tab: Tab,
    cleanup: cleanup::CleanupState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Cleanup,
}

impl App {
    fn new(path: PathBuf, ctx: &egui::Context, icon: &egui::IconData) -> Self {
        configure(ctx);
        let mark = ctx.load_texture(
            "axentra-space-mark",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let mut app = App {
            mark,
            path_text: display_path(&path).into_owned(),
            target: path.clone(),
            scanning: None,
            tree: None,
            capacity: None,
            error: None,
            expanded: HashSet::new(),
            selected: None,
            scroll_to_selected: false,
            map: None,
            map_dirty: true,
            pending_size: None,
            confirm_trash: None,
            status: String::new(),
            toast: None,
            rows: Vec::new(),
            rows_dirty: true,
            table_fraction: 0.50,
            folder_fraction: 0.65,
            tab: Tab::Overview,
            cleanup: Default::default(),
        };
        app.start_scan(path);
        app
    }

    fn start_scan(&mut self, path: PathBuf) {
        // Node ids must stay valid until a running cleanup has finished.
        if self.cleanup.deleting.is_some() {
            self.toast = Some(("Wait for the cleanup to finish".into(), Instant::now()));
            return;
        }
        if let Some(s) = &self.scanning {
            s.progress.cancel.store(true, Relaxed);
        }
        self.path_text = display_path(&path).into_owned();
        self.target = path.clone();
        self.tree = None;
        self.map = None;
        self.capacity = None;
        self.confirm_trash = None;
        self.selected = None;
        self.scroll_to_selected = false;
        self.pending_size = None;
        self.rows.clear();
        self.expanded.clear();
        self.toast = None;
        self.error = None;
        self.status.clear();
        let progress = Arc::new(Progress::default());
        let (tx, rx) = mpsc::channel();
        let p = Arc::clone(&progress);
        std::thread::spawn(move || {
            let result = scan::scan(&path, &p).map(|tree| ScanResult {
                tree,
                capacity: Capacity::read(&path),
            });
            let _ = tx.send(result);
        });
        self.scanning = Some(Scanning {
            progress,
            rx,
            started: Instant::now(),
        });
    }

    fn scan_field(&mut self) {
        // A CLI target may contain non-UTF-8 bytes. Rescanning its displayed
        // representation must reuse the original path.
        let path = if self.path_text == display_path(&self.target) {
            self.target.clone()
        } else if self.path_text == "~" || self.path_text.starts_with("~/") {
            home_dir().join(self.path_text.strip_prefix("~/").unwrap_or(""))
        } else {
            PathBuf::from(&self.path_text)
        };
        self.start_scan(path);
    }

    fn poll_scan(&mut self) {
        let Some(s) = &self.scanning else { return };
        match s.rx.try_recv() {
            Ok(Ok(result)) => {
                let outcome = if s.progress.cancel.load(Relaxed) {
                    "Scan stopped"
                } else {
                    "Scan complete"
                };
                self.status = format!("{outcome}  ·  {:.1} s", s.started.elapsed().as_secs_f32());
                if result.tree.errors > 0 {
                    self.status
                        .push_str(&format!("  ·  {} unreadable", grouped(result.tree.errors)));
                }
                self.tree = Some(result.tree);
                self.cleanup = Default::default();
                self.capacity = result.capacity;
                self.expanded.insert(0);
                self.map_dirty = true;
                self.rows_dirty = true;
                self.scanning = None;
            }
            Ok(Err(e)) => {
                self.error = Some(format!(
                    "Could not scan {} — {e}",
                    display_path(&self.target)
                ));
                self.scanning = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error = Some("The scan worker exited early.".into());
                self.scanning = None;
            }
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(t) = &self.tree else { return };
        let mut stack = vec![(0u32, 0u16)];
        while let Some((i, d)) = stack.pop() {
            self.rows.push((i, d));
            if self.expanded.contains(&i) {
                stack.extend(t.children(i).rev().map(|c| (c, d + 1)));
            }
        }
        self.rows_dirty = false;
    }

    fn select(&mut self, i: u32) {
        let Some(t) = &self.tree else { return };
        let mut p = i;
        while p != 0 {
            p = t.nodes[p as usize].parent;
            self.rows_dirty |= self.expanded.insert(p);
        }
        self.selected = Some(i);
        self.scroll_to_selected = true;
    }

    fn trash(&mut self, i: u32, path: &Path) {
        let Some(t) = &mut self.tree else { return };
        if i == 0 || t.nodes.get(i as usize).is_none_or(|n| n.removed) || t.path(i) != path {
            return;
        }
        let result = std::path::absolute(path).and_then(|absolute| {
            std::process::Command::new("gio")
                .args(["trash", "--"])
                .arg(absolute)
                .output()
        });
        match result {
            Ok(o) if o.status.success() => {
                t.remove(i);
                self.toast = Some((
                    format!("Moved {} to Trash", display_path(path)),
                    Instant::now(),
                ));
                self.selected = None;
                self.error = None;
                self.map_dirty = true;
                self.rows_dirty = true;
            }
            Ok(o) => {
                self.error = Some(format!(
                    "Trash failed — {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
            Err(e) => self.error = Some(format!("Trash failed — {e}")),
        }
    }

    fn map_view(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        let Some(t) = &self.tree else { return };
        if t.nodes[0].size == 0 || (t.nodes[0].is_dir() && t.nodes[0].files == 0) {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No file blocks to display",
                regular(14.0),
                MUTED,
            );
            return;
        }
        let ppp = ui.ctx().pixels_per_point();
        let want = [
            (rect.width() * ppp).round().max(1.0) as usize,
            (rect.height() * ppp).round().max(1.0) as usize,
        ];
        let stale = self.map.as_ref().is_none_or(|m| m.px_size != want);
        if stale || self.map_dirty {
            let ready = self.map_dirty
                || self.map.is_none()
                || match self.pending_size {
                    Some((s, at)) if s == want => at.elapsed() >= Duration::from_millis(120),
                    _ => {
                        self.pending_size = Some((want, Instant::now()));
                        false
                    }
                };
            if ready {
                let rects = treemap::layout(t, want[0] as f64, want[1] as f64);
                let (px, hit_ids) = treemap::render(t, &rects, want[0], want[1], DIR_COLOR);
                let img = egui::ColorImage::from_rgba_unmultiplied(want, &px);
                let tex = ui
                    .ctx()
                    .load_texture("treemap", img, egui::TextureOptions::NEAREST);
                self.map = Some(Map {
                    rects,
                    hit_ids,
                    tex,
                    px_size: want,
                });
                self.map_dirty = false;
                self.pending_size = None;
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(130));
            }
        }
        let Some(m) = &self.map else { return };
        egui::Image::from_texture(&m.tex)
            .corner_radius(5)
            .paint_at(ui, rect);
        let p = ui.painter_at(rect);
        p.rect_stroke(rect, 5, Stroke::new(1.0, LINE), StrokeKind::Inside);
        // While a resize is debounced, draw and hit-test in the same scaled texture coordinates.
        let sx = rect.width() / m.px_size[0] as f32;
        let sy = rect.height() / m.px_size[1] as f32;
        if let Some(s) = self.selected
            && let Some(r) = m.rects.get(s as usize)
            && r.w > 0.0
        {
            let tile = egui::Rect::from_min_size(
                rect.min + vec2(r.x as f32 * sx, r.y as f32 * sy),
                vec2(r.w as f32 * sx, r.h as f32 * sy),
            );
            p.rect_stroke(tile, 1, Stroke::new(3.0, CANVAS), StrokeKind::Inside);
            p.rect_stroke(
                tile,
                1,
                Stroke::new(1.5, Color32::WHITE),
                StrokeKind::Inside,
            );
        }
        if let Some(pos) = resp.hover_pos() {
            let q = pos - rect.min;
            let x = (q.x / sx) as usize;
            let y = (q.y / sy) as usize;
            if x < m.px_size[0] && y < m.px_size[1] {
                let i = m.hit_ids[y * m.px_size[0] + x];
                let path = t.path(i);
                resp.clone().on_hover_text(format!(
                    "{}\n{}",
                    display_path(&path),
                    human(t.nodes[i as usize].size)
                ));
                if resp.clicked() {
                    self.select(i);
                }
            }
        }
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

fn main() -> eframe::Result {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(home_dir);
    let icon = Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/axentra-space-256.png"))
            .expect("bundled icon"),
    );
    eframe::run_native(
        "Axentra Space",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_app_id("axentra-space")
                .with_decorations(false)
                .with_icon(Arc::clone(&icon))
                .with_inner_size([1200.0, 800.0])
                .with_min_inner_size([700.0, 450.0]),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(App::new(path, &cc.egui_ctx, &icon)))),
    )
}
