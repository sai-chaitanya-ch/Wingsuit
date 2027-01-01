//! Desktop tray & floating launcher UI modules for Windows 11.

pub mod config;
pub mod creds;
pub mod hotkey;
#[cfg(windows)]
pub mod intent;

#[cfg(windows)]
pub mod companion_win;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod webview;
#[cfg(windows)]
pub mod worker;

#[cfg(windows)]
pub fn run() -> Result<(), String> {
    tray::run()
}

#[cfg(windows)]
pub fn show_fatal_error(msg: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::HSTRING;
    // SAFETY: valid null-terminated UTF-16 strings for a modal Win32 dialog.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(msg),
            &HSTRING::from("Wingsuit"),
            MB_OK | MB_ICONERROR,
        );
    }
}
