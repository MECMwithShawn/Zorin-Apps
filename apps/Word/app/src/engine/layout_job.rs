//! Re-layout scheduling: layout must never block typing.
//!
//! The [`LayoutEngine`] lays the document out again whenever the editor's revision (or a
//! layout option) changes. While a pass is cheap (incremental layout of one paragraph is
//! a few milliseconds) it runs on the UI thread so the caret and the text never lag. When
//! a pass takes longer than [`ASYNC_THRESHOLD`], later passes move to a worker thread:
//! the latest `Document` snapshot (a cheap clone of `Arc`ed blocks) and the `Layouter`
//! go to the worker, and the canvas keeps painting the previous `LayoutDoc` until the new
//! one arrives (caret and selection may use the stale layout briefly; every geometry
//! query clamps, so stale paths never panic). When passes become cheap again, layout
//! returns to the UI thread.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aw_layout::{LayoutDoc, LayoutOptions, Layouter};
use aw_model::Document;
use aw_text::FontSystem;

/// A synchronous pass slower than this moves layout to the worker (Word-like typing
/// needs the frame to stay under ~16 ms).
pub const ASYNC_THRESHOLD: Duration = Duration::from_millis(12);
/// Passes faster than this bring layout back to the UI thread.
pub const SYNC_THRESHOLD: Duration = Duration::from_millis(6);

/// Something that wakes the UI when a background pass finishes.
pub type Waker = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;

struct Job {
    doc: Document,
    rev: u64,
    opts: LayoutOptions,
    layouter: Box<Layouter>,
}

struct Done {
    layout: Arc<LayoutDoc>,
    rev: u64,
    opts: LayoutOptions,
    layouter: Box<Layouter>,
    elapsed: Duration,
}

struct Worker {
    tx: Sender<Job>,
    rx: Receiver<Done>,
}

/// Where layout currently runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// On the UI thread, inside `update`.
    Sync,
    /// On the worker thread.
    Async,
}

/// The current layout of the document and the machinery that keeps it current.
pub struct LayoutEngine {
    fonts: Arc<FontSystem>,
    /// `None` while lent to the worker.
    layouter: Option<Box<Layouter>>,
    current: Arc<LayoutDoc>,
    current_rev: Option<u64>,
    current_opts: LayoutOptions,
    mode: Mode,
    worker: Option<Worker>,
    /// The newest request that could not be sent yet (the worker was busy).
    wanted: Option<(Document, u64, LayoutOptions)>,
    in_flight: Option<u64>,
    last_elapsed: Duration,
    waker: Waker,
    /// Never use the worker (tests that need deterministic layout, `--screenshot`).
    force_sync: bool,
}

impl LayoutEngine {
    pub fn new(fonts: Arc<FontSystem>) -> Self {
        Self {
            fonts,
            layouter: Some(Box::new(Layouter::new())),
            current: Arc::new(LayoutDoc::default()),
            current_rev: None,
            current_opts: LayoutOptions::default(),
            mode: Mode::Sync,
            worker: None,
            wanted: None,
            in_flight: None,
            last_elapsed: Duration::ZERO,
            waker: Arc::new(Mutex::new(None)),
            force_sync: false,
        }
    }

    /// Never move layout to the worker.
    pub fn set_force_sync(&mut self, on: bool) {
        self.force_sync = on;
        if on {
            self.mode = Mode::Sync;
        }
    }

    /// The function called when a background pass finishes (repaints the window).
    pub fn set_waker(&self, wake: Box<dyn Fn() + Send>) {
        if let Ok(mut w) = self.waker.lock() {
            *w = Some(wake);
        }
    }

    /// The layout to paint and hit-test (possibly one revision behind in async mode).
    pub fn current(&self) -> &Arc<LayoutDoc> {
        &self.current
    }

    /// The revision `current()` was laid out from.
    pub fn current_rev(&self) -> Option<u64> {
        self.current_rev
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// How long the last pass took.
    pub fn last_elapsed(&self) -> Duration {
        self.last_elapsed
    }

    /// The layout is up to date for `rev` and `opts`.
    pub fn is_current(&self, rev: u64, opts: &LayoutOptions) -> bool {
        self.current_rev == Some(rev) && self.current_opts == *opts
    }

    /// A background pass is running or queued.
    pub fn busy(&self) -> bool {
        self.in_flight.is_some() || self.wanted.is_some()
    }

    /// Forget every cached layout (a different document was opened, fonts changed). The
    /// next `update` lays out from scratch on the UI thread.
    pub fn reset(&mut self) {
        // A pass in flight still returns its layouter; its result is dropped by revision.
        self.wanted = None;
        if let Some(l) = self.layouter.as_mut() {
            l.invalidate();
        } else {
            self.layouter = Some(Box::new(Layouter::new()));
            // The lent layouter comes back later and is then discarded.
            self.in_flight = self.in_flight.map(|_| u64::MAX);
        }
        self.current = Arc::new(LayoutDoc::default());
        self.current_rev = None;
        self.mode = Mode::Sync;
    }

    /// Take finished background results. Returns true when `current()` changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Some(done) = self.worker.as_ref().and_then(|w| w.rx.try_recv().ok()) {
            changed |= self.accept(done);
        }
        changed
    }

    fn accept(&mut self, done: Done) -> bool {
        let stale_reset = self.in_flight == Some(u64::MAX);
        self.in_flight = None;
        self.last_elapsed = done.elapsed;
        if stale_reset {
            // Started before `reset`: the layouter belongs to the old document.
            self.flush_wanted();
            return false;
        }
        if self.layouter.is_none() {
            self.layouter = Some(done.layouter);
        }
        let newer = self.current_rev.is_none_or(|r| done.rev >= r);
        if newer {
            self.current = done.layout;
            self.current_rev = Some(done.rev);
            self.current_opts = done.opts;
        }
        if done.elapsed < SYNC_THRESHOLD && self.wanted.is_none() {
            self.mode = Mode::Sync;
        }
        self.flush_wanted();
        newer
    }

    fn flush_wanted(&mut self) {
        if let Some((doc, rev, opts)) = self.wanted.take() {
            if self.is_current(rev, &opts) {
                return;
            }
            self.send(doc, rev, opts);
        }
    }

    /// Lay out `doc` (revision `rev`) if the current layout is older. Returns true when
    /// `current()` changed during this call.
    pub fn update(&mut self, doc: &Document, rev: u64, opts: &LayoutOptions) -> bool {
        let mut changed = self.poll();
        if self.is_current(rev, opts) {
            return changed;
        }
        if self.mode == Mode::Async && !self.force_sync && self.current_rev.is_some() {
            if self.in_flight.is_some() || self.layouter.is_none() {
                self.wanted = Some((doc.clone(), rev, opts.clone()));
            } else {
                self.send(doc.clone(), rev, opts.clone());
            }
            return changed;
        }
        if self.layouter.is_none() {
            // Lent to the worker (mode just switched back): wait for it in the background.
            self.wanted = Some((doc.clone(), rev, opts.clone()));
            return changed;
        }
        changed |= self.run_sync(doc, rev, opts);
        changed
    }

    fn run_sync(&mut self, doc: &Document, rev: u64, opts: &LayoutOptions) -> bool {
        let Some(layouter) = self.layouter.as_mut() else {
            return false;
        };
        let t = Instant::now();
        let layout = layouter.layout(doc, &self.fonts, opts);
        let elapsed = t.elapsed();
        self.last_elapsed = elapsed;
        self.current = layout;
        self.current_rev = Some(rev);
        self.current_opts = opts.clone();
        if elapsed > ASYNC_THRESHOLD && !self.force_sync {
            log::debug!(
                "layout took {:.1} ms; moving layout to the worker",
                elapsed.as_secs_f64() * 1000.0
            );
            self.mode = Mode::Async;
        }
        true
    }

    fn send(&mut self, doc: Document, rev: u64, opts: LayoutOptions) {
        let Some(layouter) = self.layouter.take() else {
            self.wanted = Some((doc, rev, opts));
            return;
        };
        if self.worker.is_none() {
            self.worker = self.spawn_worker();
        }
        let Some(w) = &self.worker else {
            // No thread: lay out here after all.
            self.layouter = Some(layouter);
            self.mode = Mode::Sync;
            self.run_sync(&doc, rev, &opts);
            return;
        };
        match w.tx.send(Job {
            doc,
            rev,
            opts,
            layouter,
        }) {
            Ok(()) => self.in_flight = Some(rev),
            Err(mpsc::SendError(job)) => {
                // The worker died (a layout panic): carry on synchronously.
                self.worker = None;
                self.layouter = Some(job.layouter);
                self.mode = Mode::Sync;
                self.run_sync(&job.doc, job.rev, &job.opts);
            }
        }
    }

    fn spawn_worker(&self) -> Option<Worker> {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (done_tx, rx) = mpsc::channel::<Done>();
        let fonts = self.fonts.clone();
        let waker = self.waker.clone();
        std::thread::Builder::new()
            .name("layout".into())
            .spawn(move || {
                while let Ok(mut job) = jobs.recv() {
                    // Only the newest job matters.
                    while let Ok(newer) = jobs.try_recv() {
                        job = Job {
                            layouter: job.layouter,
                            ..newer
                        };
                    }
                    let t = Instant::now();
                    let layout = job.layouter.layout(&job.doc, &fonts, &job.opts);
                    let done = Done {
                        layout,
                        rev: job.rev,
                        opts: job.opts,
                        layouter: job.layouter,
                        elapsed: t.elapsed(),
                    };
                    if done_tx.send(done).is_err() {
                        break;
                    }
                    if let Ok(w) = waker.lock()
                        && let Some(wake) = w.as_ref()
                    {
                        wake();
                    }
                }
            })
            .ok()
            .map(|_| Worker { tx, rx })
    }

    /// Block until the layout matches `rev` (tests and QA scripts), at most `timeout`.
    pub fn wait_for(&mut self, doc: &Document, rev: u64, opts: &LayoutOptions, timeout: Duration) {
        let t = Instant::now();
        loop {
            self.update(doc, rev, opts);
            if self.is_current(rev, opts) || t.elapsed() > timeout {
                return;
            }
            if let Some(w) = &self.worker
                && let Ok(done) = w.rx.recv_timeout(Duration::from_millis(20))
            {
                self.accept(done);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::testing::doc_with_paragraphs;

    fn fonts() -> Arc<FontSystem> {
        Arc::new(FontSystem::new())
    }

    #[test]
    fn sync_layout_follows_revisions() {
        let mut e = LayoutEngine::new(fonts());
        // On a busy machine the first pass can take longer than the async threshold;
        // this test is about the synchronous path.
        e.set_force_sync(true);
        let doc = doc_with_paragraphs(&["one", "two"]);
        let opts = LayoutOptions::default();
        assert!(e.update(&doc, 1, &opts));
        assert!(e.is_current(1, &opts));
        assert_eq!(e.current().pages.len(), 1);
        // Same revision: nothing to do.
        assert!(!e.update(&doc, 1, &opts));
        // A changed option is a new layout.
        let marks = LayoutOptions {
            show_marks: true,
            ..LayoutOptions::default()
        };
        assert!(e.update(&doc, 1, &marks));
        assert!(e.is_current(1, &marks));
    }

    #[test]
    fn async_mode_keeps_the_old_layout_until_the_new_one_arrives() {
        let mut e = LayoutEngine::new(fonts());
        let opts = LayoutOptions::default();
        let doc1 = doc_with_paragraphs(&["first"]);
        e.update(&doc1, 1, &opts);
        e.mode = Mode::Async;
        let paras: Vec<String> = (0..200).map(|i| format!("paragraph {i}")).collect();
        let refs: Vec<&str> = paras.iter().map(String::as_str).collect();
        let doc2 = doc_with_paragraphs(&refs);
        e.update(&doc2, 2, &opts);
        // Either still the old layout (in flight) or already the new one; never empty.
        assert!(!e.current().pages.is_empty());
        e.wait_for(&doc2, 2, &opts, Duration::from_secs(20));
        assert!(e.is_current(2, &opts));
        assert!(!e.current().pages.is_empty());
        // Several quick revisions: only the newest must end up current.
        e.mode = Mode::Async;
        for rev in 3..8 {
            e.update(&doc2, rev, &opts);
        }
        e.wait_for(&doc2, 7, &opts, Duration::from_secs(20));
        assert!(e.is_current(7, &opts));
    }

    #[test]
    fn reset_while_in_flight_is_safe() {
        let mut e = LayoutEngine::new(fonts());
        let opts = LayoutOptions::default();
        let doc = doc_with_paragraphs(&["a", "b"]);
        e.update(&doc, 1, &opts);
        e.mode = Mode::Async;
        e.update(&doc, 2, &opts);
        e.reset();
        assert!(e.current().pages.is_empty());
        let other = doc_with_paragraphs(&["other"]);
        e.update(&other, 10, &opts);
        e.wait_for(&other, 10, &opts, Duration::from_secs(20));
        assert!(e.is_current(10, &opts));
    }

    #[test]
    fn force_sync_never_uses_the_worker() {
        let mut e = LayoutEngine::new(fonts());
        e.set_force_sync(true);
        e.mode = Mode::Async;
        e.set_force_sync(true);
        let doc = doc_with_paragraphs(&["x"]);
        e.update(&doc, 1, &LayoutOptions::default());
        assert!(e.is_current(1, &LayoutOptions::default()));
        assert!(e.worker.is_none());
    }
}
