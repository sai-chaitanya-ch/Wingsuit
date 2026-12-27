//! Win32 system tray icon, native frameless resizable/draggable floating pill & workspace window,
//! dual global hotkeys, and message loop.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, FillRect, GetMonitorInfoW, HDC, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos, GetMessageW, GetWindowRect, HICON, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST, HWND_TOPMOST,
    ICONINFO, IDC_ARROW, IsWindowVisible, IsZoomed, LoadCursorW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MINMAXINFO, MSG,
    NCCALCSIZE_PARAMS, PM_NOREMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW, SIZE_MAXIMIZED,
    SIZE_RESTORED, SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME, SPI_GETWORKAREA, SW_HIDE, SW_MAXIMIZE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
    ShowWindow,
    SystemParametersInfoW, TPM_BOTTOMALIGN, TPM_RIGHTALIGN, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
    WM_HOTKEY, WM_LBUTTONUP,
    WM_NCCALCSIZE, WM_NCHITTEST, WM_RBUTTONUP, WM_SIZE, WNDCLASSW, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{HSTRING, PCWSTR};

use super::config::{self, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH};
use super::hotkey::{
    self, DEFAULT_HOTKEY, DEFAULT_VOICE_HOTKEY, FALLBACK_LAUNCH_HOTKEYS, FALLBACK_VOICE_HOTKEYS, HotkeysState,
};
use super::webview::WebViewHost;
use super::worker::{self, UiCommand, UiEvent, WorkerHandle};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_WORKER: u32 = WM_APP + 2;
const WM_APP_QUIT: u32 = WM_APP + 3;

const HOTKEY_LAUNCH_ID: i32 = 1;
const HOTKEY_VOICE_ID: i32 = 2;
const TRAY_ID: u32 = 1;

const IDM_OPEN: usize = 1001;
const IDM_VOICE: usize = 1006;
const IDM_STOP: usize = 1002;
const IDM_SETTINGS: usize = 1003;
const IDM_HISTORY: usize = 1004;
const IDM_QUIT: usize = 1005;

const PILL_W: i32 = 640;
const PILL_H: i32 = 62;
const VOICE_W: i32 = 680;
const VOICE_H: i32 = 136;
const EXEC_DRAWER_W: i32 = 412;
const EXEC_DRAWER_H: i32 = 430;
const MIN_PILL_W: i32 = 460;
const MIN_PILL_H: i32 = 56;
const MAX_PILL_W: i32 = 960;
const MAX_PILL_H: i32 = 400;
const MIN_DRAWER_W: i32 = 540;
const MIN_DRAWER_H: i32 = 420;
const RESIZE_INSET_DIP: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellMode {
    Pill,
    Voice,
    ExecDrawer,
    Workspace,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum HostAction {
    HideToTray,
    QuitApp,
    StartDrag,
    DragMove {
        #[serde(default)]
        dx: Option<i32>,
        #[serde(default)]
        dy: Option<i32>,
    },
    EndDrag,
    ToggleMaximize,
    ResetPosition,
    SetView {
        view: String,
    },
    SetMode {
        mode: String,
        #[serde(default)]
        width: Option<i32>,
        #[serde(default)]
        height: Option<i32>,
    },
    ResizeWindow {
        width: i32,
        height: i32,
    },
    OpenUrl {
        url: String,
    },
    PickExecutable {
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        title: Option<String>,
    },
    SetWakeIndicator {
        active: bool,
        #[serde(default)]
        phrase: String,
    },
    ShowVoiceCapsule,
    PauseHotkeys,
    ResumeHotkeys,
}

struct AppState {
    hwnd: HWND,
    icon: HICON,
    webview: Option<WebViewHost>,
    worker: WorkerHandle,
    events: Arc<Mutex<VecDeque<UiEvent>>>,
    expanded: bool,
    shell_mode: ShellMode,
    pill_w: i32,
    pill_h: i32,
    exec_w: i32,
    exec_h: i32,
    drawer_w: i32,
    drawer_h: i32,
    logical_w: i32,
    logical_h: i32,
    programmatic_resize: bool,
    user_moved: bool,
    anchor_cx: i32,
    anchor_bottom: i32,
    dragging: bool,
    drag_cur_x: i32,
    drag_cur_y: i32,
    drag_win_x: i32,
    drag_win_y: i32,
    dark_mode: bool,
    always_on_top: bool,
    hotkeys: HotkeysState,
    status_prefix: String,
}

thread_local! {
    static STATE: RefCell<Option<Box<AppState>>> = const { RefCell::new(None) };
}

/// Pure hit-testing for all 4 edges and 4 corners of the frameless Win32 host window.
pub fn hit_test_border(rect: [i32; 4], x: i32, y: i32, edge: i32, corner: i32, maximized: bool) -> isize {
    if maximized {
        return HTCLIENT as isize;
    }
    let [left, top, right, bottom] = rect;
    if x < left || x >= right || y < top || y >= bottom {
        return HTCLIENT as isize;
    }
    let on_left = x - left < edge;
    let on_right = right - x <= edge;
    let on_top = y - top < edge;
    let on_bottom = bottom - y <= edge;
    let near_left = x - left < corner;
    let near_right = right - x <= corner;
    let near_top = y - top < corner;
    let near_bottom = bottom - y <= corner;

    if (on_top && near_left) || (on_left && near_top) {
        HTTOPLEFT as isize
    } else if (on_top && near_right) || (on_right && near_top) {
        HTTOPRIGHT as isize
    } else if (on_bottom && near_left) || (on_left && near_bottom) {
        HTBOTTOMLEFT as isize
    } else if (on_bottom && near_right) || (on_right && near_bottom) {
        HTBOTTOMRIGHT as isize
    } else if on_left {
        HTLEFT as isize
    } else if on_right {
        HTRIGHT as isize
    } else if on_top {
        HTTOP as isize
    } else if on_bottom {
        HTBOTTOM as isize
    } else {
        HTCLIENT as isize
    }
}

pub fn run() -> Result<(), String> {
    // SAFETY: process-wide DPI awareness and STA COM apartment on the UI thread.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            return Err(format!("UI COM init failed: {}", windows::core::Error::from(hr)));
        }
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }

    let initial_cfg = config::config_path()
        .map(|p| config::load_config_from(&p))
        .unwrap_or_default();
    let dark_mode = resolve_dark_mode(&initial_cfg.theme);
    let always_on_top = initial_cfg.always_on_top;
    let (init_drawer_w, init_drawer_h) = if initial_cfg.remember_window_size {
        config::clamp_window_dims(initial_cfg.window_width, initial_cfg.window_height)
    } else {
        (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
    };
    let icon = create_canopy_icon()?;

    // SAFETY: registering class and creating the frameless thick-frame host window on UI thread.
    let hwnd = unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("GetModuleHandleW: {e}"))?
            .into();
        let class_name = HSTRING::from("WingsuitTrayWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let ex_style = if always_on_top {
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW
        } else {
            WS_EX_TOOLWINDOW
        };
        let style = WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN;
        let title = HSTRING::from("Wingsuit");
        let hwnd = CreateWindowExW(
            ex_style,
            &class_name,
            &title,
            style,
            0,
            0,
            PILL_W,
            PILL_H,
            None,
            None,
            Some(hinst),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        apply_window_chrome(hwnd, dark_mode);
        hwnd
    };

    let hotkeys = HotkeysState {
        launcher: hotkey::register_hwnd_hotkey(
            hwnd,
            HOTKEY_LAUNCH_ID,
            &initial_cfg.hotkey,
            FALLBACK_LAUNCH_HOTKEYS,
            DEFAULT_HOTKEY,
        ),
        voice: hotkey::register_hwnd_hotkey(
            hwnd,
            HOTKEY_VOICE_ID,
            &initial_cfg.voice_hotkey,
            FALLBACK_VOICE_HOTKEYS,
            DEFAULT_VOICE_HOTKEY,
        ),
    };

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
    worker.shared.set_hotkeys_state(hotkeys.clone());

    add_tray_icon(hwnd, icon, &format_tray_tip("Ready", &hotkeys))?;

    let worker_msg = worker.clone();
    let webview = WebViewHost::create(hwnd, dark_mode, move |raw_json| {
        if let Ok(action) = serde_json::from_str::<HostAction>(&raw_json) {
            match action {
                HostAction::HideToTray => hide_window(hwnd),
                HostAction::QuitApp => unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0));
                },
                HostAction::StartDrag => start_window_drag(hwnd),
                HostAction::DragMove { dx, dy } => drag_window_move(hwnd, dx, dy),
                HostAction::EndDrag => end_window_drag(hwnd),
                HostAction::ToggleMaximize => toggle_maximize(hwnd),
                HostAction::ResetPosition => reset_window_position(hwnd),
                HostAction::SetView { view } => {
                    let next = if view == "home" {
                        ShellMode::Pill
                    } else {
                        ShellMode::Workspace
                    };
                    set_shell_mode(hwnd, next, None, None);
                }
                HostAction::SetMode { mode, width, height } => {
                    let next = match mode.as_str() {
                        "workspace" => ShellMode::Workspace,
                        "voice" => ShellMode::Voice,
                        "drawer" => ShellMode::ExecDrawer,
                        _ => ShellMode::Pill,
                    };
                    set_shell_mode(hwnd, next, width, height);
                }
                HostAction::ResizeWindow { width, height } => {
                    resize_current_mode(hwnd, width, height);
                }
                HostAction::OpenUrl { url } => {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", &url])
                            .spawn();
                    }
                }
                HostAction::PickExecutable { request_id, title } => {
                    let selected = pick_executable_dialog(hwnd, title.as_deref());
                    post_to_ui(serde_json::json!({
                        "type": "executable_picked",
                        "request_id": request_id,
                        "path": selected,
                    }));
                }
                HostAction::SetWakeIndicator { active, phrase } => {
                    let tip = STATE.with(|slot| {
                        let mut b = slot.borrow_mut();
                        let st = b.as_mut()?;
                        st.status_prefix = if active {
                            let label = if phrase.trim().is_empty() { "Hey Wingsuit" } else { phrase.trim() };
                            format!("Listening for '{label}'")
                        } else {
                            "Ready".into()
                        };
                        Some(format_tray_tip(&st.status_prefix, &st.hotkeys))
                    });
                    if let Some(tip) = tip {
                        update_tray_tooltip(&tip);
                    }
                }
                HostAction::ShowVoiceCapsule => {
                    set_shell_mode(hwnd, ShellMode::Voice, Some(VOICE_W), Some(VOICE_H));
                    show_window(hwnd);
                }
                HostAction::PauseHotkeys => pause_hotkeys(hwnd),
                HostAction::ResumeHotkeys => resume_hotkeys(hwnd),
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
            shell_mode: ShellMode::Pill,
            pill_w: PILL_W,
            pill_h: PILL_H,
            exec_w: EXEC_DRAWER_W,
            exec_h: EXEC_DRAWER_H,
            drawer_w: init_drawer_w,
            drawer_h: init_drawer_h,
            logical_w: PILL_W,
            logical_h: PILL_H,
            programmatic_resize: false,
            user_moved: false,
            anchor_cx: 0,
            anchor_bottom: 0,
            dragging: false,
            drag_cur_x: 0,
            drag_cur_y: 0,
            drag_win_x: 0,
            drag_win_y: 0,
            dark_mode,
            always_on_top,
            hotkeys,
            status_prefix: "Ready".into(),
        }));
    });

    // Show the floating pill anchored near the bottom-center of the work area.
    resize_window(hwnd, PILL_W, PILL_H);
    show_window(hwnd);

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
        WM_NCCALCSIZE if wparam.0 != 0 => {
            if unsafe { IsZoomed(hwnd).as_bool() } {
                // Keep maximized content strictly within the monitor work area / frame inset.
                let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                let dpi = unsafe { GetDpiForWindow(hwnd).max(96) };
                let cx =
                    unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
                let cy =
                    unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
                params.rgrc[0].left += cx;
                params.rgrc[0].right -= cx;
                params.rgrc[0].top += cy;
                params.rgrc[0].bottom -= cy;
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok() {
                let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
                let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
                let scale = dpi / 96.0;
                let edge = ((RESIZE_INSET_DIP + 2.0) * scale).round() as i32;
                let corner = (edge * 3).max(14);
                let code = hit_test_border([wr.left, wr.top, wr.right, wr.bottom], x, y, edge, corner, zoomed);
                return LRESULT(code);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let (min_w, min_h, max_w, max_h) = current_track_bounds(hwnd);
            mmi.ptMinTrackSize.x = min_w;
            mmi.ptMinTrackSize.y = min_h;
            mmi.ptMaxTrackSize.x = max_w;
            mmi.ptMaxTrackSize.y = max_h;
            let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(mon, &mut mi).as_bool() } {
                let wa = mi.rcWork;
                let mr = mi.rcMonitor;
                mmi.ptMaxPosition.x = wa.left - mr.left;
                mmi.ptMaxPosition.y = wa.top - mr.top;
                mmi.ptMaxSize.x = wa.right - wa.left;
                mmi.ptMaxSize.y = wa.bottom - wa.top;
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            let hdc = HDC(wparam.0 as *mut _);
            let mut rc = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
                // Paint transparent black so DWM Acrylic/Mica sheet shows behind WebView2.
                unsafe {
                    let brush = CreateSolidBrush(COLORREF(0x0000_0000));
                    let _ = FillRect(hdc, &rc, brush);
                    let _ = DeleteObject(brush.into());
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SIZE => {
            let width = (lparam.0 & 0xffff) as i32;
            let height = ((lparam.0 >> 16) & 0xffff) as i32;
            let kind = wparam.0 as u32;
            let zoomed = kind == SIZE_MAXIMIZED || unsafe { IsZoomed(hwnd).as_bool() };
            let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
            let scale = dpi / 96.0;
            let is_workspace = STATE.with(|slot| slot.borrow().as_ref().is_some_and(|st| st.shell_mode == ShellMode::Workspace));
            let inset = if zoomed || !is_workspace {
                0
            } else {
                (RESIZE_INSET_DIP * scale).round() as i32
            };
            let (wv, notify_state, log_w, log_h) = STATE.with(|slot| {
                let mut borrow = slot.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return (None, false, 0, 0);
                };
                if !st.programmatic_resize && !zoomed && kind == SIZE_RESTORED && width > 0 && height > 0 {
                    let lw = ((width as f64) / scale).round() as i32;
                    let lh = ((height as f64) / scale).round() as i32;
                    if st.expanded {
                        let (cw, ch) = config::clamp_window_dims(lw, lh);
                        st.drawer_w = cw;
                        st.drawer_h = ch;
                        st.logical_w = cw;
                        st.logical_h = ch;
                    } else {
                        st.pill_w = lw.clamp(MIN_PILL_W, MAX_PILL_W);
                        st.pill_h = lh.clamp(MIN_PILL_H, MAX_PILL_H);
                        st.logical_w = st.pill_w;
                        st.logical_h = st.pill_h;
                    }
                }
                (st.webview.clone(), width > 0 && height > 0, st.logical_w, st.logical_h)
            });
            // Resize WebView2 only after releasing `STATE` borrow so synchronous COM/Win32
            // messages pumped by `SetBounds` can never re-enter `BorrowMutError`.
            if let Some(wv) = wv {
                wv.resize_bounds(inset, inset, (width - inset).max(1), (height - inset).max(1));
            }
            // Force a clean full-client DWM repaint so no stale backdrop ghost rect remains
            // after resizing or maximizing between ShellMode states.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                let _ = RedrawWindow(
                    Some(hwnd),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
                );
            }
            if notify_state {
                post_to_ui(serde_json::json!({
                    "type": "window_state",
                    "maximized": zoomed,
                    "width": log_w,
                    "height": log_h,
                }));
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            capture_user_anchor(hwnd);
            let save_dims = STATE.with(|slot| {
                let borrow = slot.borrow();
                let st = borrow.as_ref()?;
                if st.expanded && unsafe { !IsZoomed(hwnd).as_bool() } {
                    Some((st.drawer_w, st.drawer_h))
                } else {
                    None
                }
            });
            if let Some((w, h)) = save_dims {
                STATE.with(|slot| {
                    if let Some(st) = slot.borrow().as_ref() {
                        st.worker.dispatch(UiCommand::SaveWindowSize { width: w, height: h });
                    }
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Minimize to tray without interrupting running tasks.
            hide_window(hwnd);
            LRESULT(0)
        }
        WM_APP_QUIT => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_LAUNCH_ID => {
            toggle_window(hwnd);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_VOICE_ID => {
            STATE.with(|slot| {
                if let Some(st) = slot.borrow().as_ref() {
                    st.worker.shared.stop_speech();
                }
            });
            show_window(hwnd);
            post_to_ui(serde_json::json!({ "type": "trigger_voice" }));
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
        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            match id {
                IDM_OPEN => show_window(hwnd),
                IDM_VOICE => {
                    STATE.with(|slot| {
                        if let Some(st) = slot.borrow().as_ref() {
                            st.worker.shared.stop_speech();
                        }
                    });
                    show_window(hwnd);
                    post_to_ui(serde_json::json!({ "type": "trigger_voice" }));
                }
                IDM_STOP => {
                    STATE.with(|slot| {
                        if let Some(st) = slot.borrow().as_ref() {
                            st.worker.dispatch(UiCommand::StopTask);
                        }
                    });
                }
                IDM_SETTINGS => {
                    show_window(hwnd);
                    set_shell_mode(hwnd, ShellMode::Workspace, None, None);
                    post_to_ui(serde_json::json!({ "type": "navigate", "view": "settings" }));
                }
                IDM_HISTORY => {
                    show_window(hwnd);
                    set_shell_mode(hwnd, ShellMode::Workspace, None, None);
                    post_to_ui(serde_json::json!({ "type": "navigate", "view": "history" }));
                }
                IDM_QUIT => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            STATE.with(|slot| {
                if let Some(st) = slot.borrow().as_ref() {
                    st.worker.shared.refresh_overlay_monitors();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(mut st) = STATE.with(|slot| slot.borrow_mut().take()) {
                st.worker.shared.stop_requested.store(true, Ordering::SeqCst);
                st.worker.shared.shutdown_overlay();
                st.worker.shared.cancel_prompts();
                drop(st.webview.take());
                remove_tray_icon(st.hwnd);
                hotkey::unregister_hwnd_hotkey(st.hwnd, HOTKEY_LAUNCH_ID);
                hotkey::unregister_hwnd_hotkey(st.hwnd, HOTKEY_VOICE_ID);
                unsafe {
                    let _ = DestroyIcon(st.icon);
                }
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn current_track_bounds(hwnd: HWND) -> (i32, i32, i32, i32) {
    let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
    let scale = dpi / 96.0;
    let expanded = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.expanded));
    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (wa_w, wa_h) = if unsafe { GetMonitorInfoW(mon, &mut mi).as_bool() } {
        (mi.rcWork.right - mi.rcWork.left, mi.rcWork.bottom - mi.rcWork.top)
    } else {
        (1920, 1080)
    };
    if expanded {
        (
            (MIN_DRAWER_W as f64 * scale).round() as i32,
            (MIN_DRAWER_H as f64 * scale).round() as i32,
            wa_w,
            wa_h,
        )
    } else {
        (
            (MIN_PILL_W as f64 * scale).round() as i32,
            (MIN_PILL_H as f64 * scale).round() as i32,
            ((MAX_PILL_W as f64 * scale).round() as i32).min(wa_w),
            ((MAX_PILL_H as f64 * scale).round() as i32).min(wa_h),
        )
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
            UiEvent::ApplyHotkeys {
                preferred_launch,
                preferred_voice,
            } => {
                let target_hwnd = STATE.with(|slot| slot.borrow().as_ref().map(|st| st.hwnd));
                if let Some(hwnd) = target_hwnd {
                    apply_hotkeys(hwnd, preferred_launch, preferred_voice);
                }
                continue;
            }
            UiEvent::ApplyWindowPrefs { theme, always_on_top } => {
                let target_hwnd = STATE.with(|slot| slot.borrow().as_ref().map(|st| st.hwnd));
                if let Some(hwnd) = target_hwnd {
                    apply_window_prefs(hwnd, theme, *always_on_top);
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
                set_status_prefix(&format!("Running: {}", truncate(title, 56)));
            }
            UiEvent::TaskFinished { landed, .. } => {
                let label = if *landed { "Ready" } else { "Attention needed" };
                set_status_prefix(label);
            }
            _ => {}
        }
        if let Ok(val) = serde_json::to_value(&ev) {
            post_to_ui(val);
        }
    }
}

fn apply_window_prefs(hwnd: HWND, theme: &str, always_on_top: bool) {
    let dark = resolve_dark_mode(theme);
    let wv = STATE.with(|slot| {
        let mut b = slot.borrow_mut();
        let st = b.as_mut()?;
        st.dark_mode = dark;
        st.always_on_top = always_on_top;
        st.webview.clone()
    });
    if let Some(wv) = wv {
        wv.set_dark_mode(dark);
    }
    apply_window_chrome(hwnd, dark);
    let insert_after = if always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
    // SAFETY: update topmost state without stealing focus or moving window.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn post_to_ui(val: serde_json::Value) {
    let wv = STATE.with(|slot| slot.borrow().as_ref().and_then(|st| st.webview.clone()));
    if let Some(wv) = wv {
        wv.post_json(&val);
    }
}

fn set_status_prefix(prefix: &str) {
    let tip = STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let st = borrow.as_mut()?;
        st.status_prefix = prefix.to_string();
        Some(format_tray_tip(&st.status_prefix, &st.hotkeys))
    });
    if let Some(tip) = tip {
        update_tray_tooltip(&tip);
    }
}

fn format_tray_tip(status: &str, hotkeys: &HotkeysState) -> String {
    let l = hotkeys.launcher.active.as_deref().unwrap_or("Ctrl+Alt+Space");
    let v = hotkeys.voice.active.as_deref().unwrap_or("Ctrl+Alt+V");
    format!("Wingsuit — {status} ({l} | Mic {v})")
}

fn apply_hotkeys(hwnd: HWND, preferred_launch: &str, preferred_voice: &str) {
    let launcher = hotkey::register_hwnd_hotkey(
        hwnd,
        HOTKEY_LAUNCH_ID,
        preferred_launch,
        FALLBACK_LAUNCH_HOTKEYS,
        DEFAULT_HOTKEY,
    );
    let voice = hotkey::register_hwnd_hotkey(
        hwnd,
        HOTKEY_VOICE_ID,
        preferred_voice,
        FALLBACK_VOICE_HOTKEYS,
        DEFAULT_VOICE_HOTKEY,
    );
    let state = HotkeysState { launcher, voice };
    let tip = STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let st = borrow.as_mut()?;
        st.hotkeys = state.clone();
        st.worker.shared.set_hotkeys_state(state.clone());
        Some(format_tray_tip(&st.status_prefix, &st.hotkeys))
    });
    if let Some(tip) = tip {
        update_tray_tooltip(&tip);
    }
    post_to_ui(serde_json::json!({
        "type": "hotkeys_status_updated",
        "hotkeys": state,
    }));
}

fn pause_hotkeys(hwnd: HWND) {
    hotkey::unregister_hwnd_hotkey(hwnd, HOTKEY_LAUNCH_ID);
    hotkey::unregister_hwnd_hotkey(hwnd, HOTKEY_VOICE_ID);
    let state = STATE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let st = borrow.as_mut()?;
        st.hotkeys.launcher.paused = true;
        st.hotkeys.voice.paused = true;
        st.worker.shared.set_hotkeys_state(st.hotkeys.clone());
        Some(st.hotkeys.clone())
    });
    if let Some(hotkeys) = state {
        post_to_ui(serde_json::json!({
            "type": "hotkeys_status_updated",
            "hotkeys": hotkeys,
        }));
    }
}

fn resume_hotkeys(hwnd: HWND) {
    let cfg = config::config_path()
        .map(|p| config::load_config_from(&p))
        .unwrap_or_default();
    apply_hotkeys(hwnd, &cfg.hotkey, &cfg.voice_hotkey);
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
        let _ = AppendMenuW(menu, MF_STRING, IDM_VOICE, &HSTRING::from("Voice Command..."));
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
        if IsWindowVisible(hwnd).as_bool() {
            hide_window(hwnd);
        } else {
            show_window(hwnd);
        }
    }
}

fn show_window(hwnd: HWND) {
    // SAFETY: brings popup to front cleanly without resetting maximized or user-resized size.
    unsafe {
        if !IsZoomed(hwnd).as_bool() {
            let (w, h) = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map_or((PILL_W, PILL_H), |st| (st.logical_w, st.logical_h))
            });
            resize_window(hwnd, w, h);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn hide_window(hwnd: HWND) {
    let was_paused = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|st| st.hotkeys.launcher.paused || st.hotkeys.voice.paused)
    });
    if was_paused {
        resume_hotkeys(hwnd);
    }
    // SAFETY: hides popup without closing or interrupting background worker.
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn toggle_maximize(hwnd: HWND) {
    // SAFETY: toggles WS_MAXIMIZEBOX state cleanly.
    unsafe {
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.expanded = true;
                }
            });
            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
        }
    }
}

fn reset_window_position(hwnd: HWND) {
    let (w, h) = STATE.with(|s| {
        let mut b = s.borrow_mut();
        if let Some(st) = b.as_mut() {
            st.user_moved = false;
            (st.logical_w, st.logical_h)
        } else {
            (PILL_W, PILL_H)
        }
    });
    unsafe {
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    resize_window(hwnd, w, h);
}

fn set_shell_mode(hwnd: HWND, mode: ShellMode, req_w: Option<i32>, req_h: Option<i32>) {
    let (changed, target_w, target_h) = STATE.with(|s| {
        let mut borrow = s.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return (false, PILL_W, PILL_H);
        };
        let prev_mode = st.shell_mode;
        let prev_w = st.logical_w;
        let prev_h = st.logical_h;
        st.shell_mode = mode;
        st.expanded = mode == ShellMode::Workspace;
        match mode {
            ShellMode::Workspace => {
                if let (Some(w), Some(h)) = (req_w, req_h) {
                    let (cw, ch) = config::clamp_window_dims(w, h);
                    st.drawer_w = cw;
                    st.drawer_h = ch;
                }
                st.logical_w = st.drawer_w;
                st.logical_h = st.drawer_h;
            }
            ShellMode::Voice => {
                let w = req_w.unwrap_or(VOICE_W).clamp(520, MAX_PILL_W);
                let h = req_h.unwrap_or(VOICE_H).clamp(112, 220);
                st.logical_w = w;
                st.logical_h = h;
            }
            ShellMode::ExecDrawer => {
                let w = req_w.unwrap_or(st.exec_w).clamp(360, 540);
                let h = req_h.unwrap_or(st.exec_h).clamp(240, 580);
                st.exec_w = w;
                st.exec_h = h;
                st.logical_w = w;
                st.logical_h = h;
            }
            ShellMode::Pill => {
                let w = req_w.unwrap_or(PILL_W).clamp(MIN_PILL_W, MAX_PILL_W);
                let h = req_h.unwrap_or(PILL_H).clamp(MIN_PILL_H, MAX_PILL_H);
                st.pill_w = w;
                st.pill_h = h;
                st.logical_w = w;
                st.logical_h = h;
            }
        }
        (
            prev_mode != mode || prev_w != st.logical_w || prev_h != st.logical_h,
            st.logical_w,
            st.logical_h,
        )
    });
    if unsafe { IsZoomed(hwnd).as_bool() } {
        if mode != ShellMode::Workspace {
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            resize_window(hwnd, target_w, target_h);
        }
        return;
    }
    if changed {
        resize_window(hwnd, target_w, target_h);
    }
}

fn pick_executable_dialog(hwnd: HWND, title: Option<&str>) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    // SAFETY: STA COM modal file open dialog owned by `hwnd`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR);
        if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
            let _ = dialog.SetTitle(&HSTRING::from(t));
        }
        let _ = dialog.SetDefaultExtension(&HSTRING::from("exe"));
        dialog.Show(Some(hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pwstr.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
        s.filter(|p| !p.trim().is_empty())
    }
}

fn resize_current_mode(hwnd: HWND, req_w: i32, req_h: i32) {
    if unsafe { IsZoomed(hwnd).as_bool() } {
        return;
    }
    let (target_w, target_h) = STATE.with(|s| {
        let mut borrow = s.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return (req_w, req_h);
        };
        if st.expanded {
            let (cw, ch) = config::clamp_window_dims(req_w, req_h);
            st.drawer_w = cw;
            st.drawer_h = ch;
            st.logical_w = cw;
            st.logical_h = ch;
            (cw, ch)
        } else {
            st.pill_w = req_w.clamp(MIN_PILL_W, MAX_PILL_W);
            st.pill_h = req_h.clamp(MIN_PILL_H, MAX_PILL_H);
            st.logical_w = st.pill_w;
            st.logical_h = st.pill_h;
            (st.pill_w, st.pill_h)
        }
    });
    resize_window(hwnd, target_w, target_h);
}

fn start_window_drag(hwnd: HWND) {
    if unsafe { IsZoomed(hwnd).as_bool() } {
        return;
    }
    let mut cur = POINT::default();
    let mut wr = RECT::default();
    // SAFETY: valid owned `hwnd`.
    if unsafe { GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut wr).is_ok() } {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.dragging = true;
                st.drag_cur_x = cur.x;
                st.drag_cur_y = cur.y;
                st.drag_win_x = wr.left;
                st.drag_win_y = wr.top;
            }
        });
    }
}

fn drag_window_move(hwnd: HWND, req_dx: Option<i32>, req_dy: Option<i32>) {
    // SAFETY: reads OS physical button state so a missed pointerup never leaves drag latched.
    let left_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
    if !left_down || unsafe { IsZoomed(hwnd).as_bool() } {
        end_window_drag(hwnd);
        return;
    }
    let origin = STATE.with(|s| {
        let borrow = s.borrow();
        let st = borrow.as_ref()?;
        if st.dragging {
            Some((st.drag_cur_x, st.drag_cur_y, st.drag_win_x, st.drag_win_y))
        } else {
            None
        }
    });
    let Some((cx, cy, wx, wy)) = origin else {
        return;
    };
    let (nx, ny) = if let (Some(dx), Some(dy)) = (req_dx, req_dy) {
        (wx + dx, wy + dy)
    } else {
        let mut cur = POINT::default();
        if unsafe { GetCursorPos(&mut cur) }.is_err() {
            return;
        }
        (wx + (cur.x - cx), wy + (cur.y - cy))
    };
    // SAFETY: valid owned `hwnd`.
    unsafe {
        let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn end_window_drag(hwnd: HWND) {
    let was_dragging = STATE.with(|s| {
        let mut borrow = s.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return false;
        };
        let prev = st.dragging;
        st.dragging = false;
        prev
    });
    if was_dragging {
        capture_user_anchor(hwnd);
    }
}

fn capture_user_anchor(hwnd: HWND) {
    let mut r = RECT::default();
    // SAFETY: valid owned `hwnd`.
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() && unsafe { !IsZoomed(hwnd).as_bool() } {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.user_moved = true;
                st.anchor_cx = (r.left + r.right) / 2;
                st.anchor_bottom = r.bottom;
            }
        });
    }
}

fn resize_window(hwnd: HWND, req_w: i32, req_h: i32) {
    if unsafe { IsZoomed(hwnd).as_bool() } {
        return;
    }
    let (shell_mode, user_moved, anchor_cx, anchor_bottom) = STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.programmatic_resize = true;
            st.logical_w = req_w;
            st.logical_h = req_h;
            (st.shell_mode, st.user_moved, st.anchor_cx, st.anchor_bottom)
        } else {
            (ShellMode::Pill, false, 0, 0)
        }
    });

    // SAFETY: DPI & work area positioning keeping bottom/center (or lower-right for ExecDrawer) anchored cleanly.
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96) as f64;
        let scale = dpi / 96.0;
        let (min_lw, max_lw, min_lh, max_lh) = match shell_mode {
            ShellMode::Workspace => (MIN_DRAWER_W, 1600, MIN_DRAWER_H, 1200),
            ShellMode::ExecDrawer => (360, 560, 220, 620),
            ShellMode::Voice => (520, MAX_PILL_W, 112, 240),
            ShellMode::Pill => (MIN_PILL_W, MAX_PILL_W, MIN_PILL_H, MAX_PILL_H),
        };
        let clamped_w = req_w.clamp(min_lw, max_lw);
        let clamped_h = req_h.clamp(min_lh, max_lh);
        let w = (clamped_w as f64 * scale).round() as i32;
        let h = (clamped_h as f64 * scale).round() as i32;
        let margin = (18.0 * scale).round() as i32;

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
        let min_phys_w = (min_lw as f64 * scale).round() as i32;
        let min_phys_h = (min_lh as f64 * scale).round() as i32;
        let max_w = (wa.right - wa.left - margin * 2).max(min_phys_w);
        let max_h = (wa.bottom - wa.top - margin * 2).max(min_phys_h);
        let w = w.clamp(min_phys_w, max_w);
        let h = h.clamp(min_phys_h, max_h);

        let (raw_x, raw_y) = if shell_mode == ShellMode::ExecDrawer && !user_moved {
            (wa.right - w - margin, wa.bottom - h - margin)
        } else if shell_mode == ShellMode::Workspace && !user_moved {
            ((wa.left + wa.right - w) / 2, (wa.top + wa.bottom - h) / 2)
        } else if user_moved {
            (anchor_cx - w / 2, anchor_bottom - h)
        } else {
            ((wa.left + wa.right - w) / 2, wa.bottom - h - margin)
        };
        let x = raw_x.clamp(wa.left + margin, (wa.right - w - margin).max(wa.left + margin));
        let y = raw_y.clamp(wa.top + margin, (wa.bottom - h - margin).max(wa.top + margin));

        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        let mut actual = RECT::default();
        if GetWindowRect(hwnd, &mut actual).is_ok() {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.anchor_cx = (actual.left + actual.right) / 2;
                    st.anchor_bottom = actual.bottom;
                }
            });
        }
    }
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.programmatic_resize = false;
        }
    });
}

#[repr(C)]
struct DwmMargins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const DwmMargins) -> windows::core::HRESULT;
}

fn apply_window_chrome(hwnd: HWND, dark_mode: bool) {
    // DWMWA_USE_IMMERSIVE_DARK_MODE = 20
    // DWMWA_WINDOW_CORNER_PREFERENCE = 33 (DWMWCP_ROUND = 2)
    // DWMWA_BORDER_COLOR = 34 (DWMWA_COLOR_NONE = 0xFFFFFFFE removes bright grey/white outer rim)
    // DWMWA_SYSTEMBACKDROP_TYPE = 38 (0 = None: prevents stale Win11 Acrylic ghost rect on WS_POPUP resize/maximize)
    let dark_val: i32 = if dark_mode { 1 } else { 0 };
    let round_val: i32 = 2;
    let backdrop_val: i32 = 0;
    let border: COLORREF = COLORREF(0xFFFF_FFFE);
    let margins = DwmMargins {
        left: -1,
        right: -1,
        top: -1,
        bottom: -1,
    };
    // SAFETY: standard DWM attributes; ignored harmlessly on older Windows builds.
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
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
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(38),
            &backdrop_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn resolve_dark_mode(theme: &str) -> bool {
    match theme.trim().to_ascii_lowercase().as_str() {
        "dark" => true,
        "light" => false,
        _ => is_windows_dark_mode(),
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
    let ids = STATE.with(|slot| slot.borrow().as_ref().map(|st| (st.hwnd, st.icon)));
    if let Some((hwnd, icon)) = ids {
        let mut nid = make_nid(hwnd, icon, tip);
        nid.uFlags = NIF_TIP;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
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
                let wing_dist = (fy - (9.0 + (fx - 16.0).abs() * 0.72)).abs();
                let body_dist = ((fx - 16.0).abs() + (fy - 19.0).abs() * 0.45) - 2.4;
                let is_mark =
                    ((8.5..=22.0).contains(&fy) && wing_dist < 2.2) || ((14.0..=23.0).contains(&fy) && body_dist < 0.0);
                px[(y * SIZE + x) as usize] = if is_mark {
                    0xFFFF_FFFF
                } else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_covers_all_four_edges_four_corners_center_and_maximized() {
        let r = [100, 200, 700, 600];
        let edge = 6;
        let corner = 18;

        // 4 corners
        assert_eq!(hit_test_border(r, 102, 202, edge, corner, false), HTTOPLEFT as isize);
        assert_eq!(hit_test_border(r, 698, 202, edge, corner, false), HTTOPRIGHT as isize);
        assert_eq!(hit_test_border(r, 102, 598, edge, corner, false), HTBOTTOMLEFT as isize);
        assert_eq!(
            hit_test_border(r, 698, 598, edge, corner, false),
            HTBOTTOMRIGHT as isize
        );

        // 4 edges outside corner zones
        assert_eq!(hit_test_border(r, 102, 400, edge, corner, false), HTLEFT as isize);
        assert_eq!(hit_test_border(r, 698, 400, edge, corner, false), HTRIGHT as isize);
        assert_eq!(hit_test_border(r, 400, 202, edge, corner, false), HTTOP as isize);
        assert_eq!(hit_test_border(r, 400, 598, edge, corner, false), HTBOTTOM as isize);

        // Center returns HTCLIENT
        assert_eq!(hit_test_border(r, 400, 400, edge, corner, false), HTCLIENT as isize);

        // Maximized returns HTCLIENT even at edges/corners
        assert_eq!(hit_test_border(r, 101, 201, edge, corner, true), HTCLIENT as isize);
    }
}
