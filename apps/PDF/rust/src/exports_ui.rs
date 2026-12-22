use super::*;
use axentra_pdf::{
    document::Operation,
    exports::{self, ImageOptions, RasterFormat, TextFormat},
    pages::parse_page_range,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ExportKind {
    Text,
    Html,
    Image,
    Word,
    Excel,
    PowerPoint,
}
impl ExportKind {
    fn title(self) -> &'static str {
        match self {
            Self::Text => "Convert to Plain text",
            Self::Html => "Convert to Web page",
            Self::Image => "Convert to Images",
            Self::Word => "Convert to Microsoft Word",
            Self::Excel => "Convert to Microsoft Excel",
            Self::PowerPoint => "Convert to Microsoft PowerPoint",
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Html => "html",
            Self::Image => "",
            Self::Word => "docx",
            Self::Excel => "xlsx",
            Self::PowerPoint => "pptx",
        }
    }
    fn filter(self) -> &'static str {
        match self {
            Self::Text => "Text files (*.txt)",
            Self::Html => "HTML files (*.html)",
            Self::Image => "",
            Self::Word => "Word documents (*.docx)",
            Self::Excel => "Excel workbooks (*.xlsx)",
            Self::PowerPoint => "PowerPoint presentations (*.pptx)",
        }
    }
}
struct Options {
    pages: Vec<usize>,
    path: PathBuf,
    layout: bool,
    images: ImageOptions,
    open_after: bool,
    one_sheet: bool,
}
unsafe fn settings(
    window: Ptr<QMainWindow>,
    kind: ExportKind,
    count: usize,
    default: &Path,
) -> Result<Option<Options>> {
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs(kind.title()));
    dialog.resize_2a(560, 0);
    let form = QFormLayout::new_1a(&dialog);
    let pages = QLineEdit::from_q_widget(&dialog);
    pages.set_object_name(&qs("ExportPages"));
    pages.set_text(&qs("all"));
    pages.set_placeholder_text(&qs(format!("1-{count}, odd, even")));
    form.add_row_q_string_q_widget(&qs("Pages:"), &pages);
    let path = QLineEdit::from_q_widget(&dialog);
    path.set_object_name(&qs("ExportPath"));
    path.set_text(&qs(default.to_string_lossy()));
    let row = QHBoxLayout::new_0a();
    row.add_widget(&path);
    let browse = QPushButton::from_q_string_q_widget(&qs("…"), &dialog);
    browse.set_object_name(&qs("BrowseExport"));
    row.add_widget(&browse);
    form.add_row_q_string_q_layout(
        &qs(if kind == ExportKind::Image {
            "Folder:"
        } else {
            "Save as:"
        }),
        &row,
    );
    let dialog_ptr = dialog.as_ptr();
    let path_ptr = path.as_ptr();
    let browse_slot = SlotNoArgs::new(&dialog, move || {
        let chosen = if kind == ExportKind::Image {
            QFileDialog::get_existing_directory_3a(
                dialog_ptr,
                &qs("Output Folder"),
                &path_ptr.text(),
            )
        } else {
            QFileDialog::get_save_file_name_4a(
                dialog_ptr,
                &qs("Save As"),
                &path_ptr.text(),
                &qs(kind.filter()),
            )
        }
        .to_std_string();
        if !chosen.is_empty() {
            let mut value = PathBuf::from(chosen);
            if kind != ExportKind::Image
                && !value
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(kind.extension()))
            {
                value = PathBuf::from(format!("{}.{}", value.display(), kind.extension()));
            }
            path_ptr.set_text(&qs(value.to_string_lossy()));
        }
    });
    browse.clicked().connect(&browse_slot);
    let format = QComboBox::new_1a(&dialog);
    format.set_object_name(&qs("ExportFormat"));
    for label in ["PNG", "JPEG", "TIFF"] {
        format.add_item_q_string(&qs(label));
    }
    let dpi = QSpinBox::new_1a(&dialog);
    dpi.set_object_name(&qs("ExportDpi"));
    dpi.set_range(36, 1200);
    dpi.set_value(150);
    dpi.set_suffix(&qs(" dpi"));
    let single = QCheckBox::from_q_string_q_widget(&qs("Multi-page TIFF (one file)"), &dialog);
    single.set_object_name(&qs("ExportSingleTiff"));
    single.set_enabled(false);
    let single_ptr = single.as_ptr();
    let format_slot = SlotOfInt::new(&dialog, move |index| {
        single_ptr.set_enabled(index == 2);
        if index != 2 {
            single_ptr.set_checked(false);
        }
    });
    format.current_index_changed().connect(&format_slot);
    let layout = QCheckBox::from_q_string_q_widget(&qs("Keep page layout (spacing)"), &dialog);
    layout.set_object_name(&qs("ExportLayout"));
    if kind == ExportKind::Image {
        form.add_row_q_string_q_widget(&qs("Format:"), &format);
        form.add_row_q_string_q_widget(&qs("Resolution:"), &dpi);
        form.add_row_q_widget(&single);
    } else {
        format.hide();
        if kind == ExportKind::PowerPoint {
            form.add_row_q_string_q_widget(&qs("Slide image quality:"), &dpi);
        } else {
            dpi.hide();
        }
        single.hide();
    }
    if kind == ExportKind::Text {
        form.add_row_q_widget(&layout);
    } else {
        layout.hide();
    }
    let one_sheet =
        QCheckBox::from_q_string_q_widget(&qs("Put all tables on one worksheet"), &dialog);
    one_sheet.set_object_name(&qs("ExportOneSheet"));
    if kind == ExportKind::Excel {
        form.add_row_q_widget(&one_sheet);
    } else {
        one_sheet.hide();
    }
    let open = QCheckBox::from_q_string_q_widget(&qs("Open the result when done"), &dialog);
    open.set_object_name(&qs("ExportOpen"));
    open.set_checked(true);
    form.add_row_q_widget(&open);
    let error = QLabel::from_q_widget(&dialog);
    error.set_object_name(&qs("ExportError"));
    error.set_word_wrap(true);
    pages_ui::mark_error(error.as_ptr());
    form.add_row_q_widget(&error);
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("PageDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    buttons
        .button(q_dialog_button_box::StandardButton::Ok)
        .set_text(&qs("Convert"));
    let pages_ptr = pages.as_ptr();
    let error_ptr = error.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || {
        match parse_page_range(&pages_ptr.text().to_std_string(), count) {
            Ok(_) if path_ptr.text().to_std_string().trim().is_empty() => {
                error_ptr.set_text(&qs("Choose an output path"))
            }
            Ok(_) => dialog_ptr.accept(),
            Err(e) => error_ptr.set_text(&qs(e.to_string())),
        }
    });
    let no = SlotNoArgs::new(&dialog, move || dialog_ptr.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    form.add_row_q_widget(&buttons);
    if pages_ui::run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
        return Ok(None);
    }
    let pages = parse_page_range(&pages.text().to_std_string(), count)?;
    let mut path = PathBuf::from(path.text().to_std_string());
    if kind != ExportKind::Image && path.extension().is_none() {
        path.set_extension(kind.extension());
    }
    Ok(Some(Options {
        pages: pages.clone(),
        path,
        layout: layout.is_checked(),
        open_after: open.is_checked(),
        one_sheet: one_sheet.is_checked(),
        images: ImageOptions {
            pages,
            dpi: dpi.value() as u32,
            format: match format.current_index() {
                1 => RasterFormat::Jpeg,
                2 => RasterFormat::Tiff,
                _ => RasterFormat::Png,
            },
            single_tiff: single.is_checked(),
        },
    }))
}
impl Desktop {
    pub(super) unsafe fn export_document(&mut self, kind: ExportKind) -> Result<()> {
        let index = self.current()?;
        let doc = &self.documents[index].doc;
        doc.require(Operation::Copy)?;
        let name = doc
            .path()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Document".into());
        let parent = doc
            .path()
            .and_then(|p| p.parent())
            .unwrap_or(Path::new("."));
        let default = if kind == ExportKind::Image {
            parent.join(format!("{name}_images"))
        } else {
            parent.join(format!("{name}.{}", kind.extension()))
        };
        let Some(options) = settings(self.window, kind, doc.page_count()?, &default)? else {
            return Ok(());
        };
        if kind != ExportKind::Image {
            for tab in &self.documents {
                tab.doc.validate_export_path(&options.path)?;
            }
            if options.path.try_exists()?
                && QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
                    self.window,
                    &qs("Replace export?"),
                    &qs(format!(
                        "{} already exists. Replace it?",
                        options.path.display()
                    )),
                    Answer::Yes | Answer::Cancel,
                    Answer::Cancel,
                ) != Answer::Yes
            {
                return Ok(());
            }
        }
        let progress = QProgressDialog::new_1a(self.window);
        progress.set_window_title(&qs("Converting document"));
        progress.set_minimum_duration(0);
        progress.set_auto_close(false);
        progress.set_auto_reset(false);
        progress.set_window_modality(qt_core::WindowModality::ApplicationModal);
        progress.set_range(0, options.pages.len() as i32);
        let cancel = QPushButton::from_q_string_q_widget(&qs("Cancel"), &progress);
        cancel.set_object_name(&qs("CancelExport"));
        progress.set_cancel_button(&cancel);
        progress.show();
        let callback = |done: usize, total: usize| {
            progress.set_label_text(&qs(format!(
                "Converting page {} of {total}",
                (done + 1).min(total)
            )));
            progress.set_value(done as i32);
            QCoreApplication::process_events_0a();
            !progress.was_canceled()
        };
        let result = match kind {
            ExportKind::Image => doc
                .export_images(&options.images, &options.path, &name, callback)
                .map(|_| ()),
            ExportKind::Word | ExportKind::Excel | ExportKind::PowerPoint => doc.export_office(
                &options.pages,
                match kind {
                    ExportKind::Word => axentra_pdf::office_exports::OfficeFormat::Word,
                    ExportKind::Excel => axentra_pdf::office_exports::OfficeFormat::Excel {
                        one_sheet: options.one_sheet,
                    },
                    _ => axentra_pdf::office_exports::OfficeFormat::PowerPoint {
                        dpi: options.images.dpi,
                    },
                },
                &options.path,
                callback,
            ),
            _ => doc.export_text_file(
                &options.pages,
                if kind == ExportKind::Html {
                    TextFormat::Html
                } else {
                    TextFormat::Text {
                        layout: options.layout,
                    }
                },
                &name,
                &options.path,
                callback,
            ),
        };
        progress.close();
        progress.delete_later();
        match result {
            Err(e) if e.is::<exports::Cancelled>() => return Ok(()),
            Err(e) => return Err(e),
            Ok(()) => (),
        }
        self.status
            .set_text(&qs(format!("Exported to {}", options.path.display())));
        if options.open_after {
            let absolute = std::fs::canonicalize(&options.path)?;
            anyhow::ensure!(
                qt_gui::QDesktopServices::open_url(&qt_core::QUrl::from_local_file(&qs(
                    absolute.to_string_lossy()
                ))),
                "Export was saved, but no application could open the result"
            );
        }
        Ok(())
    }
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive, Step};
    use anyhow::ensure;
    use std::cell::Cell;
    let mut doc = Document::from_plain_text("Résumé 文書 & <literal>")?;
    doc.add_blank_page(200., 100.)?;
    doc.add_text(1, 20., 40., 14., "SECOND PAGE 98765")?;
    doc.rotate_page(1, 90)?;
    let source = output.join("export-source.pdf");
    doc.save(&source)?;
    let before = doc.snapshot()?;
    state.borrow_mut().add_document(doc)?;
    let window = state.borrow().window;
    let text_path = output.join("export-selected.txt");
    drive(
        window,
        actions["to-text"],
        vec![Step {
            title: ExportKind::Text.title(),
            texts: vec![
                ("ExportPages", "2".into()),
                ("ExportPath", text_path.to_string_lossy().into_owned()),
            ],
            checks: vec![("ExportOpen", false), ("ExportLayout", true)],
            ..Step::default()
        }],
    )?;
    let text = std::fs::read_to_string(text_path)?;
    ensure!(
        text.contains("SECOND PAGE 98765") && !text.contains("Résumé"),
        "Text export selected the wrong page"
    );
    drive(
        window,
        actions["to-html"],
        vec![Step {
            title: ExportKind::Html.title(),
            texts: vec![
                ("ExportPages", "1".into()),
                (
                    "ExportPath",
                    output.join("export.html").to_string_lossy().into_owned(),
                ),
            ],
            checks: vec![("ExportOpen", false)],
            ..Step::default()
        }],
    )?;
    for (format, single, label) in [
        (0, false, "png"),
        (1, false, "jpeg"),
        (2, false, "tiff"),
        (2, true, "multi"),
    ] {
        drive(
            window,
            actions["to-image"],
            vec![Step {
                title: ExportKind::Image.title(),
                texts: vec![
                    ("ExportPages", "all".into()),
                    (
                        "ExportPath",
                        output
                            .join(format!("export-{label}"))
                            .to_string_lossy()
                            .into_owned(),
                    ),
                ],
                combos: vec![("ExportFormat", format)],
                number: Some(("ExportDpi", 72)),
                checks: vec![("ExportOpen", false), ("ExportSingleTiff", single)],
                ..Step::default()
            }],
        )?;
    }
    let cancelled_path = output.join("export-cancelled.txt");
    drive(
        window,
        actions["to-text"],
        vec![Step {
            title: ExportKind::Text.title(),
            texts: vec![("ExportPath", cancelled_path.to_string_lossy().into_owned())],
            cancel: true,
            ..Step::default()
        }],
    )?;
    ensure!(!cancelled_path.exists(), "Cancelled dialog wrote output");
    // Cancel through the real progress button before any images are published.
    let cancelled_folder = output.join("export-cancelled-images");
    let clicked = Rc::new(Cell::new(false));
    let done = clicked.clone();
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if !modal.is_null() && modal.window_title().to_std_string() == "Converting document" {
            if let Ok(button) = modal.find_child::<QPushButton>("CancelExport") {
                done.set(true);
                timer_ptr.stop();
                button.click();
            }
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(1);
    drive(
        window,
        actions["to-image"],
        vec![Step {
            title: ExportKind::Image.title(),
            texts: vec![(
                "ExportPath",
                cancelled_folder.to_string_lossy().into_owned(),
            )],
            checks: vec![("ExportOpen", false)],
            ..Step::default()
        }],
    )?;
    timer.stop();
    ensure!(clicked.get(), "Progress Cancel button was not exercised");
    ensure!(
        !cancelled_folder.exists() || std::fs::read_dir(&cancelled_folder)?.count() == 0,
        "Cancelled conversion left images"
    );
    let index = state.borrow().current()?;
    ensure!(
        &*before == &*state.borrow().documents[index].doc.snapshot()?
            && !state.borrow().documents[index].doc.is_modified(),
        "Export changed source document/history"
    );
    ensure!(
        &*before == std::fs::read(&source)?.as_slice(),
        "Export changed source file"
    );
    // Capture the existing conversion dialog for visual review without exporting.
    let screenshot = output.join("export-dialog.png");
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if !modal.is_null() && modal.window_title().to_std_string() == ExportKind::Image.title() {
            modal
                .grab_0a()
                .save_q_string(&qs(screenshot.to_string_lossy()));
            timer_ptr.stop();
            modal
                .find_child::<QDialogButtonBox>("PageDialogButtons")
                .unwrap()
                .button(q_dialog_button_box::StandardButton::Cancel)
                .click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(30);
    actions["to-image"].trigger();
    timer.stop();
    atomic_write(
        &output.join("exports-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true,"checks":10,"workflows":["selected page text/layout","Unicode HTML","PNG pages","JPEG pages","TIFF pages","multi-page TIFF","settings Cancel","progress Cancel","source/history unchanged","original dialog controls"]
        }))?,
    )?;
    Ok(())
}

pub(super) unsafe fn smoke_office(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive, Step};
    use anyhow::ensure;
    let mut doc = Document::from_bytes(
        include_bytes!("../../tests/fixtures/office/export-table.pdf"),
        None,
    )?;
    doc.save(&output.join("office-export-source.pdf"))?;
    let before = doc.snapshot()?;
    state.borrow_mut().add_document(doc)?;
    let index = state.borrow().current()?;
    let window = state.borrow().window;
    for (action, kind, name, one_sheet, pages) in [
        (
            "to-word",
            ExportKind::Word,
            "office-word.docx",
            false,
            "all",
        ),
        (
            "to-excel",
            ExportKind::Excel,
            "office-excel.xlsx",
            false,
            "all",
        ),
        (
            "to-excel",
            ExportKind::Excel,
            "office-one-sheet.xlsx",
            true,
            "all",
        ),
        (
            "to-powerpoint",
            ExportKind::PowerPoint,
            "office-slides.pptx",
            false,
            "all",
        ),
        (
            "to-powerpoint",
            ExportKind::PowerPoint,
            "office-selected.pptx",
            false,
            "2",
        ),
    ] {
        drive(
            window,
            actions[action],
            vec![Step {
                title: kind.title(),
                texts: vec![
                    ("ExportPages", pages.into()),
                    (
                        "ExportPath",
                        output.join(name).to_string_lossy().into_owned(),
                    ),
                ],
                number: Some(("ExportDpi", 72)),
                checks: vec![("ExportOpen", false), ("ExportOneSheet", one_sheet)],
                ..Step::default()
            }],
        )?;
        ensure!(output.join(name).is_file(), "Office output missing: {name}");
    }
    ensure!(
        &*before == &*state.borrow().documents[index].doc.snapshot()?
            && !state.borrow().documents[index].doc.is_modified(),
        "Office export changed the open PDF"
    );
    let mut unicode = Document::from_plain_text("Résumé 文書 & <literal>")?;
    unicode.save(&output.join("office-unicode-source.pdf"))?;
    state.borrow_mut().add_document(unicode)?;
    drive(
        window,
        actions["to-word"],
        vec![Step {
            title: ExportKind::Word.title(),
            texts: vec![(
                "ExportPath",
                output
                    .join("office-unicode.docx")
                    .to_string_lossy()
                    .into_owned(),
            )],
            checks: vec![("ExportOpen", false)],
            ..Step::default()
        }],
    )?;
    let screenshot = output.join("office-dialog.png");
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if !modal.is_null() && modal.window_title().to_std_string() == ExportKind::Excel.title() {
            modal
                .grab_0a()
                .save_q_string(&qs(screenshot.to_string_lossy()));
            timer_ptr.stop();
            modal
                .find_child::<QDialogButtonBox>("PageDialogButtons")
                .unwrap()
                .button(q_dialog_button_box::StandardButton::Cancel)
                .click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(25);
    actions["to-excel"].trigger();
    timer.stop();
    atomic_write(
        &output.join("office-exports-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true,"checks":8,"workflows":["Word dialog","Excel per-page sheets","Excel one worksheet","PowerPoint DPI","selected slide","Unicode Word","source/history preservation","Excel dialog Cancel"]
        }))?,
    )?;
    Ok(())
}
