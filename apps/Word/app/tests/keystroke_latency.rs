//! Keystroke latency on a long document (functional QA, scenario "50 pages").
//!
//! The UI thread's share of a keystroke is `input::type_text` + `EditorHost::refresh`
//! (editing, incremental layout or hand-off to the layout worker, counts, ribbon state).
//! It must stay well inside one 60 Hz frame (16 ms) at the start and at the end of a
//! 50-page document with headings, lists and a table. The time until the new layout is
//! available (`settle`) is reported too: that is when the typed character can be drawn.
//!
//! Run in release (the debug build is several times slower and only smoke-tests):
//! `cargo test --release -p axentra-word --test keystroke_latency -- --ignored --nocapture`

use std::sync::Arc;
use std::time::{Duration, Instant};

use aw_model::{DocPos, Selection};
use axentra_word::command::{AppCommand, BulletChoice};
use axentra_word::engine::input;
use axentra_word::engine::{EditorHost, HostConfig};
use axentra_word::host::DocumentHost;
use eframe::egui::{Key, Modifiers};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::temp_dir;

/// A synthetic report: headings, body paragraphs, bulleted lists and a table per chapter.
fn long_report(chapters: usize) -> String {
    let body = "The quarterly review covers supply, staffing and the new maintenance plan. \
                Each region reported its figures on time, and the summary tables below \
                compare them with the targets agreed at the start of the year. ";
    let mut s = String::new();
    for c in 0..chapters {
        s.push_str(&format!("Chapter {c}: operations review\n"));
        for p in 0..6 {
            s.push_str(&format!("{p}. {body}{body}\n"));
        }
    }
    s
}

fn percentile(v: &mut [Duration], p: f64) -> Duration {
    v.sort();
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i.min(v.len() - 1)]
}

/// Type `n` characters one at a time, as the window does (one keystroke per frame).
fn type_keys(h: &mut EditorHost, n: usize) -> (Vec<Duration>, Vec<Duration>) {
    let mut ui = Vec::with_capacity(n);
    let mut visible = Vec::with_capacity(n);
    for i in 0..n {
        let ch = if i % 6 == 5 { " " } else { "x" };
        let t = Instant::now();
        input::type_text(h, ch);
        h.refresh();
        ui.push(t.elapsed());
        h.settle(Duration::from_secs(30));
        visible.push(t.elapsed());
    }
    (ui, visible)
}

#[test]
#[ignore = "timing; run with --release"]
fn typing_in_a_50_page_document_stays_inside_a_frame() {
    let dir = temp_dir("latency-50");
    // The window's threading (background layout and counts), not the headless default.
    let mut cfg = HostConfig::headless(dir.join("run"));
    cfg.background_layout = true;
    cfg.background_counts = true;
    let fonts = Arc::new(aw_text::FontSystem::new());
    let mut h = EditorHost::with_fonts(cfg, fonts);
    let chapters = 54;
    h.editor_mut().paste_text(&long_report(chapters));
    // Chapter titles in Heading 1, two bulleted paragraphs per chapter, and a table at
    // the end of every sixth chapter (from the bottom, so earlier indices stay valid).
    for c in (0..chapters).rev() {
        let first = c * 7;
        if c % 6 == 5 {
            h.editor_mut().sel = Selection::caret(DocPos::body(first + 6, 0));
            h.apply(&AppCommand::InsertTable { rows: 4, cols: 3 });
        }
        h.editor_mut().sel = Selection {
            anchor: DocPos::body(first + 2, 0),
            focus: DocPos::body(first + 3, 0),
            ..Selection::caret(DocPos::body(first + 2, 0))
        };
        h.apply(&AppCommand::Bullets(BulletChoice::Toggle));
        h.editor_mut().sel = Selection::caret(DocPos::body(first, 0));
        h.apply(&AppCommand::ApplyStyle("Heading1".into()));
    }
    h.refresh();
    h.settle(Duration::from_secs(60));
    let pages = h.layout().pages.len();
    eprintln!("{pages} pages, {} words", h.status().words);
    assert!(pages >= 50, "only {pages} pages");

    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    let mut report = Vec::new();
    for (name, key) in [("start", Key::Home), ("end", Key::End)] {
        assert!(input::key(&mut h, key, ctrl));
        h.refresh();
        h.settle(Duration::from_secs(30));
        let (mut ui, mut visible) = type_keys(&mut h, 120);
        let (ui50, ui95, ui_max) = (
            percentile(&mut ui, 0.5),
            percentile(&mut ui, 0.95),
            *ui.iter().max().unwrap(),
        );
        let (v50, v95) = (
            percentile(&mut visible, 0.5),
            percentile(&mut visible, 0.95),
        );
        eprintln!(
            "typing at the {name}: UI thread p50 {ui50:?} p95 {ui95:?} max {ui_max:?}; \
             layout ready p50 {v50:?} p95 {v95:?}"
        );
        report.push((name, ui95, ui_max, v95));
    }
    h.editor().doc.check().unwrap();
    if !cfg!(debug_assertions) {
        for (name, ui95, ui_max, v95) in report {
            assert!(
                ui95 < Duration::from_millis(16),
                "typing at the {name}: UI thread p95 {ui95:?}"
            );
            assert!(
                ui_max < Duration::from_millis(50),
                "typing at the {name}: UI thread max {ui_max:?}"
            );
            assert!(
                v95 < Duration::from_millis(16),
                "typing at the {name}: layout ready p95 {v95:?}"
            );
        }
    }
}
