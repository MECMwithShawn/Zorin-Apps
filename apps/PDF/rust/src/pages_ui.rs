//! Page Layout dialogs retain the original labels, choices and page ranges.
use super::*;
use anyhow::ensure;
use axentra_pdf::{
    document::Operation,
    pages::{format_page_range, parse_page_range},
};
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PageCommand {
    Insert,
    Extract,
    Split,
    Combine,
    Move,
    Rotate,
    Blank,
    Delete,
}

pub(super) fn actions() -> Vec<(&'static str, PageCommand, &'static str, &'static str)> {
    use PageCommand::*;
    vec![
        ("insert", Insert, "Insert From File", "insert-page"),
        ("extract", Extract, "Extract", "extract"),
        ("split", Split, "Split", "split"),
        ("combine", Combine, "Combine Files", "merge"),
        ("move-pages", Move, "Move Pages", "next"),
        ("rotate-pages", Rotate, "Rotate Pages", "rotate-cw"),
    ]
}
pub(super) fn enabled(doc: &Document, command: PageCommand) -> bool {
    match command {
        PageCommand::Extract | PageCommand::Split => doc.allows(Operation::Copy),
        PageCommand::Combine => true,
        _ => !doc.has_signature() && doc.allows(Operation::Assemble),
    }
}
/// Runs a parented dialog modally and frees it afterwards. The size is settled
/// before the first map, so the compositor does not see a resize while it
/// animates the dialog in, and one repaint ~60 ms after showing covers a
/// first frame lost during that animation (seen as a blink on GNOME). ritual's
/// QBox never deletes a parented widget, so without delete_later every dialog
/// would stay alive (hidden) until exit. Deletion is deferred, so callers may
/// still read the dialog's widgets after this returns.
pub(super) unsafe fn run_modal(dialog: &QBox<QDialog>) -> i32 {
    let code = show_modal(dialog);
    dialog.delete_later();
    code
}
/// Like run_modal but keeps the dialog for another exec(); call delete_later
/// on it when done.
pub(super) unsafe fn show_modal(dialog: &QBox<QDialog>) -> i32 {
    if dialog.test_attribute(qt_core::WidgetAttribute::WAResized) {
        // Keep an explicit size (export/PDF/A dialogs), but never below the hint.
        let hint = dialog.size_hint();
        dialog.resize_2a(
            dialog.width().max(hint.width()),
            dialog.height().max(hint.height()),
        );
    } else {
        dialog.adjust_size();
    }
    let target = dialog.as_ptr();
    let nudge = QTimer::new_1a(dialog);
    nudge.set_single_shot(true);
    let repaint = SlotNoArgs::new(&nudge, move || target.update());
    nudge.timeout().connect(&repaint);
    nudge.start_1a(60);
    let code = dialog.exec();
    nudge.stop();
    nudge.delete_later();
    code
}
/// Validation message label: themed colour (readable in dark mode) and its
/// height reserved up front so showing a message does not resize the dialog.
pub(super) unsafe fn mark_error(label: Ptr<QLabel>) {
    label.set_property(
        c"role".as_ptr(),
        &qt_core::QVariant::from_q_string(&qs("error")),
    );
    label.set_word_wrap(true);
    label.set_minimum_height(label.font_metrics().height());
}
unsafe fn dialog_buttons(dialog: Ptr<QDialog>, layout: Ptr<QFormLayout>) -> Ptr<QDialogButtonBox> {
    let buttons = QDialogButtonBox::from_q_widget(dialog);
    buttons.set_object_name(&qs("PageDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    let yes = SlotNoArgs::new(dialog, move || dialog.accept());
    let no = SlotNoArgs::new(dialog, move || dialog.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    layout.add_row_q_widget(&buttons);
    buttons.as_ptr()
}
unsafe fn combo(parent: Ptr<QDialog>, name: &str, items: &[&str]) -> QBox<QComboBox> {
    let box_ = QComboBox::new_1a(parent);
    box_.set_object_name(&qs(name));
    for item in items {
        box_.add_item_q_string(&qs(item));
    }
    box_
}
unsafe fn location(parent: Ptr<QDialog>, current: usize) -> QBox<QComboBox> {
    combo(
        parent,
        "PageLocation",
        &[
            &format!("After current page ({})", current + 1),
            &format!("Before current page ({})", current + 1),
            "At end of document",
            "At start of document",
        ],
    )
}
fn position(choice: i32, count: usize, current: usize) -> usize {
    [current + 1, current, count, 0][choice.clamp(0, 3) as usize]
}

unsafe fn range_dialog(
    window: Ptr<QMainWindow>,
    title: &str,
    prompt: &str,
    count: usize,
    default: &[usize],
    options: &[&str],
    option_label: &str,
) -> Option<(Vec<usize>, i32)> {
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs(title));
    let layout = QFormLayout::new_1a(&dialog);
    layout.add_row_q_widget(&QLabel::from_q_string_q_widget(&qs(prompt), &dialog));
    let range = QLineEdit::from_q_widget(&dialog);
    range.set_object_name(&qs("PageRange"));
    range.set_text(&qs(format_page_range(default)));
    range.set_placeholder_text(&qs("e.g. 1-3, 5, 8-  (all, odd, even)"));
    layout.add_row_q_string_q_widget(&qs(format!("Pages (1-{count}):")), &range);
    let option = combo(dialog.as_ptr(), "PageOption", options);
    if options.is_empty() {
        option.hide();
    } else {
        layout.add_row_q_string_q_widget(&qs(option_label), &option);
    }
    let error = QLabel::from_q_widget(&dialog);
    error.set_object_name(&qs("PageRangeError"));
    mark_error(error.as_ptr());
    layout.add_row_q_widget(&error);
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("PageDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    let ptr = dialog.as_ptr();
    let range_ptr = range.as_ptr();
    let error_ptr = error.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || {
        match parse_page_range(&range_ptr.text().to_std_string(), count) {
            Ok(_) => ptr.accept(),
            Err(e) => error_ptr.set_text(&qs(e.to_string())),
        }
    });
    let no = SlotNoArgs::new(&dialog, move || ptr.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    layout.add_row_q_widget(&buttons);
    if run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
        return None;
    }
    Some((
        parse_page_range(&range.text().to_std_string(), count).ok()?,
        option.current_index(),
    ))
}

impl Desktop {
    unsafe fn read_page_source(&self, path: &Path) -> Result<Option<Document>> {
        let doc = match Document::open(path, None) {
            Ok(doc) => doc,
            Err(error) if error.to_string() == "Document password required" => {
                let Some(password) = input(
                    self.window,
                    "Document password",
                    &format!(
                        "Password for {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    "",
                    true,
                ) else {
                    return Ok(None);
                };
                let password = Zeroizing::new(password);
                Document::open(path, Some(&password))?
            }
            Err(error) => return Err(error),
        };
        doc.require(Operation::Copy)?;
        Ok(Some(doc))
    }
    pub(super) unsafe fn dispatch_page(&mut self, command: PageCommand) -> Result<()> {
        use PageCommand::*;
        if command == Combine {
            let paths = QFileDialog::get_open_file_names_4a(
                self.window,
                &qs("Combine Files"),
                &qs(""),
                &qs("PDF files (*.pdf)"),
            );
            if paths.is_empty() {
                return Ok(());
            }
            let mut documents = Vec::new();
            for i in 0..paths.count_0a() {
                let path = PathBuf::from(paths.at(i).to_std_string());
                let Some(doc) = self.read_page_source(&path)? else {
                    return Ok(());
                };
                documents.push(doc);
            }
            let merged = Document::merge_documents(&documents.iter().collect::<Vec<_>>())?;
            return self.add_document(merged);
        }
        let index = self.current()?;
        if !enabled(&self.documents[index].doc, command) {
            bail!("This document does not permit that page operation")
        }
        let count = self.documents[index].doc.page_count()?;
        let current = self.documents[index].page;
        match command {
            Blank => {
                let dialog = QDialog::new_1a(self.window);
                dialog.set_window_title(&qs("Insert Blank Pages"));
                let layout = QFormLayout::new_1a(&dialog);
                let amount = QSpinBox::new_1a(&dialog);
                amount.set_object_name(&qs("PageCount"));
                amount.set_range(1, 999);
                let size = combo(
                    dialog.as_ptr(),
                    "PageSize",
                    &["Same as current page", "A4", "Letter", "Legal", "A3", "A5"],
                );
                let orientation = combo(
                    dialog.as_ptr(),
                    "PageOrientation",
                    &["Portrait", "Landscape"],
                );
                let at = location(dialog.as_ptr(), current);
                layout.add_row_q_string_q_widget(&qs("Number of pages:"), &amount);
                layout.add_row_q_string_q_widget(&qs("Page size:"), &size);
                layout.add_row_q_string_q_widget(&qs("Orientation:"), &orientation);
                layout.add_row_q_string_q_widget(&qs("Location:"), &at);
                dialog_buttons(dialog.as_ptr(), layout.as_ptr());
                if run_modal(&dialog) == q_dialog::DialogCode::Accepted.to_int() {
                    let bounds = self.documents[index].doc.page_bounds(current)?;
                    let sizes = [
                        (bounds.width(), bounds.height()),
                        (595., 842.),
                        (612., 792.),
                        (612., 1008.),
                        (842., 1191.),
                        (420., 595.),
                    ];
                    let (w, h) = sizes[size.current_index() as usize];
                    let (w, h) = if orientation.current_index() == 0 {
                        (w.min(h), w.max(h))
                    } else {
                        (w.max(h), w.min(h))
                    };
                    let at = position(at.current_index(), count, current);
                    self.documents[index].doc.insert_blank_pages(
                        at,
                        amount.value() as usize,
                        w,
                        h,
                    )?;
                    self.documents[index].page = at;
                }
            }
            Insert => {
                // One dialog: the file is chosen inside it (Browse...), so the
                // file chooser and this dialog do not open back to back.
                let dialog = QDialog::new_1a(self.window);
                dialog.set_window_title(&qs("Insert Pages"));
                let layout = QFormLayout::new_1a(&dialog);
                let source_row = QWidget::new_1a(&dialog);
                let row = QHBoxLayout::new_1a(&source_row);
                row.set_contents_margins_4a(0, 0, 0, 0);
                let path_edit = QLineEdit::from_q_widget(&source_row);
                path_edit.set_object_name(&qs("InsertSourcePath"));
                path_edit.set_minimum_width(320);
                path_edit.set_placeholder_text(&qs("Choose a PDF file"));
                let browse = QPushButton::from_q_string_q_widget(&qs("Browse..."), &source_row);
                browse.set_object_name(&qs("InsertBrowse"));
                row.add_widget(&path_edit);
                row.add_widget(&browse);
                layout.add_row_q_string_q_widget(&qs("From file:"), &source_row);
                let at = location(dialog.as_ptr(), current);
                layout.add_row_q_string_q_widget(&qs("Location:"), &at);
                let error = QLabel::from_q_widget(&dialog);
                error.set_object_name(&qs("InsertError"));
                mark_error(error.as_ptr());
                layout.add_row_q_widget(&error);
                let (parent, edit) = (dialog.as_ptr(), path_edit.as_ptr());
                let choose = SlotNoArgs::new(&dialog, move || {
                    let chosen = QFileDialog::get_open_file_name_4a(
                        parent,
                        &qs("Insert Pages From"),
                        &edit.text(),
                        &qs("PDF files (*.pdf)"),
                    );
                    if !chosen.is_empty() {
                        edit.set_text(&chosen);
                    }
                });
                browse.clicked().connect(&choose);
                let buttons = QDialogButtonBox::from_q_widget(&dialog);
                buttons.set_object_name(&qs("PageDialogButtons"));
                buttons.set_standard_buttons(
                    q_dialog_button_box::StandardButton::Ok
                        | q_dialog_button_box::StandardButton::Cancel,
                );
                let error_ptr = error.as_ptr();
                let yes = SlotNoArgs::new(&dialog, move || {
                    let text = edit.text().to_std_string();
                    if text.trim().is_empty() {
                        error_ptr.set_text(&qs("Choose the PDF to insert pages from"));
                    } else if !Path::new(text.trim()).is_file() {
                        error_ptr.set_text(&qs("That file does not exist"));
                    } else {
                        parent.accept();
                    }
                });
                let no = SlotNoArgs::new(&dialog, move || parent.reject());
                buttons.accepted().connect(&yes);
                buttons.rejected().connect(&no);
                layout.add_row_q_widget(&buttons);
                if run_modal(&dialog) == q_dialog::DialogCode::Accepted.to_int() {
                    let path = PathBuf::from(path_edit.text().to_std_string().trim());
                    let Some(source) = self.read_page_source(&path)? else {
                        return Ok(());
                    };
                    let at = position(at.current_index(), count, current);
                    self.documents[index].doc.insert_pages(
                        &source,
                        &(0..source.page_count()?).collect::<Vec<_>>(),
                        at,
                    )?;
                    self.documents[index].page = at;
                }
            }
            Extract => {
                if let Some((pages, option)) = range_dialog(
                    self.window,
                    "Extract Pages",
                    "Save which pages as a new PDF?",
                    count,
                    &[current],
                    &["Save to a file", "Open in a new tab"],
                    "Then:",
                ) {
                    let mut extracted = self.documents[index].doc.extract_pages(&pages)?;
                    if option == 1 {
                        return self.add_document(extracted);
                    }
                    let path = QFileDialog::get_save_file_name_4a(
                        self.window,
                        &qs("Save Extracted Pages"),
                        &qs("document_extract.pdf"),
                        &qs("PDF files (*.pdf)"),
                    )
                    .to_std_string();
                    if !path.is_empty() {
                        extracted.save(Path::new(&path))?;
                    }
                }
            }
            Delete | Rotate | Move => {
                let (title, prompt, options, option_label) = match command {
                    Delete => ("Delete Pages", "Delete which pages?", vec![], ""),
                    Rotate => (
                        "Rotate Pages",
                        "Rotate which pages?",
                        vec!["90° clockwise", "90° counter-clockwise", "180°"],
                        "Direction:",
                    ),
                    _ => ("Move Pages", "Move which pages?", vec![], ""),
                };
                if let Some((pages, option)) = range_dialog(
                    self.window,
                    title,
                    prompt,
                    count,
                    &[current],
                    &options,
                    option_label,
                ) {
                    match command {
                        Delete => self.documents[index].doc.delete_pages(&pages)?,
                        Rotate => self.documents[index]
                            .doc
                            .rotate_pages(&pages, [90, -90, 180][option as usize])?,
                        _ => {
                            let dialog = QDialog::new_1a(self.window);
                            dialog.set_window_title(&qs("Move Pages"));
                            let layout = QFormLayout::new_1a(&dialog);
                            let to = QSpinBox::new_1a(&dialog);
                            to.set_object_name(&qs("MoveBeforePage"));
                            to.set_range(1, count as i32 + 1);
                            to.set_value(current as i32 + 1);
                            layout.add_row_q_string_q_widget(
                                &qs(format!("Before page ({} = end):", count + 1)),
                                &to,
                            );
                            dialog_buttons(dialog.as_ptr(), layout.as_ptr());
                            if run_modal(&dialog) == q_dialog::DialogCode::Accepted.to_int() {
                                let moved = self.documents[index]
                                    .doc
                                    .move_pages(&pages, to.value() as usize - 1)?;
                                self.documents[index].page = moved[0];
                            }
                        }
                    }
                }
            }
            Split => {
                let dialog = QDialog::new_1a(self.window);
                dialog.set_window_title(&qs("Split Document"));
                let layout = QFormLayout::new_1a(&dialog);
                let every = QSpinBox::new_1a(&dialog);
                every.set_object_name(&qs("PagesPerFile"));
                every.set_range(1, count as i32);
                layout.add_row_q_string_q_widget(&qs("Pages per file:"), &every);
                let info = QLabel::from_q_widget(&dialog);
                info.set_text(&qs(format!("Creates {count} file(s)")));
                layout.add_row_q_widget(&info);
                let label = info.as_ptr();
                let change = SlotOfInt::new(&dialog, move |n| {
                    label.set_text(&qs(format!(
                        "Creates {} file(s)",
                        count.div_ceil(n as usize)
                    )))
                });
                every.value_changed().connect(&change);
                dialog_buttons(dialog.as_ptr(), layout.as_ptr());
                if run_modal(&dialog) == q_dialog::DialogCode::Accepted.to_int() {
                    let directory = QFileDialog::get_existing_directory_2a(
                        self.window,
                        &qs("Save Split Files To"),
                    )
                    .to_std_string();
                    if !directory.is_empty() {
                        let doc = &self.documents[index].doc;
                        let stem = doc
                            .path()
                            .and_then(Path::file_stem)
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "document".into());
                        doc.split_pages(every.value() as usize, Path::new(&directory), &stem)?;
                    }
                }
            }
            Combine => unreachable!(),
        }
        self.refresh()
    }
}

/// Drives the same modal dialogs as a user. Only called by --smoke-test.
pub(super) unsafe fn accept_default(action: Ptr<QAction>, window: Ptr<QMainWindow>) {
    let timer = QTimer::new_1a(window);
    let ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        let dialog = modal.as_ptr().dynamic_cast::<QDialog>();
        if !dialog.is_null() {
            ptr.stop();
            dialog.accept();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(20);
    action.trigger();
    timer.stop();
}

#[derive(Default)]
pub(super) struct Step {
    pub title: &'static str,
    pub file: Option<PathBuf>,
    pub text: Option<(&'static str, &'static str)>,
    pub input: Option<&'static str>,
    pub combos: Vec<(&'static str, i32)>,
    pub number: Option<(&'static str, i32)>,
    pub texts: Vec<(&'static str, String)>,
    pub checks: Vec<(&'static str, bool)>,
    pub radios: Vec<&'static str>,
    pub cancel: bool,
}
pub(super) unsafe fn drive(
    window: Ptr<QMainWindow>,
    action: Ptr<QAction>,
    steps: Vec<Step>,
) -> Result<()> {
    drive_with(window, steps, || { action.trigger(); Ok(()) })
}
pub(super) unsafe fn drive_with(
    window: Ptr<QMainWindow>,
    steps: Vec<Step>,
    run: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let timer = QTimer::new_1a(window);
    let next = Rc::new(Cell::new(0usize));
    let error = Rc::new(RefCell::new(None));
    let counter = next.clone();
    let prepared = Cell::new(None);
    let failure = error.clone();
    let expected = steps.len();
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        let result = (|| -> Result<()> {
            let step = steps
                .get(counter.get())
                .context("Unexpected extra modal dialog")?;
            ensure!(
                modal.window_title().to_std_string() == step.title,
                "Expected {}, got {}",
                step.title,
                modal.window_title().to_std_string()
            );
            if let Some(path) = &step.file {
                let file = modal.as_ptr().dynamic_cast::<QFileDialog>();
                ensure!(!file.is_null(), "Missing native file dialog");
                if prepared.get() != Some(counter.get()) {
                    file.set_directory_q_string(&qs(path
                        .parent()
                        .context("Missing parent")?
                        .to_string_lossy()));
                    file.select_file(&qs(path.to_string_lossy()));
                    prepared.set(Some(counter.get()));
                    return Ok(());
                }
                modal
                    .find_child::<QLineEdit>("fileNameEdit")
                    .map_err(|e| anyhow::anyhow!("{e}"))?
                    .set_text(&qs(path.to_string_lossy()));
            }
            if let Some((name, text)) = step.text {
                modal
                    .find_child::<QLineEdit>(name)
                    .map_err(|e| anyhow::anyhow!("{e}"))?
                    .set_text(&qs(text));
            }
            if let Some(text) = step.input {
                let input = modal.as_ptr().dynamic_cast::<QInputDialog>();
                ensure!(!input.is_null(), "Expected an input dialog");
                input.set_text_value(&qs(text));
            }
            for (name, value) in &step.combos {
                modal
                    .find_child::<QComboBox>(name)
                    .map_err(|e| anyhow::anyhow!("{e}"))?
                    .set_current_index(*value);
            }
            for (name, value) in &step.texts {
                modal.find_child::<QLineEdit>(name)
                    .map_err(|e| anyhow::anyhow!("{e}"))?.set_text(&qs(value));
            }
            for (name, value) in &step.checks {
                modal.find_child::<QCheckBox>(name)
                    .map_err(|e| anyhow::anyhow!("{e}"))?.set_checked(*value);
            }
            for name in &step.radios {
                modal.find_child::<QRadioButton>(name)
                    .map_err(|e| anyhow::anyhow!("{e}"))?.set_checked(true);
            }
            if let Some((name, value)) = step.number {
                modal
                    .find_child::<QSpinBox>(name)
                    .map_err(|e| anyhow::anyhow!("{e}"))?
                    .set_value(value);
            }
            if let Ok(buttons) = modal.find_child::<QDialogButtonBox>("PageDialogButtons") {
                buttons
                    .button(if step.cancel { q_dialog_button_box::StandardButton::Cancel } else { q_dialog_button_box::StandardButton::Ok })
                    .click();
            } else if let Ok(buttons) = modal.find_child::<QDialogButtonBox>("buttonBox") {
                let open = buttons.button(q_dialog_button_box::StandardButton::Open);
                let save = buttons.button(q_dialog_button_box::StandardButton::Save);
                if !open.is_null() {
                    open.click();
                } else if !save.is_null() {
                    save.click();
                } else {
                    bail!("File chooser has no Open or Save button")
                }
            } else {
                modal.as_ptr().dynamic_cast::<QDialog>().accept();
            }
            if !modal.is_visible() {
                counter.set(counter.get() + 1);
                if counter.get() == expected {
                    timer_ptr.stop();
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            *failure.borrow_mut() = Some(e.to_string());
            timer_ptr.stop();
            modal.as_ptr().dynamic_cast::<QDialog>().reject();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(25);
    let result = run();
    timer.stop();
    result?;
    if let Some(e) = error.borrow_mut().take() {
        bail!("{e}")
    }
    ensure!(next.get() == expected, "Not all page dialogs were reached");
    Ok(())
}
pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    let window = state.borrow().window;
    window
        .find_child::<QTabWidget>("Ribbon")
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .set_current_index(4);
    actions["new"].trigger();
    let index = state.borrow().current()?;
    drive(
        window,
        actions["blank"],
        vec![Step {
            title: "Insert Blank Pages",
            number: Some(("PageCount", 2)),
            combos: vec![("PageSize", 2), ("PageOrientation", 1), ("PageLocation", 3)],
            ..Step::default()
        }],
    )?;
    ensure!(
        state.borrow().documents[index].doc.page_count()? == 3,
        "Blank count was ignored"
    );
    let bounds = state.borrow().documents[index].doc.page_bounds(0)?;
    ensure!(
        bounds.width() == 792. && bounds.height() == 612.,
        "Blank size/orientation was ignored"
    );
    drive(
        window,
        actions["insert"],
        vec![
            Step {
                title: "Insert Pages",
                cancel: true,
                ..Step::default()
            },
        ],
    )?;
    ensure!(
        state.borrow().documents[index].doc.page_count()? == 3,
        "Cancelled Insert Pages changed the document"
    );
    drive(
        window,
        actions["insert"],
        vec![Step {
            title: "Insert Pages",
            texts: vec![("InsertSourcePath", output.join("forms.pdf").to_string_lossy().into_owned())],
            ..Step::default()
        }],
    )?;
    ensure!(
        state.borrow().documents[index].doc.fields()?.len() == 5,
        "Inserted form fields missing"
    );
    actions["duplicate"].trigger();
    ensure!(
        state.borrow().documents[index].doc.fields()?.len() == 10,
        "Duplicated form fields missing"
    );
    drive(
        window,
        actions["extract"],
        vec![Step {
            title: "Extract Pages",
            text: Some(("PageRange", "2-3")),
            combos: vec![("PageOption", 1)],
            ..Step::default()
        }],
    )?;
    {
        let mut ui = state.borrow_mut();
        let extract = ui.current()?;
        ensure!(
            ui.documents[extract].doc.is_modified(),
            "Generated document can close without prompting"
        );
        ensure!(
            ui.documents[extract].doc.page_count()? == 2,
            "Range extraction failed"
        );
        ui.documents[extract]
            .doc
            .save(&output.join("pages-extracted.pdf"))?;
    }
    actions["close"].trigger();
    drive(
        window,
        actions["move-pages"],
        vec![
            Step {
                title: "Move Pages",
                text: Some(("PageRange", "2-3")),
                ..Step::default()
            },
            Step {
                title: "Move Pages",
                number: Some(("MoveBeforePage", 1)),
                ..Step::default()
            },
        ],
    )?;
    drive(
        window,
        actions["rotate-pages"],
        vec![Step {
            title: "Rotate Pages",
            text: Some(("PageRange", "1-2")),
            combos: vec![("PageOption", 2)],
            ..Step::default()
        }],
    )?;
    {
        let mut ui = state.borrow_mut();
        ensure!(
            ui.documents[index].doc.fields()?.iter().all(|f| f.page < 2),
            "Moving fields failed"
        );
        ui.documents[index]
            .doc
            .save(&output.join("pages-organized.pdf"))?;
    }
    let split = output.join("pages-split");
    std::fs::create_dir_all(&split)?;
    drive(
        window,
        actions["split"],
        vec![
            Step {
                title: "Split Document",
                number: Some(("PagesPerFile", 2)),
                ..Step::default()
            },
            Step {
                title: "Save Split Files To",
                file: Some(split.clone()),
                ..Step::default()
            },
        ],
    )?;
    ensure!(
        Document::open(&split.join("pages-organized_part001.pdf"), None)?
            .fields()?
            .len()
            == 10,
        "Split lost form data"
    );
    ensure!(
        Document::open(&split.join("pages-organized_part003.pdf"), None)?.page_count()? == 1,
        "Split produced wrong page counts"
    );
    QCoreApplication::process_events_0a();
    ensure!(
        window.width() <= 1500,
        "Page Layout ribbon does not fit desktop"
    );
    window
        .grab_0a()
        .save_q_string(&qs(output.join("pages-window.png").to_string_lossy()));
    drive(
        window,
        actions["combine"],
        vec![Step {
            title: "Combine Files",
            file: Some(output.join("pages-extracted.pdf")),
            ..Step::default()
        }],
    )?;
    {
        let mut ui = state.borrow_mut();
        let merged = ui.current()?;
        ensure!(
            ui.documents[merged].doc.fields()?.len() == 10,
            "Combining lost fields"
        );
        ui.documents[merged]
            .doc
            .save(&output.join("pages-combined.pdf"))?;
    }
    actions["close"].trigger();
    drive(
        window,
        actions["delete"],
        vec![Step {
            title: "Delete Pages",
            text: Some(("PageRange", "1-2")),
            ..Step::default()
        }],
    )?;
    ensure!(
        state.borrow().documents[index].doc.fields()?.is_empty(),
        "Delete retained removed fields"
    );
    actions["undo"].trigger();
    {
        let mut ui = state.borrow_mut();
        ensure!(
            ui.documents[index].doc.fields()?.len() == 10,
            "Undo did not restore fields"
        );
        ui.documents[index]
            .doc
            .save(&output.join("pages-organized.pdf"))?;
    }
    actions["close"].trigger();
    atomic_write(
        &output.join("pages-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true,"checks":["blank count/size/orientation/location","insert PDF via the single Insert Pages dialog",
            "duplicate preserves fields","extract page range to unsaved tab","move page range",
            "rotate page range","split via folder chooser","combine via file chooser",
            "delete removes fields","undo restores fields","save and reopen","ribbon fits desktop"]
        }))?,
    )?;
    window
        .find_child::<QTabWidget>("Ribbon")
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .set_current_index(0);
    Ok(())
}
