//! Pictures: decoded off the UI thread into egui textures sized to how they are drawn.
//!
//! * Formats: PNG, JPEG, GIF, BMP and WebP (the `image` features the workspace enables).
//!   EMF, WMF, SVG, TIFF and anything unrecognised draw the grey placeholder box with a
//!   picture icon (as PDF export does).
//! * A picture is decoded at most at the size it is drawn in device pixels (never above its
//!   own size), on one of two worker threads; until then a light grey box is drawn. After a
//!   large zoom change it is decoded again (the old texture stays until the new one is
//!   ready).
//! * Entries are keyed by the address of the picture's bytes (`Arc<[u8]>`), which the entry
//!   keeps alive, so the address cannot be reused while it is cached.

use std::collections::HashMap;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use aw_model::{ImageId, ImageStore};
use eframe::egui::{self, Color32, ColorImage, Rect, Shape, TextureHandle, TextureOptions, pos2};
use image::{DynamicImage, ImageFormat};

use super::gpu::prims_to_shapes;
use super::scene::{self, Prim};

/// Largest decoded side.
const MAX_SIDE: u32 = 4096;
/// Entries unused this many frames lose their texture.
const IDLE_FRAMES: u64 = 600;
/// Entries kept at most.
const MAX_ENTRIES: usize = 256;
/// Worker threads.
const WORKERS: usize = 2;
/// Colour of a picture still being decoded.
const PENDING_FILL: Color32 = Color32::from_rgb(0xF0, 0xF0, 0xF0);

/// The formats we can decode, from the magic bytes, else from the extension.
pub(crate) fn classify(bytes: &[u8], ext: &str) -> Option<ImageFormat> {
    let supported = |f: ImageFormat| {
        matches!(
            f,
            ImageFormat::Png
                | ImageFormat::Jpeg
                | ImageFormat::Gif
                | ImageFormat::Bmp
                | ImageFormat::WebP
        )
    };
    match image::guess_format(bytes) {
        Ok(f) => supported(f).then_some(f),
        Err(_) => ImageFormat::from_extension(ext).filter(|f| supported(*f)),
    }
}

/// A decoded picture (straight alpha RGBA).
#[derive(Clone, Debug)]
pub(crate) struct Decoded {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The picture's own size.
    pub source: [u32; 2],
}

/// Decode `bytes` and reduce it to at most `target` (never enlarged). Errors are strings
/// (corrupt data, limits exceeded, decoder panics).
pub(crate) fn decode(
    bytes: &[u8],
    format: ImageFormat,
    target: [u32; 2],
) -> Result<Decoded, String> {
    let run = || -> Result<Decoded, String> {
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(30_000);
        limits.max_image_height = Some(30_000);
        limits.max_alloc = Some(768 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode().map_err(|e| e.to_string())?;
        let source = [img.width(), img.height()];
        if source[0] == 0 || source[1] == 0 {
            return Err("empty picture".into());
        }
        let tw = target[0].clamp(1, MAX_SIDE).min(source[0]);
        let th = target[1].clamp(1, MAX_SIDE).min(source[1]);
        let img = if [tw, th] == source {
            img
        } else if source[0] >= 2 * tw && source[1] >= 2 * th {
            img.thumbnail_exact(tw, th)
        } else {
            img.resize_exact(tw, th, image::imageops::FilterType::Triangle)
        };
        let rgba = DynamicImage::to_rgba8(&img);
        let (width, height) = rgba.dimensions();
        Ok(Decoded {
            rgba: rgba.into_raw(),
            width,
            height,
            source,
        })
    };
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| Err("decoder panicked".into()))
}

/// Device-pixel size a picture drawn in `rect` (logical points) needs.
pub(crate) fn target_size(rect: Rect, ppp: f32, max_side: u32) -> [u32; 2] {
    let side = |v: f32| {
        let v = (v * ppp).round();
        if v.is_finite() {
            (v.max(1.0) as u32).min(max_side.max(1))
        } else {
            1
        }
    };
    [side(rect.width()), side(rect.height())]
}

type Key = (usize, usize);

struct Job {
    key: Key,
    ticket: u64,
    bytes: Arc<[u8]>,
    format: ImageFormat,
    target: [u32; 2],
    ctx: Option<egui::Context>,
}

struct Done {
    key: Key,
    ticket: u64,
    result: Result<Decoded, String>,
}

struct Entry {
    bytes: Arc<[u8]>,
    format: Option<ImageFormat>,
    texture: Option<(TextureHandle, [u32; 2])>,
    source: Option<[u32; 2]>,
    /// Ticket and target of the decode in flight.
    pending: Option<(u64, [u32; 2])>,
    failed: bool,
    last_used: u64,
}

/// Counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageStats {
    /// Pictures with a texture.
    pub ready: usize,
    /// Decodes started.
    pub decodes: u64,
    /// Pictures that could not be decoded (placeholder drawn).
    pub failed: usize,
}

pub(crate) struct ImageCache {
    entries: HashMap<Key, Entry>,
    jobs: Option<Sender<Job>>,
    workers_started: bool,
    done_tx: Sender<Done>,
    done_rx: Receiver<Done>,
    next_ticket: u64,
    frame: u64,
    decodes: u64,
}

fn worker(rx: Arc<Mutex<Receiver<Job>>>, out: Sender<Done>) {
    loop {
        let job = {
            let guard = rx.lock().unwrap_or_else(PoisonError::into_inner);
            guard.recv()
        };
        let Ok(job) = job else {
            return;
        };
        let result = decode(&job.bytes, job.format, job.target);
        if out
            .send(Done {
                key: job.key,
                ticket: job.ticket,
                result,
            })
            .is_err()
        {
            return;
        }
        if let Some(ctx) = job.ctx {
            ctx.request_repaint();
        }
    }
}

impl ImageCache {
    pub(crate) fn new() -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            jobs: None,
            workers_started: false,
            done_tx,
            done_rx,
            next_ticket: 1,
            frame: 1,
            decodes: 0,
        }
    }

    pub(crate) fn stats(&self) -> ImageStats {
        ImageStats {
            ready: self
                .entries
                .values()
                .filter(|e| e.texture.is_some())
                .count(),
            decodes: self.decodes,
            failed: self
                .entries
                .values()
                .filter(|e| e.format.is_none() || (e.failed && e.texture.is_none()))
                .count(),
        }
    }

    fn start_workers(&mut self) {
        if self.workers_started {
            return;
        }
        self.workers_started = true;
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let mut any = false;
        for i in 0..WORKERS {
            let rx = rx.clone();
            let out = self.done_tx.clone();
            if std::thread::Builder::new()
                .name(format!("axentra-image-{i}"))
                .spawn(move || worker(rx, out))
                .is_ok()
            {
                any = true;
            }
        }
        self.jobs = any.then_some(tx);
    }

    /// Upload finished decodes (call once per frame before drawing).
    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(done) = self.done_rx.try_recv() {
            let Some(e) = self.entries.get_mut(&done.key) else {
                continue;
            };
            if e.pending.is_none_or(|(t, _)| t != done.ticket) {
                continue;
            }
            e.pending = None;
            match done.result {
                Ok(d) => {
                    let size = [d.width as usize, d.height as usize];
                    if d.rgba.len() != size[0] * size[1] * 4 {
                        e.failed = true;
                        continue;
                    }
                    let image = ColorImage::from_rgba_unmultiplied(size, &d.rgba);
                    let name = format!("axentra-picture-{:x}", done.key.0);
                    let handle = ctx.load_texture(name, image, TextureOptions::LINEAR);
                    e.texture = Some((handle, [d.width, d.height]));
                    e.source = Some(d.source);
                    e.failed = false;
                }
                Err(err) => {
                    log::warn!("picture could not be decoded: {err}");
                    e.failed = true;
                }
            }
        }
    }

    fn request(&mut self, key: Key, target: [u32; 2], ctx: &egui::Context) {
        self.start_workers();
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        let Some(e) = self.entries.get_mut(&key) else {
            return;
        };
        let Some(format) = e.format else {
            return;
        };
        e.pending = Some((ticket, target));
        self.decodes += 1;
        let job = Job {
            key,
            ticket,
            bytes: e.bytes.clone(),
            format,
            target,
            ctx: Some(ctx.clone()),
        };
        let job = match &self.jobs {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        // No worker thread: decode here.
        let result = decode(&job.bytes, job.format, job.target);
        let _ = self.done_tx.send(Done {
            key,
            ticket,
            result,
        });
        self.poll(ctx);
    }

    /// Shapes for picture `id` drawn in `rect` (absolute logical points). `unit` is device
    /// pixels per logical pixel at 100 % zoom (placeholder strokes).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shapes(
        &mut self,
        ctx: &egui::Context,
        store: &ImageStore,
        id: ImageId,
        rect: Rect,
        ppp: f32,
        unit: f32,
        fade: Option<Color32>,
        dark: bool,
        out: &mut Vec<Shape>,
    ) {
        let placeholder = |out: &mut Vec<Shape>| {
            let dev = Rect::from_min_max(
                pos2(rect.min.x * ppp, rect.min.y * ppp),
                pos2(rect.max.x * ppp, rect.max.y * ppp),
            );
            let mut prims: Vec<Prim> = Vec::new();
            scene::image_placeholder(dev, unit, dark, &mut prims);
            prims_to_shapes(&prims, 1.0 / ppp, out);
        };
        let Some(src) = store.get(id) else {
            placeholder(out);
            return;
        };
        let key: Key = (src.bytes.as_ptr() as usize, src.bytes.len());
        let frame = self.frame;
        let e = self.entries.entry(key).or_insert_with(|| Entry {
            bytes: src.bytes.clone(),
            format: classify(&src.bytes, &src.ext),
            texture: None,
            source: None,
            pending: None,
            failed: false,
            last_used: frame,
        });
        e.last_used = frame;
        if e.format.is_none() || (e.failed && e.texture.is_none()) {
            placeholder(out);
            return;
        }
        let max_side = ctx.input(|i| i.max_texture_side).min(MAX_SIDE as usize) as u32;
        let target = target_size(rect, ppp, max_side);
        let mut want = None;
        match &e.texture {
            Some((tex, size)) => {
                out.push(Shape::image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                ));
                let src_size = e.source.unwrap_or(*size);
                let grow = (target[0] as f32 > size[0] as f32 * 1.25 && size[0] < src_size[0])
                    || (target[1] as f32 > size[1] as f32 * 1.25 && size[1] < src_size[1]);
                let shrink = size[0].max(size[1]) > 512
                    && target[0] * 2 < size[0]
                    && target[1] * 2 < size[1];
                if (grow || shrink) && e.pending.is_none() && !e.failed {
                    want = Some(target);
                }
            }
            None => {
                out.push(Shape::rect_filled(rect, 0.0, PENDING_FILL));
                if e.pending.is_none() {
                    want = Some(target);
                }
            }
        }
        if let Some(f) = fade {
            out.push(Shape::rect_filled(rect, 0.0, f));
        }
        if let Some(t) = want {
            self.request(key, t, ctx);
        }
    }

    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.entries
            .retain(|_, e| frame.saturating_sub(e.last_used) <= IDLE_FRAMES || e.pending.is_some());
        if self.entries.len() > MAX_ENTRIES {
            let mut ages: Vec<(u64, Key)> = self
                .entries
                .iter()
                .map(|(k, e)| (e.last_used, *k))
                .collect();
            ages.sort_unstable();
            for (_, k) in ages.iter().take(self.entries.len() - MAX_ENTRIES) {
                self.entries.remove(k);
            }
        }
        self.frame += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([
                (x * 255 / w.max(1)) as u8,
                (y * 255 / h.max(1)) as u8,
                128,
                255,
            ]);
        }
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .expect("encode png");
        out
    }

    #[test]
    fn classify_by_magic_then_extension() {
        assert_eq!(classify(&png(2, 2), "bin"), Some(ImageFormat::Png));
        assert_eq!(classify(b"\x01\x00\x00\x00 EMF junk", "emf"), None);
        assert_eq!(classify(b"<svg xmlns=", "svg"), None);
        assert_eq!(classify(b"II*\0tiff", "tiff"), None, "TIFF is not enabled");
        // Unknown magic but a known extension: try (and fail later if it is not one).
        assert_eq!(classify(b"???", "png"), Some(ImageFormat::Png));
    }

    #[test]
    fn decode_scales_down_but_never_up() {
        let bytes = png(40, 20);
        let d = decode(&bytes, ImageFormat::Png, [10, 5]).unwrap();
        assert_eq!((d.width, d.height, d.source), (10, 5, [40, 20]));
        let d = decode(&bytes, ImageFormat::Png, [400, 200]).unwrap();
        assert_eq!((d.width, d.height), (40, 20));
        assert_eq!(d.rgba.len(), 40 * 20 * 4);
    }

    #[test]
    fn corrupt_data_is_an_error_not_a_panic() {
        let mut bytes = png(16, 16);
        bytes.truncate(40);
        assert!(decode(&bytes, ImageFormat::Png, [16, 16]).is_err());
        assert!(decode(b"", ImageFormat::Jpeg, [16, 16]).is_err());
        assert!(decode(&[0xFF; 100], ImageFormat::Gif, [16, 16]).is_err());
    }

    #[test]
    fn target_size_is_clamped() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.4, 0.1));
        assert_eq!(target_size(r, 2.0, 4096), [201, 1]);
        let huge = Rect::from_min_max(pos2(0.0, 0.0), pos2(1e9, f32::NAN));
        assert_eq!(target_size(huge, 1.0, 4096), [4096, 1]);
    }
}
