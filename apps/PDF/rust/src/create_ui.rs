use super::*;
use std::cell::Cell;
pub(super) const FILTER: &str = "Documents and images (*.pdf *.doc *.docx *.odt *.rtf *.xls *.xlsx *.ods *.csv *.ppt *.pptx *.odp *.html *.htm *.xps *.oxps *.epub *.mobi *.fb2 *.cbz *.svg *.txt *.png *.jpg *.jpeg *.bmp *.gif *.tif *.tiff *.pnm *.pgm *.pbm *.ppm *.jxr *.jpx *.psd);;PDF files (*.pdf);;All files (*)";

impl Desktop {
    pub(super) unsafe fn import_office(&mut self, path: &Path) -> Result<()> {
        let progress = QProgressDialog::new_1a(self.window);
        progress.set_window_title(&qs("Converting to PDF"));
        progress.set_label_text(&qs(format!(
            "Converting {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
        let cancel = QPushButton::from_q_string_q_widget(&qs("Cancel"), &progress);
        cancel.set_object_name(&qs("CancelOfficeConversion"));
        progress.set_cancel_button(&cancel);
        progress.set_range(0, 0);
        progress.set_minimum_duration(0);
        progress.set_window_modality(qt_core::WindowModality::ApplicationModal);
        progress.show();
        let result = Document::from_office_file(path, || {
            QCoreApplication::process_events_0a();
            !progress.was_canceled()
        });
        progress.close();
        progress.delete_later();
        match result {
            Ok(doc) => {
                let name = path
                    .with_extension("pdf")
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                self.add_named_document(doc, name)
            }
            Err(e) if e.is::<axentra_pdf::office::Cancelled>() => Ok(()),
            Err(e) => Err(e),
        }
    }
    pub(super) unsafe fn create_from_file(&mut self) -> Result<()> {
        let paths = QFileDialog::get_open_file_names_4a(
            self.window,
            &qs("Create PDF From"),
            &qs(""),
            &qs(FILTER),
        );
        for i in 0..paths.count_0a() {
            self.open_path(Path::new(&paths.at(i).to_std_string()))?;
        }
        Ok(())
    }
    pub(super) unsafe fn create_from_clipboard(&mut self) -> Result<()> {
        let clipboard = qt_gui::QGuiApplication::clipboard();
        let image = clipboard.image_0a();
        let doc = if !image.is_null() {
            let pixels = i64::from(image.width()) * i64::from(image.height());
            anyhow::ensure!(
                pixels > 0 && pixels <= 32_000_000,
                "Clipboard image exceeds 32 megapixels"
            );
            let directory = tempfile::tempdir()?;
            let path = directory.path().join("clipboard.png");
            anyhow::ensure!(
                image.save_q_string(&qs(path.to_string_lossy())),
                "Could not read clipboard image"
            );
            Document::from_convertible_file(&path)?
        } else {
            let text = clipboard.text().to_std_string();
            if text.trim().is_empty() {
                QMessageBox::information_q_widget2_q_string(
                    self.window,
                    &qs("From Clipboard"),
                    &qs("The clipboard has no image or text."),
                );
                return Ok(());
            }
            Document::from_plain_text(&text)?
        };
        self.add_named_document(doc, Some("Clipboard.pdf".into()))
    }
}
pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive, Step};
    use anyhow::ensure;
    let clipboard = qt_gui::QGuiApplication::clipboard();
    clipboard.set_text_1a(&qs("Clipboard résumé — 文書 & <literal>\nSecond line"));
    actions["from-clipboard"].trigger();
    let index = state.borrow().current()?;
    {
        let mut ui = state.borrow_mut();
        let doc = &mut ui.documents[index].doc;
        ensure!(
            doc.is_modified() && doc.path().is_none(),
            "Generated document did not require Save As"
        );
        let text = doc.text(0)?;
        ensure!(
            text.contains("文書") && text.contains("<literal>"),
            "Unicode/literal clipboard text changed"
        );
        doc.save(&output.join("created-text.pdf"))?;
        ui.refresh()?;
    }
    let png = state.borrow().documents[index].doc.render_page(0, 0.7)?;
    let image = QImage::from_data_uchar_int(png.as_ptr(), png.len() as i32);
    clipboard.set_image_1a(&image);
    actions["from-clipboard"].trigger();
    {
        let mut ui = state.borrow_mut();
        let index = ui.current()?;
        ensure!(
            ui.documents[index].doc.text(0)?.trim().is_empty(),
            "Image conversion fabricated text"
        );
        ui.documents[index]
            .doc
            .save(&output.join("created-image.pdf"))?;
        ui.refresh()?;
    }
    let path = output.join("create-fixture.svg");
    atomic_write(&path, br#"<svg xmlns="http://www.w3.org/2000/svg" width="250" height="120"><rect width="250" height="120" fill="lightblue"/><text x="20" y="50" font-size="20">Native vector import</text></svg>"#)?;
    let window = state.borrow().window;
    drive(
        window,
        actions["from-file"],
        vec![Step {
            title: "Create PDF From",
            file: Some(path),
            ..Step::default()
        }],
    )?;
    {
        let mut ui = state.borrow_mut();
        let index = ui.current()?;
        ensure!(
            ui.documents[index]
                .doc
                .text(0)?
                .contains("Native vector import"),
            "Vector import became a raster"
        );
        ui.documents[index]
            .doc
            .save(&output.join("created-vector.pdf"))?;
        ui.refresh()?;
        ui.window
            .find_child::<QTabWidget>("Ribbon")
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .set_current_index(1);
        ui.window
            .grab_0a()
            .save_q_string(&qs(output.join("create-window.png").to_string_lossy()));
    }
    // Opt-in for test machines without LibreOffice Writer; the result records the skip.
    if std::env::var_os("AXENTRA_PDF_SMOKE_SKIP_OFFICE").is_some() {
        clipboard.clear_0a();
        atomic_write(
            &output.join("create-native.json"),
            &serde_json::to_vec_pretty(&serde_json::json!({
                "ok":true,"checks":5,"officeSkipped":true,"workflows":["clipboard Unicode/literal text","clipboard image",
                "native file picker/vector import","generated unsaved document","save/reopen"]
            }))?,
        )?;
        return Ok(());
    }
    let office_path = output.join("create-office-fixture.rtf");
    let office_bytes = br"{\rtf1\ansi Native Office import\par Second paragraph}";
    atomic_write(&office_path, office_bytes)?;
    drive(
        window,
        actions["from-file"],
        vec![Step {
            title: "Create PDF From",
            file: Some(office_path.clone()),
            ..Step::default()
        }],
    )?;
    {
        let mut ui = state.borrow_mut();
        let index = ui.current()?;
        let doc = &mut ui.documents[index].doc;
        ensure!(
            doc.path().is_none() && doc.is_modified(),
            "Office input did not require Save As"
        );
        ensure!(
            doc.text(0)?.contains("Native Office import"),
            "Office conversion lost text"
        );
        doc.save(&output.join("created-office.pdf"))?;
        ui.refresh()?;
    }
    let count = state.borrow().documents.len();
    let cancelled = Rc::new(Cell::new(false));
    let clicked = cancelled.clone();
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let polls = Cell::new(0);
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() || modal.window_title().to_std_string() != "Converting to PDF" {
            return;
        }
        polls.set(polls.get() + 1);
        if polls.get() < 3 {
            return;
        }
        if let Ok(button) = modal.find_child::<QPushButton>("CancelOfficeConversion") {
            clicked.set(true);
            timer_ptr.stop();
            button.click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(25);
    drive(
        window,
        actions["from-file"],
        vec![Step {
            title: "Create PDF From",
            file: Some(office_path.clone()),
            ..Step::default()
        }],
    )?;
    timer.stop();
    ensure!(
        cancelled.get() && state.borrow().documents.len() == count,
        "Cancel changed the open documents"
    );
    ensure!(
        std::fs::read(&office_path)? == office_bytes,
        "Office import changed its input"
    );
    clipboard.clear_0a();
    atomic_write(
        &output.join("create-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true,"checks":8,"workflows":["clipboard Unicode/literal text","clipboard image",
            "native file picker/vector import","generated unsaved document","save/reopen",
            "native Office import","Office cancellation button","Office input preservation"]
        }))?,
    )?;
    Ok(())
}
