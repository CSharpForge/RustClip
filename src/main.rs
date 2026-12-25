// No console window next to the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(error) = rustclip::app::run() {
        rustclip::platform::show_error(&format!("RustClip can't start.\n\n{error:#}"));
        std::process::exit(1);
    }
}
