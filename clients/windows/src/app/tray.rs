//! Win32 system tray icon, rounded floating popup window, global hotkey, and message loop.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, HICON, HTCAPTION, ICONINFO, IDC_ARROW,
    IsIconic, LoadCursorW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, SPI_GETWORKAREA, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, SystemParametersInfoW, TPM_BOTTOMALIGN, TPM_RIGHTALIGN, TrackPopupMenu, TranslateMessage, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SIZE,
    WNDCLASSW, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR};

use super::config;
use super::hotkey::{self, HotkeyStatus};
use super::instance;
use super::webview::WebViewHost;
use super::worker::{self, UiCommand, UiEvent, WorkerHandle};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_WORKER: u32 = WM_APP + 2;
const WM_APP_ACTIVATE: u32 = WM_APP + 3;

const HOTKEY_ID: i32 = 1;
const TRAY_ID: u32 = 1;

const IDM_OPEN: usize = 1001;
const IDM_STOP: usize = 1002;
const IDM_SETTINGS: usize = 1003;
const IDM_HISTORY: usize = 1004;
const IDM_QUIT: usize = 1005;

const COMPACT_W: i32 = 420;
const COMPACT_H: i32 = 600;
const EXPANDED_W: i32 = 740;
const EXPANDED_H: i32 = 580;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum HostAction {
    HideToTray,
    QuitApp,
    StartDrag,
    SetView { view: String },
    OpenUrl { url: String },
    PauseHotkey,
    ResumeHotkey,
}

struct AppState {
    hwnd: HWND,
    icon: HICON,
    webview: Option<WebViewHost>,
    worker: WorkerHandle,
    events: Arc<Mutex<VecDeque<UiEvent>>>,
    expanded: bool,
    hotkey: HotkeyStatus,
    status_prefix: String,
}

thread_local! {
    static STATE: RefCell<Option<Box<AppState>>> = const { RefCell::new(None) };
}

pub fn run() -> Result<(), String> {
    let names = instance::instance_names(None);
    let _instance_guard = match instance::acquire_or_activate(&names, WM_APP_ACTIVATE)? {
        instance::AcquireResult::Primary(guard) => guard,
        instance::AcquireResult::AlreadyRunning { .. } => return Ok(()),
    };

    // SAFETY: process-wide DPI awareness and STA COM apartment on the UI thread.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            return Err(format!("UI COM init failed: {}", windows::core::Error::from(hr)));
        }
        // Ensure a Win32 message queue exists before background threads use PostMessageW.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }

    let initial_cfg = config::config_path()
        .map(|p| config::load_config_from(&p))
        .unwrap_or_default();
    let dark_mode = is_windows_dark_mode();
    let icon = create_canopy_icon()?;

    // SAFETY: registering class and creating the floating host window on UI thread.
    let hwnd = unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("GetModuleHandleW: {e}"))?
            .into();
        let class_name = HSTRING::from(&names.window_class);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let title = HSTRING::from(&names.window_title);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            &class_name,
            &title,
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            COMPACT_W,
            COMPACT_H,
            None,
            None,
            Some(hinst),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        apply_window_chrome(hwnd, dark_mode);
        hwnd
    };

    let initial_hotkey = hotkey::register_hwnd_hotkey(hwnd, HOTKEY_ID, &initial_cfg.hotkey);

    let events: Arc<Mutex<VecDeque<UiEvent>>> = Arc::new(Mutex::new(VecDeque::new()));
    let events_w = Arc::clone(&events);
    let hwnd_bits = hwnd.0 as isize;
    let worker = worker::spawn(move |ev| {
        events_w.lock().unwrap_or_else(|e| e.into_inner()).push_back(ev);
        // SAFETY: hwnd stays valid until WM_DESTROY runs on the UI thread.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_bits as *mut _)), WM_APP_WORKER, WPARAM(0), LPARAM(0));
        }
    });
    worker.shared.set_hotkey_status(initial_hotkey.clone());

    add_tray_icon(hwnd, icon, &format_tray_tip("Ready", &initial_hotkey))?;

    // Set up WebView2 host and connect inbound JSON commands.
    let worker_msg = worker.clone();
    let webview = WebViewHost::create(hwnd, dark_mode, move |raw_json| {
        if let Ok(action) = serde_json::from_str::<HostAction>(&raw_json) {
            match action {
                HostAction::HideToTray => hide_window(hwnd),
                HostAction::QuitApp => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                HostAction::StartDrag => unsafe {
                    let _ = ReleaseCapture();
                    let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    );
                },
                HostAction::SetView { view } => {
                    let expand = matches!(view.as_str(), "settings" | "history");
                    resize_and_anchor(hwnd, expand);
                }
                HostAction::OpenUrl { url } => {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", &url])
                            .spawn();
                    }
                }
                HostAction::PauseHotkey => pause_hotkey(hwnd),
                HostAction::ResumeHotkey => resume_hotkey(hwnd),
            }
            return;
        }
        if let Ok(cmd) = serde_json::from_str::<UiCommand>(&raw_json) {
            worker_msg.dispatch(cmd);
        }
    })?;

    STATE.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(AppState {
            hwnd,
            icon,
            webview: Some(webview),
            worker,
            events,
            expanded: false,
            hotkey: initial_hotkey,
            status_prefix: "Ready".into(),
        }));
    });

    // Show the floating launcher on first open and position cleanly above taskbar tray.
    resize_and_anchor(hwnd, false);
    show_window(hwnd);

    // Win32 message loop.
    // SAFETY: standard STA Win32 event loop.
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            let width = (lparam.0 & 0xffff) as i32;
            let height = ((lparam.0 >> 16) & 0xffff) as i32;
            STATE.with(|slot| {
                if let Some(st) = slot.borrow().as_ref()
                    && let Some(wv) = &st.webview
                {
                    wv.resize(width, height);
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            // Minimize to tray without interrupting running tasks.
            hide_window(hwnd);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
            toggle_window(hwnd);
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let ev = (lparam.0 & 0xffff) as u32;
            match ev {
                WM_LBUTTONUP => toggle_window(hwnd),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_tray_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_WORKER => {
            drain_worker_events();
            LRESULT(0)
        }
        WM_APP_ACTIVATE => {
            activate_window(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            match id {
                IDM_OPEN => show_window(hwnd),
                IDM_STOP => {
                    STATE.with(|slot| {
                        if let Some(st) = slot.borrow().as_ref() {
                            st.worker.dispatch(UiCommand::StopTask);
                        }
                    });
                }
                IDM_SETTINGS => {
                    show_window(hwnd);
                    send_ui_nav("settings");
                    resize_and_anchor(hwnd, true);
                }
                IDM_HISTORY => {
                    show_window(hwnd);
                    send_ui_nav("history");
                    resize_and_anchor(hwnd, true);
                }
                IDM_QUIT => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            STATE.with(|slot| {
                if let Some(mut st) = slot.borrow_mut().take() {
                    st.worker.shared.stop_requested.store(true, Ordering::SeqCst);
                    st.worker.shared.cancel_prompts();
                    st.webview.take();
                    remove_tray_icon(st.hwnd);
                    hotkey::unregister_hwnd_hotkey(st.hwnd, HOTKEY_ID);
                    unsafe {
                        let _ = DestroyIcon(st.icon);
                    }
                }
            });
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn drain_worker_events() {
    let batch: Vec<UiEvent> = STATE.with(|slot| {
        let borrow = slot.borrow();
        let Some(st) = borrow.as_ref() else {
            return Vec::new();
        };
        let mut q = st.events.lock().unwrap_or_else(|e| e.into_inner());
        q.drain(..).collect()
    });
    for ev in batch {
        match &ev {
            UiEvent::ApplyHotkey { preferred } => {
                let target_hwnd = STATE.with(|slot| slot.borrow().as_ref().map(|st| st.hwnd));
                if let Some(hwnd) = target_hwnd {
                    apply_hotkey(hwnd, preferred);
                }
                continue;
            }
            UiEvent::DisclosureNeeded { .. } | UiEvent::ConfirmNeeded { .. } => {
                let target_hwnd = STATE.with(|slot| slot.borrow().as_ref().map(|st| st.hwnd));
                if let Some(hwnd) = target_hwnd {
                    show_window(hwnd);
                }
            }
            UiEvent::TaskStarted { title, .. } => {
                set_status_prefix(&format!("Running: {}", truncate(title, 60)));
            }
            UiEvent::TaskFinished { landed, .. } => {
                let label = if *landed { "Ready" } else { "Attention needed" };
                set_status_prefix(label);
            }
            _ => {}
        }
        post_event_to_webview(&ev);
    }
}

fn post_event_to_webview(ev: &UiEvent) {
    if let Ok(val) = serde_json::to_value(ev) {
        STATE.with(|slot| {
            if let Some(st) = slot.borrow().as_ref()
                && let Some(wv) = &st.webview
            {
                wv.post_json(&val);
            }
        });
    }
}

fn format_tray_tip(prefix: &str, hk: &HotkeyStatus) -> String {
    let shortcut = match (&hk.active, hk.paused) {
        (_, true) => "Shortcut paused",
        (Some(active), false) => active.as_str(),
        (None, false) => "No shortcut",
    };
    format!("Wingsuit — {prefix} ({shortcut})")
}

fn set_status_prefix(prefix: &str) {
    let tip = STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let st = borrow.as_mut()?;
        st.status_prefix = prefix.to_string();
        Some(format_tray_tip(&st.status_prefix, &st.hotkey))
    });
    if let Some(t) = tip {
        update_tray_tooltip(&t);
    }
}

fn apply_hotkey(hwnd: HWND, preferred: &str) {
    let status = hotkey::register_hwnd_hotkey(hwnd, HOTKEY_ID, preferred);
    let tip = STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let st = borrow.as_mut()?;
        st.hotkey = status.clone();
        st.worker.shared.set_hotkey_status(status.clone());
        Some(format_tray_tip(&st.status_prefix, &st.hotkey))
    });
    if let Some(t) = tip {
        update_tray_tooltip(&t);
    }
    post_event_to_webview(&UiEvent::HotkeyStatusUpdated { status });
}

fn pause_hotkey(hwnd: HWND) {
    hotkey::unregister_hwnd_hotkey(hwnd, HOTKEY_ID);
    let updated = STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let st = borrow.as_mut()?;
        st.hotkey.paused = true;
        st.worker.shared.set_hotkey_status(st.hotkey.clone());
        Some((st.hotkey.clone(), format_tray_tip(&st.status_prefix, &st.hotkey)))
    });
    if let Some((status, tip)) = updated {
        update_tray_tooltip(&tip);
        post_event_to_webview(&UiEvent::HotkeyStatusUpdated { status });
    }
}

fn resume_hotkey(hwnd: HWND) {
    let preferred = STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| st.hotkey.preferred.clone())
            .unwrap_or_else(|| hotkey::DEFAULT_HOTKEY.to_string())
    });
    apply_hotkey(hwnd, &preferred);
}

fn send_ui_nav(view: &str) {
    let val = serde_json::json!({ "type": "navigate", "view": view });
    STATE.with(|slot| {
        if let Some(st) = slot.borrow().as_ref()
            && let Some(wv) = &st.webview
        {
            wv.post_json(&val);
        }
    });
}

fn show_tray_menu(hwnd: HWND) {
    let running = STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|st| st.worker.running.load(Ordering::SeqCst))
    });
    // SAFETY: Win32 popup menu tied to tray right-click; destroyed immediately after tracking.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN, &HSTRING::from("Open Wingsuit"));
        let stop_flags = if running { MF_STRING } else { MF_STRING | MF_GRAYED };
        let _ = AppendMenuW(menu, stop_flags, IDM_STOP, &HSTRING::from("Stop Current Task"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, IDM_SETTINGS, &HSTRING::from("Settings..."));
        let _ = AppendMenuW(menu, MF_STRING, IDM_HISTORY, &HSTRING::from("Task History..."));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT, &HSTRING::from("Quit Wingsuit"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

fn toggle_window(hwnd: HWND) {
    // SAFETY: querying visibility of our own popup window.
    unsafe {
        if windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() {
            hide_window(hwnd);
        } else {
            show_window(hwnd);
        }
    }
}

fn show_window(hwnd: HWND) {
    let expanded = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.expanded));
    resize_and_anchor(hwnd, expanded);
    // SAFETY: brings popup to front cleanly.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn activate_window(hwnd: HWND) {
    // SAFETY: restores a minimized popup if iconic before bringing it to the foreground.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    show_window(hwnd);
}

fn hide_window(hwnd: HWND) {
    let was_paused = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.hotkey.paused));
    if was_paused {
        resume_hotkey(hwnd);
    }
    // SAFETY: hides popup without closing or interrupting background worker.
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn resize_and_anchor(hwnd: HWND, expanded: bool) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.expanded = expanded;
        }
    });
    // SAFETY: DPI & primary work area positioning above the bottom-right tray.
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96) as f64;
        let scale = dpi / 96.0;
        let w = ((if expanded { EXPANDED_W } else { COMPACT_W }) as f64 * scale).round() as i32;
        let h = ((if expanded { EXPANDED_H } else { COMPACT_H }) as f64 * scale).round() as i32;
        let margin = (14.0 * scale).round() as i32;

        let mut wa = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 800,
        };
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut _ as *mut _),
            Default::default(),
        );
        let max_h = (wa.bottom - wa.top - margin * 2).max(400);
        let h = h.min(max_h);
        let x = (wa.right - w - margin).max(wa.left + margin);
        let y = (wa.bottom - h - margin).max(wa.top + margin);

        let _ = SetWindowPos(hwnd, None, x, y, w, h, Default::default());
        let _ = GetWindowRect(hwnd, &mut wa);
    }
}

fn apply_window_chrome(hwnd: HWND, dark_mode: bool) {
    // DWMWA_USE_IMMERSIVE_DARK_MODE = 20, DWMWA_WINDOW_CORNER_PREFERENCE = 33 (DWMWCP_ROUND = 2)
    // DWMWA_BORDER_COLOR = 34
    let dark_val: i32 = if dark_mode { 1 } else { 0 };
    let round_val: i32 = 2;
    let border: COLORREF = COLORREF(if dark_mode { 0x0033_2E2B } else { 0x00E0_DCD8 });
    // SAFETY: standard DWM attributes; ignored harmlessly on older builds.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(20),
            &dark_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
            &round_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(34),
            &border as *const _ as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}

fn is_windows_dark_mode() -> bool {
    let mut val = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let subkey = HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = HSTRING::from("AppsUseLightTheme");
    // SAFETY: read-only HKCU registry lookup.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey,
            &name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut _ as *mut _),
            Some(&mut size),
        )
        .is_ok()
    };
    ok && val == 0
}

fn add_tray_icon(hwnd: HWND, icon: HICON, tip: &str) -> Result<(), String> {
    let nid = make_nid(hwnd, icon, tip);
    // SAFETY: registering tray icon for `hwnd`.
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
    if ok {
        Ok(())
    } else {
        Err("Failed to register system tray icon".into())
    }
}

fn update_tray_tooltip(tip: &str) {
    STATE.with(|slot| {
        if let Some(st) = slot.borrow().as_ref() {
            let mut nid = make_nid(st.hwnd, st.icon, tip);
            nid.uFlags = NIF_TIP;
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    });
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    };
    // SAFETY: removing registered tray icon on exit.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn make_nid(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let wide: Vec<u16> = tip.encode_utf16().take(127).collect();
    for (i, ch) in wide.iter().enumerate() {
        nid.szTip[i] = *ch;
    }
    nid
}

fn create_canopy_icon() -> Result<HICON, String> {
    // Render a crisp 32x32 ARGB canopy badge (#FF6233 rounded tile + white wing chevron).
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: creating temporary DIB section & mask bitmap for CreateIconIndirect.
    unsafe {
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let color_bmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("CreateDIBSection: {e}"))?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let fx = x as f32 + 0.5;
                let fy = y as f32 + 0.5;
                let cx = (fx - 16.0).abs() - 10.0;
                let cy = (fy - 16.0).abs() - 10.0;
                let d = cx.max(0.0).hypot(cy.max(0.0)) + cx.max(cy).min(0.0) - 5.0;
                if d > 0.6 {
                    px[(y * SIZE + x) as usize] = 0x0000_0000;
                    continue;
                }
                // White stylized wingsuit chevron inside the orange badge.
                let wing_dist = (fy - (9.0 + (fx - 16.0).abs() * 0.72)).abs();
                let body_dist = ((fx - 16.0).abs() + (fy - 19.0).abs() * 0.45) - 2.4;
                let is_mark =
                    ((8.5..=22.0).contains(&fy) && wing_dist < 2.2) || ((14.0..=23.0).contains(&fy) && body_dist < 0.0);
                px[(y * SIZE + x) as usize] = if is_mark {
                    0xFFFF_FFFF
                } else {
                    // Warm canopy gradient (#FF8F61 -> #FF6233 -> #E34A1C)
                    let t = (y as f32) / (SIZE as f32);
                    let r = (255.0 - t * 28.0) as u32;
                    let g = (143.0 - t * 69.0) as u32;
                    let b = (97.0 - t * 69.0) as u32;
                    0xFF00_0000 | (r << 16) | (g << 8) | b
                };
            }
        }
        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&ii).map_err(|e| format!("CreateIconIndirect: {e}"));
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
        let _ = DeleteDC(dc);
        icon
    }
}

fn truncate(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push_str("...");
    }
    out
}
