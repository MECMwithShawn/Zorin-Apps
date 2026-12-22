//! Original Forms ribbon, field properties and in-place editors backed by Rust.
use super::*;
use axentra_pdf::{
    document::Operation,
    forms::{parse_form_data, FieldChanges, FieldInfo, FieldKind, NewField},
};
use mupdf::Rect;
use qt_core::{Key, KeyboardModifier, QPoint, WidgetAttribute};
use serde_json::Value;
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FormCommand {
    Create(FieldKind),
    Edit,
    Highlight,
    Reset,
    Required,
    Import,
    Export,
    Flatten,
    Cancel,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum FormTool {
    Create(FieldKind),
    Edit,
}
pub(super) struct InlineEditor {
    index: usize,
    page: usize,
    xref: i32,
    widget: Ptr<QWidget>,
    multiline: bool,
}
extern "C" {
    fn axentra_install_input_bridge(
        widget: *mut QWidget,
        data: *mut c_void,
        callback: extern "C" fn(*mut c_void, *mut QWidget, i32, f64, f64, i32, i32) -> bool,
    );
}
pub(super) unsafe fn install_input(widget: Ptr<QWidget>, data: *mut c_void) {
    axentra_install_input_bridge(widget.as_raw_ptr() as *mut QWidget, data, input_event);
}
pub(super) fn actions() -> Vec<(&'static str, FormCommand, &'static str, &'static str)> {
    use FieldKind::*;
    use FormCommand::*;
    vec![
        ("form-highlight", Highlight, "Highlight Fields", "fields"),
        ("form-reset", Reset, "Reset Form", "reset"),
        ("form-required", Required, "Check Required", "check"),
        ("field-text", Create(Text), "Text Field", "form-text"),
        (
            "field-checkbox",
            Create(Checkbox),
            "Check Box",
            "form-check",
        ),
        ("field-radio", Create(Radio), "Radio Button", "form-radio"),
        ("field-combo", Create(Combo), "Combo Box", "form-combo"),
        ("field-list", Create(List), "List Box", "form-list"),
        ("field-button", Create(Button), "Button", "form-button"),
        (
            "field-signature",
            Create(Signature),
            "Signature Field",
            "form-signature",
        ),
        ("form-edit", Edit, "Edit Fields", "fields"),
        ("form-import", Import, "Import Data", "import"),
        ("form-export", Export, "Export Data", "export"),
        ("form-flatten", Flatten, "Flatten Form", "flatten"),
        ("form-cancel", Cancel, "Stop Editing Fields", "cursor"),
    ]
}
pub(super) fn enabled(doc: &Document, command: FormCommand) -> bool {
    use FormCommand::*;
    match command {
        Create(_) | Edit => !doc.has_signature() && doc.allows(Operation::EditForms),
        Reset | Import => !doc.has_signature() && doc.allows(Operation::FillForms),
        Flatten => !doc.has_signature() && doc.allows(Operation::Modify),
        Export => doc.allows(Operation::Copy),
        _ => true,
    }
}
fn dimensions(kind: FieldKind) -> (f32, f32) {
    match kind {
        FieldKind::Checkbox | FieldKind::Radio => (14., 14.),
        FieldKind::List => (160., 60.),
        FieldKind::Combo => (160., 22.),
        FieldKind::Signature => (200., 50.),
        FieldKind::Button => (90., 24.),
        FieldKind::Text => (180., 22.),
    }
}
fn inside(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.x0 && x <= rect.x1 && y >= rect.y0 && y <= rect.y1
}

impl Desktop {
    pub(super) unsafe fn cancel_form_drag(&mut self) {
        self.form_drag = None;
        if let Some(band) = self.form_band.take() {
            band.hide();
            band.delete_later();
        }
    }
    pub(super) unsafe fn refresh_form_actions(&self) {
        for (command, action) in &self.actions {
            let Command::Form(command) = command else {
                continue;
            };
            let checked = match command {
                FormCommand::Create(kind) => self.form_tool == Some(FormTool::Create(*kind)),
                FormCommand::Edit => self.form_tool == Some(FormTool::Edit),
                FormCommand::Highlight => self
                    .current()
                    .ok()
                    .is_some_and(|i| self.documents[i].highlight_fields),
                _ => continue,
            };
            action.set_checkable(true);
            action.set_checked(checked);
        }
    }
    pub(super) unsafe fn commit_form_editor(&mut self, commit: bool) -> Result<()> {
        let Some(editor) = self.form_editor.take() else {
            return Ok(());
        };
        if commit {
            let value = if editor.multiline {
                editor
                    .widget
                    .dynamic_cast::<QPlainTextEdit>()
                    .to_plain_text()
                    .to_std_string()
            } else {
                editor
                    .widget
                    .dynamic_cast::<QLineEdit>()
                    .text()
                    .to_std_string()
            };
            let result = (|| -> Result<()> {
                let doc = &mut self
                    .documents
                    .get_mut(editor.index)
                    .context("Document no longer exists")?
                    .doc;
                let current = doc
                    .fields()?
                    .into_iter()
                    .find(|f| f.page == editor.page && f.xref == editor.xref)
                    .context("Form field no longer exists")?
                    .value;
                if current.as_str().unwrap_or_default() != value {
                    doc.set_field_value(editor.page, editor.xref, Value::String(value))?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                self.form_editor = Some(editor);
                return Err(error);
            }
        }
        editor.widget.hide();
        editor.widget.delete_later();
        Ok(())
    }
    pub(super) unsafe fn refresh_form_highlights(&mut self) -> Result<()> {
        let Ok(index) = self.current() else {
            return Ok(());
        };
        let tab = &mut self.documents[index];
        for widget in tab.field_highlights.drain(..) {
            widget.hide();
            widget.delete_later();
        }
        if !tab.highlight_fields && !matches!(self.form_tool, Some(FormTool::Edit)) {
            return Ok(());
        }
        for field in tab.doc.fields()?.into_iter().filter(|f| f.page == tab.page) {
            let highlight = QFrame::new_1a(tab.image);
            highlight.set_attribute_2a(WidgetAttribute::WATransparentForMouseEvents, true);
            highlight.set_style_sheet(&qs(if field.required {
                "QFrame { border: 1px solid #bd6421; background: rgba(33,107,217,24); }"
            } else { "QFrame { border: 1px solid rgba(33,107,217,100); background: rgba(33,107,217,20); }" }));
            position(highlight.as_ptr().static_upcast(), field.rect, tab.scale);
            highlight.show();
            tab.field_highlights
                .push(highlight.as_ptr().static_upcast());
        }
        Ok(())
    }
    pub(super) unsafe fn dispatch_form(&mut self, command: FormCommand) -> Result<()> {
        let index = self.current()?;
        ensure_enabled(&self.documents[index].doc, command)?;
        self.cancel_form_drag();
        use FormCommand::*;
        match command {
            Create(kind) => {
                self.form_tool = Some(FormTool::Create(kind));
                self.refresh_form_actions();
                self.status.set_text(&qs("Drag on the page to draw a field. Shift starts a new radio group. Esc returns to filling."));
                return Ok(());
            }
            Edit => {
                self.form_tool = Some(FormTool::Edit);
                self.refresh_form_actions();
                self.refresh_form_highlights()?;
                self.status.set_text(&qs("Click a form field to edit its properties. Esc returns to filling."));
                return Ok(());
            }
            Cancel => {
                self.form_tool = None;
            }
            Highlight => {
                self.documents[index].highlight_fields = !self.documents[index].highlight_fields;
                self.form_tool = None;
            }
            Reset => {
                if confirm(self.window, "Reset Form", "Clear every editable form field?") {
                    self.documents[index].doc.reset_form()?;
                }
            }
            Required => {
                let missing = self.documents[index].doc.required_fields()?;
                let text = if missing.is_empty() { "All required fields are filled in.".into() }
                    else { format!("These required fields are empty:\n\n• {}", missing.join("\n• ")) };
                QMessageBox::information_q_widget2_q_string(self.window, &qs("Required Fields"), &qs(text));
            }
            Flatten => {
                if confirm(self.window, "Flatten Form", "Replace all form fields with their current appearance?\nThe form can no longer be filled in. You can still Undo.") {
                    self.documents[index].doc.flatten_forms()?;
                }
            }
            Import => {
                let path = QFileDialog::get_open_file_name_4a(self.window, &qs("Import Form Data"), &qs(""),
                    &qs("Form data (*.json *.xfdf *.fdf *.xml)")).to_std_string();
                if !path.is_empty() {
                    use std::io::Read;
                    let mut input = String::new();
                    axentra_pdf::document::open_regular_file(Path::new(&path))?.take(16 * 1024 * 1024 + 1).read_to_string(&mut input)?;
                    let (filled, skipped) = self.documents[index]
                        .doc
                        .import_form_values_counted(parse_form_data(&input)?)?;
                    self.refresh()?;
                    self.status.set_text(&qs(if skipped == 0 {
                        format!("Imported {filled} field values")
                    } else {
                        format!("Imported {filled} field values; {skipped} read-only fields were left unchanged")
                    }));
                    return Ok(());
                }
            }
            Export => {
                let path = QFileDialog::get_save_file_name_4a(self.window, &qs("Export Form Data"), &qs("form.json"),
                    &qs("JSON (*.json);;XFDF (*.xfdf)")).to_std_string();
                if !path.is_empty() {
                    let doc = &self.documents[index].doc;
                    let content = if path.to_lowercase().ends_with(".xfdf") { doc.form_xfdf()? } else { doc.form_json()? };
                    atomic_write(Path::new(&path), content.as_bytes())?;
                }
            }
        }
        self.refresh()
    }
    unsafe fn activate_field(&mut self, field: FieldInfo) -> Result<()> {
        let index = self.current()?;
        if matches!(self.form_tool, Some(FormTool::Edit)) {
            return self.edit_field_properties(field);
        }
        if field.readonly {
            return Ok(());
        }
        let tab = &mut self.documents[index];
        tab.doc.require(Operation::FillForms)?;
        match field.kind {
            FieldKind::Checkbox => {
                tab.doc.set_field_value(field.page, field.xref, Value::Bool(
                    field.value.as_str().is_none_or(|v| v.is_empty() || v == "Off")))?;
                self.refresh()?;
            }
            FieldKind::Radio => {
                tab.doc.set_field_value(field.page, field.xref, Value::Bool(true))?;
                self.refresh()?;
            }
            FieldKind::Combo | FieldKind::List => {
                let menu = QMenu::from_q_widget(tab.image);
                let mut choices = vec![];
                for choice in &field.choices {
                    let action = menu.add_action_q_string(&qs(choice));
                    action.set_checkable(true);
                    action.set_checked(field.value == *choice || field.value.as_array().is_some_and(|v| v.contains(&Value::String(choice.clone()))));
                    choices.push((action, choice.clone()));
                }
                let point = tab.image.map_to_global(&QPoint::new_2a(
                    (field.rect.x0 * tab.scale + 16.) as i32, (field.rect.y1 * tab.scale + 16.) as i32));
                let selected = menu.exec_1a_mut(&point);
                menu.delete_later();
                if let Some((_, value)) = choices.into_iter().find(|(a, _)| a.as_raw_ptr() == selected.as_raw_ptr()) {
                    tab.doc.set_field_value(field.page, field.xref, Value::String(value))?;
                    self.refresh()?;
                }
            }
            FieldKind::Text => {
                let editor: Ptr<QWidget> = if field.multiline {
                    let input = QPlainTextEdit::from_q_widget(tab.image);
                    input.set_plain_text(&qs(field.value.as_str().unwrap_or_default()));
                    input.as_ptr().static_upcast()
                } else {
                    let input = QLineEdit::from_q_widget(tab.image);
                    input.set_text(&qs(field.value.as_str().unwrap_or_default()));
                    input.select_all();
                    input.as_ptr().static_upcast()
                };
                editor.set_object_name(&qs("FormInlineEditor"));
                editor.set_style_sheet(&qs("border: 2px solid #1E6FB8; background: #F0F7FF; color: #101820;"));
                let font = qt_gui::QFont::from_q_string(&qs("Helvetica"));
                let fontsize = if field.fontsize == 0. {
                    (field.rect.height() * 0.6).min(14.)
                } else { field.fontsize };
                font.set_point_size_f((fontsize * tab.scale).max(8.) as f64);
                editor.set_font(&font);
                position(editor, field.rect, tab.scale);
                install_input(editor, self.input_context);
                self.form_editor = Some(InlineEditor { index, page: field.page, xref: field.xref,
                    widget: editor, multiline: field.multiline });
                editor.show(); editor.set_focus_0a();
            }
            FieldKind::Signature => bail!("Signing is not available yet. This field has not been signed."),
            FieldKind::Button => {} // Do not execute embedded PDF JavaScript.
        }
        Ok(())
    }
    unsafe fn edit_field_properties(&mut self, field: FieldInfo) -> Result<()> {
        let index = self.current()?;
        if let Some(change) = properties(self.window, &field) {
            match change {
                Some(changes) => self.documents[index]
                    .doc
                    .update_field(field.page, field.xref, changes)?,
                None => self.documents[index]
                    .doc
                    .delete_field(field.page, field.xref)?,
            }
            self.refresh()?;
        }
        Ok(())
    }
    unsafe fn form_input(
        &mut self,
        watched: *mut QWidget,
        kind: i32,
        x: f64,
        y: f64,
        button: i32,
        modifiers: i32,
    ) -> Result<bool> {
        if self.link_tool.is_some() && self.link_input(watched, kind, x, y, button)? {return Ok(true);}
        if self.image_input(watched, kind, x, y, button)? { return Ok(true); }
        if self.text_input(watched, kind, x, y, button, modifiers)? { return Ok(true); }
        if let Some(editor) = &self.form_editor {
            if watched as *const QWidget == editor.widget.as_raw_ptr() {
                let advance = kind == 4 && x as i32 == Key::KeyTab.to_int();
                let cancel = kind == 4 && x as i32 == Key::KeyEscape.to_int();
                let enter = kind == 4
                    && [Key::KeyReturn.to_int(), Key::KeyEnter.to_int()].contains(&(x as i32))
                    && (!editor.multiline
                        || modifiers & KeyboardModifier::ControlModifier.to_int() != 0);
                if kind == 5 || cancel || enter || advance {
                    let (index, page, xref) = (editor.index, editor.page, editor.xref);
                    self.commit_form_editor(!cancel)?;
                    self.refresh()?;
                    if advance {
                        let fields = self.documents[index].doc.fields()?;
                        if let Some(current) =
                            fields.iter().position(|f| f.page == page && f.xref == xref)
                        {
                            if let Some(next) = fields
                                .into_iter()
                                .skip(current + 1)
                                .find(|f| f.kind == FieldKind::Text && !f.readonly)
                            {
                                self.documents[index].page = next.page;
                                self.refresh()?;
                                self.activate_field(next)?;
                            }
                        }
                    }
                    return Ok(kind == 4);
                }
                return Ok(false);
            }
        }
        let index = match self.current() {
            Ok(index) => index,
            Err(_) => return Ok(false),
        };
        let tab = &self.documents[index];
        if watched as *const QWidget != tab.image.static_upcast::<QWidget>().as_raw_ptr() {
            return Ok(false);
        }
        let (x, y) = ((x as f32 - 16.) / tab.scale, (y as f32 - 16.) / tab.scale);
        if kind == 1 && button == 1 {
            self.commit_form_editor(true)?;
            if matches!(self.form_tool, Some(FormTool::Create(_))) {
                if x < 0. || y < 0. {
                    return Ok(false);
                }
                self.form_drag = Some((x, y));
                let band = QRubberBand::new_2a(
                    q_rubber_band::Shape::Rectangle,
                    self.documents[index].image,
                );
                self.form_band = Some(band.as_ptr());
                band.show();
                return Ok(true);
            }
            if let Some(field) = self.documents[index]
                .doc
                .fields()?
                .into_iter()
                .find(|f| f.page == self.documents[index].page && inside(f.rect, x, y))
            {
                self.activate_field(field)?;
                return Ok(true);
            }
        }
        if let (Some((start_x, start_y)), Some(FormTool::Create(field_kind))) =
            (self.form_drag, self.form_tool)
        {
            let rect = Rect::new(
                start_x.min(x),
                start_y.min(y),
                start_x.max(x),
                start_y.max(y),
            );
            if kind == 2 && button & 1 != 0 {
                if let Some(band) = self.form_band {
                    position(band.static_upcast(), rect, self.documents[index].scale);
                }
                return Ok(true);
            }
            if kind == 3 && button == 1 {
                self.form_drag = None;
                if let Some(band) = self.form_band.take() {
                    band.hide();
                    band.delete_later();
                }
                let mut settings = NewField::new(field_kind);
                let tab = &mut self.documents[index];
                if field_kind == FieldKind::Radio
                    && modifiers & KeyboardModifier::ShiftModifier.to_int() == 0
                {
                    if let Some(last) = &tab.last_radio {
                        if tab.doc.fields()?.iter().any(|f| &f.name == last) {
                            settings.name = Some(last.clone());
                        }
                    }
                }
                if matches!(field_kind, FieldKind::Combo | FieldKind::List) {
                    settings.choices =
                        vec!["Option 1".into(), "Option 2".into(), "Option 3".into()];
                }
                let rect = if rect.width() < 5. && rect.height() < 5. {
                    let (width, height) = dimensions(field_kind);
                    Rect::new(start_x, start_y, start_x + width, start_y + height)
                } else {
                    rect
                };
                let xref = tab.doc.create_field(tab.page, rect, settings)?;
                let field = tab
                    .doc
                    .fields()?
                    .into_iter()
                    .find(|f| f.xref == xref)
                    .context("Created field missing")?;
                if field_kind == FieldKind::Radio {
                    tab.last_radio = Some(field.name.clone());
                }
                tab.highlight_fields = true;
                self.refresh()?;
                if matches!(field_kind, FieldKind::Combo | FieldKind::List) {
                    self.edit_field_properties(field)?;
                }
                return Ok(true);
            }
        }
        if self.form_tool.is_none() && !self.text_editing && self.image_tool.is_none() {
            return self.link_input(watched, kind, (x*self.documents[index].scale+16.) as f64, (y*self.documents[index].scale+16.) as f64, button);
        }
        Ok(false)
    }
}

fn ensure_enabled(doc: &Document, command: FormCommand) -> Result<()> {
    if !enabled(doc, command) {
        bail!("This document does not permit that form operation")
    }
    Ok(())
}
unsafe fn position(widget: Ptr<QWidget>, rect: Rect, scale: f32) {
    widget.set_geometry_4a(
        (rect.x0 * scale + 16.).round() as i32,
        (rect.y0 * scale + 16.).round() as i32,
        (rect.width() * scale).round().max(1.) as i32,
        (rect.height() * scale).round().max(1.) as i32,
    );
}
unsafe fn confirm(window: Ptr<QMainWindow>, title: &str, message: &str) -> bool {
    QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
        window,
        &qs(title),
        &qs(message),
        Answer::Yes | Answer::Cancel,
        Answer::Cancel,
    ) == Answer::Yes
}
extern "C" fn input_event(
    data: *mut c_void,
    widget: *mut QWidget,
    kind: i32,
    x: f64,
    y: f64,
    button: i32,
    modifiers: i32,
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if data.is_null() {
            return false;
        }
        let state = &*(data as *const Shared);
        let Ok(mut ui) = state.try_borrow_mut() else {
            return false;
        };
        match ui.form_input(widget, kind, x, y, button, modifiers) {
            Ok(handled) => handled,
            Err(error) => {
                report(ui.window, &error);
                true
            }
        }
    }))
    .unwrap_or(true)
}

unsafe fn properties(window: Ptr<QMainWindow>, info: &FieldInfo) -> Option<Option<FieldChanges>> {
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs(format!("{} Properties", info.name)));
    let layout = QFormLayout::new_1a(&dialog);
    let name = QLineEdit::from_q_widget(&dialog);
    name.set_text(&qs(&info.name));
    name.set_object_name(&qs("FieldName"));
    let tooltip = QLineEdit::from_q_widget(&dialog);
    tooltip.set_text(&qs(&info.tooltip));
    let required = QCheckBox::from_q_string_q_widget(&qs("Required"), &dialog);
    required.set_checked(info.required);
    required.set_object_name(&qs("FieldRequired"));
    let readonly = QCheckBox::from_q_string_q_widget(&qs("Read only"), &dialog);
    readonly.set_checked(info.readonly);
    let multiline = QCheckBox::from_q_string_q_widget(&qs("Multi-line"), &dialog);
    multiline.set_checked(info.multiline);
    let fontsize = QDoubleSpinBox::new_1a(&dialog);
    fontsize.set_range(0., 72.);
    fontsize.set_value(info.fontsize as f64);
    fontsize.set_special_value_text(&qs("Auto"));
    let choices = QPlainTextEdit::from_q_widget(&dialog);
    choices.set_plain_text(&qs(info.choices.join("\n")));
    choices.set_maximum_height(110);
    layout.add_row_q_string_q_widget(&qs("Name:"), &name);
    layout.add_row_q_string_q_widget(&qs("Tooltip:"), &tooltip);
    layout.add_row_q_widget(&required);
    layout.add_row_q_widget(&readonly);
    if info.kind == FieldKind::Text {
        layout.add_row_q_widget(&multiline);
    } else {
        multiline.hide();
    }
    if matches!(
        info.kind,
        FieldKind::Text | FieldKind::Combo | FieldKind::List
    ) {
        layout.add_row_q_string_q_widget(&qs("Font size:"), &fontsize);
    } else {
        fontsize.hide();
    }
    if matches!(info.kind, FieldKind::Combo | FieldKind::List) {
        layout.add_row_q_string_q_widget(&qs("Choices (one per line):"), &choices);
    } else {
        choices.hide();
    }
    let buttons = QDialogButtonBox::from_q_widget(&dialog);
    buttons.set_object_name(&qs("FieldDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    let delete = buttons.add_button_q_string_button_role(
        &qs("Delete Field"),
        q_dialog_button_box::ButtonRole::DestructiveRole,
    );
    let deleted = Rc::new(Cell::new(false));
    let ptr = dialog.as_ptr();
    let yes = SlotNoArgs::new(&dialog, move || ptr.accept());
    let no = SlotNoArgs::new(&dialog, move || ptr.reject());
    let deleted_clone = deleted.clone();
    let remove = SlotNoArgs::new(&dialog, move || {
        deleted_clone.set(true);
        ptr.accept();
    });
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    delete.clicked().connect(&remove);
    layout.add_row_q_widget(&buttons);
    if pages_ui::run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
        return None;
    }
    if deleted.get() {
        return Some(None);
    }
    Some(Some(FieldChanges {
        name: Some(name.text().to_std_string()),
        tooltip: Some(tooltip.text().to_std_string()),
        required: Some(required.is_checked()),
        readonly: Some(readonly.is_checked()),
        multiline: (info.kind == FieldKind::Text).then(|| multiline.is_checked()),
        fontsize: matches!(
            info.kind,
            FieldKind::Text | FieldKind::Combo | FieldKind::List
        )
        .then(|| fontsize.value() as f32),
        choices: matches!(info.kind, FieldKind::Combo | FieldKind::List).then(|| {
            choices
                .to_plain_text()
                .to_std_string()
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        }),
        rect: None,
    }))
}

/// Runs only from the explicit --smoke-test entry point. Delivers Qt input
/// events through the actual native event filter, then reopens the saved PDF.
pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use anyhow::ensure;
    use qt_core::{q_event::Type, MouseButton, QPointF};
    use qt_gui::{QKeyEvent, QMouseEvent};
    unsafe fn mouse(state: &Shared, event: Type, x: f64, y: f64) {
        let (target, scale) = {
            let ui = state.borrow();
            let index = ui.current().unwrap();
            (ui.documents[index].image, ui.documents[index].scale as f64)
        };
        let pos = QPointF::new_2a(x * scale + 16., y * scale + 16.);
        let mouse = QMouseEvent::new_5a(
            event,
            &pos,
            MouseButton::LeftButton,
            MouseButton::LeftButton.to_int().into(),
            KeyboardModifier::NoModifier.to_int().into(),
        );
        QCoreApplication::send_event(target, &mouse);
    }
    unsafe fn click(state: &Shared, x: f64, y: f64) {
        mouse(state, Type::MouseButtonPress, x, y);
        mouse(state, Type::MouseButtonRelease, x, y);
    }
    unsafe fn type_value(state: &Shared, text: &str, key: Key) -> Result<()> {
        let widget = state
            .borrow()
            .form_editor
            .as_ref()
            .context("Inline editor did not open")?
            .widget;
        widget.dynamic_cast::<QLineEdit>().set_text(&qs(text));
        let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
            Type::KeyPress,
            key.to_int(),
            KeyboardModifier::NoModifier.to_int().into(),
        );
        QCoreApplication::send_event(widget, &event);
        Ok(())
    }
    actions["new"].trigger();
    let index = state.borrow().current()?;
    let window = state.borrow().window;
    window
        .find_child::<QTabWidget>("Ribbon")
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .set_current_index(5);
    for (action, x, y, width, height) in [
        ("field-text", 72., 100., 228., 25.),
        ("field-text", 72., 150., 228., 25.),
        ("field-checkbox", 72., 210., 18., 18.),
        ("field-radio", 72., 260., 18., 18.),
        ("field-radio", 120., 260., 18., 18.),
    ] {
        actions[action].trigger();
        mouse(state, Type::MouseButtonPress, x, y);
        mouse(state, Type::MouseMove, x + width, y + height);
        mouse(state, Type::MouseButtonRelease, x + width, y + height);
    }
    ensure!(
        state.borrow().documents[index].doc.fields()?.len() == 5,
        "Drawing fields failed"
    );
    actions["form-cancel"].trigger();
    click(state, 100., 110.);
    type_value(state, "Alice", Key::KeyReturn)?;
    ensure!(
        state.borrow().documents[index].doc.export_form_values()?["Text1"] == "Alice",
        "Enter did not commit form text"
    );
    click(state, 100., 110.);
    type_value(state, "Discard this edit", Key::KeyEscape)?;
    ensure!(
        state.borrow().documents[index].doc.export_form_values()?["Text1"] == "Alice",
        "Escape changed form text"
    );
    click(state, 100., 110.);
    type_value(state, "Alice updated", Key::KeyTab)?;
    type_value(state, "Second field", Key::KeyReturn)?;
    click(state, 80., 219.);
    click(state, 80., 268.);
    click(state, 128., 268.);
    let fields = state.borrow().documents[index].doc.fields()?;
    ensure!(
        fields[3].value == "Off" && fields[4].value == fields[4].on_state,
        "Radio click did not clear its sibling"
    );
    ensure!(
        state.borrow().documents[index].doc.export_form_values()?["Check Box1"] == true,
        "Checkbox click failed"
    );
    // Exercise the same properties dialog as an ordinary Edit Fields click.
    actions["form-edit"].trigger();
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let answered = Rc::new(Cell::new(false));
    let answered_clone = answered.clone();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        if let (Ok(name), Ok(required), Ok(buttons)) = (
            modal.find_child::<QLineEdit>("FieldName"),
            modal.find_child::<QCheckBox>("FieldRequired"),
            modal.find_child::<QDialogButtonBox>("FieldDialogButtons"),
        ) {
            name.set_text(&qs("FullName"));
            required.set_checked(true);
            answered_clone.set(true);
            timer_ptr.stop();
            buttons
                .button(q_dialog_button_box::StandardButton::Ok)
                .click();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(30);
    click(state, 100., 110.);
    timer.stop();
    ensure!(answered.get(), "Properties dialog did not open");
    actions["form-cancel"].trigger();
    let values = state.borrow().documents[index].doc.export_form_values()?;
    ensure!(
        values["FullName"] == "Alice updated" && values["Text2"] == "Second field",
        "Properties or Tab navigation failed"
    );
    let field = state.borrow().documents[index].doc.fields()?.remove(0);
    ensure!(field.required, "Required property was not saved");
    {
        let mut ui = state.borrow_mut();
        ui.documents[index].doc.save(&output.join("forms.pdf"))?;
        ui.refresh()?;
    }
    click(state, 100., 160.);
    let editor = state
        .borrow()
        .form_editor
        .as_ref()
        .context("Inline editor missing")?
        .widget;
    editor
        .dynamic_cast::<QLineEdit>()
        .set_text(&qs("Saved from inline editor"));
    actions["save"].trigger();
    ensure!(
        Document::open(&output.join("forms.pdf"), None)?.export_form_values()?["Text2"]
            == "Saved from inline editor",
        "Save did not commit pending inline text"
    );
    click(state, 100., 160.);
    let editor = state
        .borrow()
        .form_editor
        .as_ref()
        .context("Inline editor missing")?
        .widget;
    editor
        .dynamic_cast::<QLineEdit>()
        .set_text(&qs("Second field"));
    ensure!(
        !super::close_with_answer(window, Answer::Cancel) && window.is_visible(),
        "Close Cancel did not preserve the pending form edit"
    );
    actions["save"].trigger();
    click(state, 100., 160.);
    let editor = state
        .borrow()
        .form_editor
        .as_ref()
        .context("Inline editor missing")?
        .widget;
    editor
        .dynamic_cast::<QLineEdit>()
        .set_text(&qs("Committed by scrolling"));
    let scroll = state.borrow().documents[index]
        .container
        .vertical_scroll_bar();
    scroll.set_value(40);
    ensure!(
        state.borrow().form_editor.is_none(),
        "Scroll did not close the inline editor"
    );
    ensure!(
        state.borrow().documents[index].doc.export_form_values()?["Text2"]
            == "Committed by scrolling",
        "Scroll did not commit pending form text"
    );
    scroll.set_value(0);
    click(state, 100., 160.);
    type_value(state, "Second field", Key::KeyReturn)?;
    actions["save"].trigger();
    QCoreApplication::process_events_0a();
    ensure!(
        window.width() <= 1500,
        "Forms ribbon does not fit the test desktop"
    );
    window
        .grab_0a()
        .save_q_string(&qs(output.join("forms-window.png").to_string_lossy()));
    let saved = Document::open(&output.join("forms.pdf"), None)?;
    ensure!(
        saved.export_form_values()? == values,
        "Saved form differs after reopening"
    );
    atomic_write(
        &output.join("forms-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true, "fields":5, "values":values,
            "checks":["draw fields","inline Enter","inline Escape","Tab navigation","checkbox click",
                "radio exclusivity","field properties dialog","required flag","save and reopen","ribbon fits desktop",
                "save commits active editor","window close commits active editor and Cancel preserves it",
                "scroll commits active editor"]
        }))?,
    )?;
    actions["close"].trigger();
    window
        .find_child::<QTabWidget>("Ribbon")
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .set_current_index(0);
    Ok(())
}
