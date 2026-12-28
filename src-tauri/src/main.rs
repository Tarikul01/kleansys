#![forbid(unsafe_code)]
// Without this Windows opens a console beside the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Some(code) = kleansys_lib::elevated() {
        std::process::exit(code);
    }
    kleansys_lib::run();
}
