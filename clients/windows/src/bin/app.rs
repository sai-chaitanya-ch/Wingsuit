#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("wingsuit-app is a Windows desktop application.");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = wingsuit_windows::app::run() {
        wingsuit_windows::app::show_fatal_error(&e);
        std::process::exit(1);
    }
}
