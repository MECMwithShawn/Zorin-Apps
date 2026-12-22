fn main() {
    println!("cargo:rerun-if-changed=rust/qt_close_bridge.cpp");
    println!("cargo:rerun-if-changed=rust/qt_print_bridge.cpp");
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_none() {
        return;
    }
    let qt = pkg_config::Config::new()
        .probe("Qt5PrintSupport")
        .expect("Qt 5 PrintSupport development libraries are required");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++14")
        .file("rust/qt_close_bridge.cpp")
        .file("rust/qt_print_bridge.cpp");
    for path in qt.include_paths {
        build.include(path);
    }
    build.flag_if_supported("-fPIC").compile("axentra_qt_close");
}
