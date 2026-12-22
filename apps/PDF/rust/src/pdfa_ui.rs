use super::*;
use axentra_pdf::{document::Operation, exports::Cancelled};
unsafe fn settings(window: Ptr<QMainWindow>, default: &Path) -> Result<Option<(u8, PathBuf)>> {
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs("Save as PDF/A"));
    dialog.resize_2a(560, 0);
    let form = QFormLayout::new_1a(&dialog);
    let level = QComboBox::new_1a(&dialog);
    level.set_object_name(&qs("PdfaLevel"));
    for label in ["PDF/A-2b (recommended)", "PDF/A-1b", "PDF/A-3b"] {
        level.add_item_q_string(&qs(label));
    }
    form.add_row_q_string_q_widget(&qs("Conformance:"), &level);
    let path = QLineEdit::from_q_widget(&dialog);
    path.set_object_name(&qs("PdfaPath"));
    path.set_text(&qs(default.to_string_lossy()));
    form.add_row_q_string_q_widget(&qs("Save as:"), &path);
    let explanation=QLabel::from_q_string_q_widget(&qs("Creates a separate archival copy with Ghostscript. Digital signatures and interactive features are not retained. Validate the result with veraPDF for confirmed compliance."),&dialog);
    explanation.set_word_wrap(true);
    form.add_row_q_widget(&explanation);
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("PageDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    let ptr = dialog.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || ptr.accept());
    let no = SlotNoArgs::new(&dialog, move || ptr.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    form.add_row_q_widget(&buttons);
    if pages_ui::run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
        return Ok(None);
    }
    let path = PathBuf::from(path.text().to_std_string());
    anyhow::ensure!(!path.as_os_str().is_empty(), "Choose an output file");
    Ok(Some(([2, 1, 3][level.current_index() as usize], path)))
}
impl Desktop {
    pub(super) unsafe fn save_pdfa(&mut self) -> Result<()> {
        let index = self.current()?;
        let doc = &self.documents[index].doc;
        doc.require(Operation::Copy)?;
        let default = doc
            .path()
            .map(|p| {
                p.with_file_name(format!(
                    "{}_PDFA.pdf",
                    p.file_stem().unwrap_or_default().to_string_lossy()
                ))
            })
            .unwrap_or_else(|| PathBuf::from("Document_PDFA.pdf"));
        let Some((level, path)) = settings(self.window, &default)? else {
            return Ok(());
        };
        for tab in &self.documents {
            tab.doc.validate_export_path(&path)?;
        }
        if path.try_exists()?
            && QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
                self.window,
                &qs("Replace export?"),
                &qs(format!("{} already exists. Replace it?", path.display())),
                Answer::Yes | Answer::Cancel,
                Answer::Cancel,
            ) != Answer::Yes
        {
            return Ok(());
        }
        let progress = QProgressDialog::new_1a(self.window);
        progress.set_window_title(&qs("Creating PDF/A"));
        progress.set_label_text(&qs("Creating archival copy"));
        progress.set_window_modality(qt_core::WindowModality::ApplicationModal);
        progress.set_range(0, 0);
        progress.set_minimum_duration(0);
        let cancel = QPushButton::from_q_string_q_widget(&qs("Cancel"), &progress);
        cancel.set_object_name(&qs("CancelPdfa"));
        progress.set_cancel_button(&cancel);
        progress.show();
        let result = doc.export_pdfa(&path, level, || {
            QCoreApplication::process_events_0a();
            !progress.was_canceled()
        });
        progress.close();
        progress.delete_later();
        match result {
            Ok(()) => {
                self.status.set_text(&qs(format!(
                    "Saved PDF/A-{level}b copy to {}. Validate with veraPDF to confirm compliance.",
                    path.display()
                )));
                Ok(())
            }
            Err(e) if e.is::<Cancelled>() => Ok(()),
            Err(e) => Err(e),
        }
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
    let mut doc = Document::from_bytes(
        include_bytes!("../../tests/fixtures/office/export-table.pdf"),
        None,
    )?;
    doc.save(&output.join("pdfa-source.pdf"))?;
    let before = doc.snapshot()?;
    state.borrow_mut().add_document(doc)?;
    let index = state.borrow().current()?;
    let window = state.borrow().window;
    for (choice, level) in [(0, 2), (1, 1), (2, 3)] {
        drive(
            window,
            actions["to-pdfa"],
            vec![Step {
                title: "Save as PDF/A",
                combos: vec![("PdfaLevel", choice)],
                texts: vec![(
                    "PdfaPath",
                    output
                        .join(format!("archive-{level}b.pdf"))
                        .to_string_lossy()
                        .into_owned(),
                )],
                ..Step::default()
            }],
        )?;
        ensure!(
            Document::open(&output.join(format!("archive-{level}b.pdf")), None)?
                .text(0)?
                .contains("Quarterly"),
            "PDF/A lost searchable text"
        );
    }
    let clicked = Rc::new(Cell::new(false));
    let done = clicked.clone();
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if !modal.is_null() && modal.window_title().to_std_string() == "Creating PDF/A" {
            if let Ok(button) = modal.find_child::<QPushButton>("CancelPdfa") {
                done.set(true);
                timer_ptr.stop();
                button.click();
            }
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(1);
    let cancelled = output.join("cancelled-pdfa.pdf");
    drive(
        window,
        actions["to-pdfa"],
        vec![Step {
            title: "Save as PDF/A",
            texts: vec![("PdfaPath", cancelled.to_string_lossy().into_owned())],
            ..Step::default()
        }],
    )?;
    timer.stop();
    ensure!(
        clicked.get() && !cancelled.exists(),
        "PDF/A Cancel wrote output"
    );
    ensure!(
        &*before == &*state.borrow().documents[index].doc.snapshot()?
            && !state.borrow().documents[index].doc.is_modified(),
        "PDF/A conversion changed source"
    );
    atomic_write(
        &output.join("pdfa-native.json"),
        &serde_json::to_vec_pretty(
            &serde_json::json!({"ok":true,"checks":5,"workflows":["PDF/A-1b","PDF/A-2b","PDF/A-3b","progress Cancel","source unchanged"]}),
        )?,
    )?;
    Ok(())
}
