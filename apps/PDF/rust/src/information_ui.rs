use super::*;
use axentra_pdf::{document::Operation, information::SUMMARY_FIELDS};
use qt_core::{DockWidgetArea, QUrl};
use qt_gui::QDesktopServices;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum InfoCommand {
    Properties,
    Attachments,
    Add,
    Save,
    Open,
    Delete,
}
pub(super) struct AttachmentPane {
    dock: Ptr<QDockWidget>,
    list: Ptr<QListWidget>,
    names: Vec<String>,
    opened_files: Vec<tempfile::TempDir>,
}
pub(super) fn actions() -> Vec<(&'static str, InfoCommand, &'static str, &'static str)> {
    use InfoCommand::*;
    vec![
        ("properties", Properties, "Properties", "info"),
        ("attachments", Attachments, "Attachments", "attach"),
        ("attachment-add", Add, "Attach File", "attach"),
        ("attachment-save", Save, "Save As…", "save-as"),
        ("attachment-open", Open, "Open", "open"),
        ("attachment-delete", Delete, "Delete", "trash"),
    ]
}
pub(super) fn enabled(doc: &Document, command: InfoCommand) -> bool {
    match command {
        InfoCommand::Add | InfoCommand::Delete => {
            !doc.has_signature() && doc.allows(Operation::Modify)
        }
        InfoCommand::Save | InfoCommand::Open => doc.allows(Operation::Copy),
        _ => true,
    }
}
pub(super) unsafe fn pane(
    window: Ptr<QMainWindow>,
    actions: &BTreeMap<&str, Ptr<QAction>>,
    pages: Ptr<QListWidget>,
) -> AttachmentPane {
    let dock = QDockWidget::from_q_string_q_widget(&qs("Attachments"), window);
    dock.set_object_name(&qs("AttachmentsPane"));
    let body = QWidget::new_1a(&dock);
    let column = QVBoxLayout::new_1a(&body);
    column.set_contents_margins_4a(0, 0, 0, 0);
    let bar = QWidget::new_1a(&body);
    let row = QHBoxLayout::new_1a(&bar);
    row.set_contents_margins_4a(2, 2, 2, 2);
    for id in [
        "attachment-add",
        "attachment-save",
        "attachment-open",
        "attachment-delete",
    ] {
        row.add_widget(&button(bar.as_ptr(), actions[id], false));
    }
    column.add_widget(&bar);
    let list = QListWidget::new_1a(&body);
    list.set_object_name(&qs("AttachmentsList"));
    let open = actions["attachment-open"];
    let double_click = SlotOfQListWidgetItem::new(&list, move |_| open.trigger());
    list.item_double_clicked().connect(&double_click);
    column.add_widget(&list);
    dock.set_widget(&body);
    window.add_dock_widget_2a(DockWidgetArea::LeftDockWidgetArea, &dock);
    let visibility = qt_core::SlotOfBool::new(&dock, move |_| update_navigation_visibility(window, pages));
    dock.visibility_changed().connect(&visibility);
    dock.hide();
    AttachmentPane {
        dock: dock.as_ptr(),
        list: list.as_ptr(),
        names: vec![],
        opened_files: vec![],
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
    let window = state.borrow().window;
    actions["new"].trigger();
    let index = state.borrow().current()?;
    let timer = QTimer::new_1a(window);
    let ptr = timer.as_ptr();
    let reached = Rc::new(Cell::new(false));
    let seen = reached.clone();
    let screenshot = output.join("properties-window.png");
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        if let (Ok(title), Ok(author), Ok(buttons), Ok(tabs)) = (
            modal.find_child::<QLineEdit>("MetadataTitle"),
            modal.find_child::<QLineEdit>("MetadataAuthor"),
            modal.find_child::<QDialogButtonBox>("PropertiesButtons"),
            modal.find_child::<QTabWidget>("PropertiesTabs"),
        ) {
            title.set_text(&qs("Résumé — 文書"));
            author.set_text(&qs("Axentra native fixture"));
            if tabs.count() == 4 {
                seen.set(true);
            }
            modal
                .grab_0a()
                .save_q_string(&qs(screenshot.to_string_lossy()));
            ptr.stop();
            buttons
                .button(q_dialog_button_box::StandardButton::Ok)
                .click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(25);
    actions["properties"].trigger();
    timer.stop();
    ensure!(reached.get(), "Original Properties tabs were not displayed");
    ensure!(
        state.borrow().documents[index].doc.information()?.summary["Title"] == "Résumé — 文書",
        "Metadata edit failed"
    );
    let fixture = output.join("attachment-fixture.bin");
    let bytes = b"Native attachment\0\xff\n";
    atomic_write(&fixture, bytes)?;
    drive(
        window,
        actions["attachment-add"],
        vec![Step {
            title: "Attach File",
            file: Some(fixture.clone()),
            ..Step::default()
        }],
    )?;
    ensure!(
        state.borrow().documents[index].doc.attachments()?.len() == 1,
        "Attach dialog did not add file"
    );
    {
        let ui = state.borrow();
        let pane = ui.attachments.as_ref().context("Attachment pane missing")?;
        ensure!(
            pane.dock.is_visible() && pane.list.count() == 1,
            "Attachments pane did not update"
        );
    }
    let saved = output.join("attachment-saved.bin");
    drive(
        window,
        actions["attachment-save"],
        vec![Step {
            title: "Save Attachment",
            file: Some(saved.clone()),
            ..Step::default()
        }],
    )?;
    ensure!(std::fs::read(&saved)? == bytes, "Attachment bytes changed");
    // Opening an attachment requires the same explicit confirmation as before.
    // Decline in the fixture so no external application handles a real file.
    let timer = QTimer::new_1a(window);
    let ptr = timer.as_ptr();
    let confirmed = Rc::new(Cell::new(false));
    let flag = confirmed.clone();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        let message = modal.as_ptr().dynamic_cast::<QMessageBox>();
        if !message.is_null() && modal.window_title().to_std_string() == "Open Attachment" {
            flag.set(true);
            ptr.stop();
            message.button(Answer::No).click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(25);
    actions["attachment-open"].trigger();
    timer.stop();
    ensure!(
        confirmed.get(),
        "Attachment opening skipped its confirmation"
    );
    ensure!(
        state
            .borrow()
            .attachments
            .as_ref()
            .unwrap()
            .opened_files
            .is_empty(),
        "Declining Open wrote a temporary file"
    );
    actions["attachment-delete"].trigger();
    ensure!(
        state.borrow().documents[index]
            .doc
            .attachments()?
            .is_empty(),
        "Delete did not remove attachment"
    );
    actions["undo"].trigger();
    {
        let mut ui = state.borrow_mut();
        ensure!(
            ui.documents[index].doc.attachments()?.len() == 1,
            "Undo did not restore attachment"
        );
        ui.documents[index]
            .doc
            .save(&output.join("information.pdf"))?;
        ui.refresh()?;
    }
    window
        .grab_0a()
        .save_q_string(&qs(output.join("attachments-window.png").to_string_lossy()));
    ensure!(
        window.width() <= 1500,
        "Attachments pane expands the window beyond the desktop"
    );
    let reopened = Document::open(&output.join("information.pdf"), None)?;
    ensure!(
        reopened.information()?.summary["Title"] == "Résumé — 文書",
        "Metadata failed after save"
    );
    ensure!(
        &**reopened.attachment_bytes("attachment-fixture.bin")? == bytes,
        "Attachment failed after save"
    );
    actions["close"].trigger();
    if state
        .borrow()
        .attachments
        .as_ref()
        .unwrap()
        .dock
        .is_visible()
    {
        actions["attachments"].trigger();
    }
    atomic_write(
        &output.join("information-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true,"checks":["Properties Summary/Description/Security/Fonts tabs","Unicode metadata editing",
            "Attach File chooser","Attachments pane refresh","Save As exact binary round trip",
            "Open confirmation No creates no file","delete and undo","save and reopen"],
            "remaining":["Opening an accepted attachment in its external default application is not exercised"]
        }))?,
    )?;
    Ok(())
}
unsafe fn row(layout: Ptr<QFormLayout>, parent: Ptr<QWidget>, name: &str, value: &str) {
    let label = QLabel::from_q_string_q_widget(&qs(value), parent);
    label.set_word_wrap(true);
    label.set_text_interaction_flags(
        qt_core::TextInteractionFlag::TextSelectableByMouse
            .to_int()
            .into(),
    );
    layout.add_row_q_string_q_widget(&qs(format!("{name}:")), &label);
}
fn date(value: &str) -> String {
    let value = value.strip_prefix("D:").unwrap_or(value);
    if value.len() >= 8 && value.as_bytes()[..8].iter().all(u8::is_ascii_digit) {
        let mut result = format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..8]);
        if value.len() >= 12 && value.as_bytes()[8..12].iter().all(u8::is_ascii_digit) {
            result.push_str(&format!(" {}:{}", &value[8..10], &value[10..12]));
        }
        result
    } else {
        value.into()
    }
}
unsafe fn properties(
    window: Ptr<QMainWindow>,
    doc: &Document,
) -> Result<Option<BTreeMap<String, String>>> {
    let information = doc.information()?;
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs("Document Properties"));
    dialog.resize_2a(560, 480);
    let column = QVBoxLayout::new_1a(&dialog);
    let tabs = QTabWidget::new_1a(&dialog);
    tabs.set_object_name(&qs("PropertiesTabs"));
    column.add_widget(&tabs);
    let summary = QWidget::new_1a(&tabs);
    let form = QFormLayout::new_1a(&summary);
    let mut edits = Vec::new();
    for (key, label) in SUMMARY_FIELDS {
        let edit = QLineEdit::from_q_widget(&summary);
        edit.set_object_name(&qs(format!("Metadata{key}")));
        edit.set_text(&qs(&information.summary[key]));
        edit.set_read_only(doc.has_signature() || !doc.allows(Operation::Modify));
        form.add_row_q_string_q_widget(&qs(format!("{label}:")), &edit);
        edits.push((key, edit));
    }
    tabs.add_tab_2a(&summary, &qs("Summary"));
    let description = QWidget::new_1a(&tabs);
    let form = QFormLayout::new_1a(&description);
    let bounds = doc.page_bounds(0)?;
    let path = doc
        .path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(not saved)".into());
    let size = doc
        .path()
        .and_then(|p| p.metadata().ok())
        .map(|m| m.len())
        .unwrap_or(doc.snapshot()?.len() as u64);
    for (name, value) in [
        ("File", path),
        ("File size", format!("{size} bytes")),
        ("Pages", doc.page_count()?.to_string()),
        (
            "Page size",
            format!(
                "{:.0} × {:.0} mm  ({:.0} × {:.0} pt)",
                bounds.width() / 72. * 25.4,
                bounds.height() / 72. * 25.4,
                bounds.width(),
                bounds.height()
            ),
        ),
        ("PDF version", information.format),
        ("Created", date(&information.created)),
        ("Modified", date(&information.modified)),
        (
            "Tagged PDF",
            if information.tagged { "Yes" } else { "No" }.into(),
        ),
        (
            "Form fields",
            if doc.fields()?.is_empty() {
                "No"
            } else {
                "Yes"
            }
            .into(),
        ),
    ] {
        row(form.as_ptr(), description.as_ptr(), name, &value);
    }
    tabs.add_tab_2a(&description, &qs("Description"));
    let security = QWidget::new_1a(&tabs);
    let form = QFormLayout::new_1a(&security);
    row(
        form.as_ptr(),
        security.as_ptr(),
        "Security method",
        if doc.encrypted() {
            "Password security"
        } else {
            "No security"
        },
    );
    row(
        form.as_ptr(),
        security.as_ptr(),
        "Encryption",
        &information.encryption,
    );
    for (label, operation) in [
        ("Printing", Operation::Print),
        ("Changing the document", Operation::Modify),
        ("Copying content", Operation::Copy),
        ("Commenting", Operation::Annotate),
        ("Filling form fields", Operation::FillForms),
        ("Content accessibility", Operation::Accessibility),
        ("Document assembly", Operation::Assemble),
    ] {
        row(
            form.as_ptr(),
            security.as_ptr(),
            label,
            if doc.allows(operation) {
                "Allowed for this session"
            } else {
                "Not allowed"
            },
        );
    }
    if doc.has_signature() {
        row(
            form.as_ptr(),
            security.as_ptr(),
            "Signatures",
            "Read-only; cryptographic validation is not yet available",
        );
    }
    tabs.add_tab_2a(&security, &qs("Security"));
    let fonts = QTableWidget::new_3a(information.fonts.len() as i32, 4, &tabs);
    let headers = qt_core::QStringList::new();
    for heading in ["Font", "Type", "Encoding", "Embedded"] {
        headers.append_q_string(&qs(heading));
    }
    fonts.set_horizontal_header_labels(&headers);
    fonts.set_edit_triggers(q_abstract_item_view::EditTrigger::NoEditTriggers.into());
    for (index, font) in information.fonts.iter().enumerate() {
        for (col, text) in [&font.name, &font.kind, &font.encoding, &font.embedded]
            .iter()
            .enumerate()
        {
            fonts.set_item(
                index as i32,
                col as i32,
                QTableWidgetItem::from_q_string(&qs(text)).into_ptr(),
            );
        }
    }
    fonts.horizontal_header().set_stretch_last_section(true);
    tabs.add_tab_2a(&fonts, &qs("Fonts"));
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("PropertiesButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    let ptr = dialog.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || ptr.accept());
    let no = SlotNoArgs::new(&dialog, move || ptr.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    column.add_widget(&buttons);
    if pages_ui::run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
        return Ok(None);
    }
    let mut changed = BTreeMap::new();
    for (key, edit) in edits {
        let text = edit.text().to_std_string();
        if text != information.summary[key] {
            changed.insert(key.into(), text);
        }
    }
    Ok(Some(changed))
}
impl Desktop {
    pub(super) unsafe fn refresh_attachments(&mut self) -> Result<()> {
        let current = self.current().ok();
        let Some(pane) = &mut self.attachments else {
            return Ok(());
        };
        let selected = pane
            .names
            .get(pane.list.current_row().max(0) as usize)
            .cloned();
        pane.list.clear();
        pane.names.clear();
        if !pane.dock.is_visible() {
            return Ok(());
        }
        if let Some(index) = current {
            for file in self.documents[index].doc.attachments()? {
                let item = QListWidgetItem::from_q_string(&qs(format!(
                    "{}  ({} bytes)",
                    file.filename, file.size
                )));
                item.set_tool_tip(&qs(&file.description));
                pane.list.add_item_q_list_widget_item(item.into_ptr());
                pane.names.push(file.name);
            }
            if !pane.names.is_empty() {
                let at = selected
                    .and_then(|name| pane.names.iter().position(|n| *n == name))
                    .unwrap_or(0);
                pane.list.set_current_row_1a(at as i32);
            }
        }
        Ok(())
    }
    pub(super) unsafe fn dispatch_info(&mut self, command: InfoCommand) -> Result<()> {
        let index = self.current()?;
        if !enabled(&self.documents[index].doc, command) {
            bail!("This document does not permit that attachment operation")
        }
        match command {
            InfoCommand::Properties => {
                if let Some(changes) = properties(self.window, &self.documents[index].doc)? {
                    let xmp = self.documents[index].doc.set_metadata(changes)?;
                    if xmp == axentra_pdf::information::XmpSync::Removed {
                        QMessageBox::information_q_widget2_q_string(
                            self.window,
                            &qs("Document Properties"),
                            &qs("This PDF's XMP metadata could not be updated, so it was removed. Otherwise other apps would keep showing the old title, author and keywords. You can still Undo."),
                        );
                    }
                }
            }
            InfoCommand::Attachments => {
                if let Some(pane) = &self.attachments {
                    pane.dock.set_visible(!pane.dock.is_visible());
                }
            }
            InfoCommand::Add => {
                let path =
                    QFileDialog::get_open_file_name_3a(self.window, &qs("Attach File"), &qs(""))
                        .to_std_string();
                if !path.is_empty() {
                    self.documents[index]
                        .doc
                        .add_attachment(Path::new(&path), "")?;
                    if let Some(pane) = &self.attachments {
                        pane.dock.show();
                    }
                }
            }
            InfoCommand::Save | InfoCommand::Open | InfoCommand::Delete => {
                let pane = self
                    .attachments
                    .as_mut()
                    .context("Attachments pane missing")?;
                let selected = pane.list.current_row();
                if selected < 0 {
                    return Ok(());
                }
                let name = pane
                    .names
                    .get(selected as usize)
                    .context("Attachment selection is out of date")?
                    .clone();
                if command == InfoCommand::Delete {
                    self.documents[index].doc.delete_attachment(&name)?;
                } else {
                    let file = self.documents[index]
                        .doc
                        .attachments()?
                        .into_iter()
                        .find(|f| f.name == name)
                        .context("Attachment missing")?;
                    let basename = file
                        .filename
                        .rsplit(['/', '\\'])
                        .next()
                        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                        .unwrap_or("attachment");
                    if command==InfoCommand::Save {
                        let path=QFileDialog::get_save_file_name_3a(self.window,&qs("Save Attachment"),&qs(basename)).to_std_string();
                        if !path.is_empty() { atomic_write(Path::new(&path),&self.documents[index].doc.attachment_bytes(&name)?)?; }
                    } else if QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
                        self.window,&qs("Open Attachment"),&qs(format!("Open '{name}' with its default application?\nOnly open attachments from sources you trust.")),
                        Answer::Yes|Answer::No,Answer::No)==Answer::Yes {
                        let directory=tempfile::Builder::new().prefix("axentra-att-").tempdir()?;
                        let path=directory.path().join(basename);
                        atomic_write(&path,&self.documents[index].doc.attachment_bytes(&name)?)?;
                        if !QDesktopServices::open_url(&QUrl::from_local_file(&qs(path.to_string_lossy()))) {
                            bail!("The desktop could not open this attachment. Use Save As to choose an application.")
                        }
                        pane.opened_files.push(directory);
                    }
                }
            }
        }
        self.refresh()
    }
}
