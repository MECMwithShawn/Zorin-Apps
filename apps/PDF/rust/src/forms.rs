//! AcroForm editing stays inside the document's permission and undo transaction.
use crate::document::{Document, Operation};
use anyhow::{bail, ensure, Context, Result};
use mupdf::{
    pdf::{FieldFlags, PdfAnnotationType, PdfDocument, PdfObject, PdfWidget, WidgetType},
    Font, Rect, SimpleFontEncoding,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Text,
    Checkbox,
    Radio,
    Combo,
    List,
    Button,
    Signature,
}
impl FieldKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Checkbox => "Check Box",
            Self::Radio => "Radio",
            Self::Combo => "Combo Box",
            Self::List => "List Box",
            Self::Button => "Button",
            Self::Signature => "Signature",
        }
    }
    fn flags(self) -> FieldFlags {
        match self {
            Self::Radio => FieldFlags::RADIO | FieldFlags::NO_TOGGLE_TO_OFF,
            Self::Combo => FieldFlags::COMBO,
            Self::Button => FieldFlags::PUSHBUTTON,
            _ => FieldFlags::empty(),
        }
    }
    fn field_type(self) -> &'static str {
        match self {
            Self::Text => "Tx",
            Self::Checkbox | Self::Radio | Self::Button => "Btn",
            Self::Combo | Self::List => "Ch",
            Self::Signature => "Sig",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FieldInfo {
    pub page: usize,
    pub xref: i32,
    pub name: String,
    pub kind: FieldKind,
    pub value: Value,
    pub rect: Rect,
    pub choices: Vec<String>,
    pub tooltip: String,
    pub required: bool,
    pub readonly: bool,
    pub multiline: bool,
    pub fontsize: f32,
    pub on_state: String,
    pub is_signed: bool,
}

#[derive(Clone, Debug)]
pub struct NewField {
    pub kind: FieldKind,
    pub name: Option<String>,
    pub choices: Vec<String>,
    pub value: Value,
    pub tooltip: String,
    pub required: bool,
    pub readonly: bool,
    pub multiline: bool,
    pub fontsize: f32,
    pub caption: String,
}
impl NewField {
    pub fn new(kind: FieldKind) -> Self {
        Self {
            kind,
            name: None,
            choices: vec![],
            value: Value::Null,
            tooltip: String::new(),
            required: false,
            readonly: false,
            multiline: false,
            fontsize: 0.,
            caption: String::new(),
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct FieldChanges {
    pub name: Option<String>,
    pub tooltip: Option<String>,
    pub choices: Option<Vec<String>>,
    pub required: Option<bool>,
    pub readonly: Option<bool>,
    pub multiline: Option<bool>,
    pub fontsize: Option<f32>,
    pub rect: Option<Rect>,
}

fn text(object: Option<PdfObject>) -> Result<String> {
    match object {
        Some(o) if o.is_string()? => Ok(o.as_string()?),
        // Names may hold Latin-1 bytes such as /M#E4nnlich. Show them lossily
        // instead of failing the whole field list.
        Some(o) if o.is_name()? => Ok(String::from_utf8_lossy(&o.as_name()?).into_owned()),
        _ => Ok(String::new()),
    }
}
/// Field values are text or (for multi-select lists) an array of text. Nested
/// arrays are not meaningful, and a self-referencing array (`5 0 obj [5 0 R]`)
/// must not recurse forever, so depth is capped.
const MAX_VALUE_DEPTH: usize = 8;
fn value(object: Option<PdfObject>) -> Result<Value> {
    value_at(object, 0)
}
fn value_at(object: Option<PdfObject>, depth: usize) -> Result<Value> {
    match object {
        Some(o) if o.is_array()? => {
            if depth >= MAX_VALUE_DEPTH {
                return Ok(Value::String(String::new()));
            }
            ensure!(o.len()? <= 10_000, "Form field value has too many items");
            Ok(Value::Array(
                o.array_iter()?
                    .map(|v| value_at(Some(v?), depth + 1))
                    .collect::<Result<_>>()?,
            ))
        }
        other => Ok(Value::String(text(other)?)),
    }
}
/// A checkbox or radio state name that is not valid UTF-8 cannot be written
/// back faithfully through the text API; refuse instead of corrupting it.
fn writable_state(name: &str) -> Result<()> {
    ensure!(
        !name.contains(char::REPLACEMENT_CHARACTER),
        "This field uses a state name that Axentra PDF cannot set yet"
    );
    Ok(())
}
fn on_state(object: &PdfObject) -> Result<String> {
    if let Some(normal) = object
        .get_dict("AP")?
        .map(|ap| ap.get_dict("N"))
        .transpose()?
        .flatten()
    {
        if normal.is_dict()? {
            for index in 0..normal.dict_len()? {
                let name = text(normal.get_dict_key(index as i32)?)?;
                if name != "Off" {
                    return Ok(name);
                }
            }
        }
    }
    Ok(String::new())
}
fn widget_info(page: usize, widget: &PdfWidget) -> Result<FieldInfo> {
    let kind = match widget.r#type()? {
        WidgetType::Text => FieldKind::Text,
        WidgetType::Checkbox => FieldKind::Checkbox,
        WidgetType::RadioButton => FieldKind::Radio,
        WidgetType::Combobox => FieldKind::Combo,
        WidgetType::Listbox => FieldKind::List,
        WidgetType::Button => FieldKind::Button,
        WidgetType::Signature => FieldKind::Signature,
        WidgetType::Unknown => bail!("Unrecognized form field type"),
    };
    let object = widget.annotation().object();
    let flags = widget.field_flags()?;
    let choices = match object.get_dict_inheritable("Opt")? {
        Some(options) if options.is_array()? => options
            .array_iter()?
            .map(|o| {
                let o = o?;
                if o.is_array()? {
                    text(o.get_array(0)?)
                } else {
                    text(Some(o))
                }
            })
            .collect::<Result<_>>()?,
        _ => vec![],
    };
    let appearance = widget.annotation().default_appearance()?;
    Ok(FieldInfo {
        page,
        xref: widget.xref()?,
        name: widget.name()?.unwrap_or_default(),
        kind,
        value: if matches!(kind, FieldKind::Radio | FieldKind::Checkbox) {
            value(object.get_dict("AS")?)?
        } else {
            value(object.get_dict_inheritable("V")?)?
        },
        rect: widget.annotation().rect()?,
        choices,
        tooltip: text(object.get_dict_inheritable("TU")?)?,
        required: flags.contains(FieldFlags::REQUIRED),
        readonly: flags.contains(FieldFlags::READ_ONLY),
        multiline: flags.contains(FieldFlags::MULTILINE),
        fontsize: appearance.map(|a| a.size).unwrap_or(0.),
        on_state: on_state(&object)?,
        is_signed: kind == FieldKind::Signature && widget.is_signed()?,
    })
}
pub(crate) fn list_fields(pdf: &PdfDocument) -> Result<Vec<FieldInfo>> {
    let mut result = vec![];
    for index in 0..pdf.page_count()? {
        let page = pdf.load_pdf_page(index)?;
        for widget in page.widgets() {
            result.push(widget_info(index as usize, &widget)?);
        }
    }
    Ok(result)
}
fn validate_rect(rect: Rect) -> Result<()> {
    ensure!(
        [rect.x0, rect.y0, rect.x1, rect.y1]
            .iter()
            .all(|v| v.is_finite())
            && rect.width() > 0.
            && rect.height() > 0.,
        "Field rectangle must have a positive finite size"
    );
    Ok(())
}
fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 1024 && !name.contains('\0'),
        "Provide a field name of at most 1024 bytes"
    );
    Ok(())
}
fn array_of_text(pdf: &PdfDocument, values: &[String]) -> Result<PdfObject> {
    ensure!(values.len() <= 10_000, "Too many field choices");
    let mut array = pdf.new_array()?;
    for item in values {
        array.array_push(PdfObject::new_string(item)?)?;
    }
    Ok(array)
}
fn acro_fields(pdf: &mut PdfDocument) -> Result<PdfObject> {
    let mut root = pdf
        .trailer()?
        .get_dict("Root")?
        .context("PDF catalog missing")?;
    let mut form = match root.get_dict("AcroForm")? {
        Some(form) => form,
        None => {
            root.dict_put("AcroForm", pdf.new_dict()?)?;
            // try_clone deep-copies direct dictionaries/arrays. Retrieve the
            // attached object so later mutations reach the document catalog.
            root.get_dict("AcroForm")?.context("AcroForm missing")?
        }
    };
    match form.get_dict("Fields")? {
        Some(fields) => Ok(fields),
        None => {
            form.dict_put("Fields", pdf.new_array()?)?;
            Ok(form.get_dict("Fields")?.context("Fields array missing")?)
        }
    }
}
fn field_parent(object: &PdfObject) -> Result<PdfObject> {
    Ok(object.get_dict("Parent")?.unwrap_or(object.try_clone()?))
}
fn default_font(pdf: &mut PdfDocument) -> Result<String> {
    acro_fields(pdf)?;
    let mut form = pdf
        .trailer()?
        .get_dict("Root")?
        .context("PDF catalog missing")?
        .get_dict("AcroForm")?
        .context("AcroForm missing")?;
    if form.get_dict("DR")?.is_none() {
        form.dict_put("DR", pdf.new_dict()?)?;
    }
    let mut resources = form.get_dict("DR")?.context("Form resources missing")?;
    if resources.get_dict("Font")?.is_none() {
        resources.dict_put("Font", pdf.new_dict()?)?;
    }
    let mut fonts = resources.get_dict("Font")?.context("Form fonts missing")?;
    for number in 0..10_000 {
        let key = format!("AxentraHelv{number}");
        if let Some(font) = fonts.get_dict(key.as_str())? {
            if font
                .get_dict("BaseFont")?
                .map(|f| f.as_name())
                .transpose()?
                .is_some_and(|n| n == b"Helvetica")
            {
                return Ok(key);
            }
        } else {
            let font = pdf.add_simple_font(&Font::new("Helvetica")?, SimpleFontEncoding::Latin)?;
            fonts.dict_put(key.as_str(), font)?;
            return Ok(key);
        }
    }
    bail!("Too many form font resources")
}
fn select_radio(object: &mut PdfObject, selected: bool) -> Result<()> {
    let on = on_state(object)?;
    ensure!(!on.is_empty(), "Radio field has no selectable appearance");
    writable_state(&on)?;
    let mut parent = field_parent(object)?;
    if selected {
        if let Some(kids) = parent.get_dict("Kids")? {
            for kid in kids.array_iter()? {
                let mut kid = kid?;
                let state = if kid.as_indirect()? == object.as_indirect()? {
                    &on
                } else {
                    "Off"
                };
                kid.dict_put("AS", PdfObject::new_name(state)?)?;
            }
        } else {
            object.dict_put("AS", PdfObject::new_name(&on)?)?;
        }
        parent.dict_put("V", PdfObject::new_name(&on)?)?;
    } else if text(object.get_dict("AS")?)? != "Off" {
        object.dict_put("AS", PdfObject::new_name("Off")?)?;
        parent.dict_put("V", PdfObject::new_name("Off")?)?;
    }
    Ok(())
}
fn join_radio(
    pdf: &mut PdfDocument,
    object: &mut PdfObject,
    name: &str,
    flags: FieldFlags,
) -> Result<()> {
    let own = object.as_indirect()?;
    let matching: Vec<_> = list_fields(pdf)?
        .into_iter()
        .filter(|f| f.xref != own && f.name == name && f.kind == FieldKind::Radio)
        .collect();
    let mut parent = None;
    let mut loose = vec![];
    for field in matching {
        let obj = pdf.new_indirect(field.xref, 0)?;
        match obj.get_dict("Parent")? {
            Some(p) if p.get_dict("Kids")?.is_some() => {
                parent = Some(p);
            }
            _ => loose.push(obj),
        }
    }
    let new_parent = parent.is_none();
    let mut parent = match parent {
        Some(p) => p,
        None => {
            let mut p = pdf.new_dict()?;
            p.dict_put("FT", PdfObject::new_name("Btn")?)?;
            p.dict_put("T", PdfObject::new_string(name)?)?;
            p.dict_put("V", PdfObject::new_name("Off")?)?;
            p.dict_put("Kids", pdf.new_array()?)?;
            pdf.add_object(&p)?
        }
    };
    let mut group_flags = FieldKind::Radio.flags().bits() | flags.bits();
    if let Some(old) = parent.get_dict("Ff")? {
        group_flags |= old.as_int()?;
    }
    let mut kids = parent
        .get_dict("Kids")?
        .context("Radio group missing children")?;
    let mut removed = BTreeSet::new();
    loose.push(object.try_clone()?);
    for mut child in loose {
        if let Some(old) = child.get_dict("Ff")? {
            group_flags |= old.as_int()? & 3;
        }
        let mut used = BTreeSet::new();
        for kid in kids.array_iter()? {
            used.insert(on_state(&kid?)?);
        }
        let on = (1..=10_000)
            .map(|i| format!("Choice{i}"))
            .find(|s| !used.contains(s))
            .context("Too many radio buttons")?;
        let old_on = on_state(&child)?;
        let preserve =
            text(child.get_dict("AS")?)? != "Off" && text(parent.get_dict("V")?)? == "Off";
        if let Some(ap) = child.get_dict("AP")? {
            for key in ["N", "D"] {
                if let Some(mut states) = ap.get_dict(key)? {
                    if states.is_dict()? {
                        if let Some(appearance) = states.get_dict(old_on.as_str())? {
                            states.dict_put(on.as_str(), appearance)?;
                            states.dict_delete(old_on.as_str())?;
                        }
                    }
                }
            }
        }
        child.dict_put(
            "AS",
            PdfObject::new_name(if preserve { &on } else { "Off" })?,
        )?;
        if preserve {
            parent.dict_put("V", PdfObject::new_name(&on)?)?;
        }
        for key in ["T", "FT", "Ff", "V"] {
            child.dict_delete(key)?;
        }
        child.dict_put("Parent", parent.try_clone()?)?;
        removed.insert(child.as_indirect()?);
        kids.array_push(child)?;
    }
    parent.dict_put("Ff", PdfObject::new_int(group_flags)?)?;
    let mut fields = acro_fields(pdf)?;
    for index in (0..fields.len()?).rev() {
        if removed.contains(
            &fields
                .get_array(index as i32)?
                .context("Missing field")?
                .as_indirect()?,
        ) {
            fields.array_delete(index as i32)?;
        }
    }
    if new_parent {
        fields.array_push(parent)?;
    }
    Ok(())
}

fn apply_value(
    pdf: &mut PdfDocument,
    page_no: usize,
    xref: i32,
    input: &Value,
    respect_readonly: bool,
) -> Result<()> {
    let page = pdf.load_pdf_page(page_no as i32)?;
    let mut widget = page
        .load_widget(xref)?
        .context("Form field no longer exists")?;
    let info = widget_info(page_no, &widget)?;
    ensure!(
        !respect_readonly || !info.readonly,
        "Field '{}' is read-only",
        info.name
    );
    ensure!(
        !matches!(info.kind, FieldKind::Signature | FieldKind::Button),
        "This field cannot be filled as text"
    );
    let mut object = widget.annotation().object();
    if info.kind == FieldKind::Radio {
        return select_radio(
            &mut object,
            input == &Value::Bool(true)
                || input
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s != "Off" && s == info.on_state),
        );
    }
    let string = match input {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    if info.kind == FieldKind::List && input.is_array() {
        let items: Vec<String> = input
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .context("List selections must be text")
            })
            .collect::<Result<_>>()?;
        ensure!(
            items.iter().all(|v| info.choices.contains(v)),
            "Unknown list choice"
        );
        let flags = widget.field_flags()?;
        ensure!(
            items.len() <= 1 || flags.contains(FieldFlags::MULTI_SELECT),
            "This list accepts one selection"
        );
        let mut field = field_parent(&object)?;
        field.dict_put("V", array_of_text(pdf, &items)?)?;
        field.dict_delete("I")?;
        let mut annotation = widget.into_annotation();
        annotation.set_rect(info.rect)?;
        annotation.update()?;
    } else {
        let fill = if info.kind == FieldKind::Checkbox {
            if input == &Value::Bool(false)
                || input.is_null()
                || ["", "Off", "false", "False", "0"].contains(&string.as_str())
            {
                "Off".into()
            } else {
                ensure!(
                    !info.on_state.is_empty(),
                    "Checkbox has no selectable appearance"
                );
                writable_state(&info.on_state)?;
                info.on_state
            }
        } else {
            if matches!(info.kind, FieldKind::Combo | FieldKind::List) {
                ensure!(
                    string.is_empty()
                        || info.choices.contains(&string)
                        || widget.field_flags()?.contains(FieldFlags::EDIT),
                    "Unknown field choice"
                );
            }
            string
        };
        ensure!(
            widget.set_value(pdf, &fill, true)?,
            "Field rejected the value"
        );
        widget.update()?;
    }
    Ok(())
}

impl Document {
    pub fn fields(&self) -> Result<Vec<FieldInfo>> {
        list_fields(&self.inner)
    }

    pub fn create_field(&mut self, page_no: usize, rect: Rect, settings: NewField) -> Result<i32> {
        self.check_page(page_no)?;
        validate_rect(rect)?;
        ensure!(
            settings.fontsize.is_finite() && (0. ..=72.).contains(&settings.fontsize),
            "Invalid field font size"
        );
        let names: BTreeSet<_> = self.fields()?.into_iter().map(|f| f.name).collect();
        let name = settings.name.clone().unwrap_or_else(|| {
            (1..)
                .map(|i| format!("{}{i}", settings.kind.prefix()))
                .find(|n| !names.contains(n))
                .unwrap()
        });
        check_name(&name)?;
        self.edit("Add form field", Operation::EditForms, |pdf| {
            let font = default_font(pdf)?;
            let mut flags = settings.kind.flags();
            flags.set(FieldFlags::REQUIRED, settings.required);
            flags.set(FieldFlags::READ_ONLY, settings.readonly);
            flags.set(
                FieldFlags::MULTILINE,
                settings.multiline && settings.kind == FieldKind::Text,
            );
            let mut page = pdf.load_pdf_page(page_no as i32)?;
            let bounds = page.bounds()?;
            ensure!(
                rect.x0 >= bounds.x0
                    && rect.y0 >= bounds.y0
                    && rect.x1 <= bounds.x1
                    && rect.y1 <= bounds.y1,
                "Field rectangle is outside the page"
            );
            let mut annot = page.create_annotation(PdfAnnotationType::Widget)?;
            let mut object = annot.object();
            object.dict_put("FT", PdfObject::new_name(settings.kind.field_type())?)?;
            object.dict_put("T", PdfObject::new_string(&name)?)?;
            object.dict_put("TU", PdfObject::new_string(&settings.tooltip)?)?;
            object.dict_put("Ff", PdfObject::new_int(flags.bits())?)?;
            object.dict_put(
                "DA",
                PdfObject::new_string(&format!("/{font} {} Tf 0 g", settings.fontsize))?,
            )?;
            let mut appearance = pdf.new_dict()?;
            let mut border_color = pdf.new_array()?;
            for component in [0.4, 0.45, 0.5] {
                border_color.array_push(PdfObject::new_real(component)?)?;
            }
            appearance.dict_put("BC", border_color)?;
            object.dict_put("MK", appearance)?;
            let choices = if settings.choices.is_empty() {
                vec!["Option 1".into(), "Option 2".into()]
            } else {
                settings.choices.clone()
            };
            if matches!(settings.kind, FieldKind::Combo | FieldKind::List) {
                object.dict_put("Opt", array_of_text(pdf, &choices)?)?;
            }
            if matches!(settings.kind, FieldKind::Checkbox | FieldKind::Radio) {
                object.dict_put("AS", PdfObject::new_name("Off")?)?;
                object.dict_put("V", PdfObject::new_name("Off")?)?;
            }
            if settings.kind == FieldKind::Button {
                let mut mk = object.get_dict("MK")?.context("Field appearance missing")?;
                mk.dict_put(
                    "CA",
                    PdfObject::new_string(if settings.caption.is_empty() {
                        &name
                    } else {
                        &settings.caption
                    })?,
                )?;
                object.dict_put("MK", mk)?;
            }
            annot.set_rect(rect)?;
            annot.set_border_width(1.)?;
            acro_fields(pdf)?.array_push(object.try_clone()?)?;
            annot.update()?;
            let xref = annot.xref()?;
            if settings.kind == FieldKind::Radio {
                join_radio(
                    pdf,
                    &mut object,
                    &name,
                    flags & (FieldFlags::REQUIRED | FieldFlags::READ_ONLY),
                )?;
            }
            if !matches!(settings.kind, FieldKind::Signature | FieldKind::Button) {
                let initial = if settings.value.is_null()
                    && matches!(settings.kind, FieldKind::Combo | FieldKind::List)
                {
                    Value::String(choices[0].clone())
                } else {
                    settings.value.clone()
                };
                apply_value(pdf, page_no, xref, &initial, false)?;
            }
            Ok(xref)
        })
    }
    pub fn set_field_value(&mut self, page: usize, xref: i32, input: Value) -> Result<()> {
        self.check_page(page)?;
        self.edit("Fill form", Operation::FillForms, |pdf| {
            apply_value(pdf, page, xref, &input, true)
        })
    }
    pub fn update_field(&mut self, page_no: usize, xref: i32, changes: FieldChanges) -> Result<()> {
        self.check_page(page_no)?;
        if let Some(name) = &changes.name {
            check_name(name)?;
        }
        if let Some(rect) = changes.rect {
            validate_rect(rect)?;
        }
        if let Some(size) = changes.fontsize {
            ensure!(
                size.is_finite() && (0. ..=72.).contains(&size),
                "Invalid field font size"
            );
        }
        self.edit("Edit field properties", Operation::EditForms, |pdf| {
            let font = if changes.fontsize.is_some() {
                Some(default_font(pdf)?)
            } else {
                None
            };
            let page = pdf.load_pdf_page(page_no as i32)?;
            let widget = page
                .load_widget(xref)?
                .context("Form field no longer exists")?;
            let info = widget_info(page_no, &widget)?;
            if let Some(rect) = changes.rect {
                let bounds = page.bounds()?;
                ensure!(
                    rect.x0 >= bounds.x0
                        && rect.y0 >= bounds.y0
                        && rect.x1 <= bounds.x1
                        && rect.y1 <= bounds.y1,
                    "Field rectangle is outside the page"
                );
            }
            let mut object = widget.annotation().object();
            let mut field = field_parent(&object)?;
            if let Some(name) = &changes.name {
                field.dict_put("T", PdfObject::new_string(name)?)?;
            }
            if let Some(tooltip) = &changes.tooltip {
                field.dict_put("TU", PdfObject::new_string(tooltip)?)?;
            }
            let mut flags = widget.field_flags()?;
            for (setting, flag) in [
                (changes.required, FieldFlags::REQUIRED),
                (changes.readonly, FieldFlags::READ_ONLY),
                (
                    changes.multiline.filter(|_| info.kind == FieldKind::Text),
                    FieldFlags::MULTILINE,
                ),
            ] {
                if let Some(enabled) = setting {
                    flags.set(flag, enabled);
                }
            }
            field.dict_put("Ff", PdfObject::new_int(flags.bits())?)?;
            if let Some(choices) = &changes.choices {
                ensure!(
                    matches!(info.kind, FieldKind::Combo | FieldKind::List),
                    "Only choice fields have choices"
                );
                field.dict_put("Opt", array_of_text(pdf, choices)?)?;
            }
            if let Some(size) = changes.fontsize {
                object.dict_put(
                    "DA",
                    PdfObject::new_string(&format!("/{} {size} Tf 0 g", font.as_deref().unwrap()))?,
                )?;
            }
            // Geometry refresh marks the appearance dirty. MuPDF preserves the
            // radio group's value and keeps field flags on its parent.
            let mut annotation = widget.into_annotation();
            annotation.set_rect(changes.rect.unwrap_or(info.rect))?;
            annotation.update()?;
            Ok(())
        })
    }
    pub fn delete_field(&mut self, page_no: usize, xref: i32) -> Result<()> {
        self.check_page(page_no)?;
        self.edit("Delete form field", Operation::EditForms, |pdf| {
            let mut page = pdf.load_pdf_page(page_no as i32)?;
            let widget = page
                .load_widget(xref)?
                .context("Form field no longer exists")?;
            page.delete_widget(widget)?;
            Ok(())
        })
    }
    pub fn flatten_forms(&mut self) -> Result<()> {
        self.edit("Flatten form fields", Operation::Modify, |pdf| {
            pdf.bake(false, true)?;
            Ok(())
        })
    }
    pub fn export_form_values(&self) -> Result<Map<String, Value>> {
        self.require(Operation::Copy)?;
        let mut values = Map::new();
        for field in self.fields()? {
            match field.kind {
                FieldKind::Signature | FieldKind::Button => {}
                FieldKind::Checkbox => {
                    values.insert(
                        field.name,
                        Value::Bool(
                            field
                                .value
                                .as_str()
                                .is_some_and(|s| s != "Off" && !s.is_empty()),
                        ),
                    );
                }
                FieldKind::Radio => {
                    if field
                        .value
                        .as_str()
                        .is_some_and(|s| s != "Off" && !s.is_empty())
                    {
                        values.insert(field.name, field.value);
                    } else {
                        values
                            .entry(field.name)
                            .or_insert(Value::String("Off".into()));
                    }
                }
                _ => {
                    values.insert(field.name, field.value);
                }
            }
        }
        Ok(values)
    }
    pub fn import_form_values(&mut self, values: Map<String, Value>) -> Result<usize> {
        Ok(self.import_form_values_counted(values)?.0)
    }
    /// Returns (fields filled, read-only fields skipped). Exported data includes
    /// read-only fields, so a round trip must skip them rather than fail.
    pub fn import_form_values_counted(
        &mut self,
        values: Map<String, Value>,
    ) -> Result<(usize, usize)> {
        self.edit("Import form data", Operation::FillForms, |pdf| {
            let (mut count, mut skipped) = (0, 0);
            for field in list_fields(pdf)? {
                if matches!(field.kind, FieldKind::Signature | FieldKind::Button) {
                    continue;
                }
                if let Some(value) = values.get(&field.name) {
                    if field.readonly {
                        skipped += 1;
                        continue;
                    }
                    apply_value(pdf, field.page, field.xref, value, true)?;
                    count += 1;
                }
            }
            Ok((count, skipped))
        })
    }
    pub fn form_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(&self.export_form_values()?)?)
    }
    pub fn form_xfdf(&self) -> Result<String> {
        let mut output = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\"><fields>");
        for (name, data) in self.export_form_values()? {
            output.push_str(&format!("<field name=\"{}\">", xml_escape(&name)?));
            let values = match data {
                Value::Array(v) => v,
                v => vec![v],
            };
            for item in values {
                let string = match item {
                    Value::Bool(true) => "Yes".into(),
                    Value::Bool(false) => "Off".into(),
                    Value::Null => String::new(),
                    Value::String(s) => s,
                    value => value.to_string(),
                };
                output.push_str(&format!("<value>{}</value>", xml_escape(&string)?));
            }
            output.push_str("</field>");
        }
        output.push_str("</fields></xfdf>");
        Ok(output)
    }
    pub fn reset_form(&mut self) -> Result<()> {
        self.edit("Reset form", Operation::FillForms, |pdf| {
            for field in list_fields(pdf)? {
                if field.readonly || matches!(field.kind, FieldKind::Signature | FieldKind::Button)
                {
                    continue;
                }
                apply_value(pdf, field.page, field.xref, &Value::Null, true)?;
            }
            Ok(())
        })
    }
    pub fn required_fields(&self) -> Result<Vec<String>> {
        let mut missing = BTreeSet::new();
        let mut filled = BTreeSet::new();
        for field in self.fields()? {
            if !field.required {
                continue;
            }
            missing.insert(field.name.clone());
            let has_value = match field.value {
                Value::String(s) => {
                    !s.trim().is_empty()
                        && (!matches!(field.kind, FieldKind::Checkbox | FieldKind::Radio)
                            || s != "Off")
                }
                Value::Array(a) => !a.is_empty(),
                Value::Bool(b) => b,
                _ => false,
            };
            if has_value {
                filled.insert(field.name);
            }
        }
        Ok(missing.difference(&filled).cloned().collect())
    }
}

fn xml_escape(input: &str) -> Result<String> {
    ensure!(
        input
            .chars()
            .all(|c| matches!(c, '\t' | '\n' | '\r')
                || c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}'),
        "Form data contains characters XML cannot represent"
    );
    Ok(input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;"))
}

/// Parse bounded JSON, XFDF or FDF data. XML entities/DTDs are not enabled.
pub fn parse_form_data(input: &str) -> Result<Map<String, Value>> {
    ensure!(input.len() <= 16 * 1024 * 1024, "Form data exceeds 16 MiB");
    let input = input.trim_start_matches('\u{feff}').trim_start();
    if input.starts_with('{') {
        return Ok(serde_json::from_str(input)?);
    }
    if input.starts_with('<') {
        let xml = roxmltree::Document::parse_with_options(
            input,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 100_000,
            },
        )?;
        ensure!(
            xml.root_element().tag_name().name() == "xfdf",
            "Expected XFDF form data"
        );
        let mut output = Map::new();
        fn walk(
            node: roxmltree::Node<'_, '_>,
            prefix: &str,
            depth: usize,
            output: &mut Map<String, Value>,
        ) -> Result<()> {
            ensure!(depth <= 64, "Form hierarchy is too deep");
            for field in node.children().filter(|n| {
                n.has_tag_name(("http://ns.adobe.com/xfdf/", "field")) || n.has_tag_name("field")
            }) {
                let part = field.attribute("name").context("Field name missing")?;
                let name = format!("{prefix}{part}");
                check_name(&name)?;
                let values: Vec<_> = field
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "value")
                    .map(|n| {
                        Value::String(
                            n.children()
                                .filter(|n| n.is_text())
                                .filter_map(|n| n.text())
                                .collect(),
                        )
                    })
                    .collect();
                if !values.is_empty() {
                    ensure!(
                        !output.contains_key(&name),
                        "Duplicate field data for {name}"
                    );
                    output.insert(
                        name.clone(),
                        if values.len() == 1 {
                            values[0].clone()
                        } else {
                            Value::Array(values)
                        },
                    );
                }
                walk(field, &format!("{name}."), depth + 1, output)?;
            }
            Ok(())
        }
        for fields in xml
            .root_element()
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "fields")
        {
            walk(fields, "", 0, &mut output)?;
        }
        return Ok(output);
    }
    if input.starts_with("%FDF-") {
        // MuPDF's PDF-object parser understands escaped/nested strings and hex
        // values, unlike splitting field data on '/T' or parentheses.
        let holder = PdfDocument::new();
        let start = input.find("<<").context("FDF dictionary missing")?;
        let root = holder.new_object_from_str(&input[start..])?;
        let fields = root
            .get_dict("FDF")?
            .context("FDF root missing")?
            .get_dict("Fields")?
            .context("FDF fields missing")?;
        fn walk(
            fields: PdfObject,
            prefix: &str,
            depth: usize,
            output: &mut Map<String, Value>,
        ) -> Result<()> {
            ensure!(
                depth <= 64 && fields.len()? <= 10_000,
                "FDF field hierarchy is too large"
            );
            for field in fields.array_iter()? {
                let field = field?;
                let name = format!("{prefix}{}", text(field.get_dict("T")?)?);
                check_name(&name)?;
                if let Some(v) = field.get_dict("V")? {
                    ensure!(
                        !output.contains_key(&name),
                        "Duplicate field data for {name}"
                    );
                    output.insert(name.clone(), value(Some(v))?);
                }
                if let Some(kids) = field.get_dict("Kids")? {
                    walk(kids, &format!("{name}."), depth + 1, output)?;
                }
            }
            Ok(())
        }
        let mut output = Map::new();
        walk(fields, "", 0, &mut output)?;
        return Ok(output);
    }
    bail!("Unrecognized form data; expected JSON, XFDF or FDF")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_fields_are_reachable_from_catalog_with_font_resources() -> Result<()> {
        let mut doc = Document::blank()?;
        let a = doc.create_field(
            0,
            Rect::new(10., 10., 100., 30.),
            NewField::new(FieldKind::Text),
        )?;
        let b = doc.create_field(
            0,
            Rect::new(10., 50., 100., 70.),
            NewField::new(FieldKind::Text),
        )?;
        let form = doc
            .inner
            .trailer()?
            .get_dict("Root")?
            .unwrap()
            .get_dict("AcroForm")?
            .unwrap();
        let fields = form.get_dict("Fields")?.unwrap();
        let ids = fields
            .array_iter()?
            .map(|o| o?.as_indirect())
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(ids, vec![a, b]);
        let fonts = form.get_dict("DR")?.unwrap().get_dict("Font")?.unwrap();
        let font = fonts.get_dict("AxentraHelv0")?.unwrap();
        assert_eq!(font.get_dict("BaseFont")?.unwrap().as_name()?, b"Helvetica");
        doc.set_field_value(0, a, Value::String("Catalog field".into()))?;
        let copy = doc.extract_pages(&[0])?;
        assert_eq!(copy.fields()?.len(), 2);
        assert_eq!(copy.fields()?[0].value, "Catalog field");
        Ok(())
    }
    #[test]
    fn create_fill_save_reopen_reset_and_flatten() -> Result<()> {
        let mut document = Document::blank()?;
        let mut field = NewField::new(FieldKind::Text);
        field.required = true;
        let name = document.create_field(0, Rect::new(72., 100., 300., 125.), field)?;
        let check = document.create_field(
            0,
            Rect::new(72., 140., 90., 158.),
            NewField::new(FieldKind::Checkbox),
        )?;
        let mut field = NewField::new(FieldKind::Combo);
        field.choices = vec!["Red".into(), "Green".into(), "Blue".into()];
        let combo = document.create_field(0, Rect::new(72., 180., 250., 205.), field)?;
        document.create_field(
            0,
            Rect::new(72., 300., 300., 350.),
            NewField::new(FieldKind::Signature),
        )?;
        assert_eq!(document.required_fields()?, vec!["Text1"]);
        document.set_field_value(0, name, Value::String("Alice".into()))?;
        document.set_field_value(0, check, Value::Bool(true))?;
        document.set_field_value(0, combo, Value::String("Blue".into()))?;
        let values = document.export_form_values()?;
        assert_eq!(values["Text1"], "Alice");
        assert_eq!(values["Check Box1"], true);
        assert_eq!(values["Combo Box1"], "Blue");
        assert!(document.required_fields()?.is_empty());
        assert_eq!(document.fields()?.len(), 4);
        let temp = tempfile::tempdir()?;
        document.save(&temp.path().join("form.pdf"))?;
        let mut reopened = Document::open(&temp.path().join("form.pdf"), None)?;
        assert_eq!(reopened.export_form_values()?, values);
        reopened.reset_form()?;
        assert_eq!(reopened.export_form_values()?["Text1"], "");
        assert_eq!(reopened.export_form_values()?["Check Box1"], false);
        assert_eq!(reopened.import_form_values(values)?, 3);
        reopened.flatten_forms()?;
        assert!(reopened.fields()?.is_empty());
        assert!(reopened.text(0)?.contains("Alice"));
        reopened.undo()?;
        assert_eq!(reopened.fields()?.len(), 4);
        Ok(())
    }
    #[test]
    fn self_referencing_value_array_does_not_recurse_forever() -> Result<()> {
        let mut document = Document::blank()?;
        let xref = document.create_field(
            0,
            Rect::new(72., 100., 300., 125.),
            NewField::new(FieldKind::Text),
        )?;
        document.edit("Cycle fixture", Operation::Modify, |pdf| {
            let array = pdf.new_array()?;
            let mut cycle = pdf.add_object(&array)?;
            cycle.array_push(cycle.try_clone()?)?;
            let mut widget = pdf.new_indirect(xref, 0)?;
            widget.dict_put("V", cycle)?;
            Ok(())
        })?;
        let reopened = Document::from_bytes(&document.snapshot()?, None)?;
        let fields = reopened.fields()?;
        assert_eq!(fields.len(), 1);
        assert!(fields[0].value.is_array());
        Ok(())
    }
    #[test]
    fn radios_are_exclusive_and_survive_reopen() -> Result<()> {
        let mut document = Document::blank()?;
        let mut field = NewField::new(FieldKind::Radio);
        field.name = Some("Choice".into());
        field.required = true;
        let a = document.create_field(0, Rect::new(72., 100., 90., 118.), field.clone())?;
        let b = document.create_field(0, Rect::new(120., 100., 138., 118.), field)?;
        let fields = document.fields()?;
        assert_ne!(fields[0].on_state, fields[1].on_state);
        assert_eq!(document.required_fields()?, vec!["Choice"]);
        document.set_field_value(0, a, Value::Bool(true))?;
        document.set_field_value(0, b, Value::Bool(true))?;
        let fields = document.fields()?;
        assert_eq!(fields[0].value, "Off");
        assert_eq!(fields[1].value, fields[1].on_state);
        assert!(document.required_fields()?.is_empty());
        let reopened = Document::from_bytes(&document.snapshot()?, None)?;
        assert_eq!(reopened.fields()?[0].value, "Off");
        assert_eq!(reopened.fields()?[1].value, fields[1].on_state);
        assert_eq!(reopened.export_form_values()?.len(), 1);
        Ok(())
    }
    #[test]
    fn bad_import_rolls_back_all_fields_and_readonly_is_enforced() -> Result<()> {
        let mut document = Document::blank()?;
        let a = document.create_field(
            0,
            Rect::new(72., 100., 300., 125.),
            NewField::new(FieldKind::Text),
        )?;
        let mut field = NewField::new(FieldKind::Text);
        field.readonly = true;
        let b = document.create_field(0, Rect::new(72., 140., 300., 165.), field)?;
        let mut combo = NewField::new(FieldKind::Combo);
        combo.choices = vec!["Red".into(), "Blue".into()];
        document.create_field(0, Rect::new(72., 180., 300., 205.), combo)?;
        let before = document.snapshot()?;
        assert!(document
            .set_field_value(0, b, Value::String("no".into()))
            .is_err());
        // An invalid value anywhere rolls back every field in the import.
        let values = serde_json::from_value(
            serde_json::json!({"Text1":"changed","Combo Box1":"Purple"}),
        )?;
        assert!(document.import_form_values(values).is_err());
        assert_eq!(&*before, &*document.snapshot()?);
        // Export -> Import round trip: read-only fields are skipped, not fatal.
        let mut exported = document.export_form_values()?;
        exported.insert("Text1".into(), Value::String("changed".into()));
        exported.insert("Text2".into(), Value::String("blocked".into()));
        assert_eq!(document.import_form_values_counted(exported)?, (2, 1));
        let fields = document.fields()?;
        assert_eq!(fields[0].value, "changed");
        assert_eq!(fields[1].value, "");
        document.undo()?;
        document.set_field_value(0, a, Value::String("yes".into()))?;
        document.delete_field(0, b)?;
        assert_eq!(document.fields()?.len(), 2);
        document.undo()?;
        assert_eq!(document.fields()?.len(), 3);
        Ok(())
    }
    #[test]
    fn radio_properties_apply_to_group_and_preserve_selection() -> Result<()> {
        let mut document = Document::blank()?;
        let mut field = NewField::new(FieldKind::Radio);
        field.name = Some("Choice".into());
        field.required = true;
        field.readonly = true;
        let a = document.create_field(0, Rect::new(72., 100., 90., 118.), field.clone())?;
        field.readonly = false;
        let b = document.create_field(0, Rect::new(120., 100., 138., 118.), field)?;
        assert!(document.fields()?.iter().all(|f| f.required && f.readonly));
        document.update_field(
            0,
            b,
            FieldChanges {
                readonly: Some(false),
                ..Default::default()
            },
        )?;
        assert!(document.fields()?.iter().all(|f| f.required && !f.readonly));
        document.set_field_value(0, a, Value::Bool(true))?;
        document.update_field(
            0,
            b,
            FieldChanges {
                name: Some("Renamed".into()),
                ..Default::default()
            },
        )?;
        let fields = document.fields()?;
        assert!(fields.iter().all(|f| f.name == "Renamed"));
        assert_eq!(fields[0].value, fields[0].on_state);
        assert_eq!(fields[1].value, "Off");
        for f in fields {
            assert!(document
                .inner
                .new_indirect(f.xref, 0)?
                .get_dict("Ff")?
                .is_none());
        }
        Ok(())
    }
    #[test]
    fn form_data_roundtrips_escaping_nested_names_and_multiple_values() -> Result<()> {
        let mut document = Document::blank()?;
        let mut field = NewField::new(FieldKind::Text);
        field.name = Some("A<&\"B".into());
        let xref = document.create_field(0, Rect::new(72., 100., 300., 125.), field)?;
        document.set_field_value(0, xref, Value::String("Zoë & <friends>".into()))?;
        assert_eq!(
            parse_form_data(&document.form_json()?)?,
            document.export_form_values()?
        );
        assert_eq!(
            parse_form_data(&document.form_xfdf()?)?,
            document.export_form_values()?
        );
        let nested = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><fields><field name="Contact"><field name="Names"><value>Alice</value><value>Bob</value></field></field></fields></xfdf>"#;
        assert_eq!(
            parse_form_data(nested)?["Contact.Names"],
            serde_json::json!(["Alice", "Bob"])
        );
        let fdf = r"%FDF-1.2
1 0 obj << /FDF << /Fields [ << /T (Name) /V (Bob \(Sales\)) >> << /T (Agreed) /V /Yes >> ] >> >> endobj";
        assert_eq!(parse_form_data(fdf)?["Name"], "Bob (Sales)");
        assert_eq!(parse_form_data(fdf)?["Agreed"], "Yes");
        assert!(parse_form_data(r#"<!DOCTYPE xfdf [<!ENTITY data SYSTEM "file:///etc/passwd">]><xfdf><fields><field name="x"><value>&data;</value></field></fields></xfdf>"#).is_err());
        Ok(())
    }
    #[test]
    fn encryption_allows_filling_without_granting_design_or_copy_permissions() -> Result<()> {
        use mupdf::pdf::{Encryption, PdfWriteOptions, Permission};
        let mut owner = Document::blank()?;
        let xref = owner.create_field(
            0,
            Rect::new(72., 100., 300., 125.),
            NewField::new(FieldKind::Text),
        )?;
        let mut options = PdfWriteOptions::default();
        options.set_encryption(Encryption::Aes256);
        options.set_user_password("reader");
        options.set_owner_password("owner");
        options.set_permissions(Permission::FORM);
        let mut bytes = vec![];
        owner.inner.write_to_with_options(&mut bytes, options)?;
        let mut reader = Document::from_bytes(&bytes, Some("reader"))?;
        reader.set_field_value(0, xref, Value::String("Allowed fill".into()))?;
        assert!(reader.export_form_values().is_err());
        assert!(reader
            .update_field(
                0,
                xref,
                FieldChanges {
                    name: Some("Blocked".into()),
                    ..Default::default()
                }
            )
            .is_err());
        assert!(reader.delete_field(0, xref).is_err());
        assert!(reader.flatten_forms().is_err());
        assert!(reader
            .create_field(
                0,
                Rect::new(72., 150., 300., 175.),
                NewField::new(FieldKind::Text)
            )
            .is_err());
        let saved = reader.snapshot()?;
        assert!(Document::from_bytes(&saved, None).is_err());
        let reopened = Document::from_bytes(&saved, Some("owner"))?;
        assert_eq!(reopened.export_form_values()?["Text1"], "Allowed fill");
        Ok(())
    }
}
