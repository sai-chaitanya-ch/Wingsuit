//! Single-instance mutex guard and second-launch window activation on Windows.

pub const DEFAULT_MUTEX_NAME: &str = "Local\\WingsuitTrayAppMutex";
pub const DEFAULT_WINDOW_CLASS: &str = "WingsuitTrayWindow";
pub const DEFAULT_WINDOW_TITLE: &str = "Wingsuit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceNames {
    pub mutex_name: String,
    pub window_class: String,
    pub window_title: String,
}

/// Derive instance mutex, window class, and title.
///
/// An optional `WINGSUIT_INSTANCE_NAME` (sanitized to `[A-Za-z0-9_-]`) allows
/// automated integration tests to isolate competing launches without colliding
/// with an existing desktop session.
pub fn instance_names(tag_override: Option<&str>) -> InstanceNames {
    let raw = tag_override
        .map(str::to_string)
        .or_else(|| std::env::var("WINGSUIT_INSTANCE_NAME").ok());
    let sanitized: String = raw
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(48)
        .collect();

    if sanitized.is_empty() {
        InstanceNames {
            mutex_name: DEFAULT_MUTEX_NAME.to_string(),
            window_class: DEFAULT_WINDOW_CLASS.to_string(),
            window_title: DEFAULT_WINDOW_TITLE.to_string(),
        }
    } else {
        InstanceNames {
            mutex_name: format!("{DEFAULT_MUTEX_NAME}_{sanitized}"),
            window_class: format!("{DEFAULT_WINDOW_CLASS}_{sanitized}"),
            window_title: format!("{DEFAULT_WINDOW_TITLE} [{sanitized}]"),
        }
    }
}

#[cfg(windows)]
pub struct SingleInstanceGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: mutex handle acquired by CreateMutexW and closed once when the app exits.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
pub enum AcquireResult {
    Primary(SingleInstanceGuard),
    AlreadyRunning { activated: bool },
}

#[cfg(windows)]
pub fn acquire_or_activate(names: &InstanceNames, activate_msg: u32) -> Result<AcquireResult, String> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::HSTRING;

    let mutex_w = HSTRING::from(&names.mutex_name);
    // SAFETY: creating a session-local named mutex; handle ownership is wrapped in SingleInstanceGuard.
    let handle = unsafe { CreateMutexW(None, false, &mutex_w) }.map_err(|e| format!("CreateMutexW failed: {e}"))?;
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

    if already_exists {
        // SAFETY: we do not own the primary instance; release our duplicate handle before activating it.
        unsafe {
            let _ = CloseHandle(handle);
        }
        let activated = activate_existing_window(&names.window_class, activate_msg);
        return Ok(AcquireResult::AlreadyRunning { activated });
    }

    Ok(AcquireResult::Primary(SingleInstanceGuard { handle }))
}

#[cfg(windows)]
pub fn activate_existing_window(window_class: &str, activate_msg: u32) -> bool {
    use std::time::Duration;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
    };
    use windows::core::{HSTRING, PCWSTR};

    let class_w = HSTRING::from(window_class);
    // Poll briefly in case the primary instance acquired the mutex and is still creating its HWND.
    for attempt in 0..25 {
        // SAFETY: FindWindowW with a valid null-terminated UTF-16 class name.
        if let Ok(hwnd) = unsafe { FindWindowW(&class_w, PCWSTR::null()) }
            && !hwnd.0.is_null()
        {
            let mut pid: u32 = 0;
            // SAFETY: querying process ID of existing Wingsuit window to allow foreground activation.
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != 0 {
                    let _ = AllowSetForegroundWindow(pid);
                }
                if PostMessageW(Some(hwnd), activate_msg, WPARAM(0), LPARAM(0)).is_ok() {
                    return true;
                }
            }
        }
        if attempt + 1 < 25 {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names_default_and_sanitized_override() {
        let def = instance_names(Some(""));
        assert_eq!(def.mutex_name, DEFAULT_MUTEX_NAME);
        assert_eq!(def.window_class, DEFAULT_WINDOW_CLASS);
        assert_eq!(def.window_title, DEFAULT_WINDOW_TITLE);

        let custom = instance_names(Some("test_123\\bad chars!"));
        assert_eq!(custom.mutex_name, "Local\\WingsuitTrayAppMutex_test_123badchars");
        assert_eq!(custom.window_class, "WingsuitTrayWindow_test_123badchars");
        assert_eq!(custom.window_title, "Wingsuit [test_123badchars]");
    }
}
