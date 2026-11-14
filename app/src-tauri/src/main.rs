// Hide the console window on Windows release builds. Harmless on macOS, and
// present so a future port does not have to remember it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    firedrill_app_lib::run()
}
