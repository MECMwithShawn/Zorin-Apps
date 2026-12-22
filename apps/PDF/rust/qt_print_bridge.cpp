// QtPrintSupport is absent from the generated Rust bindings. These wrappers
// expose Qt objects/settings only. Selection, permissions and painting are Rust.
#include <QPrinter>
#include <QPrintDialog>
#include <QDialog>
#include <QString>

extern "C" {
struct AxentraPrintSettings {
    int range, first, last, resolution, reverse, copies, collate, hardware_copies;
};
QPrinter *axentra_printer_new() { return new QPrinter(QPrinter::HighResolution); }
void axentra_printer_delete(QPrinter *printer) { delete printer; }
void axentra_printer_setup(QPrinter *printer, const QString *name, int pages) {
    printer->setDocName(*name);
    printer->setFromTo(1, pages);
}
QDialog *axentra_print_dialog(QPrinter *printer, QWidget *parent, int pages) {
    auto dialog = new QPrintDialog(printer, parent);
    dialog->setOption(QAbstractPrintDialog::PrintCurrentPage, true);
    dialog->setMinMax(1, pages);
    return dialog;
}
QPaintDevice *axentra_printer_device(QPrinter *printer) { return printer; }
void axentra_printer_settings(QPrinter *printer, AxentraPrintSettings *settings) {
    settings->range = int(printer->printRange());
    settings->first = printer->fromPage();
    settings->last = printer->toPage();
    settings->resolution = printer->resolution();
    settings->reverse = printer->pageOrder() == QPrinter::LastPageFirst;
    settings->copies = printer->copyCount();
    settings->collate = printer->collateCopies();
    settings->hardware_copies = printer->supportsMultipleCopies();
}
bool axentra_printer_new_page(QPrinter *printer) { return printer->newPage(); }
bool axentra_printer_abort(QPrinter *printer) { return printer->abort(); }
int axentra_printer_state(QPrinter *printer) { return int(printer->printerState()); }
void axentra_printer_pdf(QPrinter *printer, const QString *path, int range,
                        int first, int last, bool reverse) {
    printer->setOutputFormat(QPrinter::PdfFormat);
    printer->setOutputFileName(*path);
    printer->setResolution(300);
    printer->setPrintRange(QPrinter::PrintRange(range));
    printer->setFromTo(first, last);
    printer->setPageOrder(reverse ? QPrinter::LastPageFirst : QPrinter::FirstPageFirst);
}
}
