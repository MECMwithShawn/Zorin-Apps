use super::*;
use anyhow::ensure;
use axentra_pdf::{
    document::Operation,
    printing::{selected_pages, Selection},
};
use qt_core::{QRect, QString};
use qt_gui::{QPaintDevice, QPainter};

#[repr(C)]
#[derive(Default)]
struct Settings {
    range: i32,
    first: i32,
    last: i32,
    resolution: i32,
    reverse: i32,
    copies: i32,
    collate: i32,
    hardware_copies: i32,
}
extern "C" {
    fn axentra_printer_new() -> *mut c_void;
    fn axentra_printer_delete(printer: *mut c_void);
    fn axentra_printer_setup(printer: *mut c_void, name: *const QString, pages: i32);
    fn axentra_print_dialog(printer: *mut c_void, parent: *mut QWidget, pages: i32)
        -> *mut QDialog;
    fn axentra_printer_device(printer: *mut c_void) -> *mut QPaintDevice;
    fn axentra_printer_settings(printer: *mut c_void, settings: *mut Settings);
    fn axentra_printer_new_page(printer: *mut c_void) -> bool;
    fn axentra_printer_abort(printer: *mut c_void) -> bool;
    fn axentra_printer_state(printer: *mut c_void) -> i32;
    fn axentra_printer_pdf(
        printer: *mut c_void,
        path: *const QString,
        range: i32,
        first: i32,
        last: i32,
        reverse: bool,
    );
}
struct Printer(*mut c_void);
impl Drop for Printer {
    fn drop(&mut self) {
        unsafe { axentra_printer_delete(self.0) }
    }
}
impl Printer {
    unsafe fn new(doc: &Document) -> Result<Self> {
        doc.require(Operation::Print)?;
        let printer = Self(axentra_printer_new());
        ensure!(!printer.0.is_null(), "Could not create the printer");
        let title = doc
            .path()
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.pdf".into());
        axentra_printer_setup(
            printer.0,
            qs(title).as_raw_ptr(),
            i32::try_from(doc.page_count()?)?,
        );
        Ok(printer)
    }
    unsafe fn dialog(&self, window: Ptr<QMainWindow>, pages: usize) -> Result<bool> {
        let dialog = QBox::from_raw(axentra_print_dialog(
            self.0,
            window.static_upcast::<QWidget>().as_mut_raw_ptr(),
            i32::try_from(pages)?,
        ));
        ensure!(!dialog.is_null(), "Could not open the print dialog");
        dialog.set_object_name(&qs("PrintDialog"));
        let accepted = dialog.exec() == q_dialog::DialogCode::Accepted.to_int();
        // The dialog holds a QPrinter* that is deleted when printing ends.
        // Unparent it so dropping the QBox deletes it now, not at exit.
        dialog.set_parent_1a(cpp_core::NullPtr);
        Ok(accepted)
    }
    unsafe fn paint(&self, doc: &Document, current: usize) -> Result<usize> {
        doc.require(Operation::Print)?;
        let mut settings = Settings::default();
        axentra_printer_settings(self.0, &mut settings);
        let selection = match settings.range {
            0 => Selection::All,
            2 => Selection::Range {
                first: usize::try_from(settings.first)?,
                last: usize::try_from(settings.last)?,
            },
            3 => Selection::Current(current),
            _ => bail!("The selected print range is not supported"),
        };
        let pages = selected_pages(doc.page_count()?, selection, settings.reverse != 0)?;
        let copies = if settings.hardware_copies != 0 {
            1
        } else {
            settings.copies.max(1) as usize
        };
        ensure!(
            copies <= 999 && pages.len().saturating_mul(copies) <= 100_000,
            "Print job is too large"
        );
        let mut order = Vec::with_capacity(pages.len() * copies);
        if settings.collate != 0 {
            for _ in 0..copies {
                order.extend_from_slice(&pages);
            }
        } else {
            for page in pages {
                order.extend(std::iter::repeat_n(page, copies));
            }
        }
        let dpi = doc.print_dpi(u32::try_from(settings.resolution)?)?;
        // Preflight page dimensions before submitting any page to the spooler.
        for &page in &order {
            let bounds = doc.page_bounds(page)?;
            let pixels = f64::from(bounds.width())
                * f64::from(bounds.height())
                * (f64::from(dpi) / 72.).powi(2);
            ensure!(
                pixels > 0. && pixels <= 32_000_000.,
                "Page exceeds the safe printing size"
            );
        }
        let painter = QPainter::new_0a();
        ensure!(
            painter.begin(Ptr::from_raw(axentra_printer_device(self.0))),
            "Could not start the print job"
        );
        let result = (|| -> Result<()> {
            for (number, &page) in order.iter().enumerate() {
                if number > 0 {
                    ensure!(
                        axentra_printer_new_page(self.0),
                        "The printer could not start another page"
                    );
                }
                let bytes = doc.render_for_print(page, dpi)?;
                let image =
                    QImage::from_data_uchar_int(bytes.as_ptr(), i32::try_from(bytes.len())?);
                ensure!(!image.is_null(), "Could not decode the printed page");
                let view = painter.viewport();
                let ratio = (view.width() as f64 / image.width() as f64)
                    .min(view.height() as f64 / image.height() as f64);
                let width = (image.width() as f64 * ratio).round() as i32;
                let height = (image.height() as f64 * ratio).round() as i32;
                let target = QRect::from_4_int(
                    view.x() + (view.width() - width) / 2,
                    view.y() + (view.height() - height) / 2,
                    width,
                    height,
                );
                painter.draw_image_q_rect_q_image(&target, &image);
                ensure!(
                    axentra_printer_state(self.0) < 2,
                    "The print job was aborted or failed"
                );
            }
            Ok(())
        })();
        if result.is_err() {
            axentra_printer_abort(self.0);
        }
        let finished = painter.end();
        result?;
        ensure!(
            finished && axentra_printer_state(self.0) < 2,
            "The printer could not finish the job"
        );
        Ok(order.len())
    }
}
impl Desktop {
    pub(super) unsafe fn print_document(&mut self) -> Result<()> {
        let index = self.current()?;
        let tab = &self.documents[index];
        let printer = Printer::new(&tab.doc)?;
        if !printer.dialog(self.window, tab.doc.page_count()?)? {
            return Ok(());
        }
        let count = printer.paint(&tab.doc, tab.page)?;
        self.status
            .set_text(&qs(format!("Sent {count} page(s) to the printer")));
        Ok(())
    }
}

pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use std::cell::Cell;
    actions["new"].trigger();
    {
        let mut desktop = state.borrow_mut();
        let index = desktop.current()?;
        let doc = &mut desktop.documents[index].doc;
        doc.add_blank_page(595., 842.)?;
        doc.add_blank_page(842., 595.)?;
        for i in 0..3 {
            doc.add_text(i, 40., 100., 30., &format!("Printing Page {}", i + 1))?;
        }
        doc.save(&output.join("print-source.pdf"))?;
        desktop.refresh()?;
    }
    // Exercise the real platform dialog and cancel without a spooler side effect.
    let reached = Rc::new(Cell::new(false));
    let observed = reached.clone();
    let timer = QTimer::new_1a(state.borrow().window);
    let ptr = timer.as_ptr();
    let output_copy = output.to_owned();
    let slot = SlotNoArgs::new(&timer, move || {
        let modal = QApplication::active_modal_widget();
        if !modal.is_null() && modal.object_name().to_std_string() == "PrintDialog" {
            observed.set(true);
            modal
                .grab_0a()
                .save_q_string(&qs(output_copy.join("print-dialog.png").to_string_lossy()));
            modal.static_downcast::<QDialog>().reject();
            ptr.stop();
        }
    });
    timer.timeout().connect(&slot);
    timer.start_1a(100);
    actions["print"].trigger();
    timer.stop();
    ensure!(reached.get(), "Print action did not open the native dialog");
    let desktop = state.borrow();
    let doc = &desktop.documents[desktop.current()?].doc;
    for (name, range, first, last, reverse, expected) in [
        ("print-all.pdf", 0, 1, 3, false, 3),
        ("print-range.pdf", 2, 2, 3, true, 2),
        ("print-current.pdf", 3, 1, 3, false, 1),
    ] {
        let printer = Printer::new(doc)?;
        let path = output.join(name);
        axentra_printer_pdf(
            printer.0,
            qs(path.to_string_lossy()).as_raw_ptr(),
            range,
            first,
            last,
            reverse,
        );
        ensure!(
            printer.paint(doc, 1)? == expected,
            "Unexpected printed page count"
        );
        ensure!(
            Document::open(&path, None)?.page_count()? == expected,
            "Printed output did not reopen"
        );
    }
    std::fs::write(
        output.join("printing-native.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "ok":true, "checks":["File/Print native dialog and Cancel","all pages to Qt PDF printer",
            "page range and reverse order","current page","portrait and landscape scaling","printed PDFs reopen"],
            "remaining":["Physical printer/spooler delivery is not exercised"]
        }))?,
    )?;
    drop(desktop);
    actions["close"].trigger();
    Ok(())
}
