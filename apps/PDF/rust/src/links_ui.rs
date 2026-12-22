//! Original Add/Edit Link dialog, rectangle tools and confirmed link navigation.
use super::*;
use anyhow::ensure;
use axentra_pdf::{
    document::Operation,
    links::{LinkNavigation, LinkTarget, PageLink},
};
use mupdf::{DestinationKind, Rect};
use qt_core::{Key, QUrl, WidgetAttribute};

unsafe fn place(widget: Ptr<QWidget>, rect: Rect, scale: f32) {
    widget.set_geometry_4a(
        (rect.x0 * scale + 16.).round() as i32,
        (rect.y0 * scale + 16.).round() as i32,
        (rect.width() * scale).round().max(1.) as i32,
        (rect.height() * scale).round().max(1.) as i32,
    );
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive_with, Step};
    use qt_core::{q_event::Type, KeyboardModifier, MouseButton, QPointF};
    use qt_gui::{QKeyEvent, QMouseEvent};
    let window = state.borrow().window;
    let mut doc = Document::blank()?;
    doc.add_blank_page(595., 842.)?;
    doc.add_text(0, 72., 100., 16., "Go to page two")?;
    doc.add_text(0, 72., 210., 16., "Example web address")?;
    doc.add_text(1, 72., 100., 16., "Link target page")?;
    doc.save(&output.join("links-before.pdf"))?;
    state.borrow_mut().add_document(doc)?;
    unsafe fn mouse(state: &Shared, kind: Type, x: f32, y: f32) -> Result<()> {
        let ui = state.borrow();
        let tab = &ui.documents[ui.current()?];
        let target = tab.image;
        let pos = QPointF::new_2a((x * tab.scale + 16.) as f64, (y * tab.scale + 16.) as f64);
        drop(ui);
        let event = QMouseEvent::new_5a(
            kind,
            &pos,
            MouseButton::LeftButton,
            MouseButton::LeftButton.to_int().into(),
            KeyboardModifier::NoModifier.to_int().into(),
        );
        QCoreApplication::send_event(target, &event);
        Ok(())
    }
    unsafe fn draw(state: &Shared, rect: Rect) -> Result<()> {
        mouse(state, Type::MouseButtonPress, rect.x0, rect.y0)?;
        mouse(state, Type::MouseMove, rect.x1, rect.y1)?;
        mouse(state, Type::MouseButtonRelease, rect.x1, rect.y1)
    }
    actions["add-link"].trigger();
    drive_with(
        window,
        vec![Step {
            title: "Add Link",
            number: Some(("LinkPage", 2)),
            ..Step::default()
        }],
        || draw(state, Rect::new(70., 80., 260., 110.)),
    )?;
    drive_with(
        window,
        vec![Step {
            title: "Add Link",
            radios: vec!["LinkWeb"],
            texts: vec![(
                "LinkAddress",
                "https://example.com/axentra?source=pdf".into(),
            )],
            ..Step::default()
        }],
        || draw(state, Rect::new(70., 190., 300., 220.)),
    )?;
    drive_with(
        window,
        vec![Step {
            title: "Add Link",
            cancel: true,
            ..Step::default()
        }],
        || draw(state, Rect::new(70., 300., 300., 330.)),
    )?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ensure!(
            ui.documents[i].doc.page_links(0)?.len() == 2,
            "Native link creation or Cancel failed"
        );
        ui.documents[i].doc.save(&output.join("links-added.pdf"))?;
    }
    // Escape restores ordinary link following.
    let widget = {
        let ui = state.borrow();
        ui.documents[ui.current()?].image
    };
    let esc = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
        Type::KeyPress,
        Key::KeyEscape.to_int(),
        KeyboardModifier::NoModifier.to_int().into(),
    );
    QCoreApplication::send_event(widget, &esc);
    ensure!(
        state.borrow().link_tool.is_none(),
        "Link placement did not stop"
    );
    mouse(state, Type::MouseButtonPress, 100., 95.)?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ensure!(ui.documents[i].page == 1, "Internal link did not navigate");
        ui.documents[i].page = 0;
        ui.refresh()?;
    }
    // The original browser confirmation must be reached; declining opens nothing.
    {
        let timer = QTimer::new_1a(window);
        let ptr = timer.as_ptr();
        let confirmed = Rc::new(std::cell::Cell::new(false));
        let reached = confirmed.clone();
        let slot = SlotNoArgs::new(window, move || {
            let modal = QApplication::active_modal_widget();
            if modal.is_null() || modal.window_title().to_std_string() != "Open Link" {
                return;
            }
            let box_ = modal.as_ptr().dynamic_cast::<QMessageBox>();
            assert!(box_
                .text()
                .to_std_string()
                .contains("https://example.com/axentra?source=pdf"));
            ptr.stop();
            reached.set(true);
            box_.button(Answer::No).click();
        });
        timer.timeout().connect(&slot);
        timer.start_1a(20);
        mouse(state, Type::MouseButtonPress, 100., 205.)?;
        timer.stop();
        ensure!(confirmed.get(), "Web link confirmation missing");
    }
    actions["edit-links"].trigger();
    drive_with(
        window,
        vec![Step {
            title: "Edit Link",
            radios: vec!["LinkWeb"],
            texts: vec![("LinkAddress", "https://example.com/updated".into())],
            ..Step::default()
        }],
        || mouse(state, Type::MouseButtonPress, 100., 95.),
    )?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ui.documents[i]
            .doc
            .save(&output.join("links-updated.pdf"))?;
        ui.window
            .find_child::<QTabWidget>("Ribbon")
            .unwrap()
            .set_current_index(2);
        ui.window
            .grab_0a()
            .save_q_string(&qs(output.join("link-tools.png").to_string_lossy()));
    }
    {
        let timer = QTimer::new_1a(window);
        let ptr = timer.as_ptr();
        let reached = Rc::new(std::cell::Cell::new(false));
        let result = reached.clone();
        let screenshot = output.join("link-dialog.png");
        let slot = SlotNoArgs::new(window, move || {
            let modal = QApplication::active_modal_widget();
            if modal.is_null() || modal.window_title().to_std_string() != "Edit Link" {
                return;
            }
            modal
                .grab_0a()
                .save_q_string(&qs(screenshot.to_string_lossy()));
            ptr.stop();
            result.set(true);
            modal
                .find_child::<QPushButton>("DeletePageLink")
                .unwrap()
                .click();
        });
        timer.timeout().connect(&slot);
        timer.start_1a(20);
        mouse(state, Type::MouseButtonPress, 100., 205.)?;
        timer.stop();
        ensure!(reached.get(), "Delete Link button missing");
    }
    {
        let ui = state.borrow();
        ensure!(
            ui.documents[ui.current()?].doc.page_links(0)?.len() == 1,
            "Link deletion failed"
        );
    }
    actions["undo"].trigger();
    {
        let ui = state.borrow();
        ensure!(
            ui.documents[ui.current()?].doc.page_links(0)?.len() == 2,
            "Link undo failed"
        );
    }
    actions["redo"].trigger();
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ensure!(
            ui.documents[i].doc.page_links(0)?.len() == 1,
            "Link redo failed"
        );
        ui.documents[i]
            .doc
            .save(&output.join("links-deleted.pdf"))?;
        ui.link_tool = None;
    }
    actions["close"].trigger();
    // A cropped, rotated page uses the same displayed coordinates for draw and edit.
    let mut doc = Document::open(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/editing/mixed-rotated.pdf"),
        None,
    )?;
    doc.save(&output.join("links-rotated-before.pdf"))?;
    state.borrow_mut().add_document(doc)?;
    actions["add-link"].trigger();
    drive_with(
        window,
        vec![Step {
            title: "Add Link",
            radios: vec!["LinkWeb"],
            texts: vec![("LinkAddress", "https://example.com/rotated".into())],
            ..Step::default()
        }],
        || draw(state, Rect::new(40., 40., 240., 80.)),
    )?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        let link = ui.documents[i].doc.page_links(0)?[0].clone();
        ensure!(
            link.rect == Rect::new(40., 40., 240., 80.),
            "Rotated link coordinates changed"
        );
        ui.documents[i]
            .doc
            .save(&output.join("links-rotated.pdf"))?;
        ui.link_tool = None;
    }
    actions["close"].trigger();
    atomic_write(&output.join("links-native.json"),br#"{"ok":true,"checks":10,"workflows":["Add Link rectangle and page selection","web address radio button","Cancel preserves link count","Escape exits placement","internal page navigation","web confirmation declined","Edit Link address","Delete Link button","undo and redo","cropped rotated page coordinates"]}"#)?;
    Ok(())
}
impl Desktop {
    pub(super) unsafe fn cancel_link_drag(&mut self) {
        self.link_drag = None;
        if let Some(band) = self.link_band.take() {
            band.hide();
            band.delete_later();
        }
    }
    pub(super) unsafe fn refresh_link_highlights(&mut self) -> Result<()> {
        for widget in self.link_highlights.drain(..) {
            widget.hide();
            widget.delete_later();
        }
        if self.link_tool != Some(false) {
            return Ok(());
        }
        let Ok(index) = self.current() else {
            return Ok(());
        };
        let tab = &self.documents[index];
        for link in tab.doc.page_links(tab.page)? {
            let frame = QFrame::new_1a(tab.image);
            frame.set_attribute_2a(WidgetAttribute::WATransparentForMouseEvents, true);
            frame.set_style_sheet(&qs(
                "QFrame { border:1px solid rgba(15,118,110,160); background:rgba(15,118,110,20); }",
            ));
            place(frame.as_ptr().static_upcast(), link.rect, tab.scale);
            frame.show();
            self.link_highlights.push(frame.as_ptr().static_upcast());
        }
        Ok(())
    }
    pub(super) unsafe fn start_link_tool(&mut self, add: bool) -> Result<()> {
        let index = self.current()?;
        self.documents[index].doc.require(Operation::Modify)?;
        self.form_tool = None;
        self.text_editing = false;
        self.image_tool = None;
        self.cancel_form_drag();
        self.cancel_image_drag();
        self.cancel_link_drag();
        self.link_tool = if self.link_tool == Some(add) {
            None
        } else {
            Some(add)
        };
        self.refresh()?;
        if let Some(add) = self.link_tool {
            self.status.set_text(&qs(if add {
                "Drag a rectangle to create a link. Esc cancels."
            } else {
                "Click a link to change or delete it. Esc exits."
            }));
        }
        Ok(())
    }
    unsafe fn edit_link_dialog(
        &mut self,
        index: usize,
        rect: Rect,
        selected: Option<PageLink>,
    ) -> Result<()> {
        let dialog = QDialog::new_1a(self.window);
        dialog.set_window_title(&qs(if selected.is_some() {
            "Edit Link"
        } else {
            "Add Link"
        }));
        dialog.resize_2a(460, 0);
        let form = QFormLayout::new_1a(&dialog);
        let page_radio =
            QRadioButton::from_q_string_q_widget(&qs("Go to a page in this document"), &dialog);
        page_radio.set_object_name(&qs("LinkGoTo"));
        let web = QRadioButton::from_q_string_q_widget(&qs("Open a web page"), &dialog);
        web.set_object_name(&qs("LinkWeb"));
        let page = QSpinBox::new_1a(&dialog);
        page.set_object_name(&qs("LinkPage"));
        page.set_range(1, self.documents[index].doc.page_count()? as i32);
        let address = QLineEdit::from_q_widget(&dialog);
        address.set_object_name(&qs("LinkAddress"));
        address.set_placeholder_text(&qs("https://"));
        page_radio.set_checked(true);
        if let Some(link) = &selected {
            match self.documents[index].doc.link_navigation(link)? {
                LinkNavigation::Web(uri) => {
                    web.set_checked(true);
                    address.set_text(&qs(uri));
                }
                LinkNavigation::Page { page: target, .. } => page.set_value(target as i32 + 1),
                _ => {
                    if let Some(mupdf::pdf::LinkAction::Action(mupdf::pdf::PdfAction::Uri(uri))) =
                        &link.action
                    {
                        web.set_checked(true);
                        address.set_text(&qs(uri));
                    }
                }
            }
        }
        form.add_row_q_widget(&page_radio);
        form.add_row_q_string_q_widget(&qs("Page:"), &page);
        form.add_row_q_widget(&web);
        form.add_row_q_string_q_widget(&qs("Address:"), &address);
        let buttons = QDialogButtonBox::from_q_widget(&dialog);
        buttons.set_object_name(&qs("PageDialogButtons"));
        buttons.set_standard_buttons(
            q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
        );
        let parent = dialog.as_ptr();
        let yes = SlotNoArgs::new(&dialog, move || parent.accept());
        let no = SlotNoArgs::new(&dialog, move || parent.reject());
        buttons.accepted().connect(&yes);
        buttons.rejected().connect(&no);
        let deleted = Rc::new(std::cell::Cell::new(false));
        let removed = deleted.clone();
        let remove = SlotNoArgs::new(&dialog, move || {
            removed.set(true);
            parent.accept();
        });
        if selected.is_some() {
            let button = buttons.add_button_q_string_button_role(
                &qs("Delete Link"),
                q_dialog_button_box::ButtonRole::DestructiveRole,
            );
            button.set_object_name(&qs("DeletePageLink"));
            button.clicked().connect(&remove);
        }
        form.add_row_q_widget(&buttons);
        if pages_ui::run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
            return Ok(());
        }
        let current_page = self.documents[index].page;
        let doc = &mut self.documents[index].doc;
        if deleted.get() {
            doc.delete_page_link(selected.as_ref().context("No link selected")?)?;
        } else {
            let target = if web.is_checked() {
                LinkTarget::Web(address.text().to_std_string().trim().into())
            } else {
                LinkTarget::Page(page.value() as usize - 1)
            };
            if let Some(link) = &selected {
                doc.update_page_link(link, target)?;
            } else {
                doc.add_page_link(current_page, rect, target)?;
            }
        }
        Ok(())
    }
    unsafe fn follow_page_link(&mut self, index: usize, link: &PageLink) -> Result<()> {
        match self.documents[index].doc.link_navigation(link)? {
            LinkNavigation::Page { page, view } => {
                self.documents[index].page = page;
                self.refresh()?;
                let tab = &self.documents[index];
                let top = match view {
                    DestinationKind::XYZ { top, .. }
                    | DestinationKind::FitH { top }
                    | DestinationKind::FitBH { top } => top,
                    _ => Some(0.),
                };
                if let Some(top) = top {
                    if top.is_finite() {
                        tab.container
                            .vertical_scroll_bar()
                            .set_value((top * tab.scale).round() as i32);
                    }
                }
            }
            LinkNavigation::Web(uri) => {
                if QMessageBox::question_q_widget2_q_string_q_flags_standard_button_standard_button(
                    self.window,
                    &qs("Open Link"),
                    &qs(format!("Open this address in your browser?\n\n{uri}")),
                    Answer::Yes | Answer::No,
                    Answer::No,
                ) == Answer::Yes
                {
                    ensure!(
                        qt_gui::QDesktopServices::open_url(&QUrl::new_1a(&qs(uri))),
                        "Could not open the address in your browser"
                    );
                }
            }
            LinkNavigation::File(path) => self.open_path(&path)?,
            LinkNavigation::Unsupported => self
                .status
                .set_text(&qs("This link target cannot be opened.")),
        }
        Ok(())
    }
    pub(super) unsafe fn link_input(
        &mut self,
        watched: *mut QWidget,
        kind: i32,
        x: f64,
        y: f64,
        button: i32,
    ) -> Result<bool> {
        let Ok(index) = self.current() else {
            return Ok(false);
        };
        let tab = &self.documents[index];
        if watched as *const QWidget != tab.image.static_upcast::<QWidget>().as_raw_ptr() {
            return Ok(false);
        }
        if kind == 4 && x as i32 == Key::KeyEscape.to_int() && self.link_tool.is_some() {
            self.link_tool = None;
            self.refresh()?;
            return Ok(true);
        }
        if !(1..=3).contains(&kind) {
            return Ok(false);
        }
        let (x, y) = ((x as f32 - 16.) / tab.scale, (y as f32 - 16.) / tab.scale);
        if self.link_tool == Some(true) {
            let bounds = tab.doc.page_bounds(tab.page)?;
            if kind == 1
                && button == 1
                && x >= bounds.x0
                && y >= bounds.y0
                && x <= bounds.x1
                && y <= bounds.y1
            {
                self.link_drag = Some((x, y));
                let band = QRubberBand::new_2a(q_rubber_band::Shape::Rectangle, tab.image);
                self.link_band = Some(band.as_ptr());
                band.show();
                return Ok(true);
            }
            if let Some((a, b)) = self.link_drag {
                let (x, y) = (x.clamp(bounds.x0, bounds.x1), y.clamp(bounds.y0, bounds.y1));
                let rect = Rect::new(a.min(x), b.min(y), a.max(x), b.max(y));
                if kind == 2 {
                    if let Some(band) = self.link_band {
                        place(band.static_upcast(), rect, tab.scale);
                    }
                }
                if kind == 3 && button == 1 {
                    self.cancel_link_drag();
                    if rect.width() >= 3. && rect.height() >= 3. {
                        self.edit_link_dialog(index, rect, None)?;
                    }
                    self.refresh()?;
                }
            }
            return Ok(true);
        }
        if kind == 1 && button == 1 {
            if let Some(link) = tab
                .doc
                .page_links(tab.page)?
                .into_iter()
                .rev()
                .find(|link| {
                    x >= link.rect.x0 && x <= link.rect.x1 && y >= link.rect.y0 && y <= link.rect.y1
                })
            {
                if self.link_tool == Some(false) {
                    self.edit_link_dialog(index, link.rect, Some(link))?;
                    self.refresh()?;
                } else {
                    self.follow_page_link(index, &link)?;
                }
                return Ok(true);
            }
        }
        Ok(self.link_tool.is_some())
    }
}
