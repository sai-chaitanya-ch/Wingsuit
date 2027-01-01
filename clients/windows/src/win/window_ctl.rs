//! Native Win32 window management backend (`ShowWindowAsync`, `SetWindowPos`,
//! polite `WM_SYSCOMMAND/SC_CLOSE`). Never kills processes and refuses to act
//! on `wingsuit-app.exe`.

use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, IsZoomed, PostMessageW, SC_CLOSE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync, WM_SYSCOMMAND,
};

use super::probe;
use crate::window_ctl::{WindowOp, WorkArea, resolve_app_exe, snap_bounds};

fn find_target_window(exe_name: &str) -> Result<HWND, String> {
    let fg = unsafe { GetForegroundWindow() };
    let mut matches = Vec::new();
    for (hwnd_raw, _info) in probe::windows() {
        let hwnd = HWND(hwnd_raw as *mut _);
        if let Some(path) = probe::image_path(_info.owner.pid)
            && let Some(fname) = Path::new(&path).file_name().and_then(|s| s.to_str())
        {
            if fname.eq_ignore_ascii_case("wingsuit-app.exe") {
                continue;
            }
            if fname.eq_ignore_ascii_case(exe_name) {
                matches.push(hwnd);
            }
        }
    }
    if matches.is_empty() {
        return Err(format!("No open window found for {exe_name}."));
    }
    if matches.contains(&fg) {
        return Ok(fg);
    }
    Ok(matches[0])
}

/// Apply a safe Win32 window action (`focus`, `minimize`, `maximize`, `restore`, `snap_left`, `snap_right`, `close`).
/// Note: callers MUST obtain explicit user confirmation before passing `WindowOp::Close`.
pub fn execute(app: &str, op: WindowOp) -> Result<String, String> {
    let (canonical, exe) = resolve_app_exe(app).ok_or_else(|| format!("Unsupported window control app '{app}'."))?;
    let hwnd = find_target_window(exe)?;

    match op {
        WindowOp::Focus => {
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            Ok(format!("Switched to {canonical}."))
        }
        WindowOp::Close => {
            // Polite SC_CLOSE honors the application's own unsaved-work dialog.
            unsafe {
                PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0))
                    .map_err(|e| format!("Windows refused close request: {e}"))?;
            }
            Ok(format!(
                "Sent polite close request to {canonical} (unsaved-work prompts preserved)."
            ))
        }
        WindowOp::Minimize => {
            let ok = unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) }.as_bool();
            if !ok {
                return Err(format!("Windows could not minimize {canonical}."));
            }
            Ok(format!("Minimized {canonical}."))
        }
        WindowOp::Maximize => {
            let ok = unsafe { ShowWindowAsync(hwnd, SW_MAXIMIZE) }.as_bool();
            if !ok {
                return Err(format!("Windows could not maximize {canonical}."));
            }
            Ok(format!("Maximized {canonical}."))
        }
        WindowOp::Restore => {
            let ok = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) }.as_bool();
            if !ok {
                return Err(format!("Windows could not restore {canonical}."));
            }
            Ok(format!("Restored {canonical}."))
        }
        WindowOp::SnapLeft | WindowOp::SnapRight => {
            unsafe {
                if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                    return Err("Could not read monitor work area.".into());
                }
                let work = WorkArea {
                    left: mi.rcWork.left,
                    top: mi.rcWork.top,
                    width: (mi.rcWork.right - mi.rcWork.left).max(1),
                    height: (mi.rcWork.bottom - mi.rcWork.top).max(1),
                };
                let target = snap_bounds(op, work).ok_or("Invalid snap operation")?;
                SetWindowPos(
                    hwnd,
                    None,
                    target.left,
                    target.top,
                    target.width,
                    target.height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .map_err(|e| format!("Windows could not snap {canonical}: {e}"))?;
            }
            let side = if op == WindowOp::SnapLeft { "left" } else { "right" };
            Ok(format!("Snapped {canonical} to the {side} half."))
        }
    }
}
