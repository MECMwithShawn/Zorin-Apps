//! Page Layout → Page Marks dialogs with the original labels, defaults and
//! ranges, plus Crop Pages (new in the Rust app).
use super::*;
use anyhow::ensure;
use axentra_pdf::{
    document::Operation,
    editing::FONT_CHOICES,
    images::read_image,
    pages::parse_page_range,
    stamping::{
        Background, Bates, CropMode, HeaderFooter, MarkPosition, TextStyle, Watermark,
        WatermarkSource, SLOTS, TOKENS,
    },
};
use qt_gui::QColor;
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum MarkCommand {
    HeaderFooter,
    Watermark,
    Bates,
    Background,
    Crop,
}
pub(super) fn actions() -> Vec<(&'static str, MarkCommand, &'static str, &'static str)> {
    use MarkCommand::*;
    vec![
        ("header-footer", HeaderFooter, "Header &&\nFooter", "header-footer"),
        ("watermark", Watermark, "Watermark", "watermark"),
        ("bates", Bates, "Bates Numbering", "bates"),
        ("background", Background, "Background", "background"),
        ("crop", Crop, "Crop Pages", "crop"),
    ]
}
pub(super) fn enabled(doc: &Document) -> bool {
    !doc.has_signature() && doc.allows(Operation::Modify)
}
const LOCKED: &str = "This document's security settings do not allow changing its content.\nUse Protect → Unlock with the permissions password to lift the restrictions.";

unsafe fn spin(dialog: &QBox<QDialog>, name: &str, range: (i32, i32), value: i32, suffix: &str) -> QBox<QSpinBox> {
    let spin = QSpinBox::new_1a(dialog);
    spin.set_object_name(&qs(name));
    spin.set_range(range.0, range.1);
    spin.set_value(value);
    spin.set_suffix(&qs(suffix));
    spin
}
unsafe fn font_combo(dialog: &QBox<QDialog>, name: &str, code: &str) -> QBox<QComboBox> {
    let fonts = QComboBox::new_1a(dialog);
    fonts.set_object_name(&qs(name));
    for (label, _) in FONT_CHOICES {
        fonts.add_item_q_string(&qs(label));
    }
    fonts.set_current_index(FONT_CHOICES.iter().position(|(_, c)| *c == code).unwrap_or(0) as i32);
    fonts
}
fn font_code(index: i32) -> String {
    FONT_CHOICES[(index.max(0) as usize).min(FONT_CHOICES.len() - 1)].1.into()
}
/// A swatch button that opens the "Choose colour" picker.
unsafe fn colour(dialog: &QBox<QDialog>, name: &str, initial: [f32; 3]) -> (QBox<QPushButton>, Rc<Cell<u32>>) {
    let value = initial
        .iter()
        .fold(0u32, |rgb, c| rgb << 8 | (c * 255.).round().clamp(0., 255.) as u32);
    let chosen = Rc::new(Cell::new(value));
    let button = QPushButton::from_q_widget(dialog);
    button.set_object_name(&qs(name));
    let paint = |button: Ptr<QPushButton>, rgb: u32| {
        button.set_text(&qs(format!("#{rgb:06X}")));
        button.set_style_sheet(&qs(format!(
            "QPushButton {{ border-left: 18px solid #{rgb:06X}; padding: 3px 8px; }}"
        )));
    };
    paint(button.as_ptr(), value);
    let (ptr, picked, parent) = (button.as_ptr(), chosen.clone(), dialog.as_ptr());
    let choose = SlotNoArgs::new(dialog, move || {
        let current = QColor::from_rgb_1a(picked.get());
        let result = QColorDialog::get_color_3a(&current, parent, &qs("Choose colour"));
        if result.is_valid() {
            picked.set(result.rgb() & 0xffffff);
            paint(ptr, picked.get());
        }
    });
    button.clicked().connect(&choose);
    (button, chosen)
}
fn rgb(value: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((value >> shift) & 255) as f32 / 255.)
}
/// Opacity slider and spin box, 5-100 %, kept in step.
unsafe fn opacity(dialog: &QBox<QDialog>, form: &QBox<QFormLayout>, name: &str, value: i32) -> QBox<QSpinBox> {
    let row = QWidget::new_1a(dialog);
    let layout = QHBoxLayout::new_1a(&row);
    layout.set_contents_margins_4a(0, 0, 0, 0);
    let slider = QSlider::from_orientation_q_widget(qt_core::Orientation::Horizontal, &row);
    slider.set_range(5, 100);
    slider.set_value(value);
    let number = spin(dialog, name, (5, 100), value, " %");
    layout.add_widget(&slider);
    layout.add_widget(&number);
    let (s, n) = (slider.as_ptr(), number.as_ptr());
    slider.value_changed().connect(&SlotOfInt::new(dialog, move |v| n.set_value(v)));
    number.value_changed().connect(&SlotOfInt::new(dialog, move |v| s.set_value(v)));
    form.add_row_q_string_q_widget(&qs("Opacity:"), &row);
    number
}
unsafe fn pages(dialog: &QBox<QDialog>, form: &QBox<QFormLayout>, count: usize) -> QBox<QLineEdit> {
    let range = QLineEdit::from_q_widget(dialog);
    range.set_object_name(&qs("PageRange"));
    range.set_text(&qs("all"));
    range.set_placeholder_text(&qs("all, 1-3, 5, odd, even"));
    range.set_tool_tip(&qs(format!("Pages 1-{count}, e.g. 1-3, 5, 8-  ·  all  ·  odd  ·  even")));
    form.add_row_q_string_q_widget(&qs("Pages:"), &range);
    range
}
/// Apply/Cancel; Apply only closes the dialog once the page range is valid.
unsafe fn run(dialog: &QBox<QDialog>, form: &QBox<QFormLayout>, range: &QBox<QLineEdit>, count: usize) -> Option<Vec<usize>> {
    let error = QLabel::from_q_widget(dialog);
    error.set_object_name(&qs("PageRangeError"));
    pages_ui::mark_error(error.as_ptr());
    form.add_row_q_widget(&error);
    let buttons = QDialogButtonBox::from_q_widget(dialog);
    buttons.set_object_name(&qs("PageDialogButtons"));
    buttons.set_standard_buttons(
        q_dialog_button_box::StandardButton::Ok | q_dialog_button_box::StandardButton::Cancel,
    );
    buttons.button(q_dialog_button_box::StandardButton::Ok).set_text(&qs("Apply"));
    let (ptr, range_ptr, error_ptr) = (dialog.as_ptr(), range.as_ptr(), error.as_ptr());
    let yes = SlotNoArgs::new(dialog, move || {
        match parse_page_range(&range_ptr.text().to_std_string(), count) {
            Ok(_) => ptr.accept(),
            Err(e) => error_ptr.set_text(&qs(e.to_string())),
        }
    });
    let no = SlotNoArgs::new(dialog, move || ptr.reject());
    buttons.accepted().connect(&yes);
    buttons.rejected().connect(&no);
    form.add_row_q_widget(&buttons);
    if pages_ui::run_modal(&dialog) != q_dialog::DialogCode::Accepted.to_int() {
        return None;
    }
    parse_page_range(&range.text().to_std_string(), count).ok()
}
unsafe fn new_dialog(window: Ptr<QMainWindow>, title: &str) -> (QBox<QDialog>, QBox<QFormLayout>) {
    let dialog = QDialog::new_1a(window);
    dialog.set_window_title(&qs(title));
    let form = QFormLayout::new_1a(&dialog);
    (dialog, form)
}

unsafe fn header_footer(window: Ptr<QMainWindow>, count: usize) -> Option<HeaderFooter> {
    let (dialog, form) = new_dialog(window, "Header & Footer");
    let grid_widget = QWidget::new_1a(&dialog);
    let grid = QGridLayout::new_1a(&grid_widget);
    grid.set_contents_margins_4a(0, 0, 0, 0);
    for (column, label) in ["Left", "Center", "Right"].iter().enumerate() {
        grid.add_widget_3a(&QLabel::from_q_string_q_widget(&qs(label), &grid_widget), 0, column as i32 + 1);
    }
    let last = Rc::new(Cell::new(4usize));
    let mut fields = Vec::new();
    for (index, _) in SLOTS.iter().enumerate() {
        if index % 3 == 0 {
            let row = if index == 0 { "Header" } else { "Footer" };
            grid.add_widget_3a(&QLabel::from_q_string_q_widget(&qs(row), &grid_widget), index as i32 / 3 + 1, 0);
        }
        let field = QLineEdit::from_q_widget(&grid_widget);
        field.set_object_name(&qs(format!("HeaderFooter{index}")));
        field.set_minimum_width(170);
        if index == 4 {
            field.set_text(&qs("Page <<page>> of <<pages>>"));
        }
        let focused = last.clone();
        field
            .cursor_position_changed()
            .connect(&qt_core::SlotOfIntInt::new(&dialog, move |_, _| focused.set(index)));
        grid.add_widget_3a(&field, index as i32 / 3 + 1, index as i32 % 3 + 1);
        fields.push(field);
    }
    form.add_row_q_widget(&grid_widget);
    let tokens = QWidget::new_1a(&dialog);
    let token_row = QHBoxLayout::new_1a(&tokens);
    token_row.set_contents_margins_4a(0, 0, 0, 0);
    let pointers: Vec<Ptr<QLineEdit>> = fields.iter().map(|f| f.as_ptr()).collect();
    for token in TOKENS {
        let insert = QPushButton::from_q_string_q_widget(&qs(token), &tokens);
        let (focused, pointers) = (last.clone(), pointers.clone());
        insert.clicked().connect(&SlotNoArgs::new(&dialog, move || {
            let field = pointers[focused.get()];
            field.insert(&qs(format!("<<{token}>>")));
            field.set_focus_0a();
        }));
        token_row.add_widget(&insert);
    }
    token_row.add_stretch_0a();
    form.add_row_q_string_q_widget(&qs("Insert:"), &tokens);
    let font = font_combo(&dialog, "MarkFont", "helv");
    form.add_row_q_string_q_widget(&qs("Font:"), &font);
    let size = spin(&dialog, "MarkSize", (4, 72), 10, "");
    form.add_row_q_string_q_widget(&qs("Size:"), &size);
    let (colour_button, chosen) = colour(&dialog, "MarkColour", [0.2, 0.2, 0.2]);
    form.add_row_q_string_q_widget(&qs("Colour:"), &colour_button);
    let side = spin(&dialog, "SideMargin", (0, 200), 36, " pt");
    form.add_row_q_string_q_widget(&qs("Side margin:"), &side);
    let vertical = spin(&dialog, "VerticalMargin", (0, 200), 24, " pt");
    form.add_row_q_string_q_widget(&qs("Top/bottom margin:"), &vertical);
    let start = spin(&dialog, "StartNumber", (1, 100_000), 1, "");
    form.add_row_q_string_q_widget(&qs("Start page number at:"), &start);
    let range = pages(&dialog, &form, count);
    let pages = run(&dialog, &form, &range, count)?;
    Some(HeaderFooter {
        slots: std::array::from_fn(|i| fields[i].text().to_std_string()),
        style: TextStyle { font: font_code(font.current_index()), size: size.value() as f32, color: rgb(chosen.get()) },
        side_margin: side.value() as f32,
        vertical_margin: vertical.value() as f32,
        start_number: start.value() as usize,
        pages,
    })
}

unsafe fn watermark(window: Ptr<QMainWindow>, count: usize) -> Result<Option<Watermark>> {
    let (dialog, form) = new_dialog(window, "Watermark");
    let source = QWidget::new_1a(&dialog);
    let source_row = QHBoxLayout::new_1a(&source);
    source_row.set_contents_margins_4a(0, 0, 0, 0);
    let as_text = QRadioButton::from_q_string_q_widget(&qs("Text"), &source);
    as_text.set_object_name(&qs("WatermarkText"));
    as_text.set_checked(true);
    let as_image = QRadioButton::from_q_string_q_widget(&qs("Image"), &source);
    as_image.set_object_name(&qs("WatermarkImage"));
    source_row.add_widget(&as_text);
    source_row.add_widget(&as_image);
    source_row.add_stretch_0a();
    form.add_row_q_string_q_widget(&qs("Source:"), &source);
    let text = QLineEdit::from_q_widget(&dialog);
    text.set_object_name(&qs("WatermarkTextValue"));
    text.set_text(&qs("CONFIDENTIAL"));
    form.add_row_q_string_q_widget(&qs("Text:"), &text);
    let image_row = QWidget::new_1a(&dialog);
    let image_layout = QHBoxLayout::new_1a(&image_row);
    image_layout.set_contents_margins_4a(0, 0, 0, 0);
    let path = QLineEdit::from_q_widget(&image_row);
    path.set_object_name(&qs("WatermarkImagePath"));
    let browse = QPushButton::from_q_string_q_widget(&qs("Browse…"), &image_row);
    image_layout.add_widget(&path);
    image_layout.add_widget(&browse);
    let (path_ptr, image_ptr, parent) = (path.as_ptr(), as_image.as_ptr(), dialog.as_ptr());
    browse.clicked().connect(&SlotNoArgs::new(&dialog, move || {
        let chosen = QFileDialog::get_open_file_name_4a(
            parent,
            &qs("Watermark Image"),
            &path_ptr.text(),
            &qs("Images (*.png *.jpg *.jpeg *.bmp *.gif *.tif *.tiff *.webp)"),
        );
        if !chosen.is_empty() {
            path_ptr.set_text(&chosen);
            image_ptr.set_checked(true);
        }
    }));
    path.text_edited().connect(&qt_core::SlotOfQString::new(&dialog, move |_| image_ptr.set_checked(true)));
    form.add_row_q_string_q_widget(&qs("Image:"), &image_row);
    let font = font_combo(&dialog, "MarkFont", "hebo");
    form.add_row_q_string_q_widget(&qs("Font:"), &font);
    let size = spin(&dialog, "MarkSize", (6, 300), 60, "");
    form.add_row_q_string_q_widget(&qs("Size:"), &size);
    let (colour_button, chosen) = colour(&dialog, "MarkColour", [0.75, 0.1, 0.1]);
    form.add_row_q_string_q_widget(&qs("Colour:"), &colour_button);
    let scale = spin(&dialog, "ImageSize", (5, 100), 50, " % of page width");
    form.add_row_q_string_q_widget(&qs("Image size:"), &scale);
    let opacity = opacity(&dialog, &form, "MarkOpacity", 25);
    let angle = spin(&dialog, "MarkRotation", (-180, 180), 45, "°");
    form.add_row_q_string_q_widget(&qs("Rotation:"), &angle);
    let position = QComboBox::new_1a(&dialog);
    position.set_object_name(&qs("MarkPosition"));
    for label in ["center", "top", "bottom"] {
        position.add_item_q_string(&qs(label));
    }
    form.add_row_q_string_q_widget(&qs("Position:"), &position);
    let behind = QCheckBox::from_q_string_q_widget(&qs("Place behind page content"), &dialog);
    behind.set_object_name(&qs("WatermarkBehind"));
    form.add_row_q_widget(&behind);
    let range = pages(&dialog, &form, count);
    let Some(pages) = run(&dialog, &form, &range, count) else {
        return Ok(None);
    };
    let source = if as_image.is_checked() {
        let file = path.text().to_std_string();
        ensure!(!file.trim().is_empty(), "Choose a watermark image");
        WatermarkSource::Image(read_image(Path::new(file.trim()))?)
    } else {
        WatermarkSource::Text(text.text().to_std_string())
    };
    Ok(Some(Watermark {
        source,
        style: TextStyle { font: font_code(font.current_index()), size: size.value() as f32, color: rgb(chosen.get()) },
        image_scale: scale.value() as f32 / 100.,
        opacity: opacity.value() as f32 / 100.,
        angle: angle.value() as f32,
        position: [MarkPosition::Center, MarkPosition::Top, MarkPosition::Bottom][position.current_index().clamp(0, 2) as usize],
        behind: behind.is_checked(),
        pages,
    }))
}

unsafe fn bates(window: Ptr<QMainWindow>, count: usize) -> Option<Bates> {
    let (dialog, form) = new_dialog(window, "Bates Numbering");
    let prefix = QLineEdit::from_q_widget(&dialog);
    prefix.set_object_name(&qs("BatesPrefix"));
    form.add_row_q_string_q_widget(&qs("Prefix:"), &prefix);
    let start = spin(&dialog, "BatesStart", (0, 1_000_000_000), 1, "");
    form.add_row_q_string_q_widget(&qs("Start:"), &start);
    let digits = spin(&dialog, "BatesDigits", (1, 15), 6, "");
    form.add_row_q_string_q_widget(&qs("Digits:"), &digits);
    let suffix = QLineEdit::from_q_widget(&dialog);
    suffix.set_object_name(&qs("BatesSuffix"));
    form.add_row_q_string_q_widget(&qs("Suffix:"), &suffix);
    let position = QComboBox::new_1a(&dialog);
    position.set_object_name(&qs("MarkPosition"));
    for label in SLOTS {
        position.add_item_q_string(&qs(label));
    }
    position.set_current_index(5);
    form.add_row_q_string_q_widget(&qs("Position:"), &position);
    let size = spin(&dialog, "MarkSize", (4, 48), 10, "");
    form.add_row_q_string_q_widget(&qs("Size:"), &size);
    let (colour_button, chosen) = colour(&dialog, "MarkColour", [0., 0., 0.]);
    form.add_row_q_string_q_widget(&qs("Colour:"), &colour_button);
    let range = pages(&dialog, &form, count);
    let preview = QLabel::from_q_widget(&dialog);
    preview.set_object_name(&qs("BatesPreview"));
    form.add_row_q_string_q_widget(&qs("Preview:"), &preview);
    let (p, s, st, d, view) = (prefix.as_ptr(), suffix.as_ptr(), start.as_ptr(), digits.as_ptr(), preview.as_ptr());
    let update = move || {
        let label = axentra_pdf::stamping::bates_label(
            &p.text().to_std_string(),
            st.value() as u64,
            d.value() as usize,
            &s.text().to_std_string(),
        );
        let escaped = label.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        view.set_text(&qs(format!("<b>{escaped}</b>")));
    };
    update();
    let on_text = qt_core::SlotOfQString::new(&dialog, move |_| update());
    let on_number = SlotOfInt::new(&dialog, move |_| update());
    prefix.text_changed().connect(&on_text);
    suffix.text_changed().connect(&on_text);
    start.value_changed().connect(&on_number);
    digits.value_changed().connect(&on_number);
    let pages = run(&dialog, &form, &range, count)?;
    Some(Bates {
        prefix: prefix.text().to_std_string(),
        start: start.value() as u64,
        digits: digits.value() as usize,
        suffix: suffix.text().to_std_string(),
        slot: position.current_index().clamp(0, 5) as usize,
        style: TextStyle { font: "helv".into(), size: size.value() as f32, color: rgb(chosen.get()) },
        pages,
    })
}

unsafe fn background(window: Ptr<QMainWindow>, count: usize) -> Option<Background> {
    let (dialog, form) = new_dialog(window, "Background");
    let (colour_button, chosen) = colour(&dialog, "MarkColour", [1.0, 0.98, 0.9]);
    form.add_row_q_string_q_widget(&qs("Colour:"), &colour_button);
    let opacity = opacity(&dialog, &form, "MarkOpacity", 100);
    let range = pages(&dialog, &form, count);
    let pages = run(&dialog, &form, &range, count)?;
    Some(Background { color: rgb(chosen.get()), opacity: opacity.value() as f32 / 100., pages })
}

unsafe fn crop(window: Ptr<QMainWindow>, count: usize) -> Option<(Vec<usize>, CropMode)> {
    let (dialog, form) = new_dialog(window, "Crop Pages");
    let trim = QRadioButton::from_q_string_q_widget(&qs("Trim white margins"), &dialog);
    trim.set_object_name(&qs("CropTrim"));
    trim.set_checked(true);
    form.add_row_q_widget(&trim);
    let padding = spin(&dialog, "CropPadding", (0, 200), 6, " pt");
    form.add_row_q_string_q_widget(&qs("Keep around content:"), &padding);
    let fixed = QRadioButton::from_q_string_q_widget(&qs("Remove margins"), &dialog);
    fixed.set_object_name(&qs("CropMargins"));
    form.add_row_q_widget(&fixed);
    let mut margins = Vec::new();
    for (name, label) in [("CropLeft", "Left:"), ("CropTop", "Top:"), ("CropRight", "Right:"), ("CropBottom", "Bottom:")] {
        let margin = spin(&dialog, name, (0, 5000), 36, " pt");
        form.add_row_q_string_q_widget(&qs(label), &margin);
        margins.push(margin);
    }
    let (enable_trim, enable_fixed) = (padding.as_ptr(), margins.iter().map(|m| m.as_ptr()).collect::<Vec<_>>());
    let sync = move |trimming: bool| {
        enable_trim.set_enabled(trimming);
        for margin in &enable_fixed {
            margin.set_enabled(!trimming);
        }
    };
    sync(true);
    trim.toggled().connect(&qt_core::SlotOfBool::new(&dialog, sync));
    form.add_row_q_widget(&QLabel::from_q_string_q_widget(
        &qs("Cropping hides the margins; Undo or another crop brings them back."),
        &dialog,
    ));
    let range = pages(&dialog, &form, count);
    let pages = run(&dialog, &form, &range, count)?;
    let mode = if trim.is_checked() {
        CropMode::Trim { padding: padding.value() as f32 }
    } else {
        let v: Vec<f32> = margins.iter().map(|m| m.value() as f32).collect();
        CropMode::Margins { left: v[0], top: v[1], right: v[2], bottom: v[3] }
    };
    Some((pages, mode))
}

impl Desktop {
    pub(super) unsafe fn dispatch_mark(&mut self, command: MarkCommand) -> Result<()> {
        let index = self.current()?;
        let doc = &self.documents[index].doc;
        ensure!(!doc.has_signature(), "This signed PDF is open read-only");
        ensure!(doc.allows(Operation::Modify), "{LOCKED}");
        let count = doc.page_count()?;
        let window = self.window;
        let doc = &mut self.documents[index].doc;
        let status = match command {
            MarkCommand::HeaderFooter => {
                let Some(options) = header_footer(window, count) else { return Ok(()) };
                doc.add_header_footer(&options)?;
                "Header & footer added".to_string()
            }
            MarkCommand::Watermark => {
                let Some(options) = watermark(window, count)? else { return Ok(()) };
                doc.add_watermark(&options)?;
                "Watermark added".to_string()
            }
            MarkCommand::Bates => {
                let Some(options) = bates(window, count) else { return Ok(()) };
                let (first, last) = doc.add_bates_numbers(&options)?;
                format!("Bates numbers {first} – {last} applied")
            }
            MarkCommand::Background => {
                let Some(options) = background(window, count) else { return Ok(()) };
                doc.add_background(&options)?;
                "Background added".to_string()
            }
            MarkCommand::Crop => {
                let Some((pages, mode)) = crop(window, count) else { return Ok(()) };
                match doc.crop_pages(&pages, mode)? {
                    0 => "No pages needed cropping".to_string(),
                    n => format!("Cropped {n} page(s)"),
                }
            }
        };
        self.refresh()?;
        self.status.set_text(&qs(status));
        Ok(())
    }
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use super::pages_ui::{drive, Step};
    let window = state.borrow().window;
    window
        .find_child::<QTabWidget>("Ribbon")
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .set_current_index(4);
    actions["new"].trigger();
    let index = state.borrow().current()?;
    {
        let mut ui = state.borrow_mut();
        let doc = &mut ui.documents[index].doc;
        doc.add_blank_page(595., 842.)?;
        doc.add_blank_page(595., 842.)?;
        doc.rotate_page(1, 90)?;
        doc.add_text(0, 200., 400., 24., "Axentra page marks")?;
        ui.refresh()?;
    }
    let doc_text = |page: usize| -> Result<String> { state.borrow().documents[index].doc.text(page) };
    let undo_label = || state.borrow().documents[index].doc.undo_label().map(str::to_owned);
    let status = || state.borrow().status.text().to_std_string();
    // Cancel leaves the document unchanged.
    let before = undo_label();
    drive(window, actions["header-footer"], vec![Step { title: "Header & Footer", cancel: true, ..Step::default() }])?;
    ensure!(undo_label() == before, "Cancelled header & footer changed the document");
    drive(
        window,
        actions["header-footer"],
        vec![Step {
            title: "Header & Footer",
            texts: vec![("HeaderFooter0", "Axentra <<pages>>".into())],
            number: Some(("StartNumber", 5)),
            ..Step::default()
        }],
    )?;
    ensure!(doc_text(0)?.contains("Page 5 of 7") && doc_text(2)?.contains("Page 7 of 7"), "Footer text missing");
    ensure!(doc_text(1)?.contains("Axentra 7"), "Header text missing on the rotated page");
    ensure!(status() == "Header & footer added", "Header & footer status missing");
    drive(
        window,
        actions["bates"],
        vec![Step {
            title: "Bates Numbering",
            texts: vec![("BatesPrefix", "AX-".into())],
            number: Some(("BatesDigits", 4)),
            ..Step::default()
        }],
    )?;
    ensure!(status() == "Bates numbers AX-0001 – AX-0003 applied", "Bates status: {}", status());
    ensure!(doc_text(1)?.contains("AX-0002"), "Bates number missing");
    drive(window, actions["watermark"], vec![Step { title: "Watermark", ..Step::default() }])?;
    ensure!((0..3).all(|p| doc_text(p).is_ok_and(|t| t.contains("CONFIDENTIAL"))), "Text watermark missing");
    let image = output.join("watermark-image.png");
    atomic_write(&image, include_bytes!("../../tests/fixtures/images/quadrants.png"))?;
    // Semi-transparent images are not listed by Edit Images, so compare renders.
    let render_before = state.borrow().documents[index].doc.render_page(2, 0.5)?;
    drive(
        window,
        actions["watermark"],
        vec![Step {
            title: "Watermark",
            radios: vec!["WatermarkImage"],
            texts: vec![("WatermarkImagePath", image.to_string_lossy().into_owned()), ("PageRange", "3".into())],
            checks: vec![("WatermarkBehind", true)],
            ..Step::default()
        }],
    )?;
    ensure!(
        undo_label().as_deref() == Some("Add watermark")
            && state.borrow().documents[index].doc.render_page(2, 0.5)? != render_before,
        "Image watermark missing"
    );
    drive(window, actions["background"], vec![Step { title: "Background", texts: vec![("PageRange", "odd".into())], ..Step::default() }])?;
    ensure!(undo_label().as_deref() == Some("Add background"), "Background was not applied");
    state.borrow_mut().documents[index].page = 0;
    state.borrow_mut().refresh()?;
    QCoreApplication::process_events_0a();
    window.grab_0a().save_q_string(&qs(output.join("marks-window.png").to_string_lossy()));
    state.borrow_mut().documents[index].doc.save(&output.join("marks.pdf"))?;
    actions["close"].trigger();
    // Crop, in a fresh document: trim to the content, then fixed margins on a
    // rotated page as displayed.
    actions["new"].trigger();
    let index = state.borrow().current()?;
    {
        let mut ui = state.borrow_mut();
        let doc = &mut ui.documents[index].doc;
        doc.add_blank_page(595., 842.)?;
        doc.rotate_page(1, 90)?;
        doc.add_text(0, 200., 400., 24., "Axentra page marks")?;
        ui.refresh()?;
    }
    let doc_text = |page: usize| -> Result<String> { state.borrow().documents[index].doc.text(page) };
    let bounds = |page: usize| state.borrow().documents[index].doc.page_bounds(page);
    let full = bounds(0)?;
    drive(window, actions["crop"], vec![Step { title: "Crop Pages", texts: vec![("PageRange", "1".into())], ..Step::default() }])?;
    let trimmed = bounds(0)?;
    ensure!(trimmed.width() < full.width() - 40. && trimmed.height() < full.height() - 30., "Trim did not crop: {trimmed:?}");
    ensure!(doc_text(0)?.contains("Axentra page marks"), "Trim cut off content");
    ensure!(status() == "Cropped 1 page(s)", "Crop status: {}", status());
    drive(
        window,
        actions["crop"],
        vec![Step {
            title: "Crop Pages",
            radios: vec!["CropMargins"],
            number: Some(("CropLeft", 100)),
            texts: vec![("PageRange", "2".into())],
            ..Step::default()
        }],
    )?;
    let rotated = bounds(1)?;
    ensure!(
        (rotated.width() - (842. - 136.)).abs() < 0.5 && (rotated.height() - (595. - 72.)).abs() < 0.5,
        "Margin crop on the rotated page: {rotated:?}"
    );
    actions["undo"].trigger();
    ensure!((bounds(1)?.width() - 842.).abs() < 0.5, "Crop undo failed");
    actions["redo"].trigger();
    state.borrow_mut().refresh()?;
    // Dragging page 1 below page 2 in the page list moves it in the document.
    let list = state.borrow().pages;
    let root = qt_core::QModelIndex::new();
    ensure!(list.model().move_row(&root, 0, &root, 2), "Page list refused the move");
    for _ in 0..5 {
        QCoreApplication::process_events_0a();
    }
    ensure!(
        doc_text(1)?.contains("Axentra page marks") && undo_label().as_deref() == Some("Move pages"),
        "Dragging a page did not move it"
    );
    ensure!(list.item(0).text().to_std_string() == "Page 1" && list.current_row() == 1, "Page list not rebuilt");
    actions["undo"].trigger();
    ensure!(doc_text(0)?.contains("Axentra page marks"), "Page move undo failed");
    QCoreApplication::process_events_0a();
    window.grab_0a().save_q_string(&qs(output.join("crop-window.png").to_string_lossy()));
    state.borrow_mut().documents[index].doc.save(&output.join("marks-cropped.pdf"))?;
    actions["close"].trigger();
    atomic_write(
        &output.join("stamping-native.json"),
        br#"{"ok":true,"checks":16,"workflows":["Header & Footer cancel","header and footer slots, tokens and start number","rotated page header","Bates numbering and status","text watermark","image watermark behind content","background on odd pages","trim white margins","margin crop on a rotated page","crop undo and redo","drag a page in the page list","page move undo","saved marked PDF","saved cropped PDF","Page Layout ribbon screenshot","crop screenshot"]}"#,
    )?;
    Ok(())
}
