mod desktop;

/// Qt 5 on GNOME picks XWayland unless told otherwise. Prefer native Wayland
/// when the session has it and the Qt Wayland platform plugin is installed;
/// AXENTRA_PDF_X11=1 or an explicit QT_QPA_PLATFORM keeps the old behaviour.
fn prefer_native_wayland() {
    if std::env::var_os("QT_QPA_PLATFORM").is_some()
        || std::env::var_os("WAYLAND_DISPLAY").is_none()
        || std::env::var_os("AXENTRA_PDF_X11").is_some_and(|v| v == "1")
    {
        return;
    }
    let plugin = [
        "/usr/lib/x86_64-linux-gnu/qt5/plugins/platforms/libqwayland-generic.so",
        "/usr/lib/aarch64-linux-gnu/qt5/plugins/platforms/libqwayland-generic.so",
        "/usr/lib/qt5/plugins/platforms/libqwayland-generic.so",
        "/usr/lib64/qt5/plugins/platforms/libqwayland-generic.so",
    ]
    .iter()
    .any(|path| std::path::Path::new(path).exists());
    if plugin {
        // Still single-threaded: nothing else reads the environment yet.
        std::env::set_var("QT_QPA_PLATFORM", "wayland");
    }
}

fn main() {
    let smoke = std::env::args().any(|arg| arg == "--smoke-test");
    if !smoke {
        prefer_native_wayland();
    }
    unsafe {
        use qt_core::{ApplicationAttribute, HighDpiScaleFactorRoundingPolicy, QCoreApplication};
        // Must be set before QApplication exists. PassThrough keeps 150 % as
        // 1.5 instead of rounding it to 2 and letting the compositor rescale.
        QCoreApplication::set_attribute_1a(ApplicationAttribute::AAEnableHighDpiScaling);
        QCoreApplication::set_attribute_1a(ApplicationAttribute::AAUseHighDpiPixmaps);
        qt_gui::QGuiApplication::set_high_dpi_scale_factor_rounding_policy(
            HighDpiScaleFactorRoundingPolicy::PassThrough,
        );
        if smoke {
            QCoreApplication::set_attribute_2a(ApplicationAttribute::AADontUseNativeDialogs, true);
        }
    }
    qt_widgets::QApplication::init(|_| unsafe { desktop::run() })
}

mod window_chrome;
