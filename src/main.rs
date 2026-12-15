#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod ui;
fn main() {
    if std::env::args_os()
        .skip(1)
        .any(|s| s == "--selftest" || s == "-t" || s == "selftest")
    {
        if cad_core::selftest().is_err() {
            std::process::exit(1)
        }
        return;
    }
    ui::run();
}
