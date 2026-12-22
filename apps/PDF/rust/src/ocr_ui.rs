use super::*;
use anyhow::ensure;
use axentra_pdf::{document::Operation, ocr, pages::parse_page_range};
use std::cell::Cell;

unsafe fn settings(window: Ptr<QMainWindow>, count: usize) -> Result<Option<ocr::Options>> {
    let data = ocr::default_data().context(
        "Install Tesseract language data (for example tesseract-ocr-eng) to recognise text",
    )?;
    let languages = ocr::languages(&data);
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs("OCR - Make Searchable"));
    let form = QFormLayout::new_1a(&dialog);
    let language = QComboBox::new_1a(&dialog);
    language.set_object_name(&qs("OcrLanguage"));
    let second = QComboBox::new_1a(&dialog);
    second.set_object_name(&qs("OcrSecondLanguage"));
    second.add_item_q_string(&qs("(none)"));
    for code in &languages {
        let label = match code.as_str() {
            "eng" => "English (eng)".into(),
            "fra" => "French (fra)".into(),
            "deu" => "German (deu)".into(),
            "spa" => "Spanish (spa)".into(),
            _ => code.clone(),
        };
        language.add_item_q_string(&qs(&label));
        second.add_item_q_string(&qs(&label));
    }
    if let Some(index) = languages.iter().position(|c| c == "eng") {
        language.set_current_index(index as i32);
    }
    form.add_row_q_string_q_widget(&qs("Language:"), &language);
    form.add_row_q_string_q_widget(&qs("Second language:"), &second);
    let pages = QLineEdit::from_q_widget(&dialog);
    pages.set_object_name(&qs("OcrPages"));
    pages.set_text(&qs("all"));
    pages.set_placeholder_text(&qs(format!("1-{count}, odd, even")));
    form.add_row_q_string_q_widget(&qs("Pages:"), &pages);
    let dpi = QSpinBox::new_1a(&dialog);
    dpi.set_object_name(&qs("OcrDpi"));
    dpi.set_range(150, 600);
    dpi.set_value(300);
    dpi.set_suffix(&qs(" dpi"));
    form.add_row_q_string_q_widget(&qs("Resolution:"), &dpi);
    let skip =
        QCheckBox::from_q_string_q_widget(&qs("Skip pages that already contain text"), &dialog);
    skip.set_checked(true);
    skip.set_object_name(&qs("OcrSkipText"));
    form.add_row_q_widget(&skip);
    form.add_row_q_widget(&QLabel::from_q_string_q_widget(
        &qs("The page images are kept; an invisible, searchable text layer is added."),
        &dialog,
    ));
    let error = QLabel::from_q_widget(&dialog);
    pages_ui::mark_error(error.as_ptr());
    form.add_row_q_widget(&error);
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("PageDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    buttons
        .button(q_dialog_button_box::StandardButton::Ok)
        .set_text(&qs("Run OCR"));
    let dialog_ptr = dialog.as_ptr();
    let pages_ptr = pages.as_ptr();
    let error_ptr = error.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || {
        match parse_page_range(&pages_ptr.text().to_std_string(), count) {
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
    let mut code = languages[language.current_index() as usize].clone();
    if second.current_index() > 0 {
        let other = &languages[second.current_index() as usize - 1];
        if *other != code {
            code.push('+');
            code.push_str(other);
        }
    }
    Ok(Some(ocr::Options {
        pages: parse_page_range(&pages.text().to_std_string(), count)?,
        language: code,
        data,
        dpi: dpi.value() as u32,
        skip_text_pages: skip.is_checked(),
    }))
}
impl Desktop {
    pub(super) unsafe fn recognise_text(&mut self) -> Result<()> {
        let index = self.current()?;
        self.documents[index].doc.require(Operation::Modify)?;
        ensure!(
            !self.documents[index].doc.has_signature(),
            "This signed PDF is open read-only"
        );
        let Some(options) = settings(self.window, self.documents[index].doc.page_count()?)? else {
            return Ok(());
        };
        let progress = QProgressDialog::new_1a(self.window);
        progress.set_window_title(&qs("Recognising text"));
        progress.set_window_modality(qt_core::WindowModality::ApplicationModal);
        progress.set_minimum_duration(0);
        progress.set_auto_close(false);
        progress.set_auto_reset(false);
        progress.set_range(0, options.pages.len() as i32);
        let cancel = QPushButton::from_q_string_q_widget(&qs("Cancel"), &progress);
        cancel.set_object_name(&qs("CancelOcr"));
        progress.set_cancel_button(&cancel);
        progress.show();
        let result = self.documents[index].doc.ocr(&options, |position, total| {
            progress.set_label_text(&qs(if position == total {
                "Finishing OCR".into()
            } else {
                format!("Recognising page {} of {total}", position + 1)
            }));
            progress.set_value(position as i32);
            QCoreApplication::process_events_0a();
            !progress.was_canceled()
        });
        progress.close();
        progress.delete_later();
        match result {
            Ok(count) => {
                self.refresh()?;
                self.status.set_text(&qs(if count == 0 {
                    "No pages needed OCR or no text was recognised.".into()
                } else {
                    format!("OCR added searchable text to {count} page(s)")
                }));
                Ok(())
            }
            Err(error) if error.is::<ocr::Cancelled>() => Ok(()),
            Err(error) => Err(error),
        }
    }
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive, Step};
    let mut text = Document::blank()?;
    text.add_text(
        0,
        70.,
        100.,
        24.,
        "SEARCHABLE SCANNED PAGE\nInvoice number 12345",
    )?;
    let png = text.render_page(0, 2.)?;
    let mut doc = Document::from_convertible_bytes(&png, "png")?;
    doc.add_note(0, 20., 20., "Retain this annotation")?;
    doc.save(&output.join("ocr-before.pdf"))?;
    let window = state.borrow().window;
    state.borrow_mut().add_document(doc)?;
    drive(
        window,
        actions["ocr"],
        vec![Step {
            title: "OCR - Make Searchable",
            number: Some(("OcrDpi", 200)),
            ..Step::default()
        }],
    )?;
    let mut ui = state.borrow_mut();
    let index = ui.current()?;
    ensure!(
        ui.documents[index].doc.text(0)?.contains("12345"),
        "Native OCR text missing"
    );
    ui.documents[index]
        .doc
        .save(&output.join("ocr-searchable.pdf"))?;
    ui.documents[index].doc.undo()?;
    ensure!(
        ui.documents[index].doc.text(0)?.trim().is_empty(),
        "OCR Undo lost the original scan"
    );
    ui.documents[index].doc.redo()?;
    ensure!(
        ui.documents[index].doc.text(0)?.contains("12345"),
        "OCR Redo lost searchable text"
    );
    ui.refresh()?;
    ui.window
        .find_child::<QTabWidget>("Ribbon")
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .set_current_index(1);
    ui.window
        .grab_0a()
        .save_q_string(&qs(output.join("ocr-window.png").to_string_lossy()));
    drop(ui);
    let cancelled = Rc::new(Cell::new(false));
    let clicked = cancelled.clone();
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() || modal.window_title().to_std_string() != "Recognising text" {
            return;
        }
        if let Ok(button) = modal.find_child::<QPushButton>("CancelOcr") {
            clicked.set(true);
            timer_ptr.stop();
            button.click();
        }
    });
    timer.timeout().connect(&slot);
    let original = Document::open(&output.join("ocr-before.pdf"), None)?;
    let snapshot = original.snapshot()?;
    state.borrow_mut().add_document(original)?;
    timer.start_1a(25);
    drive(
        window,
        actions["ocr"],
        vec![Step {
            title: "OCR - Make Searchable",
            number: Some(("OcrDpi", 200)),
            ..Step::default()
        }],
    )?;
    timer.stop();
    let ui = state.borrow();
    let index = ui.current()?;
    ensure!(
        cancelled.get(),
        "The native OCR cancel button was not reached"
    );
    ensure!(
        &*ui.documents[index].doc.snapshot()? == &*snapshot,
        "Cancellation changed the document"
    );
    atomic_write(
        &output.join("ocr-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({"ok":true,"checks":6,"workflows":[
            "original OCR settings dialog","searchable scan","save","undo/redo",
            "native Cancel button","cancel leaves original bytes unchanged"]}))?,
    )?;
    Ok(())
}
