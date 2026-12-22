//! `EditorHost` end to end without a window: type through the canvas input path, apply
//! shell commands, save .docx/.txt/.pdf, re-open, AutoRecover, and a big document whose
//! layout moves to the worker thread.

use std::sync::Arc;
use std::time::Duration;

use axentra_word::command::{AppCommand, BulletChoice, PdfOptions, SaveFormat, TemplateKind};
use axentra_word::engine::input;
use axentra_word::engine::{EditorHost, HostConfig};
use axentra_word::host::{CommandOutcome, DocumentHost};
use eframe::egui::{Key, Modifiers};

// Scratch folders in the build's target folder (never the source tree), removed when the
// tests end: the app's own test helpers.
#[path = "../src/test_support.rs"]
mod test_support;
use test_support::temp_dir;

fn fonts() -> Arc<aw_text::FontSystem> {
    static F: std::sync::OnceLock<Arc<aw_text::FontSystem>> = std::sync::OnceLock::new();
    F.get_or_init(|| Arc::new(aw_text::FontSystem::new()))
        .clone()
}

fn host(dir: &std::path::Path) -> EditorHost {
    let mut cfg = HostConfig::headless(dir.join("run"));
    cfg.user_name = "Test User".into();
    EditorHost::with_fonts(cfg, fonts())
}

fn press(h: &mut EditorHost, k: Key) {
    assert!(input::key(h, k, Modifiers::NONE), "{k:?} handled");
    h.refresh();
}

#[test]
fn type_format_save_reopen() {
    let dir = temp_dir("host-roundtrip");
    let mut h = host(&dir);
    assert!(h.is_pristine());
    assert_eq!(h.title(), "Document1");
    input::type_text(&mut h, "Quarterly Report");
    h.refresh();
    assert!(h.is_dirty() && !h.is_pristine());
    assert_eq!(
        h.apply(&AppCommand::ApplyStyle("Heading1".into())),
        CommandOutcome::Done
    );
    press(&mut h, Key::Enter);
    // Enter after a heading continues in Normal (the style's `next`).
    assert_eq!(h.ribbon_state().style_id.as_deref(), Some("Normal"));
    input::type_text(&mut h, "Revenue grew in every region.");
    press(&mut h, Key::Enter);
    h.apply(&AppCommand::Bullets(BulletChoice::Toggle));
    input::type_text(&mut h, "First point");
    press(&mut h, Key::Enter);
    input::type_text(&mut h, "Second point");
    h.refresh();
    assert!(h.ribbon_state().bullets);
    // Bold the word "every": select it with Shift+Ctrl+Left from its end.
    h.editor_mut().sel = aw_model::Selection::caret(aw_model::DocPos::body(1, 21));
    h.refresh();
    assert!(input::key(
        &mut h,
        Key::ArrowLeft,
        Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        }
    ));
    h.refresh();
    assert_eq!(h.editor().selected_text(), "every");
    h.apply(&AppCommand::Bold);
    assert!(h.ribbon_state().bold);
    let status = h.status();
    assert_eq!(status.pages, 1);
    assert_eq!(status.page, 1);
    assert_eq!(status.words, 2 + 5 + 2 + 2);
    assert_eq!(status.selection_words, Some(1));

    // Save as .docx: clean afterwards, titled after the file.
    let path = dir.join("Quarterly Report.docx");
    h.save(&path, SaveFormat::Docx).unwrap();
    assert!(!h.is_dirty());
    assert_eq!(h.title(), "Quarterly Report");
    assert_eq!(h.path(), Some(path.as_path()));
    let props = h.properties();
    assert_eq!(props.last_modified_by, "Test User");
    assert!(props.modified.is_some());

    // Re-open in a fresh host and compare text, styles, list and bold.
    let mut h2 = host(&dir);
    h2.open(&path).unwrap();
    assert!(!h2.is_dirty());
    assert_eq!(h2.title(), "Quarterly Report");
    let doc = &h2.editor().doc;
    let text = doc.plain_text();
    assert_eq!(
        text,
        "Quarterly Report\nRevenue grew in every region.\nFirst point\nSecond point\n"
    );
    let style = |i: usize| {
        doc.body.blocks[i]
            .as_paragraph()
            .and_then(|p| p.props.style.clone())
    };
    assert_eq!(style(0).as_deref(), Some("Heading1"));
    assert!(style(1).is_none_or(|s| s == "Normal"));
    let p2 = doc.body.blocks[2].as_paragraph().unwrap();
    assert!(p2.props.numbering.is_some_and(|n| n.num_id > 0));
    let p1 = doc.body.blocks[1].as_paragraph().unwrap();
    let bold: String = p1
        .spans_with_ranges()
        .filter(|(_, s)| s.props.bold == Some(true))
        .map(|(r, _)| p1.text[r.start as usize..r.end as usize].to_owned())
        .collect();
    assert_eq!(bold, "every");
    assert_eq!(h2.outline().len(), 1);
    assert_eq!(h2.outline()[0].text, "Quarterly Report");
    assert_eq!(h2.properties().last_modified_by, "Test User");
    assert_eq!(h2.suggested_file_name(), "Quarterly Report");

    // Plain text and PDF.
    let txt = dir.join("report.txt");
    h2.save(&txt, SaveFormat::Txt).unwrap();
    let saved = std::fs::read_to_string(&txt).unwrap();
    assert!(saved.starts_with("Quarterly Report\n"));
    let pdf = dir.join("report.pdf");
    h2.export_pdf(&pdf, &PdfOptions::default()).unwrap();
    let bytes = std::fs::read(&pdf).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let mut h3 = host(&dir);
    h3.open(&txt).unwrap();
    assert!(
        h3.editor()
            .doc
            .plain_text()
            .starts_with("Quarterly Report\nRevenue")
    );
}

#[test]
fn editing_keys_and_undo() {
    let dir = temp_dir("host-keys");
    let mut h = host(&dir);
    h.editor_mut().autocorrect = aw_edit::AutoCorrectOptions::none();
    input::type_text(&mut h, "abc");
    press(&mut h, Key::Backspace);
    assert_eq!(h.editor().doc.plain_text(), "ab\n");
    press(&mut h, Key::Home);
    press(&mut h, Key::Delete);
    assert_eq!(h.editor().doc.plain_text(), "b\n");
    press(&mut h, Key::End);
    press(&mut h, Key::Enter);
    input::type_text(&mut h, "second line");
    press(&mut h, Key::ArrowUp);
    assert_eq!(h.editor().sel.focus.path, aw_model::BlockPath::top(0));
    press(&mut h, Key::ArrowDown);
    assert_eq!(h.editor().sel.focus.path, aw_model::BlockPath::top(1));
    h.apply(&AppCommand::Undo);
    assert_eq!(h.editor().doc.plain_text(), "b\n\n");
    h.apply(&AppCommand::Redo);
    assert_eq!(h.editor().doc.plain_text(), "b\nsecond line\n");
    h.editor().doc.check().unwrap();
    // Viewing mode refuses typing.
    h.apply(&AppCommand::SetEditingMode(
        axentra_word::command::EditingMode::Viewing,
    ));
    assert!(h.ribbon_state().read_only);
    let before = h.editor().doc.plain_text();
    input::type_text(&mut h, "zzz");
    assert_eq!(h.editor().doc.plain_text(), before);
    assert!(matches!(
        h.apply(&AppCommand::Bold),
        CommandOutcome::Unavailable(_)
    ));
    // Internal copy and paste without a system clipboard.
    h.apply(&AppCommand::SetEditingMode(
        axentra_word::command::EditingMode::Editing,
    ));
    h.apply(&AppCommand::SelectAll);
    h.apply(&AppCommand::Copy);
    press(&mut h, Key::End);
    h.apply(&AppCommand::Paste {
        mode: axentra_word::command::PasteMode::KeepSource,
        text: None,
    });
    h.editor().doc.check().unwrap();
    assert!(h.editor().doc.plain_text().matches("second line").count() >= 2);
}

#[test]
fn new_document_templates_and_errors() {
    let dir = temp_dir("host-new");
    let mut h = host(&dir);
    input::type_text(&mut h, "text");
    h.new_document(TemplateKind::SingleSpaced);
    assert!(h.is_pristine());
    assert_eq!(h.ribbon_state().paragraph.space_after, 0.0);
    let missing = dir.join("missing.docx");
    let e = h.open(&missing).unwrap_err().to_string();
    assert!(e.contains("not found"), "{e}");
    let junk = dir.join("junk.docx");
    std::fs::write(&junk, b"garbage").unwrap();
    assert!(h.open(&junk).is_err());
    // A failed open leaves the window as it was.
    assert!(h.is_pristine());
    assert!(
        h.save(&dir, SaveFormat::Docx).is_err(),
        "saving onto a folder fails"
    );
}

#[test]
fn autorecover_writes_and_cleans_up() {
    let dir = temp_dir("host-autorecover");
    let ar = dir.join("autorecover");
    let mut h = host(&dir);
    assert_eq!(
        h.autorecover(&ar).unwrap(),
        None,
        "nothing to save when clean"
    );
    input::type_text(&mut h, "unsaved work");
    h.refresh();
    let snap = h.autorecover(&ar).unwrap().expect("snapshot");
    assert!(snap.is_file());
    let json = snap.with_extension("json");
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
    assert_eq!(meta["pid"], std::process::id());
    assert_eq!(meta["title"], "Document1");
    // Unchanged since the last snapshot: nothing new.
    assert_eq!(h.autorecover(&ar).unwrap(), None);
    // A clean save removes the snapshot.
    h.save(&dir.join("saved.docx"), SaveFormat::Docx).unwrap();
    assert!(!snap.exists() && !json.exists());
    input::type_text(&mut h, " more");
    h.refresh();
    let snap2 = h.autorecover(&ar).unwrap().expect("snapshot");
    // Closing the window removes it too.
    drop(h);
    assert!(!snap2.exists());
}

#[test]
fn big_documents_lay_out_in_the_background() {
    let dir = temp_dir("host-big");
    let mut cfg = HostConfig::headless(dir.join("run"));
    cfg.background_layout = true;
    cfg.background_counts = true;
    let mut h = EditorHost::with_fonts(cfg, fonts());
    let para = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. ";
    let text: String = (0..1200).map(|i| format!("{i} {para}\n")).collect();
    h.editor_mut().paste_text(&text);
    h.refresh();
    h.settle(Duration::from_secs(60));
    let pages = h.layout().pages.len();
    assert!(pages > 20, "{pages} pages");
    assert!(h.status().words > 20_000);
    // Typing keeps working whatever thread lays out; the layout catches up.
    for _ in 0..5 {
        input::type_text(&mut h, "x");
        h.refresh();
    }
    h.settle(Duration::from_secs(60));
    let rev = h.editor().revision();
    let _ = rev;
    assert!(h.status().pages as usize >= pages);
    h.editor().doc.check().unwrap();
}

#[test]
fn options_changes_apply_to_an_open_window() {
    let dir = temp_dir("host-settings");
    let mut h = host(&dir);
    // Headless hosts start with Word's AutoCorrect defaults: "teh" becomes "the".
    input::type_text(&mut h, "teh ");
    h.refresh();
    assert_eq!(h.editor().doc.plain_text().trim_end(), "The");
    // Turning "Replace text as you type" off in Options takes effect at once.
    let mut s = axentra_word::settings::Settings::default();
    s.autocorrect.replace_text = false;
    s.autocorrect.capitalize_sentences = false;
    s.proofing.check_spelling_as_you_type = false;
    h.settings_changed(&s);
    input::type_text(&mut h, "teh ");
    h.refresh();
    assert_eq!(h.editor().doc.plain_text().trim_end(), "The teh");
}

#[test]
fn page_x_of_y_numbers_are_bold_fields() {
    use axentra_word::command::{PageNumberAlign, PageNumberPlacement, PageNumberPosition};
    let dir = temp_dir("host-pagexofy");
    let mut h = host(&dir);
    h.apply(&AppCommand::InsertPageNumber(PageNumberPlacement {
        position: PageNumberPosition::BottomOfPage,
        align: PageNumberAlign::Center,
        page_x_of_y: true,
    }));
    let ed = h.editor();
    let aw_model::StoryId::HeaderFooter(id) = ed.sel.focus.story else {
        panic!("caret in the footer");
    };
    let story = &ed.doc.headers_footers[id.0 as usize].story;
    let p = story.blocks.iter().find_map(|b| b.as_paragraph()).unwrap();
    assert_eq!(p.objects.len(), 2, "PAGE and NUMPAGES fields");
    let bold_at = |off: usize| {
        let mut at = 0usize;
        for sp in &p.spans {
            let end = at + sp.len as usize;
            if off < end {
                return sp.props.bold == Some(true);
            }
            at = end;
        }
        false
    };
    let first = p.text.find('\u{FFFC}').unwrap();
    let second = p.text.rfind('\u{FFFC}').unwrap();
    assert!(bold_at(first) && bold_at(second), "the numbers are bold");
    assert!(!bold_at(0), "\"Page\" is not bold");
    assert!(p.text.starts_with("Page \u{FFFC} of \u{FFFC}"));
}

#[test]
fn navigation_results_list_and_select_matches() {
    use axentra_word::command::FindQuery;
    let dir = temp_dir("host-results");
    let mut h = host(&dir);
    input::type_text(&mut h, "Alpha beta gamma. Another beta here.");
    h.refresh();
    h.apply(&AppCommand::SearchDocument(FindQuery {
        text: "beta".into(),
        ..FindQuery::default()
    }));
    let results = h.search_results(10);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].hit, "beta");
    assert_eq!(results[0].before, "Alpha ");
    assert!(results[1].after.starts_with(" here"));
    h.apply(&AppCommand::GoToSearchResult(1));
    let sel = &h.editor().sel;
    assert_eq!((sel.anchor.offset, sel.focus.offset), (26, 30));
    assert!(h.search_results(10)[1].current);
    assert_eq!(h.page_sizes().len(), 1);
}

#[test]
fn new_document_from_a_template_file() {
    let dir = temp_dir("host-template");
    let mut h = host(&dir);
    input::type_text(&mut h, "Letterhead");
    h.refresh();
    h.apply(&AppCommand::ApplyStyle("Title".into()));
    let tpl = dir.join("Letter.dotx");
    h.save(&tpl, SaveFormat::Dotx).unwrap();
    let mut n = host(&dir);
    n.new_from_template_file(&tpl).unwrap();
    assert_eq!(n.title(), "Document1");
    assert!(n.path().is_none());
    assert!(!n.is_dirty());
    assert_eq!(n.editor().doc.plain_text().trim_end(), "Letterhead");
    assert_eq!(n.ribbon_state().style_id.as_deref(), Some("Title"));
    // Saving asks for a new file (no path) and writes a document, not the template.
    let out = dir.join("From template.docx");
    n.save(&out, SaveFormat::Docx).unwrap();
    assert!(std::fs::metadata(&out).unwrap().len() > 0);
    assert!(n.new_from_template_file(&dir.join("missing.dotx")).is_err());
}

#[test]
fn closing_without_saving_keeps_the_last_autorecover_copy_when_asked() {
    let dir = temp_dir("host-keep-unsaved");
    let ar = dir.join("autorecover");
    let mut h = host(&dir);
    // Options > Save "Keep the last AutoRecovered version if I close without saving".
    let mut s = axentra_word::settings::Settings::default();
    s.proofing.check_spelling_as_you_type = false;
    assert!(s.save.keep_last_autorecovered, "on by default, as in Word");
    h.settings_changed(&s);
    input::type_text(&mut h, "unsaved work");
    h.refresh();
    let snap = h.autorecover(&ar).unwrap().expect("snapshot");
    drop(h);
    assert!(!snap.exists() && !snap.with_extension("json").exists());
    let kept: Vec<_> = std::fs::read_dir(&ar)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].starts_with("Document1 (Unsaved "), "{kept:?}");
    // Off: the snapshot goes with the window.
    let mut h = host(&dir);
    s.save.keep_last_autorecovered = false;
    h.settings_changed(&s);
    input::type_text(&mut h, "more");
    h.refresh();
    let snap = h.autorecover(&ar).unwrap().expect("snapshot");
    drop(h);
    assert!(!snap.exists());
    assert_eq!(std::fs::read_dir(&ar).unwrap().count(), 1);
}

#[test]
fn autoformat_border_lines_follow_the_options() {
    let dir = temp_dir("host-border-lines");
    let mut h = host(&dir);
    input::type_text(&mut h, "---");
    press(&mut h, Key::Enter);
    let p = h.editor().doc.body.blocks[0]
        .as_paragraph()
        .unwrap()
        .clone();
    assert!(p.text.is_empty(), "{:?}", h.editor().doc.plain_text());
    assert!(p.props.borders.is_some_and(|b| b.bottom.is_some()));
    let mut s = axentra_word::settings::Settings::default();
    s.autocorrect.border_lines = false;
    s.proofing.check_spelling_as_you_type = false;
    h.settings_changed(&s);
    input::type_text(&mut h, "---");
    press(&mut h, Key::Enter);
    let p = h.editor().doc.body.blocks[1]
        .as_paragraph()
        .unwrap()
        .clone();
    assert_eq!(p.text, "---");
    assert!(p.props.borders.is_none());
}
