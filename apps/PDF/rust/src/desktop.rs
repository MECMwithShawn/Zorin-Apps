//! Native Qt desktop. The original ribbon organization, themes, and icons are
//! retained while commands are migrated to the Rust document model.
use anyhow::{bail, Context, Result};
use axentra_pdf::document::{atomic_write, Document};
use cpp_core::{CppBox, Ptr};
use qt_core::{
    qs, AlignmentFlag, QBox, QCoreApplication, QSize, QTimer, SlotNoArgs, SlotOfInt,
    ToolButtonStyle,
};
use qt_gui::{QColor, QIcon, QImage, QKeySequence, QPalette, QPixmap};
use qt_widgets::{q_line_edit::EchoMode, q_message_box::StandardButton as Answer, *};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::c_void,
    path::{Path, PathBuf},
    rc::Rc,
};
use zeroize::Zeroizing;
#[path = "forms_ui.rs"]
mod forms_ui;
use forms_ui::{FormCommand, FormTool, InlineEditor};
#[path = "pages_ui.rs"]
mod pages_ui;
use pages_ui::PageCommand;
#[path = "information_ui.rs"]
mod information_ui;
use information_ui::{AttachmentPane, InfoCommand};
#[path = "printing_ui.rs"]
mod printing_ui;
#[path = "security_ui.rs"]
mod security_ui;
use security_ui::SecurityCommand;
#[path = "bookmarks_ui.rs"]
mod bookmarks_ui;
use bookmarks_ui::{BookmarkCommand, BookmarkPane};
#[path = "layers_ui.rs"]
mod layers_ui;
use layers_ui::LayerPane;
#[path = "create_ui.rs"]
mod create_ui;
#[path = "ocr_ui.rs"]
mod ocr_ui;
#[path = "exports_ui.rs"]
mod exports_ui;
#[path = "pdfa_ui.rs"]
mod pdfa_ui;
#[path = "editing_ui.rs"]
mod editing_ui;
#[path = "images_ui.rs"]
mod images_ui;
#[path = "links_ui.rs"]
mod links_ui;
#[path = "stamping_ui.rs"]
mod stamping_ui;
use stamping_ui::MarkCommand;
use exports_ui::ExportKind;

#[derive(Clone, Copy, PartialEq)]
enum Command {
    New,
    Open,
    Save,
    SaveAs,
    Print,
    Undo,
    Redo,
    Blank,
    RotateLeft,
    RotateRight,
    Delete,
    Duplicate,
    Previous,
    Next,
    ZoomIn,
    ZoomOut,
    ActualSize,
    AddText,
    EditText,
    AddImage,
    EditImages,
    AddLink,
    EditLinks,
    Export(ExportKind),
    Theme,
    Close,
    Exit,
    Find,
    Note,
    Highlight,
    MarkRedaction,
    ApplyRedaction,
    ClearRedaction,
    Form(FormCommand),
    Page(PageCommand),
    Info(InfoCommand),
    Security(SecurityCommand),
    Bookmark(BookmarkCommand),
    Mark(MarkCommand),
    Layers,
    FromFile,
    FromClipboard,
    Ocr,
    Pdfa,
    About,
}
struct Tab {
    doc: Document,
    name: Option<String>,
    page: usize,
    scale: f32,
    image: Ptr<QLabel>,
    container: Ptr<QScrollArea>,
    field_highlights: Vec<Ptr<QWidget>>,
    highlight_fields: bool,
    last_radio: Option<String>,
}
struct Desktop {
    window: Ptr<QMainWindow>,
    tabs: Ptr<QTabWidget>,
    pages: Ptr<QListWidget>,
    status: Ptr<QLabel>,
    documents: Vec<Tab>,
    actions: Vec<(Command, Ptr<QAction>)>,
    dark: bool,
    input_context: *mut c_void,
    form_tool: Option<FormTool>,
    form_drag: Option<(f32, f32)>,
    form_band: Option<Ptr<QRubberBand>>,
    form_editor: Option<InlineEditor>,
    link_tool: Option<bool>,
    link_drag: Option<(f32, f32)>,
    link_band: Option<Ptr<QRubberBand>>,
    link_highlights: Vec<Ptr<QWidget>>,
    image_tool: Option<images_ui::ImageTool>,
    image_drag: Option<(f32, f32)>,
    image_band: Option<Ptr<QRubberBand>>,
    text_editing: bool,
    text_editor: Option<editing_ui::TextEditor>,
    attachments: Option<AttachmentPane>,
    bookmarks: Option<BookmarkPane>,
    layers: Option<LayerPane>,
}
type Shared = Rc<RefCell<Desktop>>;
unsafe fn update_navigation_visibility(window: Ptr<QMainWindow>, pages: Ptr<QListWidget>) {
    let any = ["BookmarksPane", "AttachmentsPane", "LayersPane"].iter().any(|name|
        window.find_child::<QDockWidget>(name).ok().is_some_and(|dock| dock.is_visible()));
    pages.set_visible(!any);
}
extern "C" {
    fn axentra_install_close_guard(
        window: *mut QWidget,
        data: *mut c_void,
        callback: extern "C" fn(*mut c_void) -> bool,
    );
}

impl Desktop {
    unsafe fn current(&self) -> Result<usize> {
        let index = self.tabs.current_index();
        if index < 0 || index as usize >= self.documents.len() {
            bail!("Open or create a PDF first")
        }
        Ok(index as usize)
    }
    unsafe fn add_document(&mut self, doc: Document) -> Result<()> {
        self.add_named_document(doc, None)
    }
    unsafe fn add_named_document(&mut self, doc: Document, name: Option<String>) -> Result<()> {
        let area = QScrollArea::new_1a(self.tabs);
        area.set_alignment(
            (AlignmentFlag::AlignHCenter.to_int() | AlignmentFlag::AlignTop.to_int()).into(),
        );
        // The canvas colour comes from the active theme (light.qss / dark.qss).
        area.set_object_name(&qs("PageCanvas"));
        let image = QLabel::from_q_widget(&area);
        image.set_object_name(&qs("PageImage"));
        image.set_margin(16);
        image.set_mouse_tracking(true);
        image.set_focus_policy(qt_core::FocusPolicy::StrongFocus);
        image.set_alignment(AlignmentFlag::AlignCenter.to_int().into());
        area.set_widget(&image);
        forms_ui::install_input(image.as_ptr().static_upcast(), self.input_context);
        let scroll_state = (&*(self.input_context as *const Shared)).clone();
        let window = self.window;
        let scrolled = SlotOfInt::new(&area, move |_| {
            if let Ok(mut state) = scroll_state.try_borrow_mut() {
                if state.form_editor.is_some() || state.text_editor.is_some() {
                    if let Err(error) = state.refresh() {
                        report(window, &error);
                    }
                }
            }
        });
        area.vertical_scroll_bar()
            .value_changed()
            .connect(&scrolled);
        area.horizontal_scroll_bar()
            .value_changed()
            .connect(&scrolled);
        self.tabs.block_signals(true);
        let index = self.tabs.add_tab_2a(&area, &qs("Untitled.pdf"));
        self.documents.push(Tab {
            doc,
            name,
            page: 0,
            scale: 1.0,
            image: image.as_ptr(),
            container: area.as_ptr(),
            field_highlights: vec![],
            highlight_fields: true,
            last_radio: None,
        });
        self.tabs.set_current_index(index);
        self.tabs.block_signals(false);
        self.refresh()
    }
    /// Moves page `from` to before page `to` (original numbering) after a drop
    /// in the page list, then rebuilds the list from the document either way.
    unsafe fn drag_page(&mut self, from: usize, to: usize) -> Result<()> {
        let index = self.current()?;
        self.pages.block_signals(true);
        self.pages.clear();
        self.pages.block_signals(false);
        let moved = if from == to || from + 1 == to {
            Ok(false)
        } else {
            self.documents[index].doc.move_pages(&[from], to).map(|_| true)
        };
        if let Ok(true) = moved {
            self.documents[index].page = to - usize::from(from < to);
        }
        self.refresh()?;
        if moved? {
            let page = self.documents[index].page;
            self.status.set_text(&qs(format!("Moved page {} to position {}", from + 1, page + 1)));
        }
        Ok(())
    }
    unsafe fn refresh(&mut self) -> Result<()> {
        self.commit_text_editor(true)?;
        self.commit_form_editor(true)?;
        self.cancel_form_drag();
        self.cancel_image_drag();
        self.cancel_link_drag();
        // The frames are children of the current page label. Free them before
        // any early return: closing the last tab deletes that label with them.
        for widget in self.link_highlights.drain(..) {
            widget.hide();
            widget.delete_later();
        }
        self.refresh_form_actions();
        self.refresh_attachments()?;
        self.refresh_bookmarks()?;
        self.refresh_layers()?;
        for (i, tab) in self.documents.iter().enumerate() {
            let name = tab_name(tab);
            self.tabs.set_tab_text(
                i as i32,
                &qs(format!(
                    "{}{}",
                    name,
                    if tab.doc.is_modified() { " *" } else { "" }
                )),
            );
        }
        let index = match self.current() {
            Ok(i) => i,
            Err(_) => {
                self.link_tool = None;
                self.image_tool = None;
                self.text_editing = false;
                self.window.set_window_title(&qs("Axentra PDF"));
                self.pages.clear();
                self.status
                    .set_text(&qs("Open a PDF or create a new document"));
                for (command, action) in &self.actions {
                    action.set_enabled(matches!(
                        command,
                        Command::New
                            | Command::Open
                            | Command::FromFile
                            | Command::FromClipboard
                            | Command::Theme
                            | Command::Exit
                            | Command::Page(PageCommand::Combine)
                    ));
                }
                return Ok(());
            }
        };
        let tab = &mut self.documents[index];
        let count = tab.doc.page_count()?;
        if count == 0 {
            bail!("This PDF contains no pages")
        }
        tab.page = tab.page.min(count - 1);
        self.window.set_window_title(&qs(format!(
            "{}{} - Axentra PDF",
            tab_name(tab),
            if tab.doc.is_modified() { " *" } else { "" }
        )));
        // Render at the screen's pixel density so pages stay sharp on HiDPI;
        // the logical size (and so all hit testing) is unchanged.
        let dpr = tab
            .image
            .static_upcast::<qt_gui::QPaintDevice>()
            .device_pixel_ratio_f()
            .clamp(1.0, 4.0) as f32;
        let (bytes, dpr) = match tab.doc.render_page(tab.page, tab.scale * dpr) {
            Ok(bytes) => (bytes, dpr),
            Err(_) if dpr > 1.0 => (tab.doc.render_page(tab.page, tab.scale)?, 1.0),
            Err(error) => return Err(error),
        };
        let image = QImage::from_data_uchar_int(bytes.as_ptr(), i32::try_from(bytes.len())?);
        if image.is_null() {
            bail!("Qt could not decode the rendered page")
        }
        let pixmap = QPixmap::from_image_1a(&image);
        pixmap.set_device_pixel_ratio(f64::from(dpr));
        tab.image.set_pixmap(&pixmap);
        tab.image.adjust_size();
        self.pages.block_signals(true);
        self.pages.set_drag_drop_mode(if pages_ui::enabled(&tab.doc, PageCommand::Move) {
            q_abstract_item_view::DragDropMode::InternalMove
        } else {
            q_abstract_item_view::DragDropMode::NoDragDrop
        });
        if self.pages.count() != count as i32 {
            self.pages.clear();
            for page in 0..count {
                self.pages
                    .add_item_q_string(&qs(format!("Page {}", page + 1)));
            }
        }
        self.pages.set_current_row_1a(tab.page as i32);
        self.pages.block_signals(false);
        self.status.set_text(&qs(format!(
            "Page {} of {}     {:.0}%{}{}",
            tab.page + 1,
            count,
            tab.scale * 100.0,
            if tab.doc.encrypted() {
                "     Encrypted"
            } else {
                ""
            },
            if tab.doc.signature_uncertain() {
                "     Form structure could not be fully checked — opened read-only"
            } else if tab.doc.has_signature() {
                "     Signed document — read-only; signature not validated"
            } else {
                ""
            }
        )));
        for (command, action) in &self.actions {
            let enabled = match command {
                Command::Undo => tab.doc.undo_label().is_some(),
                Command::Redo => tab.doc.redo_label().is_some(),
                Command::Delete => count > 1 && pages_ui::enabled(&tab.doc, PageCommand::Delete),
                Command::Blank
                | Command::RotateLeft
                | Command::RotateRight
                | Command::Duplicate => pages_ui::enabled(&tab.doc, PageCommand::Blank),
                Command::AddText | Command::EditText | Command::AddImage | Command::AddLink | Command::EditLinks | Command::Ocr => {
                    !tab.doc.has_signature()
                        && tab.doc.allows(axentra_pdf::document::Operation::Modify)
                }
                Command::Previous => tab.page > 0,
                Command::Next => tab.page + 1 < count,
                Command::Form(command) => forms_ui::enabled(&tab.doc, *command),
                Command::Page(command) => pages_ui::enabled(&tab.doc, *command),
                Command::Info(command) => information_ui::enabled(&tab.doc, *command),
                Command::Print => tab.doc.allows(axentra_pdf::document::Operation::Print),
                Command::Security(command) => security_ui::enabled(&tab.doc, *command),
                Command::Bookmark(command) => bookmarks_ui::enabled(&tab.doc, *command),
                Command::Mark(_) => stamping_ui::enabled(&tab.doc),
                Command::Note
                | Command::Highlight
                | Command::MarkRedaction
                | Command::ClearRedaction => {
                    !tab.doc.has_signature()
                        && tab.doc.allows(axentra_pdf::document::Operation::Annotate)
                }
                Command::ApplyRedaction => {
                    !tab.doc.has_signature()
                        && tab.doc.allows(axentra_pdf::document::Operation::Modify)
                }
                Command::Export(_) | Command::Pdfa => {
                    tab.doc.allows(axentra_pdf::document::Operation::Copy)
                }
                _ => true,
            };
            if matches!(command, Command::AddLink | Command::EditLinks) {
                if !enabled { self.link_tool=None; }
                action.set_checkable(true); action.set_checked(self.link_tool==Some(*command==Command::AddLink));
            }
            if *command == Command::AddImage && !enabled && matches!(self.image_tool, Some(images_ui::ImageTool::Add { .. })) { self.image_tool=None; }
            if matches!(command, Command::AddImage | Command::EditImages) {
                action.set_checkable(true);
                action.set_checked(match command {
                    Command::AddImage => matches!(self.image_tool, Some(images_ui::ImageTool::Add { .. })),
                    _ => matches!(self.image_tool, Some(images_ui::ImageTool::Edit)),
                });
            }
            if *command==Command::EditText {
                if !enabled {self.text_editing=false;}
                action.set_checkable(true);action.set_checked(self.text_editing);
            }
            action.set_enabled(enabled);
        }
        self.refresh_form_highlights()?;
        self.refresh_link_highlights()?;
        Ok(())
    }
    unsafe fn open_path(&mut self, path: &Path) -> Result<()> {
        let extension = path.extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
        if axentra_pdf::office::KINDS.contains(&extension.as_str()) {
            return self.import_office(path);
        }
        if axentra_pdf::create::INPUT_KINDS.contains(&extension.as_str()) {
            let doc = Document::from_convertible_file(path)?;
            let name = path.with_extension("pdf").file_name().map(|n|n.to_string_lossy().into_owned());
            return self.add_named_document(doc, name);
        }
        let doc = match Document::open(path, None) {
            Ok(doc) => doc,
            Err(error) if error.to_string() == "Document password required" => {
                let Some(password) = input(self.window, "Document password", "Password", "", true)
                else {
                    return Ok(());
                };
                let password = Zeroizing::new(password);
                Document::open(path, Some(&password))?
            }
            Err(error) => return Err(error),
        };
        self.add_document(doc)
    }
    unsafe fn save_index(&mut self, index: usize, save_as: bool) -> Result<bool> {
        let current = self.documents[index].doc.path().map(Path::to_owned);
        let path = if save_as || current.is_none() {
            let suggested = self.documents[index].name.as_deref().unwrap_or("Untitled.pdf");
            let name = current
                .as_deref()
                .unwrap_or(Path::new(suggested))
                .to_string_lossy();
            let path = QFileDialog::get_save_file_name_4a(
                self.window,
                &qs("Save PDF"),
                &qs(name.as_ref()),
                &qs("PDF documents (*.pdf)"),
            )
            .to_std_string();
            if path.is_empty() {
                return Ok(false);
            }
            PathBuf::from(path)
        } else {
            current.context("Missing save path")?
        };
        self.documents[index].doc.save(&path)?;
        self.refresh()?;
        Ok(true)
    }
    unsafe fn may_close(&mut self, index: usize) -> Result<bool> {
        if !self.documents[index].doc.is_modified() {
            return Ok(true);
        }
        // Show the document the question is about, so Save/Discard on quit
        // applies to what the user is looking at.
        if self.tabs.current_index() != index as i32 {
            self.tabs.block_signals(true);
            self.tabs.set_current_index(index as i32);
            self.tabs.block_signals(false);
            // A page that fails to render must not block quitting; still ask.
            if let Err(error) = self.refresh() {
                report(self.window, &error);
            }
        }
        let name = tab_name(&self.documents[index]);
        let answer =
            QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
                self.window,
                &qs("Unsaved changes"),
                &qs(format!("Save changes to \"{name}\" before closing?")),
                Answer::Save | Answer::Discard | Answer::Cancel,
                Answer::Cancel,
            );
        match answer {
            Answer::Save => self.save_index(index, false),
            Answer::Discard => Ok(true),
            _ => Ok(false),
        }
    }
    unsafe fn dispatch(&mut self, command: Command) -> Result<()> {
        // Escape reaches the window-level "Stop Editing" action before the
        // inline text box sees it: it must cancel that edit, not apply it.
        if command == Command::Form(FormCommand::Cancel) && self.text_editor.is_some() {
            self.commit_text_editor(false)?;
            return self.refresh();
        }
        self.commit_text_editor(true)?;
        self.commit_form_editor(command != Command::Form(FormCommand::Cancel))?;
        if matches!(command, Command::AddLink | Command::EditLinks) { return self.start_link_tool(command==Command::AddLink); }
        if matches!(command, Command::EditText | Command::AddImage | Command::EditImages | Command::Form(_)) {self.link_tool=None;self.cancel_link_drag();}
        if matches!(command, Command::AddImage | Command::EditImages) { return self.start_image_tool(command == Command::AddImage); }
        if matches!(command, Command::EditText | Command::Form(_)) { self.image_tool=None; self.cancel_image_drag(); }
        if command == Command::EditText { return self.start_text_editing(); }
        if matches!(command, Command::Form(_)) { self.text_editing=false; }
        if command == Command::Print {
            return self.print_document();
        }
        if let Command::Form(command) = command {
            return self.dispatch_form(command);
        }
        if let Command::Page(command) = command {
            return self.dispatch_page(command);
        }
        if let Command::Info(command) = command {
            return self.dispatch_info(command);
        }
        if let Command::Security(command) = command {
            return self.dispatch_security(command);
        }
        if let Command::Bookmark(command) = command {
            return self.dispatch_bookmark(command);
        }
        if let Command::Mark(command) = command {
            return self.dispatch_mark(command);
        }
        if command == Command::Layers {
            if let Some(pane) = &self.layers { pane.dock.show(); pane.dock.raise(); }
            return Ok(());
        }
        if command == Command::FromFile { return self.create_from_file(); }
        if command == Command::FromClipboard { return self.create_from_clipboard(); }
        if command == Command::Ocr { return self.recognise_text(); }
        if command == Command::Pdfa { return self.save_pdfa(); }
        if command == Command::About {
            QMessageBox::about(
                self.window,
                &qs("About Axentra PDF"),
                &qs(format!(
                    "Axentra PDF {}\n\nView, edit, convert and protect PDF documents.",
                    env!("CARGO_PKG_VERSION")
                )),
            );
            return Ok(());
        }
        if let Command::Export(kind) = command { return self.export_document(kind); }
        if command == Command::Blank {
            return self.dispatch_page(PageCommand::Blank);
        }
        if command == Command::Delete {
            return self.dispatch_page(PageCommand::Delete);
        }
        match command {
            Command::New => return self.add_document(Document::blank()?),
            Command::Open => {
                let path = QFileDialog::get_open_file_name_4a(
                    self.window,
                    &qs("Open PDF"),
                    &qs(""),
                    &qs(create_ui::FILTER),
                )
                .to_std_string();
                if !path.is_empty() {
                    self.open_path(Path::new(&path))?;
                }
                return Ok(());
            }
            Command::Theme => {
                self.dark = !self.dark;
                apply_theme(self.dark);
                return Ok(());
            }
            Command::Exit => {
                self.window.close();
                return Ok(());
            }
            _ => (),
        }
        let index = self.current()?;
        if command == Command::Close {
            if self.may_close(index)? {
                self.cancel_form_drag();
                self.tabs.block_signals(true);
                self.tabs.remove_tab(index as i32);
                let removed = self.documents.remove(index);
                removed.container.delete_later();
                self.tabs.block_signals(false);
            }
            // Also after Cancel: the tab's close button may have switched tabs
            // while its signal was blocked by the active borrow.
            self.refresh()?;
            return Ok(());
        }
        if matches!(command, Command::Save | Command::SaveAs) {
            self.save_index(index, command == Command::SaveAs)?;
            return Ok(());
        }
        let tab = &mut self.documents[index];
        match command {
            Command::Undo => tab.doc.undo()?,
            Command::Redo => tab.doc.redo()?,
            Command::RotateLeft => tab.doc.rotate_page(tab.page, -90)?,
            Command::RotateRight => tab.doc.rotate_page(tab.page, 90)?,
            Command::Duplicate => {
                tab.doc.duplicate_page(tab.page)?;
                tab.page += 1;
            }
            Command::Previous => tab.page = tab.page.saturating_sub(1),
            Command::Next => tab.page = (tab.page + 1).min(tab.doc.page_count()? - 1),
            Command::ZoomIn => tab.scale = (tab.scale * 1.2).min(4.0),
            Command::ZoomOut => tab.scale = (tab.scale / 1.2).max(0.2),
            Command::ActualSize => tab.scale = 1.0,
            Command::AddText => {
                if let Some(text) = input(self.window, "Add text", "Text to add", "", false) {
                    if let Some(position) = input(
                        self.window,
                        "Text placement",
                        "X, Y and font size (points from top-left)",
                        "50, 70, 12",
                        false,
                    ) {
                        let values: Vec<f32> = position
                            .split(',')
                            .map(|s| s.trim().parse::<f32>())
                            .collect::<std::result::Result<_, _>>()?;
                        if values.len() != 3 {
                            bail!("Enter X, Y and font size separated by commas")
                        }
                        tab.doc
                            .add_text(tab.page, values[0], values[1], values[2], &text)?;
                    }
                }
            }
            Command::Note => {
                if let Some(text) = input(self.window, "Add note", "Comment", "", false) {
                    tab.doc.add_note(tab.page, 40.0, 40.0, &text)?;
                }
            }
            Command::Highlight | Command::MarkRedaction => {
                if let Some(text) = input(
                    self.window,
                    "Find and mark",
                    "Text to mark throughout this document",
                    "",
                    false,
                ) {
                    tab.doc
                        .mark_text(&text, command == Command::MarkRedaction)?;
                }
            }
            Command::ClearRedaction => tab.doc.clear_redactions()?,
            Command::ApplyRedaction => {
                let count = tab.doc.pending_redactions()?;
                if count == 0 {
                    bail!("Mark content for redaction first")
                }
                if QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
                    self.window, &qs("Apply redactions"),
                    &qs(format!("Remove content in {count} marked areas? Review every mark first. Text, overlapping image pixels and covered graphics will be removed from the saved PDF. Other locations, metadata and attachments are not sanitized by this operation.")),
                    Answer::Yes | Answer::Cancel, Answer::Cancel) == Answer::Yes {
                    tab.doc.apply_redactions()?;
                }
            }
            Command::Find => {
                if let Some(needle) = input(self.window, "Find text", "Find in document", "", false)
                {
                    if !needle.is_empty() {
                        let needle = needle.to_lowercase();
                        let mut found = None;
                        // Start after the current page so repeating Find moves on;
                        // the current page is searched last.
                        for offset in 1..=tab.doc.page_count()? {
                            let page = (tab.page + offset) % tab.doc.page_count()?;
                            if tab.doc.text(page)?.to_lowercase().contains(&needle) {
                                found = Some(page);
                                break;
                            }
                        }
                        if let Some(page) = found {
                            tab.page = page;
                        } else {
                            bail!("Text was not found")
                        }
                    }
                }
            }
            _ => (),
        }
        self.refresh()
    }
}
fn tab_name(tab: &Tab) -> String {
    tab.doc
        .path()
        .and_then(Path::file_name)
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| tab.name.clone())
        .unwrap_or_else(|| "Untitled.pdf".into())
}
unsafe fn input(
    window: Ptr<QMainWindow>,
    title: &str,
    label: &str,
    default: &str,
    password: bool,
) -> Option<String> {
    let mut ok = false;
    let result = QInputDialog::get_text_6a(
        window,
        &qs(title),
        &qs(label),
        if password {
            EchoMode::Password
        } else {
            EchoMode::Normal
        },
        &qs(default),
        &mut ok,
    );
    ok.then(|| result.to_std_string())
}
unsafe fn report(window: Ptr<QMainWindow>, error: &anyhow::Error) {
    QMessageBox::warning_q_widget2_q_string(window, &qs("Axentra PDF"), &qs(format!("{error:#}")));
}
unsafe fn apply_theme(dark: bool) {
    QApplication::set_palette_1a(&palette(dark));
    QCoreApplication::instance()
        .static_downcast::<QApplication>()
        .set_style_sheet(&qs(if dark {
            include_str!("../assets/dark.qss")
        } else {
            include_str!("../assets/light.qss")
        }));
}
/// The original application palette (axentra/ui/theme.py), so widgets the
/// stylesheet doesn't name, such as list text and frames, follow the theme too.
unsafe fn palette(dark: bool) -> CppBox<QPalette> {
    use qt_gui::q_palette::{ColorGroup, ColorRole as R};
    let [window, text, surface, panel, accent, on_accent, muted, link, divider, border, disabled] =
        if dark {
            [0x1B1D21, 0xE4E6EA, 0x24272C, 0x282B31, 0x4AA8E0, 0x07121C, 0x9AA1AB, 0x7BC3EE, 0x33363C, 0x3B3F46, 0x5E646D]
        } else {
            [0xF3F4F6, 0x1F2328, 0xFFFFFF, 0xF8F9FA, 0x1E6FB8, 0xFFFFFF, 0x6B7280, 0x185C99, 0xE5E7EB, 0xD9DDE2, 0xA9B0B9]
        };
    let palette = QPalette::new();
    for (role, value) in [
        (R::Window, window), (R::WindowText, text), (R::Base, surface), (R::AlternateBase, panel),
        (R::Text, text), (R::Button, panel), (R::ButtonText, text), (R::BrightText, on_accent),
        (R::Highlight, accent), (R::HighlightedText, on_accent), (R::ToolTipBase, surface),
        (R::ToolTipText, text), (R::PlaceholderText, muted), (R::Link, link), (R::Light, surface),
        (R::Midlight, divider), (R::Mid, border), (R::Dark, border), (R::Shadow, 0x000000),
    ] {
        palette.set_color_2a(role, &QColor::from_rgb_1a(value));
    }
    for role in [R::WindowText, R::Text, R::ButtonText] {
        palette.set_color_3a(ColorGroup::Disabled, role, &QColor::from_rgb_1a(disabled));
    }
    palette
}
unsafe fn icon(name: &str) -> CppBox<QIcon> {
    let paths: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../assets/icons.json")).expect("compiled icons");
    let path = paths
        .get(name)
        .or_else(|| paths.get("document"))
        .expect("document icon");
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#6B7280\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{path}\"/></svg>");
    let pixmap = QPixmap::new();
    pixmap.load_from_data_uchar_uint(svg.as_ptr(), svg.len() as u32);
    QIcon::from_q_pixmap(&pixmap)
}
unsafe fn action(
    state: &Shared,
    command: Command,
    title: &str,
    icon_name: &str,
    shortcut: &str,
) -> Ptr<QAction> {
    let window = state.borrow().window;
    let action = QAction::from_q_string_q_object(&qs(title), window);
    action.set_icon(&icon(icon_name));
    action.set_object_name(&qs(format!("action-{}", icon_name)));
    if !shortcut.is_empty() {
        // "A|B" gives the action several alternative shortcuts.
        let keys = qt_gui::QListOfQKeySequence::new();
        for key in shortcut.split('|') {
            keys.append_q_key_sequence(&QKeySequence::from_q_string(&qs(key)));
        }
        action.set_shortcuts_q_list_of_q_key_sequence(&keys);
    }
    let callback_state = state.clone();
    let slot = SlotNoArgs::new(window, move || {
        if command == Command::Exit {
            window.close();
            return;
        }
        let Ok(mut state) = callback_state.try_borrow_mut() else {
            return;
        };
        if let Err(error) = state.dispatch(command) {
            report(window, &error);
        }
    });
    action.triggered().connect(&slot);
    window.add_action(&action);
    state.borrow_mut().actions.push((command, action.as_ptr()));
    action.as_ptr()
}
unsafe fn button(parent: Ptr<QWidget>, action: Ptr<QAction>, large: bool) -> QBox<QToolButton> {
    let button = QToolButton::new_1a(parent);
    button.set_default_action(action);
    button.set_object_name(&qs(if large { "RibbonLarge" } else { "RibbonSmall" }));
    button.set_tool_button_style(if large {
        ToolButtonStyle::ToolButtonTextUnderIcon
    } else {
        ToolButtonStyle::ToolButtonTextBesideIcon
    });
    button.set_icon_size(&QSize::new_2a(
        if large { 26 } else { 16 },
        if large { 26 } else { 16 },
    ));
    button
}
unsafe fn group(
    parent: Ptr<QWidget>,
    row: Ptr<QHBoxLayout>,
    title: &str,
    actions: &[Ptr<QAction>],
) {
    let frame = QFrame::new_1a(parent);
    frame.set_object_name(&qs("RibbonGroup"));
    let layout = QVBoxLayout::new_1a(&frame);
    layout.set_contents_margins_4a(8, 3, 8, 4);
    let label = QLabel::from_q_string_q_widget(&qs(title), &frame);
    label.set_object_name(&qs("RibbonGroupTitle"));
    label.set_alignment(AlignmentFlag::AlignHCenter.to_int().into());
    layout.add_widget(&label);
    if title == "Fields" {
        let commands = QGridLayout::new_0a();
        for (index, action) in actions.iter().enumerate() {
            commands.add_widget_3a(
                &button(frame.as_ptr().static_upcast(), *action, false),
                (index % 3) as i32,
                (index / 3) as i32,
            );
        }
        layout.add_layout_1a(&commands);
    } else if title == "Page Marks" {
        // As in the original: two large buttons, then a small column.
        let commands = QHBoxLayout::new_0a();
        let column = QVBoxLayout::new_0a();
        for (index, action) in actions.iter().enumerate() {
            if index < 2 {
                commands.add_widget(&button(frame.as_ptr().static_upcast(), *action, true));
            } else {
                column.add_widget(&button(frame.as_ptr().static_upcast(), *action, false));
            }
        }
        column.add_stretch_0a();
        commands.add_layout_1a(&column);
        layout.add_layout_1a(&commands);
    } else {
        let commands = QHBoxLayout::new_0a();
        for action in actions {
            commands.add_widget(&button(frame.as_ptr().static_upcast(), *action, true));
        }
        layout.add_layout_1a(&commands);
    }
    row.add_widget(&frame);
}
extern "C" fn close_guard(data: *mut c_void) -> bool {
    // Never unwind across the C++ virtual-event boundary. A nested modal dialog
    // must not close the main window while another operation owns the state.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let state = &*(data as *const Shared);
        let Ok(mut desktop) = state.try_borrow_mut() else {
            return false;
        };
        if let Err(error) = desktop.commit_text_editor(true).and_then(|_|desktop.commit_form_editor(true)) {
            report(desktop.window, &error);
            return false;
        }
        for index in 0..desktop.documents.len() {
            match desktop.may_close(index) {
                Ok(true) => (),
                Ok(false) => return false,
                Err(error) => {
                    report(desktop.window, &error);
                    return false;
                }
            }
        }
        true
    }))
    .unwrap_or(false)
}

pub unsafe fn run() -> i32 {
    apply_theme(false);
    QCoreApplication::set_application_name(&qs("Axentra PDF"));
    qt_gui::QGuiApplication::set_desktop_file_name(&qs("axentra-pdf"));
    let brand = include_bytes!("../../axentra/ui/brand/axentra-256.png");
    let brand_pixmap = QPixmap::new();
    assert!(brand_pixmap.load_from_data_uchar_uint(brand.as_ptr(), brand.len() as u32),
            "The bundled Axentra PDF icon must decode");
    let brand_icon = QIcon::from_q_pixmap(&brand_pixmap);
    qt_gui::QGuiApplication::set_window_icon(&brand_icon);
    let window = QMainWindow::new_0a();
    window.resize_2a(1400, 900);
    window.set_window_title(&qs("Axentra PDF"));
    window.set_window_icon(&brand_icon);
    let central = QWidget::new_1a(&window);
    let column = QVBoxLayout::new_1a(&central);
    column.set_contents_margins_4a(0, 0, 0, 0);
    column.set_spacing(0);
    window.set_central_widget(&central);
    let ribbon = QTabWidget::new_1a(&central);
    ribbon.set_object_name(&qs("Ribbon"));
    ribbon.tab_bar().set_object_name(&qs("RibbonTabs"));
    ribbon.set_fixed_height(160);
    let quick = QWidget::new_1a(&central);
    quick.set_object_name(&qs("RibbonBar"));
    let quickrow = QHBoxLayout::new_1a(&quick);
    quickrow.set_contents_margins_4a(4, 2, 4, 2);
    column.add_widget(&quick);
    column.add_widget(&ribbon);
    let body = QWidget::new_1a(&central);
    let bodyrow = QHBoxLayout::new_1a(&body);
    bodyrow.set_contents_margins_4a(0, 0, 0, 0);
    let pages = QListWidget::new_1a(&body);
    pages.set_object_name(&qs("Thumbnails"));
    pages.set_fixed_width(190);
    let tabs = QTabWidget::new_1a(&body);
    tabs.set_object_name(&qs("Documents"));
    tabs.set_document_mode(true);
    tabs.set_tabs_closable(true);
    bodyrow.add_widget(&pages);
    bodyrow.add_widget(&tabs);
    column.add_widget(&body);
    column.set_stretch(2, 1);
    let status = QLabel::from_q_widget(&window);
    window.status_bar().add_widget_1a(&status);
    let state = Rc::new(RefCell::new(Desktop {
        window: window.as_ptr(),
        tabs: tabs.as_ptr(),
        pages: pages.as_ptr(),
        status: status.as_ptr(),
        documents: vec![],
        actions: vec![],
        dark: false,
        input_context: std::ptr::null_mut(),
        form_tool: None,
        form_drag: None,
        form_band: None,
        form_editor: None,
        link_tool: None,
        link_drag: None,
        link_band: None,
        link_highlights: vec![],
        image_tool: None,
        image_drag: None,
        image_band: None,
        text_editing: false,
        text_editor: None,
        attachments: None,
        bookmarks: None,
        layers: None,
    }));
    let mut actions = BTreeMap::new();
    for (id, command, label, image, shortcut) in [
        ("new", Command::New, "New PDF", "new", "Ctrl+N"),
        ("open", Command::Open, "Open", "open", "Ctrl+O"),
        ("from-file", Command::FromFile, "From File", "file-create", ""),
        ("from-clipboard", Command::FromClipboard, "From Clipboard", "clipboard", ""),
        ("ocr", Command::Ocr, "OCR", "ocr", ""),
        ("save", Command::Save, "Save", "save", "Ctrl+S"),
        ("print", Command::Print, "Print", "print", "Ctrl+P"),
        (
            "save-as",
            Command::SaveAs,
            "Save As",
            "save-as",
            "Ctrl+Shift+S",
        ),
        ("undo", Command::Undo, "Undo", "undo", "Ctrl+Z"),
        ("redo", Command::Redo, "Redo", "redo", "Ctrl+Y|Ctrl+Shift+Z"),
        ("blank", Command::Blank, "Insert Blank", "insert-blank", ""),
        ("left", Command::RotateLeft, "Rotate Left", "rotate-ccw", ""),
        (
            "right",
            Command::RotateRight,
            "Rotate Right",
            "rotate-cw",
            "",
        ),
        ("delete", Command::Delete, "Delete Page", "trash", ""),
        (
            "duplicate",
            Command::Duplicate,
            "Duplicate",
            "duplicate",
            "",
        ),
        (
            "previous",
            Command::Previous,
            "Previous",
            "prev",
            "Alt+Left",
        ),
        ("next", Command::Next, "Next", "next", "Alt+Right"),
        ("zoom-in", Command::ZoomIn, "Zoom In", "zoom-in", "Ctrl++|Ctrl+="),
        (
            "zoom-out",
            Command::ZoomOut,
            "Zoom Out",
            "zoom-out",
            "Ctrl+-",
        ),
        (
            "actual",
            Command::ActualSize,
            "Actual Size",
            "actual-size",
            "Ctrl+0",
        ),
        ("add-text", Command::AddText, "Add Text", "add-text", ""),
        ("edit-text", Command::EditText, "Edit Text", "edit-text", ""),
        ("add-image", Command::AddImage, "Add Image", "add-image", ""),
        ("edit-images", Command::EditImages, "Edit Images", "edit-image", ""),
        ("add-link", Command::AddLink, "Add Link", "link", ""),
        ("edit-links", Command::EditLinks, "Edit Links", "link", ""),
        ("to-text", Command::Export(ExportKind::Text), "To Text", "text-file", ""),
        ("to-image", Command::Export(ExportKind::Image), "To Image", "add-image", ""),
        ("to-pdfa", Command::Pdfa, "PDF/A", "pdfa", ""),
        ("to-word", Command::Export(ExportKind::Word), "To Word", "word", ""),
        ("to-excel", Command::Export(ExportKind::Excel), "To Excel", "excel", ""),
        ("to-powerpoint", Command::Export(ExportKind::PowerPoint), "To PowerPoint", "powerpoint", ""),
        ("to-html", Command::Export(ExportKind::Html), "To HTML", "html", ""),
        ("theme", Command::Theme, "Light / Dark", "theme", ""),
        ("close", Command::Close, "Close Document", "close", "Ctrl+W"),
        ("exit", Command::Exit, "Exit", "exit", "Ctrl+Q"),
        ("find", Command::Find, "Find", "search", "Ctrl+F"),
        ("note", Command::Note, "Note", "note", ""),
        (
            "highlight",
            Command::Highlight,
            "Highlight Text",
            "highlight",
            "",
        ),
        (
            "mark-redact",
            Command::MarkRedaction,
            "Find and Mark",
            "search",
            "",
        ),
        (
            "apply-redact",
            Command::ApplyRedaction,
            "Apply Redactions",
            "eraser",
            "",
        ),
        (
            "clear-redact",
            Command::ClearRedaction,
            "Clear Marks",
            "trash",
            "",
        ),
        ("about", Command::About, "About", "document", ""),
    ] {
        actions.insert(id, action(&state, command, label, image, shortcut));
    }
    for (id, command, label, image) in forms_ui::actions() {
        actions.insert(
            id,
            action(
                &state,
                Command::Form(command),
                label,
                image,
                if command == FormCommand::Cancel {
                    "Escape"
                } else {
                    ""
                },
            ),
        );
    }
    for (id, command, label, image) in pages_ui::actions() {
        actions.insert(id, action(&state, Command::Page(command), label, image, ""));
    }
    for (id, command, label, image) in stamping_ui::actions() {
        actions.insert(id, action(&state, Command::Mark(command), label, image, ""));
    }
    for (id, command, label, image) in security_ui::actions() {
        actions.insert(
            id,
            action(&state, Command::Security(command), label, image, ""),
        );
    }
    for (id, command, label, image) in information_ui::actions() {
        actions.insert(
            id,
            action(
                &state,
                Command::Info(command),
                label,
                image,
                if command == InfoCommand::Properties {
                    "Ctrl+D"
                } else {
                    ""
                },
            ),
        );
    }
    state.borrow_mut().attachments = Some(information_ui::pane(
        window.as_ptr(),
        &actions,
        pages.as_ptr(),
    ));
    for (id, command, label, image) in bookmarks_ui::actions() {
        actions.insert(id, action(&state, Command::Bookmark(command), label, image, ""));
    }
    let bookmarks = bookmarks_ui::pane(&state, &actions);
    state.borrow_mut().bookmarks = Some(bookmarks);
    actions.insert("layers", action(&state, Command::Layers, "Layers", "layers", ""));
    let layers = layers_ui::pane(&state);
    state.borrow_mut().layers = Some(layers);
    let file = QToolButton::new_1a(&quick);
    file.set_text(&qs("File"));
    file.set_object_name(&qs("RibbonFile"));
    let menu = QMenu::from_q_widget(&file);
    for id in [
        "new",
        "open",
        "save",
        "save-as",
        "properties",
        "print",
        "close",
        "exit",
    ] {
        menu.add_action(actions[id]);
    }
    file.set_menu(&menu);
    file.set_popup_mode(q_tool_button::ToolButtonPopupMode::InstantPopup);
    quickrow.add_widget(&file);
    for id in ["save", "undo", "redo"] {
        quickrow.add_widget(&button(quick.as_ptr(), actions[id], false));
    }
    quickrow.add_stretch_0a();
    let chrome_context = crate::window_chrome::install(window.as_ptr(), quick.as_ptr(), quickrow.as_ptr());
    for (name, groups) in [
        (
            "Home",
            vec![
                ("Tools", vec!["open", "new", "add-text", "attachment-add"]),
                ("Page Layout", vec!["blank", "left", "right", "delete"]),
                ("Document", vec!["find", "zoom-in", "zoom-out"]),
            ],
        ),
        ("Convert", vec![("Create", vec!["from-file", "from-clipboard"]), ("Formats", vec!["to-word", "to-excel", "to-powerpoint", "to-image", "to-text", "to-html", "to-pdfa"]), ("Recognise", vec!["ocr"])]),
        ("Edit", vec![("Text", vec!["edit-text", "add-text"]), ("Images", vec!["add-image", "edit-images"]), ("Links", vec!["add-link", "edit-links"]), ("Attachments",vec!["attachment-add", "attachments"])]),
        ("Review", vec![("Markup", vec!["note", "highlight"])]),
        (
            "Page Layout",
            vec![
                ("Pages", vec!["blank", "insert", "duplicate", "delete"]),
                ("Organize", vec!["move-pages", "rotate-pages", "crop"]),
                ("Page Marks", vec!["header-footer", "watermark", "bates", "background"]),
                ("Documents", vec!["extract", "split", "combine"]),
            ],
        ),
        (
            "Forms",
            vec![
                (
                    "Fill",
                    vec!["form-highlight", "form-reset", "form-required"],
                ),
                (
                    "Fields",
                    vec![
                        "field-text",
                        "field-checkbox",
                        "field-radio",
                        "field-combo",
                        "field-list",
                        "field-button",
                        "field-signature",
                        "form-edit",
                    ],
                ),
                ("Data", vec!["form-import", "form-export", "form-flatten"]),
            ],
        ),
        ("Share", vec![("Save", vec!["save", "save-as"])]),
        (
            "Erase",
            vec![(
                "Redaction",
                vec!["mark-redact", "apply-redact", "clear-redact"],
            )],
        ),
        (
            "Protect",
            vec![(
                "Security",
                vec!["password-security", "remove-security", "unlock-document"],
            )],
        ),
        ("Accessibility", vec![]),
        (
            "View",
            vec![
                ("Navigation", vec!["previous", "next", "find"]),
                ("Zoom", vec!["zoom-in", "zoom-out", "actual"]),
                ("Appearance", vec!["theme"]),
                ("Panes", vec!["bookmarks", "attachments", "layers"]),
                ("Document", vec!["properties"]),
            ],
        ),
        ("Help", vec![("Axentra PDF", vec!["about"])]),
    ] {
        let panel = QWidget::new_1a(&ribbon);
        panel.set_object_name(&qs("RibbonPanel"));
        let row = QHBoxLayout::new_1a(&panel);
        for (title, ids) in groups {
            group(
                panel.as_ptr(),
                row.as_ptr(),
                title,
                &ids.iter().map(|id| actions[id]).collect::<Vec<_>>(),
            );
        }
        // Keep the familiar ribbon tab visible; it has no commands yet and must
        // not pretend to alter document data.
        if name == "Accessibility" {
            let label = QLabel::from_q_string_q_widget(
                &qs("Accessibility tools are planned for a later version."),
                &panel,
            );
            row.add_widget(&label);
        }
        row.add_stretch_0a();
        let scroller = QScrollArea::new_1a(&ribbon);
        scroller.set_widget(&panel);
        scroller.set_widget_resizable(true);
        scroller.set_vertical_scroll_bar_policy(qt_core::ScrollBarPolicy::ScrollBarAlwaysOff);
        scroller.set_horizontal_scroll_bar_policy(qt_core::ScrollBarPolicy::ScrollBarAsNeeded);
        scroller.set_size_policy_2a(
            q_size_policy::Policy::Ignored,
            q_size_policy::Policy::Preferred,
        );
        scroller.set_frame_shape(q_frame::Shape::NoFrame);
        ribbon.add_tab_2a(&scroller, &qs(name));
    }
    let state_change = state.clone();
    let window_ptr = window.as_ptr();
    let changed = SlotOfInt::new(&window, move |_| {
        if let Ok(mut state) = state_change.try_borrow_mut() {
            if let Err(error) = state.refresh() {
                report(window_ptr, &error);
            }
        }
    });
    tabs.current_changed().connect(&changed);
    let state_page = state.clone();
    let page_changed = SlotOfInt::new(&window, move |row| {
        if row < 0 {
            return;
        }
        if let Ok(mut state) = state_page.try_borrow_mut() {
            if let Ok(index) = state.current() {
                state.documents[index].page = row as usize;
                if let Err(error) = state.refresh() {
                    report(window_ptr, &error);
                }
            }
        }
    });
    pages.current_row_changed().connect(&page_changed);
    // Drag a page in the list to move it, as in the original thumbnail pane.
    // Qt reorders the row first; the move runs once the drop has finished.
    pages.set_drag_drop_mode(q_abstract_item_view::DragDropMode::InternalMove);
    pages.set_default_drop_action(qt_core::DropAction::MoveAction);
    let pending = Rc::new(Cell::new(None::<(usize, usize)>));
    let move_timer = QTimer::new_1a(&window);
    move_timer.set_single_shot(true);
    let (state_move, waiting) = (state.clone(), pending.clone());
    let apply_move = SlotNoArgs::new(&window, move || {
        let Some((from, to)) = waiting.take() else { return };
        if let Ok(mut state) = state_move.try_borrow_mut() {
            if let Err(error) = state.drag_page(from, to) {
                report(window_ptr, &error);
            }
        }
    });
    move_timer.timeout().connect(&apply_move);
    let timer_ptr = move_timer.as_ptr();
    let rows_moved = qt_core::SlotOfQModelIndexIntIntQModelIndexInt::new(&window, move |_, start, _, _, row| {
        pending.set(Some((start.max(0) as usize, row.max(0) as usize)));
        timer_ptr.start_1a(0);
    });
    pages.model().rows_moved().connect(&rows_moved);
    let state_close = state.clone();
    let tab_close = SlotOfInt::new(&window, move |index| {
        if let Ok(mut state) = state_close.try_borrow_mut() {
            state.tabs.set_current_index(index);
            if let Err(error) = state.dispatch(Command::Close) {
                report(window_ptr, &error);
            }
        }
    });
    tabs.tab_close_requested().connect(&tab_close);
    let guard_state = Box::new(state.clone());
    state.borrow_mut().input_context = &*guard_state as *const Shared as *mut c_void;
    axentra_install_close_guard(
        window.as_ptr().static_upcast::<QWidget>().as_raw_ptr() as *mut QWidget,
        &*guard_state as *const Shared as *mut c_void,
        close_guard,
    );
    window.show();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(index) = args.iter().position(|arg| arg == "--smoke-test") {
        let output = args
            .get(index + 1)
            .map(PathBuf::from)
            .expect("--smoke-test requires an output directory");
        let smoke_state = state.clone();
        let timer = QTimer::new_1a(&window);
        timer.set_single_shot(true);
        let done = SlotNoArgs::new(&window, move || {
            let result = smoke(&smoke_state, &output, &actions);
            if let Err(error) = result {
                eprintln!("PDF smoke test failed: {error:#}");
                QCoreApplication::exit_1a(1);
            } else {
                QCoreApplication::exit_1a(0);
            }
        });
        timer.timeout().connect(&done);
        timer.start_1a(350);
    } else {
        let result = if let Some(path) = args.first() {
            state.borrow_mut().open_path(Path::new(path))
        } else {
            state.borrow_mut().refresh()
        };
        if let Err(error) = result {
            report(window.as_ptr(), &error);
        }
    }
    let result = QApplication::exec();
    drop(window); // destroys event filter and slots before their Rust context
    drop(guard_state);
    drop(chrome_context);
    result
}
unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    std::fs::create_dir_all(output)?;
    smoke_shell(state, output, actions)?;
    actions["new"].trigger();
    {
        let mut ui = state.borrow_mut();
        ui.documents[0]
            .doc
            .add_text(0, 50.0, 70.0, 18.0, "Axentra PDF - Rust on Zorin")?;
        ui.documents[0].doc.save(&output.join("fixture.pdf"))?;
        ui.refresh()?;
    }
    let smoke_window = state.borrow().window;
    pages_ui::accept_default(actions["blank"], smoke_window);
    actions["right"].trigger();
    actions["undo"].trigger();
    actions["redo"].trigger();
    actions["duplicate"].trigger();
    let mut ui = state.borrow_mut();
    if ui.documents[0].doc.page_count()? != 3 {
        bail!("Ribbon page operations failed")
    }
    ui.documents[0].doc.save(&output.join("edited.pdf"))?;
    let reopen = Document::open(&output.join("edited.pdf"), None)?;
    if reopen.page_count()? != 3 || !reopen.text(0)?.contains("Axentra PDF") {
        bail!("Saved document failed verification")
    }
    ui.documents[0].page = 0;
    ui.refresh()?;
    QCoreApplication::process_events_0a();
    if !ui
        .window
        .grab_0a()
        .save_q_string(&qs(output.join("window.png").to_string_lossy()))
    {
        bail!("Screenshot failed")
    }
    let window = ui.window;
    let (canvas, image) = (ui.documents[0].container, ui.documents[0].image);
    drop(ui);
    // Both themes paint the canvas and the page margin; no light gray is left in dark mode.
    for (expected, shot) in [(0x16181Bu32, "window-dark.png"), (0xE8EAED, "window-light.png")] {
        actions["theme"].trigger();
        QCoreApplication::process_events_0a();
        let viewport = canvas.viewport().grab_0a().to_image();
        let margin = image.grab_0a().to_image();
        let found = [
            viewport.pixel_2a(2, viewport.height() - 3) & 0xffffff,
            margin.pixel_2a(2, 2) & 0xffffff,
        ];
        if found != [expected; 2] {
            bail!("{shot}: canvas {:06X}/{:06X}, expected {expected:06X}", found[0], found[1])
        }
        if !window.grab_0a().save_q_string(&qs(output.join(shot).to_string_lossy())) {
            bail!("Screenshot failed")
        }
    }
    forms_ui::smoke(state, output, actions)?;
    pages_ui::smoke(state, output, actions)?;
    information_ui::smoke(state, output, actions)?;
    printing_ui::smoke(state, output, actions)?;
    security_ui::smoke(state, output, actions)?;
    bookmarks_ui::smoke(state, output, actions)?;
    layers_ui::smoke(state, output, actions)?;
    create_ui::smoke(state, output, actions)?;
    ocr_ui::smoke(state, output, actions)?;
    exports_ui::smoke(state, output, actions)?;
    exports_ui::smoke_office(state, output, actions)?;
    pdfa_ui::smoke(state, output, actions)?;
    editing_ui::smoke(state, output, actions)?;
    images_ui::smoke(state, output, actions)?;
    links_ui::smoke(state, output, actions)?;
    stamping_ui::smoke(state, output, actions)?;
    let mut ui = state.borrow_mut();
    ui.documents[0].doc.add_blank_page(100.0, 100.0)?;
    drop(ui);
    qt_gui::QGuiApplication::set_quit_on_last_window_closed(false);
    // Exercise the real C++ close event, Rust guard, and Qt modal buttons.
    let cancelled = close_with_answer(window, Answer::Cancel);
    if cancelled || !window.is_visible() || !state.borrow().documents[0].doc.is_modified() {
        bail!("Cancel failed to preserve the edited document")
    }
    if !close_with_answer(window, Answer::Save) {
        bail!("Save did not allow closing")
    }
    if Document::open(&output.join("edited.pdf"), None)?.page_count()? != 4 {
        bail!("Close prompt did not save the pending edit")
    }
    window.show();
    state.borrow_mut().documents[0]
        .doc
        .add_blank_page(100.0, 100.0)?;
    if !close_with_answer(window, Answer::Discard) {
        bail!("Discard did not allow closing")
    }
    if Document::open(&output.join("edited.pdf"), None)?.page_count()? != 4 {
        bail!("Discard unexpectedly saved the pending edit")
    }
    atomic_write(
        &output.join("native-workflow.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true,"native":"Rust + Qt 5 + MuPDF","ribbonCommands": ["new","insert blank","rotate","undo","redo","duplicate"],
            "savedAndReopened":true,"pagesBeforeCloseChecks":3,"pagesAfterSavePrompt":4,"originalThemesAndIcons":true,
            "closePrompts":["cancel preserved edits","save wrote pending edit","discard left file unchanged"],
            "forms":"native drawing, inline typing, Enter/Escape, checkbox/radio clicks, properties, save/reopen",
            "limitations":["Signing is not available yet", "X11 smoke test; Wayland unverified"]
        }))?,
    )?;
    Ok(())
}
/// Runs `run` while answering the first message box with `answer`; returns
/// that message box's text.
unsafe fn answer_message(window: Ptr<QMainWindow>, answer: Answer, run: impl FnOnce()) -> String {
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let text = Rc::new(RefCell::new(String::new()));
    let seen = text.clone();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        let message = modal.as_ptr().dynamic_cast::<QMessageBox>();
        if !message.is_null() {
            let button = message.button(answer);
            if !button.is_null() {
                timer_ptr.stop();
                *seen.borrow_mut() = message.text().to_std_string();
                button.click();
            }
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(30);
    run();
    timer.stop();
    let result = text.borrow().clone();
    result
}
/// Window-level checks: title, Find, read-only command states, Edit Links
/// after closing the last tab, tab close Cancel, named quit prompt, About.
/// Runs first, with no documents open, and leaves none open.
unsafe fn smoke_shell(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use anyhow::ensure;
    use pages_ui::{drive, Step};
    let window = state.borrow().window;
    let mut fixture = Document::blank()?;
    fixture.add_text(0, 50., 70., 12., "Needle one")?;
    fixture.add_blank_page(595., 842.)?;
    fixture.add_blank_page(595., 842.)?;
    fixture.add_text(2, 50., 70., 12., "needle two")?;
    let shell = output.join("shell-a.pdf");
    fixture.save(&shell)?;
    state.borrow_mut().open_path(&shell)?;
    ensure!(
        window.window_title().to_std_string() == "shell-a.pdf - Axentra PDF",
        "Window title does not name the document: {}",
        window.window_title().to_std_string()
    );
    let page = || state.borrow().documents[0].page;
    for expected in [2, 0] {
        drive(window, actions["find"], vec![Step { title: "Find text", input: Some("needle"), ..Step::default() }])?;
        ensure!(page() == expected, "Find stayed on page {} instead of moving to {}", page() + 1, expected + 1);
    }
    // A signature field: read-only, so annotate/redact commands are disabled.
    let mut signed = mupdf::pdf::PdfDocument::new();
    signed.new_page((300.0, 300.0))?;
    let mut root = signed.trailer()?.get_dict("Root")?.context("catalog")?;
    let mut field = signed.new_dict()?;
    field.dict_put("FT", signed.new_name("Sig")?)?;
    field.dict_put("V", signed.new_dict()?)?;
    let mut fields = signed.new_array()?;
    fields.array_push(field)?;
    let mut form = signed.new_dict()?;
    form.dict_put("Fields", fields)?;
    root.dict_put("AcroForm", form)?;
    let mut bytes = Vec::new();
    signed.write_to(&mut bytes)?;
    atomic_write(&output.join("shell-signed.pdf"), &bytes)?;
    state.borrow_mut().open_path(&output.join("shell-signed.pdf"))?;
    for id in ["note", "highlight", "mark-redact", "apply-redact", "clear-redact"] {
        ensure!(!actions[id].is_enabled(), "{id} is enabled on a signed document");
    }
    ensure!(actions["to-text"].is_enabled(), "Export disabled although copying is allowed");
    actions["close"].trigger();
    actions["close"].trigger();
    ensure!(state.borrow().documents.is_empty(), "Shell fixtures did not close");
    // Edit Links on the only tab, then close it: the highlight frames die with
    // the page and must not be touched again by the next refresh.
    let mut linked = Document::blank()?;
    linked.add_page_link(0, mupdf::Rect::new(50., 50., 200., 80.), axentra_pdf::links::LinkTarget::Web("https://example.com".into()))?;
    linked.save(&output.join("shell-link.pdf"))?;
    state.borrow_mut().open_path(&output.join("shell-link.pdf"))?;
    actions["edit-links"].trigger();
    ensure!(!state.borrow().link_highlights.is_empty(), "Edit Links shows no link frames");
    actions["close"].trigger();
    ensure!(
        state.borrow().link_highlights.is_empty() && state.borrow().link_tool.is_none(),
        "Link frames outlived their closed tab"
    );
    actions["new"].trigger();
    actions["close"].trigger();
    // Tab close button + Cancel on a background tab: the window must show
    // that tab's own page count afterwards.
    state.borrow_mut().open_path(&shell)?;
    actions["new"].trigger();
    state.borrow_mut().documents[1].doc.add_text(0, 50., 70., 12., "Unsaved")?;
    state.borrow().tabs.set_current_index(0);
    {
        let mut ui = state.borrow_mut();
        ui.documents[0].page = 2;
        ui.refresh()?;
    }
    let tabs = state.borrow().tabs;
    let close_button = tabs
        .tab_bar()
        .tab_button(1, q_tab_bar::ButtonPosition::RightSide)
        .dynamic_cast::<QAbstractButton>();
    ensure!(!close_button.is_null(), "Tab has no close button");
    answer_message(window, Answer::Cancel, || close_button.click());
    {
        let ui = state.borrow();
        let status = ui.status.text().to_std_string();
        ensure!(
            ui.tabs.current_index() == 1 && status.starts_with("Page 1 of 1"),
            "After Cancel the window shows stale state: {status}"
        );
    }
    // Quit prompt: switches to the unsaved document and names it.
    tabs.set_current_index(0);
    qt_gui::QGuiApplication::set_quit_on_last_window_closed(false);
    let mut closed = true;
    let text = answer_message(window, Answer::Cancel, || closed = window.close());
    ensure!(!closed && window.is_visible(), "Cancel on quit closed the window");
    ensure!(
        state.borrow().tabs.current_index() == 1 && text.contains("\"Untitled.pdf\""),
        "Quit prompt did not show and name the unsaved document: {text}"
    );
    answer_message(window, Answer::Discard, || actions["close"].trigger());
    actions["close"].trigger();
    ensure!(state.borrow().documents.is_empty(), "Shell documents did not close");
    let about = answer_message(window, Answer::Ok, || actions["about"].trigger());
    ensure!(
        about.contains(&format!("Axentra PDF {}", env!("CARGO_PKG_VERSION"))),
        "About does not show the version: {about}"
    );
    qt_gui::QGuiApplication::set_quit_on_last_window_closed(true);
    Ok(())
}
unsafe fn close_with_answer(window: Ptr<QMainWindow>, answer: Answer) -> bool {
    let timer = QTimer::new_1a(window);
    let timer_ptr = timer.as_ptr();
    let slot = SlotNoArgs::new(window, move || {
        let modal = QApplication::active_modal_widget();
        if modal.is_null() {
            return;
        }
        let message = modal.as_ptr().dynamic_cast::<QMessageBox>();
        if !message.is_null() {
            let button = message.button(answer);
            if !button.is_null() {
                timer_ptr.stop();
                button.click();
            }
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(30);
    let accepted = window.close();
    timer.stop();
    accepted
}
