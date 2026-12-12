// The launcher's desktop entry; the app itself is lib.rs, which the Android build also starts
// (Tauri's mobile entry point).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    ffxi_launcher_lib::run()
}
