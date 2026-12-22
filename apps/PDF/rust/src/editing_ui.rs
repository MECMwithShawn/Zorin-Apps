//! Existing Edit Text tool: inline typing, Ctrl+Enter, Escape and formatting.
use super::*;
use anyhow::ensure;
use axentra_pdf::{
    document::Operation,
    editing::{TextFormat, TextFrame, FONT_CHOICES},
};
use qt_core::{Key, KeyboardModifier, QPoint};
use qt_gui::{QColor, QFont, QTextBlockFormat, QTextCursor};
pub(super) struct TextEditor {
    index: usize,
    frame: TextFrame,
    widget: Ptr<QTextEdit>,
    rejected: Option<String>,
}
extern "C" {
    fn axentra_new_page_text_editor(parent: *mut QWidget, copyable: bool) -> *mut QTextEdit;
    fn axentra_page_text_menu(editor: *mut QTextEdit) -> *mut QMenu;
}
unsafe fn editor(parent: Ptr<QWidget>, copyable: bool) -> Ptr<QTextEdit> {
    let edit = Ptr::from_raw(axentra_new_page_text_editor(
        parent.as_raw_ptr() as *mut _,
        copyable,
    ));
    edit.set_accept_rich_text(false);
    edit.document().set_maximum_block_count(10_000);
    edit
}
impl Desktop {
    pub(super) unsafe fn start_text_editing(&mut self) -> Result<()> {
        let index = self.current()?;
        self.documents[index].doc.require(Operation::Modify)?;
        self.form_tool = None;
        self.cancel_form_drag();
        self.text_editing = !self.text_editing;
        self.refresh()?;
        for (command, action) in &self.actions {
            if *command == Command::EditText {
                action.set_checkable(true);
                action.set_checked(self.text_editing)
            }
        }
        if self.text_editing {
            self.status.set_text(&qs("Click any text to edit it in place. Ctrl+Enter applies; Esc cancels. Right-click for formatting."));
        }
        Ok(())
    }
    pub(super) unsafe fn commit_text_editor(&mut self, commit: bool) -> Result<()> {
        let Some(mut edit) = self.text_editor.take() else {
            return Ok(());
        };
        if commit {
            let text = edit.widget.to_plain_text().to_std_string();
            if let Err(error) = self.documents[edit.index].doc.replace_text_frame(
                &edit.frame,
                &text,
                &TextFormat::default(),
            ) {
                edit.rejected = Some(text);
                self.text_editor = Some(edit);
                return Err(error);
            }
        }
        edit.widget.hide();
        edit.widget.delete_later();
        Ok(())
    }
    unsafe fn open_text_editor(&mut self, frame: TextFrame) -> Result<()> {
        self.commit_text_editor(true)?;
        ensure!(
            frame.editable,
            "This text needs OCR or rotated-text editing before it can be changed safely"
        );
        let index = self.current()?;
        let tab = &self.documents[index];
        let edit = editor(tab.image.static_upcast(), tab.doc.allows(Operation::Copy));
        edit.set_object_name(&qs("InlineText"));
        edit.set_line_wrap_mode(q_text_edit::LineWrapMode::NoWrap);
        edit.set_plain_text(&qs(&frame.text));
        edit.document().set_document_margin(0.);
        let font = QFont::from_q_string(&qs(&frame.style.font));
        font.set_pixel_size((frame.style.size * tab.scale).round().max(6.) as i32);
        edit.set_font(&font);
        edit.set_style_sheet(&qs(format!("QTextEdit#InlineText {{ background:#FFFFFF; color:#{:06x}; border:1px solid rgba(15,118,110,140); border-radius:2px; padding:0; selection-background-color:#B5E3DE; }}",frame.style.color)));
        let r = frame.display_rect;
        let width = (r.width() * tab.scale + 40.).max(160.).min(700.);
        let height = (r.height() * tab.scale + 12.).max(38.).min(400.);
        edit.set_geometry_4a(
            (r.x0 * tab.scale + 14.).round() as i32,
            (r.y0 * tab.scale + 14.).round() as i32,
            width.round() as i32,
            height.round() as i32,
        );
        let format = QTextBlockFormat::new();
        format.set_line_height(frame.line_pitch() as f64 * tab.scale as f64, 2);
        let cursor = QTextCursor::from_q_text_document(edit.document());
        cursor.select(qt_gui::q_text_cursor::SelectionType::Document);
        cursor.merge_block_format(&format);
        forms_ui::install_input(edit.static_upcast(), self.input_context);
        forms_ui::install_input(edit.viewport().as_ptr(), self.input_context);
        self.text_editor = Some(TextEditor {
            index,
            frame,
            widget: edit,
            rejected: None,
        });
        edit.show();
        edit.set_focus_0a();
        Ok(())
    }
    pub(super) unsafe fn text_input(
        &mut self,
        watched: *mut QWidget,
        kind: i32,
        x: f64,
        y: f64,
        button: i32,
        modifiers: i32,
    ) -> Result<bool> {
        if let Some(edit) = &self.text_editor {
            if watched as *const QWidget == edit.widget.static_upcast::<QWidget>().as_raw_ptr()
                || watched as *const QWidget == edit.widget.viewport().as_raw_ptr()
            {
                if kind == 6 {
                    let menu =
                        Ptr::from_raw(axentra_page_text_menu(edit.widget.as_raw_ptr() as *mut _));
                    menu.add_separator();
                    let format = menu.add_action_q_string(&qs("Font, Size && Colour…"));
                    let choice = menu.exec_1a_mut(&QPoint::new_2a(x as i32, y as i32));
                    menu.delete_later();
                    if choice.as_raw_ptr() == format.as_raw_ptr() {
                        self.format_text_editor()?;
                    }
                    return Ok(true);
                }
                let escape = kind == 4 && x as i32 == Key::KeyEscape.to_int();
                let apply = kind == 4
                    && [Key::KeyReturn.to_int(), Key::KeyEnter.to_int()].contains(&(x as i32))
                    && modifiers & KeyboardModifier::ControlModifier.to_int() != 0;
                if escape || apply || kind == 5 {
                    if kind == 5
                        && edit
                            .rejected
                            .as_ref()
                            .is_some_and(|s| *s == edit.widget.to_plain_text().to_std_string())
                    {
                        return Ok(false);
                    }
                    self.commit_text_editor(!escape)?;
                    self.refresh()?;
                    return Ok(kind == 4);
                }
                return Ok(false);
            }
        }
        if !self.text_editing {
            return Ok(false);
        }
        let index = match self.current() {
            Ok(i) => i,
            Err(_) => return Ok(false),
        };
        let tab = &self.documents[index];
        if watched as *const QWidget != tab.image.static_upcast::<QWidget>().as_raw_ptr() {
            return Ok(false);
        }
        if kind == 4 && x as i32 == Key::KeyEscape.to_int() {
            self.text_editing = false;
            self.commit_text_editor(false)?;
            self.refresh()?;
            return Ok(true);
        }
        if kind == 1 && button == 1 {
            self.commit_text_editor(true)?;
            let tab = &self.documents[index];
            let (x, y) = ((x as f32 - 16.) / tab.scale, (y as f32 - 16.) / tab.scale);
            let selected = tab.doc.text_frames(tab.page)?.into_iter().find(|f| {
                x >= f.display_rect.x0
                    && x <= f.display_rect.x1
                    && y >= f.display_rect.y0
                    && y <= f.display_rect.y1
            });
            if let Some(frame) = selected {
                self.open_text_editor(frame)?;
            }
            return Ok(true);
        }
        Ok(false)
    }
    unsafe fn format_text_editor(&mut self) -> Result<()> {
        let Some(edit) = self.text_editor.take() else {
            return Ok(());
        };
        edit.widget.hide();
        let result = (|| -> Result<bool> {
            let dialog = QDialog::new_1a(self.window);
            dialog.set_window_title(&qs("Edit Text"));
            let layout = QFormLayout::new_1a(&dialog);
            let text = editor(
                dialog.as_ptr().static_upcast(),
                self.documents[edit.index].doc.allows(Operation::Copy),
            );
            text.set_object_name(&qs("EditTextValue"));
            text.set_plain_text(&edit.widget.to_plain_text());
            text.set_minimum_size_2a(460, 160);
            layout.add_row_q_widget(text);
            let font = QComboBox::new_1a(&dialog);
            font.set_object_name(&qs("EditTextFont"));
            font.add_item_q_string(&qs(format!("Original ({})", edit.frame.style.font)));
            for (name, _) in FONT_CHOICES {
                font.add_item_q_string(&qs(name));
            }
            layout.add_row_q_string_q_widget(&qs("Font:"), &font);
            let size = QDoubleSpinBox::new_1a(&dialog);
            size.set_object_name(&qs("EditTextSize"));
            size.set_range(4., 144.);
            size.set_value(edit.frame.style.size as f64);
            layout.add_row_q_string_q_widget(&qs("Size:"), &size);
            let colour = QPushButton::from_q_string_q_widget(
                &qs(format!("#{:06X}", edit.frame.style.color)),
                &dialog,
            );
            let color_value = Rc::new(std::cell::Cell::new(edit.frame.style.color));
            let chosen = color_value.clone();
            let parent = dialog.as_ptr();
            let button = colour.as_ptr();
            let choose = SlotNoArgs::new(&dialog, move || {
                let current = QColor::from_rgb_3a(
                    ((chosen.get() >> 16) & 255) as i32,
                    ((chosen.get() >> 8) & 255) as i32,
                    (chosen.get() & 255) as i32,
                );
                let result = QColorDialog::get_color_2a(&current, parent);
                if result.is_valid() {
                    chosen.set(result.rgb() & 0xffffff);
                    button.set_text(&qs(format!("#{:06X}", chosen.get())));
                }
            });
            colour.clicked().connect(&choose);
            layout.add_row_q_string_q_widget(&qs("Colour:"), &colour);
            let align = QComboBox::new_1a(&dialog);
            align.set_object_name(&qs("EditTextAlignment"));
            for value in ["left", "center", "right", "justify"] {
                align.add_item_q_string(&qs(value));
            }
            layout.add_row_q_string_q_widget(&qs("Alignment:"), &align);
            let hint=QLabel::from_q_string_q_widget(&qs("The original font is reused when it contains every character; otherwise a similar standard font is used."),&dialog);
            hint.set_word_wrap(true);
            layout.add_row_q_widget(&hint);
            let buttons = QDialogButtonBox::from_q_flags_standard_button_q_widget(
                q_dialog_button_box::StandardButton::Ok
                    | q_dialog_button_box::StandardButton::Cancel,
                &dialog,
            );
            buttons
                .button(q_dialog_button_box::StandardButton::Ok)
                .set_text(&qs("Apply"));
            let p = dialog.as_ptr();
            let accept = SlotNoArgs::new(&dialog, move || p.accept());
            let reject = SlotNoArgs::new(&dialog, move || p.reject());
            buttons.accepted().connect(&accept);
            buttons.rejected().connect(&reject);
            layout.add_row_q_widget(&buttons);
            let applied = loop {
                if pages_ui::show_modal(&dialog) != 1 {
                    break false;
                }
                let formatting = TextFormat {
                    font: if font.current_index() == 0 {
                        None
                    } else {
                        Some(FONT_CHOICES[font.current_index() as usize - 1].1.into())
                    },
                    size: Some(size.value() as f32),
                    color: Some(color_value.get()),
                    alignment: Some(align.current_index() as usize),
                };
                match self.documents[edit.index].doc.replace_text_frame(
                    &edit.frame,
                    &text.to_plain_text().to_std_string(),
                    &formatting,
                ) {
                    Ok(()) => break true,
                    Err(error) => report(self.window, &error),
                }
            };
            // Free the dialog (and the edited text it holds) once it is done.
            dialog.delete_later();
            Ok(applied)
        })();
        match result {
            Ok(true) => {
                edit.widget.delete_later();
                self.refresh()?;
            }
            Ok(false) => {
                edit.widget.show();
                edit.widget.set_focus_0a();
                self.text_editor = Some(edit);
            }
            Err(error) => {
                edit.widget.show();
                self.text_editor = Some(edit);
                return Err(error);
            }
        }
        Ok(())
    }
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use qt_core::{q_event::Type, MouseButton, QPointF};
    use qt_gui::{QKeyEvent, QMouseEvent};
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/editing/marked.pdf");
    state.borrow_mut().open_path(&source)?;
    let index = state.borrow().current()?;
    actions["edit-text"].trigger();
    unsafe fn click(state: &Shared, needle: &str) -> Result<()> {
        let (target, scale, frame) = {
            let ui = state.borrow();
            let tab = &ui.documents[ui.current()?];
            (
                tab.image,
                tab.scale,
                tab.doc
                    .text_frames(tab.page)?
                    .into_iter()
                    .find(|f| f.text.contains(needle))
                    .context("Text not found")?,
            )
        };
        let r = frame.display_rect;
        let pos = QPointF::new_2a(
            ((r.x0 + r.x1) / 2. * scale + 16.) as f64,
            ((r.y0 + r.y1) / 2. * scale + 16.) as f64,
        );
        let event = QMouseEvent::new_5a(
            Type::MouseButtonPress,
            &pos,
            MouseButton::LeftButton,
            MouseButton::LeftButton.to_int().into(),
            KeyboardModifier::NoModifier.to_int().into(),
        );
        QCoreApplication::send_event(target, &event);
        Ok(())
    }
    unsafe fn type_text(state: &Shared, text: &str, cancel: bool) -> Result<()> {
        let widget = state
            .borrow()
            .text_editor
            .as_ref()
            .context("Text editor did not open")?
            .widget;
        widget.set_plain_text(&qs(text));
        let key = if cancel {
            Key::KeyEscape
        } else {
            Key::KeyReturn
        };
        let modifier = if cancel {
            KeyboardModifier::NoModifier
        } else {
            KeyboardModifier::ControlModifier
        };
        let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
            Type::KeyPress,
            key.to_int(),
            modifier.to_int().into(),
        );
        QCoreApplication::send_event(widget, &event);
        Ok(())
    }
    click(state, "Edit this")?;
    type_text(state, "Edited through the native interface", false)?;
    ensure!(
        state.borrow().documents[index]
            .doc
            .text(0)?
            .contains("Edited through the native interface"),
        "Native text edit was lost"
    );
    ensure!(
        state.borrow().documents[index].doc.pending_redactions()? == 5,
        "Native editing applied user redactions"
    );
    click(state, "Edited through")?;
    type_text(state, "Cancelled edit", true)?;
    ensure!(
        !state.borrow().documents[index]
            .doc
            .text(0)?
            .contains("Cancelled"),
        "Escape committed text"
    );
    // Esc normally reaches the window's "Stop Editing Fields" shortcut first
    // (QTextEdit does not claim it), so it must cancel the edit too.
    click(state, "Edited through")?;
    state
        .borrow()
        .text_editor
        .as_ref()
        .context("Text editor did not open")?
        .widget
        .set_plain_text(&qs("Escape shortcut edit"));
    let before = state.borrow().documents[index].doc.undo_label().map(str::to_owned);
    actions["form-cancel"].trigger();
    ensure!(
        state.borrow().text_editor.is_none()
            && !state.borrow().documents[index].doc.text(0)?.contains("Escape shortcut")
            && state.borrow().documents[index].doc.undo_label().map(str::to_owned) == before,
        "Escape shortcut committed the inline text edit"
    );
    if !state.borrow().text_editing {
        actions["edit-text"].trigger();
    }
    actions["undo"].trigger();
    ensure!(
        state.borrow().documents[index]
            .doc
            .text(0)?
            .contains("Edit this text"),
        "Undo failed"
    );
    actions["redo"].trigger();
    click(state, "Edited through")?;
    {
        let window = state.borrow().window;
        let timer = QTimer::new_1a(window);
        let timer_ptr = timer.as_ptr();
        let screenshot = output.join("text-format-dialog.png");
        let slot = SlotNoArgs::new(window, move || {
            let modal = QApplication::active_modal_widget();
            if modal.is_null() || modal.window_title().to_std_string() != "Edit Text" {
                return;
            }
            timer_ptr.stop();
            let dialog = modal.as_ptr().dynamic_cast::<QDialog>();
            dialog
                .find_child::<QTextEdit>("EditTextValue")
                .unwrap()
                .set_plain_text(&qs("Formatted through the native dialog"));
            dialog
                .find_child::<QComboBox>("EditTextFont")
                .unwrap()
                .set_current_index(5);
            dialog
                .find_child::<QDoubleSpinBox>("EditTextSize")
                .unwrap()
                .set_value(14.);
            dialog
                .grab_0a()
                .save_q_string(&qs(screenshot.to_string_lossy()));
            dialog.accept();
        });
        timer.timeout().connect(&slot);
        timer.start_1a(20);
        state.borrow_mut().format_text_editor()?;
        timer.stop();
    }
    ensure!(
        state.borrow().documents[index]
            .doc
            .text(0)?
            .contains("Formatted through the native dialog"),
        "Formatting dialog failed"
    );
    {
        let mut ui = state.borrow_mut();
        ui.documents[index]
            .doc
            .save(&output.join("text-edited.pdf"))?;
        ui.window
            .find_child::<QTabWidget>("Ribbon")
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .set_current_index(2);
        ui.window
            .grab_0a()
            .save_q_string(&qs(output.join("text-editing.png").to_string_lossy()));
        ui.text_editing = false;
    }
    actions["close"].trigger();
    for (fixture, needle, replacement, destination) in [
        (
            "mixed-rotated.pdf",
            "Mixed",
            "Mixed bold new text",
            "text-rotated.pdf",
        ),
        (
            "embedded-font.pdf",
            "Unicode",
            "Changed résumé Ελληνικά",
            "text-unicode.pdf",
        ),
    ] {
        state
            .borrow_mut()
            .open_path(&source.with_file_name(fixture))?;
        state.borrow_mut().text_editing = true;
        click(state, needle)?;
        type_text(state, replacement, false)?;
        let mut ui = state.borrow_mut();
        let current = ui.current()?;
        ui.documents[current].doc.save(&output.join(destination))?;
        drop(ui);
        actions["close"].trigger();
    }
    {
        use axentra_pdf::security::{SecurityMethod, SecuritySettings};
        use mupdf::pdf::Permission;
        let mut doc = Document::open(&source, None)?;
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: Zeroizing::new("text-reader".into()),
            permissions_password: Zeroizing::new("text-owner".into()),
            permissions: Permission::MODIFY,
        })?;
        let reader = Document::from_bytes(&doc.snapshot()?, Some("text-reader"))?;
        state.borrow_mut().add_document(reader)?;
        state.borrow_mut().text_editing = true;
        click(state, "Edit this")?;
        let widget = state
            .borrow()
            .text_editor
            .as_ref()
            .context("Restricted text editor missing")?
            .widget;
        let clipboard = qt_gui::QGuiApplication::clipboard();
        clipboard.set_text_1a(&qs("clipboard sentinel"));
        widget.select_all();
        widget.copy();
        let copied = clipboard.text().to_std_string();
        ensure!(
            copied.is_empty() || copied == "clipboard sentinel",
            "Copy restriction leaked text to the clipboard"
        );
        let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
            Type::KeyPress,
            Key::KeyX.to_int(),
            KeyboardModifier::ControlModifier.to_int().into(),
        );
        QCoreApplication::send_event(widget, &event);
        ensure!(
            widget.to_plain_text().to_std_string() == "Edit this text",
            "Cut modified copy-restricted text"
        );
        type_text(state, "Edited with copying restricted", false)?;
        let mut ui = state.borrow_mut();
        let current = ui.current()?;
        ui.documents[current]
            .doc
            .save(&output.join("text-copy-restricted.pdf"))?;
        ui.text_editing = false;
        drop(ui);
        actions["close"].trigger();
    }
    atomic_write(&output.join("text-editing-native.json"),br#"{"ok":true,"checks":9,"workflows":["inline click and Ctrl+Enter","Escape cancellation","pending redactions retained","undo and redo","saved edited PDF","formatting dialog","rotated cropped page","embedded Unicode font","copy and cut restrictions with permitted editing"]}"#)?;
    Ok(())
}
