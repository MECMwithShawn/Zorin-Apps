//! The system clipboard for document selections (research/GAPS.md §2.9).
//!
//! * One `arboard::Clipboard` lives for the whole process on a worker thread (dropping
//!   it loses the selection on X11), reached through a request channel.
//! * Copy and Cut write **only** through arboard: `text/html` carrying our marker
//!   `<!--AxentraWord:BASE64(docx bytes of the Fragment)-->` plus the plain text. The
//!   shell's `ctx.copy_text` is never called as well for document selections (two
//!   owners fight over the X11 selection through XWayland).
//! * Paste reads the HTML; the fragment is used when the marker is present and its
//!   plain text matches the clipboard text, else the plain text is pasted; an image-only
//!   clipboard becomes a picture.
//! * When arboard cannot start (no X server), the host falls back to egui's text
//!   clipboard (`ctx.copy_text` and the text carried by `Event::Paste`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use aw_edit::Fragment;
use base64::Engine as _;

/// Start of the marker comment in our HTML.
pub const MARKER_PREFIX: &str = "<!--AxentraWord:";
/// End of the marker comment.
pub const MARKER_SUFFIX: &str = "-->";
/// Largest fragment (docx bytes) we put into the marker; bigger copies go as HTML/text
/// only (other windows then paste the HTML's text).
pub const MAX_MARKER_BYTES: usize = 32 * 1024 * 1024;
/// How long a paste waits for the clipboard owner to answer.
pub const READ_TIMEOUT: Duration = Duration::from_millis(1500);

/// The marker comment for a fragment (`None` when it cannot be serialised or is huge).
pub fn encode_marker(frag: &Fragment) -> Option<String> {
    let bytes = frag.to_docx_bytes().ok()?;
    if bytes.len() > MAX_MARKER_BYTES {
        return None;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("{MARKER_PREFIX}{b64}{MARKER_SUFFIX}"))
}

/// The fragment carried by our marker inside `html`, if there is one and it decodes.
pub fn decode_marker(html: &str) -> Option<Fragment> {
    let start = html.find(MARKER_PREFIX)? + MARKER_PREFIX.len();
    let len = html[start..].find(MARKER_SUFFIX)?;
    let b64: String = html[start..start + len]
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .ok()?;
    Fragment::from_docx_bytes(&bytes).ok()
}

/// The `text/html` we offer for a fragment: a UTF-8 meta, our marker, then the semantic
/// HTML other applications read.
pub fn fragment_html(frag: &Fragment) -> String {
    let mut html = String::from("<meta charset=\"utf-8\">");
    if let Some(marker) = encode_marker(frag) {
        html.push_str(&marker);
    }
    html.push_str(&frag.to_html());
    html
}

/// Compare clipboard texts the way copies round-trip through other programs: line
/// endings normalised and trailing line breaks ignored.
pub fn same_text(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        s.trim_end_matches('\n').to_owned()
    }
    norm(a) == norm(b)
}

/// What a paste should insert.
#[derive(Clone, Debug, PartialEq)]
pub enum PasteSource {
    /// A rich fragment (ours, from this or another Axentra Word window).
    Fragment(Box<Fragment>),
    /// Plain text.
    Text(String),
    /// Nothing usable (the caller may try an image).
    Nothing,
}

/// Decide what to paste (GAPS §2.9): our marker's fragment when its plain text equals the
/// clipboard text (or no text is known), else the internal copy when its text matches,
/// else the text.
pub fn choose_paste(
    clipboard_text: Option<&str>,
    html: Option<&str>,
    internal: Option<&Fragment>,
) -> PasteSource {
    if let Some(frag) = html.and_then(decode_marker) {
        match clipboard_text {
            Some(t) if !same_text(&frag.plain_text, t) => {}
            _ => return PasteSource::Fragment(Box::new(frag)),
        }
    }
    if let (Some(frag), Some(t)) = (internal, clipboard_text)
        && same_text(&frag.plain_text, t)
    {
        return PasteSource::Fragment(Box::new(frag.clone()));
    }
    match clipboard_text {
        Some(t) if !t.is_empty() => PasteSource::Text(t.to_owned()),
        _ => PasteSource::Nothing,
    }
}

/// An RGBA image read from the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl ClipImage {
    /// PNG bytes of the image (for `Editor::insert_image`).
    pub fn to_png(&self) -> Option<Vec<u8>> {
        let img = image::RgbaImage::from_raw(self.width, self.height, self.rgba.clone())?;
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).ok()?;
        Some(out.into_inner())
    }
}

enum Request {
    SetHtml { html: String, plain: String },
    GetHtml,
    GetText,
    GetImage,
}

enum Reply {
    Text(Option<String>),
    Image(Option<ClipImage>),
}

/// The long-lived arboard worker.
pub struct SystemClipboard {
    tx: Option<Sender<(Request, Option<Sender<Reply>>)>>,
    ok: Arc<AtomicBool>,
}

impl SystemClipboard {
    /// Start the worker. It reports unavailable when arboard cannot connect (e.g. no X
    /// server for XWayland); the host then uses egui's text clipboard.
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<(Request, Option<Sender<Reply>>)>();
        let ok = Arc::new(AtomicBool::new(true));
        let flag = ok.clone();
        let spawned = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || worker(rx, flag));
        match spawned {
            Ok(_) => Self { tx: Some(tx), ok },
            Err(e) => {
                log::warn!("clipboard worker could not start: {e}");
                Self::disabled()
            }
        }
    }

    /// No system clipboard (tests, headless runs).
    pub fn disabled() -> Self {
        Self {
            tx: None,
            ok: Arc::new(AtomicBool::new(false)),
        }
    }

    /// arboard is connected.
    pub fn available(&self) -> bool {
        self.tx.is_some() && self.ok.load(Ordering::SeqCst)
    }

    /// Offer HTML (with our marker) and plain text. Returns false when the clipboard is
    /// unavailable (the caller then falls back to egui's text clipboard).
    pub fn set_html(&self, html: String, plain: String) -> bool {
        if !self.available() {
            return false;
        }
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send((Request::SetHtml { html, plain }, None)).is_ok())
    }

    fn ask(&self, req: Request, timeout: Duration) -> Option<Reply> {
        if !self.available() {
            return None;
        }
        let (rtx, rrx) = mpsc::channel();
        self.tx.as_ref()?.send((req, Some(rtx))).ok()?;
        rrx.recv_timeout(timeout).ok()
    }

    /// The clipboard's `text/html`, if any.
    pub fn get_html(&self, timeout: Duration) -> Option<String> {
        match self.ask(Request::GetHtml, timeout)? {
            Reply::Text(t) => t,
            Reply::Image(_) => None,
        }
    }

    /// The clipboard's text, if any.
    pub fn get_text(&self, timeout: Duration) -> Option<String> {
        match self.ask(Request::GetText, timeout)? {
            Reply::Text(t) => t,
            Reply::Image(_) => None,
        }
    }

    /// The clipboard's image, if any.
    pub fn get_image(&self, timeout: Duration) -> Option<ClipImage> {
        match self.ask(Request::GetImage, timeout)? {
            Reply::Image(i) => i,
            Reply::Text(_) => None,
        }
    }
}

/// Largest clipboard image accepted (pixels), so a hostile owner cannot exhaust memory.
const MAX_IMAGE_PIXELS: usize = 64 * 1024 * 1024;

fn worker(rx: Receiver<(Request, Option<Sender<Reply>>)>, ok: Arc<AtomicBool>) {
    let mut cb = match arboard::Clipboard::new() {
        Ok(cb) => Some(cb),
        Err(e) => {
            log::warn!("system clipboard unavailable, using text-only fallback: {e}");
            ok.store(false, Ordering::SeqCst);
            None
        }
    };
    while let Ok((req, reply)) = rx.recv() {
        let Some(cb) = cb.as_mut() else {
            if let Some(r) = reply {
                let _ = r.send(Reply::Text(None));
            }
            continue;
        };
        let answer = match req {
            Request::SetHtml { html, plain } => {
                if let Err(e) = cb.set_html(html, Some(plain)) {
                    log::warn!("clipboard write failed: {e}");
                }
                None
            }
            Request::GetHtml => Some(Reply::Text(cb.get().html().ok())),
            Request::GetText => Some(Reply::Text(cb.get_text().ok())),
            Request::GetImage => Some(Reply::Image(cb.get_image().ok().and_then(|img| {
                let (w, h) = (img.width, img.height);
                let bytes = img.bytes.into_owned();
                (w > 0
                    && h > 0
                    && w.saturating_mul(h) <= MAX_IMAGE_PIXELS
                    && bytes.len() == w * h * 4)
                    .then_some(ClipImage {
                        width: w as u32,
                        height: h as u32,
                        rgba: bytes,
                    })
            }))),
        };
        if let (Some(r), Some(a)) = (reply, answer) {
            let _ = r.send(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_round_trips_a_fragment() {
        let frag = Fragment::from_plain_text("Hello\nworld");
        let marker = encode_marker(&frag).expect("marker");
        assert!(marker.starts_with(MARKER_PREFIX) && marker.ends_with(MARKER_SUFFIX));
        let html = format!("<meta charset=\"utf-8\">{marker}<p>Hello</p>");
        let back = decode_marker(&html).expect("decodes");
        assert_eq!(back.plain_text, frag.plain_text);
        assert_eq!(back.open_end, frag.open_end);
        // Whitespace inserted by other programs inside the comment is tolerated.
        let b64 = &marker[MARKER_PREFIX.len()..marker.len() - MARKER_SUFFIX.len()];
        let wrapped = format!(
            "{MARKER_PREFIX}{}\n{}{MARKER_SUFFIX}",
            &b64[..10],
            &b64[10..]
        );
        assert!(decode_marker(&wrapped).is_some());
    }

    #[test]
    fn broken_markers_are_ignored() {
        assert!(decode_marker("<p>no marker</p>").is_none());
        assert!(decode_marker("<!--AxentraWord:not base64!!-->").is_none());
        assert!(
            decode_marker("<!--AxentraWord:aGVsbG8=-->").is_none(),
            "not a docx"
        );
        assert!(decode_marker("<!--AxentraWord:unterminated").is_none());
    }

    #[test]
    fn html_carries_marker_and_visible_html() {
        let frag = Fragment::from_plain_text("Bold");
        let html = fragment_html(&frag);
        assert!(html.contains(MARKER_PREFIX));
        assert!(html.contains("Bold"));
    }

    #[test]
    fn paste_uses_fragment_only_when_text_matches() {
        let frag = Fragment::from_plain_text("abc");
        let html = fragment_html(&frag);
        assert!(matches!(
            choose_paste(Some("abc"), Some(&html), None),
            PasteSource::Fragment(_)
        ));
        assert!(matches!(
            choose_paste(Some("abc\r\n"), Some(&html), None),
            PasteSource::Fragment(_)
        ));
        assert_eq!(
            choose_paste(Some("other"), Some(&html), None),
            PasteSource::Text("other".into())
        );
        assert!(matches!(
            choose_paste(None, Some(&html), None),
            PasteSource::Fragment(_)
        ));
        // Without HTML the internal copy is used when the text matches.
        assert!(matches!(
            choose_paste(Some("abc"), None, Some(&frag)),
            PasteSource::Fragment(_)
        ));
        assert_eq!(
            choose_paste(Some("xyz"), None, Some(&frag)),
            PasteSource::Text("xyz".into())
        );
        assert_eq!(choose_paste(None, None, None), PasteSource::Nothing);
        assert_eq!(choose_paste(Some(""), None, None), PasteSource::Nothing);
    }

    #[test]
    fn disabled_clipboard_degrades() {
        let cb = SystemClipboard::disabled();
        assert!(!cb.available());
        assert!(!cb.set_html("<p>x</p>".into(), "x".into()));
        assert!(cb.get_html(Duration::from_millis(1)).is_none());
        assert!(cb.get_text(Duration::from_millis(1)).is_none());
        assert!(cb.get_image(Duration::from_millis(1)).is_none());
    }

    #[test]
    fn clip_image_encodes_png() {
        let img = ClipImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
        };
        let png = img.to_png().expect("png");
        assert_eq!(&png[1..4], b"PNG");
        let bad = ClipImage {
            width: 3,
            height: 3,
            rgba: vec![0; 4],
        };
        assert!(bad.to_png().is_none());
    }
}
