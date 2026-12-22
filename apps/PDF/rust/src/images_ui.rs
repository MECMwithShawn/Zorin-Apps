//! The existing Add Image placement tool and Edit Images context menu.
use super::*;
use axentra_pdf::{
    document::Operation,
    images::{read_image, PageImage},
};
use mupdf::{Image, Rect};
use qt_core::{Key, QPoint};

const FILTER: &str = "Images (*.png *.jpg *.jpeg *.webp *.bmp *.tif *.tiff *.gif *.pnm *.pbm *.pgm *.ppm *.jpx *.jp2);;All files (*)";
pub(super) enum ImageTool {
    Add { bytes: Vec<u8>, ratio: f32 },
    Edit,
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive, drive_with, Step};
    use anyhow::ensure;
    use qt_core::{q_event::Type, KeyboardModifier, MouseButton, QPointF};
    use qt_gui::{QKeyEvent, QMouseEvent};
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/images");
    let window = state.borrow().window;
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
    unsafe fn choose(
        state: &Shared,
        name: &'static str,
        screenshot: Option<PathBuf>,
    ) -> Result<()> {
        let window = state.borrow().window;
        let timer = QTimer::new_1a(window);
        let timer_ptr = timer.as_ptr();
        let reached = Rc::new(std::cell::Cell::new(false));
        let result = reached.clone();
        let slot = SlotNoArgs::new(window, move || {
            let popup = QApplication::active_popup_widget();
            if popup.is_null() || popup.object_name().to_std_string() != "PageImageMenu" {
                return;
            }
            let menu = popup.as_ptr().dynamic_cast::<QMenu>();
            let action = menu.find_child::<QAction>(name).unwrap();
            assert!(
                action.is_enabled(),
                "Requested image menu command is disabled"
            );
            menu.set_active_action(action);
            if let Some(path) = &screenshot {
                menu.grab_0a().save_q_string(&qs(path.to_string_lossy()));
            }
            timer_ptr.stop();
            result.set(true);
            let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
                Type::KeyPress,
                Key::KeyReturn.to_int(),
                KeyboardModifier::NoModifier.to_int().into(),
            );
            QCoreApplication::send_event(menu, &event);
        });
        timer.timeout().connect(&slot);
        timer.start_1a(20);
        mouse(state, Type::MouseButtonPress, 100., 120.)?;
        timer.stop();
        ensure!(reached.get(), "Image menu was not reached");
        Ok(())
    }
    actions["new"].trigger();
    drive(
        window,
        actions["add-image"],
        vec![Step {
            title: "Add Image",
            file: Some(fixtures.join("quadrants.png")),
            ..Step::default()
        }],
    )?;
    mouse(state, Type::MouseButtonPress, 72., 100.)?;
    mouse(state, Type::MouseButtonRelease, 72., 100.)?;
    mouse(state, Type::MouseButtonPress, 300., 300.)?;
    mouse(state, Type::MouseMove, 500., 500.)?;
    mouse(state, Type::MouseButtonRelease, 500., 500.)?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        let frames = ui.documents[i].doc.page_images(0)?;
        ensure!(
            frames.len() == 2
                && (frames[0].rect.width() - 200.).abs() < 0.1
                && (frames[1].rect.y0 - 350.).abs() < 0.1,
            "Click/drag placement lost image proportions"
        );
        ui.documents[i]
            .doc
            .save(&output.join("images-inserted.pdf"))?;
        ui.window
            .find_child::<QTabWidget>("Ribbon")
            .unwrap()
            .set_current_index(2);
        ui.window
            .grab_0a()
            .save_q_string(&qs(output.join("image-tools.png").to_string_lossy()));
    }
    // Escape clears placement without committing an in-progress drag.
    mouse(state, Type::MouseButtonPress, 20., 600.)?;
    let target = {
        let ui = state.borrow();
        ui.documents[ui.current()?].image
    };
    let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
        Type::KeyPress,
        Key::KeyEscape.to_int(),
        KeyboardModifier::NoModifier.to_int().into(),
    );
    QCoreApplication::send_event(target, &event);
    ensure!(
        state.borrow().image_tool.is_none(),
        "Escape did not exit image placement"
    );
    actions["close"].trigger();

    state.borrow_mut().open_path(&fixtures.join("shared.pdf"))?;
    actions["edit-images"].trigger();
    drive_with(
        window,
        vec![Step {
            title: "Save Image",
            file: Some(output.join("image-extracted.png")),
            ..Step::default()
        }],
        || choose(state, "SavePageImage", Some(output.join("image-menu.png"))),
    )?;
    ensure!(
        Image::from_bytes(&std::fs::read(output.join("image-extracted.png"))?)?.width() == 16,
        "Image extraction dialog failed"
    );
    drive_with(
        window,
        vec![Step {
            title: "Replace Image",
            file: Some(fixtures.join("replacement.png")),
            ..Step::default()
        }],
        || choose(state, "ReplacePageImage", None),
    )?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ui.documents[i]
            .doc
            .save(&output.join("images-replaced.pdf"))?;
        ensure!(
            ui.documents[i].doc.page_images(0)?[0].xref
                == ui.documents[i].doc.page_images(1)?[0].xref,
            "Shared image identity changed"
        );
    }
    choose(state, "DeletePageImage", None)?;
    {
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ensure!(
            ui.documents[i].doc.page_images(0)?.is_empty()
                && ui.documents[i].doc.page_images(1)?.is_empty(),
            "Delete did not clear shared image appearances"
        );
        ui.documents[i]
            .doc
            .save(&output.join("images-deleted.pdf"))?;
    }
    actions["undo"].trigger();
    {
        let ui = state.borrow();
        ensure!(
            ui.documents[ui.current()?].doc.page_images(0)?.len() == 1,
            "Image undo failed"
        );
    }
    actions["redo"].trigger();
    {
        let ui = state.borrow();
        ensure!(
            ui.documents[ui.current()?].doc.page_images(0)?.is_empty(),
            "Image redo failed"
        );
    }
    actions["close"].trigger();

    for (name, destination) in [
        ("nested.pdf", "images-nested.pdf"),
        ("cmyk.pdf", "images-cmyk.pdf"),
    ] {
        state.borrow_mut().open_path(&fixtures.join(name))?;
        state.borrow_mut().image_tool = Some(ImageTool::Edit);
        if name == "cmyk.pdf" {
            drive_with(
                window,
                vec![Step {
                    title: "Save Image",
                    file: Some(output.join("image-cmyk.jpg")),
                    ..Step::default()
                }],
                || choose(state, "SavePageImage", None),
            )?;
            let ui = state.borrow();
            ui.documents[ui.current()?].doc.export_office(
                &[0],
                axentra_pdf::office_exports::OfficeFormat::Word,
                &output.join("image-cmyk.docx"),
                |_, _| true,
            )?;
        }
        drive_with(
            window,
            vec![Step {
                title: "Replace Image",
                file: Some(fixtures.join("replacement.png")),
                ..Step::default()
            }],
            || choose(state, "ReplacePageImage", None),
        )?;
        let mut ui = state.borrow_mut();
        let i = ui.current()?;
        ui.documents[i].doc.save(&output.join(destination))?;
        drop(ui);
        actions["close"].trigger();
    }
    // Display a copy-restricted document; extraction must stay disabled in its menu.
    {
        use axentra_pdf::security::{SecurityMethod, SecuritySettings};
        use mupdf::pdf::Permission;
        let mut doc = Document::open(&fixtures.join("shared.pdf"), None)?;
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: Zeroizing::new("reader".into()),
            permissions_password: Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })?;
        state
            .borrow_mut()
            .add_document(Document::from_bytes(&doc.snapshot()?, Some("reader"))?)?;
        state.borrow_mut().image_tool = Some(ImageTool::Edit);
        let timer = QTimer::new_1a(window);
        let ptr = timer.as_ptr();
        let reached = Rc::new(std::cell::Cell::new(false));
        let result = reached.clone();
        let slot = SlotNoArgs::new(window, move || {
            let popup = QApplication::active_popup_widget();
            if popup.is_null() || popup.object_name().to_std_string() != "PageImageMenu" {
                return;
            }
            for name in ["SavePageImage", "ReplacePageImage", "DeletePageImage"] {
                assert!(!popup.find_child::<QAction>(name).unwrap().is_enabled());
            }
            result.set(true);
            ptr.stop();
            popup.close();
        });
        timer.timeout().connect(&slot);
        timer.start_1a(20);
        mouse(state, Type::MouseButtonPress, 100., 120.)?;
        timer.stop();
        ensure!(reached.get(), "Restricted image menu missing");
        state.borrow_mut().image_tool = None;
        actions["close"].trigger();
    }
    atomic_write(&output.join("images-native.json"), br#"{"ok":true,"checks":12,"workflows":["Add Image chooser","click placement","drag placement preserves aspect ratio","Escape cancels unfinished placement","Save Image menu and chooser","Replace Image menu and chooser","shared image appearances","Delete Image menu","undo and redo","nested form XObject","CMYK extraction and Word export","restricted menu permissions"]}"#)?;
    Ok(())
}
impl Desktop {
    pub(super) unsafe fn cancel_image_drag(&mut self) {
        self.image_drag = None;
        if let Some(band) = self.image_band.take() {
            band.hide();
            band.delete_later();
        }
    }
    pub(super) unsafe fn start_image_tool(&mut self, add: bool) -> Result<()> {
        let index = self.current()?;
        if add {
            self.documents[index].doc.require(Operation::Modify)?;
        }
        self.cancel_image_drag();
        self.form_tool = None;
        self.cancel_form_drag();
        self.text_editing = false;
        if add {
            let path = QFileDialog::get_open_file_name_4a(
                self.window,
                &qs("Add Image"),
                &qs(""),
                &qs(FILTER),
            )
            .to_std_string();
            self.image_tool = None;
            if !path.is_empty() {
                let bytes = read_image(Path::new(&path))?;
                let image = Image::from_bytes(&bytes)?;
                self.image_tool = Some(ImageTool::Add {
                    ratio: image.height() as f32 / image.width() as f32,
                    bytes,
                });
            }
        } else {
            self.image_tool = if matches!(self.image_tool, Some(ImageTool::Edit)) {
                None
            } else {
                Some(ImageTool::Edit)
            };
        }
        self.refresh()?;
        match self.image_tool {
            Some(ImageTool::Add { .. }) => self.status.set_text(&qs("Click or drag on the page to place the image. Esc cancels.")),
            Some(ImageTool::Edit) => self.status.set_text(&qs("Click an image to replace, save or delete it. Shared copies change together. Esc exits.")),
            None => {},
        }
        Ok(())
    }
    unsafe fn image_outline(&mut self, rect: Rect, index: usize) {
        let tab = &self.documents[index];
        let band = if let Some(band) = self.image_band {
            band
        } else {
            let band = QRubberBand::new_2a(q_rubber_band::Shape::Rectangle, tab.image);
            self.image_band = Some(band.as_ptr());
            band.as_ptr()
        };
        band.set_geometry_4a(
            (rect.x0 * tab.scale + 16.).round() as i32,
            (rect.y0 * tab.scale + 16.).round() as i32,
            (rect.width() * tab.scale).round().max(1.) as i32,
            (rect.height() * tab.scale).round().max(1.) as i32,
        );
        band.show();
    }
    unsafe fn image_menu(&mut self, selected: PageImage, index: usize) -> Result<()> {
        self.image_outline(selected.rect, index);
        let menu = QMenu::from_q_widget(self.window);
        menu.set_object_name(&qs("PageImageMenu"));
        let replace = menu.add_action_q_icon_q_string(&icon("edit-image"), &qs("Replace Image…"));
        replace.set_object_name(&qs("ReplacePageImage"));
        let save = menu.add_action_q_icon_q_string(&icon("export"), &qs("Save Image As…"));
        save.set_object_name(&qs("SavePageImage"));
        menu.add_separator();
        let delete = menu.add_action_q_icon_q_string(&icon("trash"), &qs("Delete Image"));
        delete.set_object_name(&qs("DeletePageImage"));
        let tab = &self.documents[index];
        let can_edit = !tab.doc.has_signature() && tab.doc.allows(Operation::Modify);
        replace.set_enabled(can_edit);
        delete.set_enabled(can_edit);
        save.set_enabled(tab.doc.allows(Operation::Copy));
        let pos = tab.image.map_to_global(&QPoint::new_2a(
            (selected.rect.x0 * tab.scale + 16.) as i32,
            (selected.rect.y1 * tab.scale + 16.) as i32,
        ));
        let choice = menu.exec_1a_mut(&pos);
        menu.delete_later();
        if choice.as_raw_ptr() == replace.as_raw_ptr() {
            let path = QFileDialog::get_open_file_name_4a(
                self.window,
                &qs("Replace Image"),
                &qs(""),
                &qs(FILTER),
            )
            .to_std_string();
            if !path.is_empty() {
                self.documents[index].doc.replace_page_image(
                    selected.page,
                    selected.xref,
                    &read_image(Path::new(&path))?,
                )?;
            }
        } else if choice.as_raw_ptr() == save.as_raw_ptr() {
            let (_, ext) = self.documents[index]
                .doc
                .extract_page_image(selected.page, selected.xref)?;
            let path = QFileDialog::get_save_file_name_4a(
                self.window,
                &qs("Save Image"),
                &qs(format!("image.{ext}")),
                &qs(format!("Image (*.{ext})")),
            )
            .to_std_string();
            if !path.is_empty() {
                self.documents[index].doc.save_page_image(
                    selected.page,
                    selected.xref,
                    Path::new(&path),
                )?;
            }
        } else if choice.as_raw_ptr() == delete.as_raw_ptr() {
            self.documents[index]
                .doc
                .delete_page_image(selected.page, selected.xref)?;
        }
        self.cancel_image_drag();
        self.refresh()
    }
    pub(super) unsafe fn image_input(
        &mut self,
        watched: *mut QWidget,
        kind: i32,
        x: f64,
        y: f64,
        button: i32,
    ) -> Result<bool> {
        if self.image_tool.is_none() {
            return Ok(false);
        }
        let Ok(index) = self.current() else {
            return Ok(false);
        };
        let tab = &self.documents[index];
        if watched as *const QWidget != tab.image.static_upcast::<QWidget>().as_raw_ptr() {
            return Ok(false);
        }
        if kind == 4 && x as i32 == Key::KeyEscape.to_int() {
            self.image_tool = None;
            self.refresh()?;
            return Ok(true);
        }
        if !(1..=3).contains(&kind) {
            return Ok(false);
        }
        let (x, y) = ((x as f32 - 16.) / tab.scale, (y as f32 - 16.) / tab.scale);
        let bounds = tab.doc.page_bounds(tab.page)?;
        let inside = x >= bounds.x0 && y >= bounds.y0 && x <= bounds.x1 && y <= bounds.y1;
        if matches!(self.image_tool, Some(ImageTool::Edit)) {
            let selected = tab.doc.page_images(tab.page)?.into_iter().rev().find(|im| {
                x >= im.rect.x0 && x <= im.rect.x1 && y >= im.rect.y0 && y <= im.rect.y1
            });
            if let Some(im) = selected {
                if kind == 1 && button == 1 {
                    self.image_menu(im, index)?;
                } else if kind == 2 {
                    self.image_outline(im.rect, index);
                }
            } else {
                self.cancel_image_drag();
            }
            return Ok(true);
        }
        if kind == 1 && button == 1 && inside {
            self.image_drag = Some((x, y));
            return Ok(true);
        }
        if let Some((start_x, start_y)) = self.image_drag {
            let (x, y) = (x.clamp(bounds.x0, bounds.x1), y.clamp(bounds.y0, bounds.y1));
            let mut rect = Rect::new(
                start_x.min(x),
                start_y.min(y),
                start_x.max(x),
                start_y.max(y),
            );
            if kind == 2 {
                self.image_outline(rect, index);
            }
            if kind == 3 && button == 1 {
                self.cancel_image_drag();
                if let Some(ImageTool::Add { bytes, ratio }) = &self.image_tool {
                    if rect.width() < 3. || rect.height() < 3. {
                        let w = 200f32.min(bounds.width()).min(bounds.height() / ratio);
                        let h = w * ratio;
                        let (x, y) = (start_x.min(bounds.x1 - w), start_y.min(bounds.y1 - h));
                        rect = Rect::new(x, y, x + w, y + h);
                    }
                    let tab = &mut self.documents[index];
                    tab.doc.add_page_image(tab.page, rect, bytes, true, true)?;
                }
                self.refresh()?;
            }
        }
        Ok(true)
    }
}
