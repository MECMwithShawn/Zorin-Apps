use cpp_core::Ptr;
use qt_core::{qs, SlotNoArgs, WindowType};
use qt_gui::{QIcon, QPixmap};
use qt_widgets::{QHBoxLayout, QMainWindow, QToolButton, QWidget};
use std::ffi::c_void;

extern "C" {
    fn axentra_install_chrome_bridge(window: *mut QWidget, header: *mut QWidget, data: *mut c_void,
        handler: extern "C" fn(*mut c_void, i32, f64, f64, i32, bool) -> bool);
    fn axentra_window_move(window: *mut QWidget) -> bool;
    fn axentra_window_resize(window: *mut QWidget, edges: i32) -> bool;
}
pub struct Chrome { window: Ptr<QMainWindow>, maximize: Ptr<QToolButton>, press: std::cell::Cell<Option<(f64,f64)>> }
unsafe fn icon(path: &str) -> cpp_core::CppBox<QIcon> {
    let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#939daa" stroke-width="1.3"><path d="{path}"/></svg>"##);
    let pixmap = QPixmap::new(); pixmap.load_from_data_uchar_uint(svg.as_ptr(), svg.len() as u32);
    QIcon::from_q_pixmap(&pixmap)
}
impl Chrome {
    unsafe fn state(&self) {
        let max = self.window.is_maximized();
        self.maximize.set_tool_tip(&qs(if max { "Restore" } else { "Maximize" }));
        self.maximize.set_accessible_name(&qs(if max { "Restore" } else { "Maximize" }));
        self.maximize.set_icon(&icon(if max { "M5 3V1h10v10h-2 M1 5h10v10H1z" } else { "M3 3h10v10H3z" }));
    }
}
extern "C" fn input(data: *mut c_void, kind: i32, x: f64, y: f64, button: i32, header: bool) -> bool {
    unsafe {
        let chrome = &*(data as *const Chrome); let w = chrome.window;
        if kind == 4 { chrome.state(); return false; }
        if kind == 5 { chrome.press.set(None); return false; }
        if button != 1 { return false; }
        let raw = w.static_upcast::<QWidget>().as_raw_ptr() as *mut QWidget;
        if kind == 2 && header {
            if let Some((px,py)) = chrome.press.get() {
                if (x-px).hypot(y-py) > 4. { chrome.press.set(None); return axentra_window_move(raw); }
            }
        }
        if kind == 3 && header {
            chrome.press.set(None);
            if w.is_maximized() { w.show_normal(); } else { w.show_maximized(); }
            return true;
        }
        if kind == 1 {
            if !w.is_maximized() && !w.is_full_screen() {
                let mut edges = 0;
                if x < 5. { edges |= 2; } else if x >= f64::from(w.width()-5) { edges |= 4; }
                if y < 5. { edges |= 1; } else if y >= f64::from(w.height()-5) { edges |= 8; }
                if edges != 0 { return axentra_window_resize(raw, edges); }
            }
            if header { chrome.press.set(Some((x,y))); }
        }
        false
    }
}
/// The returned context must outlive the native window/filter, then can be dropped.
pub unsafe fn install(window: Ptr<QMainWindow>, header: Ptr<QWidget>, row: Ptr<QHBoxLayout>) -> Box<Chrome> {
    window.set_window_flag_2a(WindowType::FramelessWindowHint, true);
    window.set_minimum_size_2a(860, 600);
    let mut maximize = Ptr::null();
    for (name, path, action) in [("Minimize","M3 8h10",0), ("Maximize","M3 3h10v10H3z",1), ("Close","M3 3l10 10M13 3L3 13",2)] {
        let b = QToolButton::new_1a(header);
        b.set_object_name(&qs(format!("window{name}"))); b.set_accessible_name(&qs(name));
        b.set_tool_tip(&qs(name)); b.set_fixed_size_2a(36,30); b.set_auto_raise(true); b.set_icon(&icon(path));
        if action == 1 { maximize = b.as_ptr(); }
        let slot = SlotNoArgs::new(window, move || {
            match action {
                0 => window.show_minimized(),
                1 => if window.is_maximized() { window.show_normal(); } else { window.show_maximized(); },
                _ => { window.close(); }
            }
        });
        b.clicked().connect(&slot); row.add_widget(&b);
    }
    let chrome = Box::new(Chrome { window, maximize, press: std::cell::Cell::new(None) }); chrome.state();
    axentra_install_chrome_bridge(window.static_upcast::<QWidget>().as_raw_ptr() as *mut QWidget,
        header.as_raw_ptr() as *mut QWidget, &*chrome as *const Chrome as *mut c_void, input);
    chrome
}
