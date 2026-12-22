//! Keyboard routing between the document canvas and the widgets around it, run through a
//! headless egui context: an Enter that commits a ribbon box, and keys typed while a modal
//! dialog is up, must not reach the document.

use std::sync::Arc;

use axentra_word::command::AppCommand;
use axentra_word::engine::input;
use axentra_word::engine::{EditorHost, HostConfig};
use axentra_word::host::{CaretBlink, DocumentHost, ViewState};
use eframe::egui::{self, Event, Id, Key, Modifiers, RawInput, Rect, pos2, vec2};

// Scratch folders in the build's target folder (never the source tree), removed when the
// tests end: the app's own test helpers.
#[path = "../src/test_support.rs"]
mod test_support;
use test_support::temp_dir;

fn host(name: &str) -> EditorHost {
    static F: std::sync::OnceLock<Arc<aw_text::FontSystem>> = std::sync::OnceLock::new();
    let fonts = F
        .get_or_init(|| Arc::new(aw_text::FontSystem::new()))
        .clone();
    EditorHost::with_fonts(HostConfig::headless(temp_dir(name).join("run")), fonts)
}

fn view() -> ViewState {
    ViewState {
        caret: CaretBlink {
            enabled: false,
            ..Default::default()
        },
        ..Default::default()
    }
}

const FIELD: &str = "test.field";

/// One frame: a single-line field in a top panel (like the ribbon's font box) above the
/// canvas.
fn frame(
    ctx: &egui::Context,
    h: &mut EditorHost,
    view: &ViewState,
    field: &mut String,
    events: Vec<Event>,
) {
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 900.0))),
        events,
        ..Default::default()
    };
    // As the shell does: note what had the keyboard as the frame began.
    let view = ViewState {
        focus_at_start: ctx.memory(|m| m.focused()),
        ..view.clone()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        egui::Panel::top("ribbon").show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(field).id(Id::new(FIELD)));
        });
        egui::CentralPanel::default().show(ui, |ui| h.ui_canvas(ui, &view));
    });
    out.textures_delta.clear();
}

fn enter() -> Event {
    Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn paragraphs(h: &EditorHost) -> usize {
    h.editor().doc.body.blocks.len()
}

#[test]
fn enter_that_commits_a_field_stays_out_of_the_document() {
    let mut h = host("focus-field-enter");
    input::type_text(&mut h, "Hello");
    h.refresh();
    let ctx = egui::Context::default();
    let v = view();
    let mut field = String::from("Liberation Serif");
    // The document takes the keyboard at startup.
    for _ in 0..3 {
        frame(&ctx, &mut h, &v, &mut field, vec![]);
    }
    let canvas = h.focus_id().expect("canvas id");
    assert!(ctx.memory(|m| m.has_focus(canvas)));
    // The user clicks into the field (focus moves there) ...
    ctx.memory_mut(|m| m.request_focus(Id::new(FIELD)));
    frame(&ctx, &mut h, &v, &mut field, vec![]);
    frame(&ctx, &mut h, &v, &mut field, vec![]);
    assert!(ctx.memory(|m| m.has_focus(Id::new(FIELD))));
    // ... and commits it with Enter: the field gives focus up, the document takes it
    // back in the same frame, but the Enter was the field's.
    frame(&ctx, &mut h, &v, &mut field, vec![enter()]);
    assert_eq!(paragraphs(&h), 1, "Enter in the field split the paragraph");
    assert_eq!(h.editor().doc.plain_text(), "Hello\n");
    assert!(
        ctx.memory(|m| m.has_focus(canvas)),
        "the document has the keyboard again"
    );
    // The next Enter is the document's.
    frame(&ctx, &mut h, &v, &mut field, vec![enter()]);
    assert_eq!(paragraphs(&h), 2);
}

#[test]
fn a_modal_dialog_keeps_keys_from_the_document() {
    let mut h = host("focus-modal");
    input::type_text(&mut h, "Hello world");
    h.refresh();
    assert_eq!(
        h.apply(&AppCommand::SelectAll),
        axentra_word::host::CommandOutcome::Done
    );
    let ctx = egui::Context::default();
    let mut v = view();
    let mut field = String::new();
    for _ in 0..3 {
        frame(&ctx, &mut h, &v, &mut field, vec![]);
    }
    let canvas = h.focus_id().expect("canvas id");
    assert!(ctx.memory(|m| m.has_focus(canvas)));
    // A dialog opens (Ctrl+D): typing and Enter behind its backdrop change nothing.
    v.modal = true;
    for events in [
        vec![],
        vec![Event::Text("qq".into())],
        vec![enter()],
        vec![Event::Key {
            key: Key::Backspace,
            physical_key: Some(Key::Backspace),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    ] {
        frame(&ctx, &mut h, &v, &mut field, events);
        assert!(
            !ctx.memory(|m| m.has_focus(canvas)),
            "the document gives the keyboard up while a dialog is open"
        );
    }
    assert_eq!(h.editor().doc.plain_text(), "Hello world\n");
    assert_eq!(h.editor().selected_text(), "Hello world");
    // The dialog closes: the document has the keyboard back and typing works again.
    v.modal = false;
    frame(&ctx, &mut h, &v, &mut field, vec![]);
    frame(&ctx, &mut h, &v, &mut field, vec![Event::Text("Hi".into())]);
    assert!(ctx.memory(|m| m.has_focus(canvas)));
    assert_eq!(h.editor().doc.plain_text(), "Hi\n");
}

/// One frame with a modal dialog over the canvas, as at start-up when a file fails to
/// open; returns how soon egui asks to be painted again.
fn frame_with_modal(
    ctx: &egui::Context,
    h: &mut EditorHost,
    view: &ViewState,
    time: f64,
) -> std::time::Duration {
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 900.0))),
        time: Some(time),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        egui::CentralPanel::default().show(ui, |ui| h.ui_canvas(ui, view));
        egui::Modal::new(Id::new("test.modal")).show(ui.ctx(), |ui| {
            ui.label("This file isn't a Word document.");
            let _ = ui.button("OK");
        });
    });
    out.textures_delta.clear();
    out.viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(std::time::Duration::ZERO, |v| v.repaint_delay)
}

#[test]
fn a_modal_at_startup_lets_the_window_go_idle() {
    let mut h = host("focus-startup-modal");
    let ctx = egui::Context::default();
    // The shell may not have reported the dialog yet: the canvas must still notice it
    // is behind a modal and stop asking for focus every frame (which kept the window
    // repainting non-stop and starved its input).
    let v = view();
    let mut delays = Vec::new();
    for i in 0..12 {
        delays.push(frame_with_modal(&ctx, &mut h, &v, f64::from(i) * 0.5));
    }
    let canvas = h.focus_id().expect("canvas id");
    assert!(!ctx.memory(|m| m.has_focus(canvas)));
    assert!(
        delays[6..]
            .iter()
            .all(|d| *d > std::time::Duration::from_millis(100)),
        "repaints settle: {delays:?}"
    );
}
