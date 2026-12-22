use super::*;
use axentra_pdf::{
    document::Operation,
    security::{SecurityMethod, SecuritySettings},
};
use mupdf::pdf::Permission;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SecurityCommand {
    Password,
    Remove,
    Unlock,
}
pub(super) fn actions() -> Vec<(&'static str, SecurityCommand, &'static str, &'static str)> {
    use SecurityCommand::*;
    vec![
        ("password-security", Password, "Password Security", "lock"),
        ("remove-security", Remove, "Remove Security", "unlock"),
        ("unlock-document", Unlock, "Unlock", "unlock"),
    ]
}
pub(super) fn enabled(doc: &Document, command: SecurityCommand) -> bool {
    match command {
        SecurityCommand::Unlock => doc.encrypted() && !doc.allows(Operation::ChangeSecurity),
        SecurityCommand::Password => !doc.has_signature() && doc.allows(Operation::ChangeSecurity),
        SecurityCommand::Remove => {
            doc.encrypted() && !doc.has_signature() && doc.allows(Operation::ChangeSecurity)
        }
    }
}
unsafe fn dialog(window: Ptr<QMainWindow>) -> Option<SecuritySettings> {
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs("Password Security"));
    let form = QFormLayout::new_1a(&dialog);
    let require =
        QCheckBox::from_q_string_q_widget(&qs("Require a password to open the document"), &dialog);
    require.set_object_name(&qs("RequireOpenPassword"));
    form.add_row_q_widget(&require);
    let mut passwords = Vec::new();
    for (id, label) in [
        ("OpenPassword", "Open password:"),
        ("ConfirmPassword", "Confirm:"),
    ] {
        let edit = QLineEdit::from_q_widget(&dialog);
        edit.set_object_name(&qs(id));
        edit.set_echo_mode(EchoMode::Password);
        edit.set_enabled(false);
        form.add_row_q_string_q_widget(&qs(label), &edit);
        passwords.push(edit.as_ptr());
    }
    let open = passwords[0];
    let confirm = passwords[1];
    let toggle = qt_core::SlotOfBool::new(&dialog, move |checked| {
        open.set_enabled(checked);
        confirm.set_enabled(checked);
    });
    require.toggled().connect(&toggle);
    let restrict = QCheckBox::from_q_string_q_widget(&qs("Restrict editing and printing"), &dialog);
    restrict.set_object_name(&qs("RestrictPermissions"));
    form.add_row_q_widget(&restrict);
    let owner = QLineEdit::from_q_widget(&dialog);
    owner.set_object_name(&qs("OwnerPassword"));
    owner.set_echo_mode(EchoMode::Password);
    owner.set_enabled(false);
    form.add_row_q_string_q_widget(&qs("Permissions password:"), &owner);
    let mut boxes = Vec::new();
    for (id, label, bit) in [
        ("Print", "Printing", Permission::PRINT),
        ("PrintHQ", "High-quality printing", Permission::PRINT_HQ),
        ("Modify", "Changing the document", Permission::MODIFY),
        ("Copy", "Copying text and images", Permission::COPY),
        ("Annotate", "Commenting", Permission::ANNOTATE),
        ("Form", "Filling in forms", Permission::FORM),
        (
            "Accessibility",
            "Accessibility (screen readers)",
            Permission::ACCESSIBILITY,
        ),
        (
            "Assemble",
            "Inserting, deleting and rotating pages",
            Permission::ASSEMBLE,
        ),
    ] {
        let check = QCheckBox::from_q_string_q_widget(&qs(label), &dialog);
        check.set_object_name(&qs(format!("Permission{id}")));
        check.set_checked(
            bit.intersects(Permission::PRINT | Permission::PRINT_HQ | Permission::ACCESSIBILITY),
        );
        check.set_enabled(false);
        form.add_row_q_string_q_widget(&qs(""), &check);
        boxes.push((check.as_ptr(), bit.bits()));
    }
    let toggles = boxes.clone();
    let owner = owner.as_ptr();
    let toggle = qt_core::SlotOfBool::new(&dialog, move |checked| {
        owner.set_enabled(checked);
        for (check, _) in &toggles {
            check.set_enabled(checked);
        }
    });
    restrict.toggled().connect(&toggle);
    let method = QComboBox::new_1a(&dialog);
    method.set_object_name(&qs("SecurityMethod"));
    for label in [
        "AES 256-bit (recommended)",
        "AES 128-bit",
        "RC4 128-bit (legacy)",
    ] {
        method.add_item_q_string(&qs(label));
    }
    form.add_row_q_string_q_widget(&qs("Encryption:"), &method);
    let note = QLabel::from_q_string_q_widget(
        &qs("Security is applied when you save the document."),
        &dialog,
    );
    form.add_row_q_widget(&note);
    let error = QLabel::from_q_widget(&dialog);
    error.set_object_name(&qs("SecurityError"));
    pages_ui::mark_error(error.as_ptr());
    error.set_word_wrap(true);
    form.add_row_q_widget(&error);
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("SecurityButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    buttons
        .button(q_dialog_button_box::StandardButton::Ok)
        .set_text(&qs("Apply"));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let ptr = dialog.as_ptr();
    let require = require.as_ptr();
    let restrict = restrict.as_ptr();
    let method = method.as_ptr();
    let error = error.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || {
        let checked = (|| -> Result<SecuritySettings> {
            if !require.is_checked() && !restrict.is_checked() {
                bail!("Choose an open password and/or editing restrictions.")
            }
            let user = Zeroizing::new(if require.is_checked() {
                open.text().to_std_string()
            } else {
                String::new()
            });
            let confirmation = Zeroizing::new(confirm.text().to_std_string());
            if require.is_checked() {
                if user.is_empty() {
                    bail!("Enter an open password.")
                }
                if *user != *confirmation {
                    bail!("The open passwords do not match.")
                }
            }
            let owner = Zeroizing::new(if restrict.is_checked() {
                owner.text().to_std_string()
            } else {
                String::new()
            });
            if restrict.is_checked() && owner.is_empty() {
                bail!("Enter a permissions password.")
            }
            let settings = SecuritySettings {
                method: match method.current_index() {
                    1 => SecurityMethod::Aes128,
                    2 => SecurityMethod::Rc4_128,
                    _ => SecurityMethod::Aes256,
                },
                open_password: user,
                permissions_password: owner,
                permissions: if restrict.is_checked() {
                    Permission::from_bits_truncate(
                        boxes
                            .iter()
                            .filter(|(c, _)| c.is_checked())
                            .fold(0, |value, (_, bit)| value | bit),
                    )
                } else {
                    Permission::all()
                },
            };
            settings.validate()?;
            Ok(settings)
        })();
        match checked {
            Ok(settings) => {
                *output.borrow_mut() = Some(settings);
                ptr.accept();
            }
            Err(e) => error.set_text(&qs(e.to_string())),
        }
    });
    let no = SlotNoArgs::new(&dialog, move || ptr.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    form.add_row_q_widget(&buttons);
    pages_ui::run_modal(&dialog);
    for edit in [open, confirm, owner] {
        edit.clear();
    }
    let settings = result.borrow_mut().take();
    settings
}
impl Desktop {
    pub(super) unsafe fn dispatch_security(&mut self, command: SecurityCommand) -> Result<()> {
        let index = self.current()?;
        if !enabled(&self.documents[index].doc, command) {
            bail!("This security action is unavailable for the current document.")
        }
        match command {
            SecurityCommand::Password => {
                if let Some(settings) = dialog(self.window) {
                    self.documents[index].doc.set_security(&settings)?;
                }
            }
            SecurityCommand::Remove => self.documents[index].doc.remove_security()?,
            SecurityCommand::Unlock => {
                if let Some(password) = input(
                    self.window,
                    "Unlock Document",
                    "Permissions password:",
                    "",
                    true,
                ) {
                    let password = Zeroizing::new(password);
                    self.documents[index].doc.unlock_owner(&password)?;
                }
            }
        }
        self.refresh()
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
    state.borrow_mut().documents[index].doc.add_text(
        0,
        50.,
        90.,
        14.,
        "Native security fixture",
    )?;
    let timer = QTimer::new_1a(window);
    let ptr = timer.as_ptr();
    let verified = Rc::new(Cell::new(false));
    let seen = verified.clone();
    let screenshot = output.join("password-security.png");
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        if let (
            Ok(require),
            Ok(restrict),
            Ok(open),
            Ok(confirm),
            Ok(owner),
            Ok(buttons),
            Ok(error),
        ) = (
            modal.find_child::<QCheckBox>("RequireOpenPassword"),
            modal.find_child::<QCheckBox>("RestrictPermissions"),
            modal.find_child::<QLineEdit>("OpenPassword"),
            modal.find_child::<QLineEdit>("ConfirmPassword"),
            modal.find_child::<QLineEdit>("OwnerPassword"),
            modal.find_child::<QDialogButtonBox>("SecurityButtons"),
            modal.find_child::<QLabel>("SecurityError"),
        ) {
            require.set_checked(true);
            restrict.set_checked(true);
            open.set_text(&qs("native-reader"));
            confirm.set_text(&qs("mismatch"));
            owner.set_text(&qs("native-owner"));
            let apply = buttons.button(q_dialog_button_box::StandardButton::Ok);
            apply.click();
            if modal.is_visible()
                && error.text().to_std_string().contains("do not match")
                && owner.is_enabled()
                && open.echo_mode() == EchoMode::Password
            {
                seen.set(true);
            }
            confirm.set_text(&qs("native-reader"));
            modal
                .grab_0a()
                .save_q_string(&qs(screenshot.to_string_lossy()));
            ptr.stop();
            apply.click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(25);
    actions["password-security"].trigger();
    timer.stop();
    ensure!(
        verified.get(),
        "Password dialog validation or controls failed"
    );
    ensure!(
        state.borrow().documents[index].doc.encrypted(),
        "Security was not applied"
    );
    let protected = output.join("security-protected.pdf");
    drive(
        window,
        actions["save-as"],
        vec![Step {
            title: "Save PDF",
            file: Some(protected.clone()),
            ..Step::default()
        }],
    )?;
    let bytes = std::fs::read(&protected)?;
    let reader = Document::from_bytes(&bytes, Some("native-reader"))?;
    ensure!(
        !reader.allows(Operation::Modify) && reader.allows(Operation::Print),
        "Permissions lost"
    );
    state.borrow_mut().add_document(reader)?;
    ensure!(
        actions["unlock-document"].is_enabled() && !actions["remove-security"].is_enabled(),
        "Restricted action states wrong"
    );
    drive(
        window,
        actions["unlock-document"],
        vec![Step {
            title: "Unlock Document",
            input: Some("native-owner"),
            ..Step::default()
        }],
    )?;
    ensure!(
        actions["remove-security"].is_enabled(),
        "Owner unlock failed"
    );
    actions["remove-security"].trigger();
    let current = state.borrow().current()?;
    ensure!(
        !state.borrow().documents[current].doc.encrypted(),
        "Remove failed"
    );
    actions["undo"].trigger();
    ensure!(
        state.borrow().documents[current].doc.encrypted(),
        "Undo did not restore encryption"
    );
    actions["redo"].trigger();
    let unprotected = output.join("security-removed.pdf");
    drive(
        window,
        actions["save-as"],
        vec![Step {
            title: "Save PDF",
            file: Some(unprotected.clone()),
            ..Step::default()
        }],
    )?;
    ensure!(
        !Document::open(&unprotected, None)?.encrypted(),
        "Unprotected save failed"
    );
    ensure!(
        std::fs::read(&protected)? == bytes,
        "Original encrypted file changed"
    );
    atomic_write(
        &output.join("security-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok": true, "checks": ["original password dialog and masked fields", "mismatch validation",
            "encrypted Save As and restricted reopen", "owner Unlock and action permissions",
            "Remove Security with undo/redo", "unencrypted Save As preserves encrypted original"]
        }))?,
    )?;
    Ok(())
}
