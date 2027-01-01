//! Win32 system tray icon, native frameless resizable/draggable floating pill & workspace window,
//! dual global hotkeys, and message loop.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, FillRect, GetMonitorInfoW, HDC, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, FindWindowW, GetClientRect, GetCursorPos, GetMessageW, GetWindowRect, HICON,
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST,
    HWND_TOPMOST, ICONINFO, IDC_ARROW, IsWindowVisible, IsZoomed, KillTimer, LoadCursorW, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MINMAXINFO, MSG, NCCALCSIZE_PARAMS, PM_NOREMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, SIZE_MAXIMIZED, SIZE_RESTORED, SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME,
    SPI_GETWORKAREA, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TPM_BOTTOMALIGN, TPM_RIGHTALIGN, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
    WM_HOTKEY, WM_LBUTTONUP, WM_NCCALCSIZE, WM_NCHITTEST, WM_NULL, WM_RBUTTONUP, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
    WS_THICKFRAME,
};
use windows::core::{HSTRING, PCWSTR};

use super::companion_win::{CompanionHooks, CompanionWindow};
use super::config::{self, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH};
use super::hotkey::{
    self, DEFAULT_HOTKEY, DEFAULT_VOICE_HOTKEY, FALLBACK_LAUNCH_HOTKEYS, FALLBACK_VOICE_HOTKEYS, HotkeysState,
};
use super::webview::WebViewHost;
use super::worker::{self, UiCommand, UiEvent, WorkerHandle};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_WORKER: u32 = WM_APP + 2;
const WM_APP_QUIT: u32 = WM_APP + 3;
const WM_APP_SHOW_COMPANION: u32 = WM_APP + 4;
const WM_APP_ACTIVATE_INSTANCE: u32 = WM_APP + 5;
const WS_READY_FALLBACK_TIMER_ID: usize = 91;
const WS_READY_FALLBACK_MS: u32 = 2000;
const SINGLE_INSTANCE_MUTEX: &str = "Local\\WingsuitSingleInstanceMutex";

/// Authoritative dual-surface lifecycle state machine:
///   1. Companion (`WingsuitCompanionWindow`) — primary always-available surface.
///   2. Workspace (`WingsuitTrayWindow`) — secondary Control Center (lazy-created).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LifecycleState {
    pub companion_visible: bool,
    pub workspace_visible: bool,
    pub workspace_loaded: bool,
    pub workspace_ready: bool,
    pub companion_user_hidden: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LifecycleEvent {
    Boot,
    OpenWorkspace,
    CloseWorkspace,
    ToggleWorkspace,
    HideCompanion,
    ShowCompanion,
    ToggleCompanion,
    VoiceHotkey,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LifecycleEffects {
    pub ensure_companion: bool,
    pub show_companion: bool,
    pub hide_companion: bool,
    pub ensure_workspace: bool,
    pub show_workspace: bool,
    pub hide_workspace: bool,
    pub trigger_companion_voice: bool,
    pub quit: bool,
}

pub(crate) fn apply_lifecycle_event(state: &mut LifecycleState, ev: LifecycleEvent) -> LifecycleEffects {
    let mut fx = LifecycleEffects::default();
    match ev {
        LifecycleEvent::Boot => {
            state.companion_visible = true;
            state.workspace_visible = false;
            state.companion_user_hidden = false;
            fx.ensure_companion = true;
            fx.show_companion = true;
        }
        LifecycleEvent::OpenWorkspace => {
            state.workspace_visible = true;
            fx.ensure_workspace = true;
            state.workspace_loaded = true;
            fx.show_workspace = true;
            if !state.companion_user_hidden {
                state.companion_visible = true;
                fx.ensure_companion = true;
                fx.show_companion = true;
            }
        }
        LifecycleEvent::CloseWorkspace => {
            state.workspace_visible = false;
            fx.hide_workspace = true;
            // Closing/minimizing Workspace keeps Companion alive unless user explicitly hid it.
            if !state.companion_user_hidden {
                state.companion_visible = true;
            }
        }
        LifecycleEvent::ToggleWorkspace => {
            if state.workspace_visible {
                return apply_lifecycle_event(state, LifecycleEvent::CloseWorkspace);
            }
            return apply_lifecycle_event(state, LifecycleEvent::OpenWorkspace);
        }
        LifecycleEvent::HideCompanion => {
            state.companion_visible = false;
            state.companion_user_hidden = true;
            fx.hide_companion = true;
        }
        LifecycleEvent::ShowCompanion => {
            state.companion_visible = true;
            state.companion_user_hidden = false;
            fx.ensure_companion = true;
            fx.show_companion = true;
        }
        LifecycleEvent::ToggleCompanion => {
            if state.companion_visible {
                return apply_lifecycle_event(state, LifecycleEvent::HideCompanion);
            }
            return apply_lifecycle_event(state, LifecycleEvent::ShowCompanion);
        }
        LifecycleEvent::VoiceHotkey => {
            // Voice hotkey triggers ActiveCapture directly on Companion + micro-pill;
            // never forces full Workspace window open.
            state.companion_visible = true;
            state.companion_user_hidden = false;
            fx.ensure_companion = true;
            fx.show_companion = true;
            fx.trigger_companion_voice = true;
        }
        LifecycleEvent::Quit => {
            state.companion_visible = false;
            state.workspace_visible = false;
            fx.hide_companion = true;
            fx.hide_workspace = true;
            fx.quit = true;
        }
    }
    fx
}

/// Queue IPC events destined for the lazy Workspace WebView, deduplicating navigation
/// and shell_mode_request intents so Tray clicks never drop or replay stale tabs.
pub(crate) fn push_pending_ui_event(queue: &mut Vec<serde_json::Value>, val: serde_json::Value) {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "navigate" || kind == "shell_mode_request" {
        queue.retain(|existing| existing.get("type").and_then(|v| v.as_str()) != Some(kind));
    }
    if queue.len() >= 64 {
        queue.remove(0);
    }
    queue.push(val);
}

struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: handle acquired from CreateMutexW in tray::run().
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Returns `true` when CLI arguments explicitly request opening the full Workspace.
pub(crate) fn args_request_workspace<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|a| a.as_ref().trim().eq_ignore_ascii_case("--workspace"))
}

fn try_acquire_single_instance(mutex_name: &str) -> Result<Option<SingleInstanceGuard>, String> {
    let name = HSTRING::from(mutex_name);
    // SAFETY: named local mutex scoped to the current user session.
    unsafe {
        let handle = CreateMutexW(None, false, &name).map_err(|e| format!("CreateMutexW({mutex_name}) failed: {e}"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return Ok(None);
        }
        Ok(Some(SingleInstanceGuard(handle)))
    }
}

const HOTKEY_LAUNCH_ID: i32 = 1;
const HOTKEY_VOICE_ID: i32 = 2;
const TRAY_ID: u32 = 1;

const IDM_OPEN: usize = 1001;
const IDM_COMPANION: usize = 1007;
const IDM_COMPANION_CLICKTHROUGH: usize = 1008;
const IDM_VOICE: usize = 1006;
const IDM_STOP: usize = 1002;
const IDM_SETTINGS: usize = 1003;
const IDM_HISTORY: usize = 1004;
const IDM_QUIT: usize = 1005;

const PILL_W: i32 = 640;
const PILL_H: i32 = 62;
const MIN_COMPANION_W: i32 = 152;
const MIN_COMPANION_H: i32 = 156;
const MAX_COMPANION_W: i32 = 310;
const MAX_COMPANION_H: i32 = 316;
const EDGE_SNAP_DIP: f64 = 28.0;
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
    Companion,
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
    HideCompanion,
    ResetCompanionPosition,
    CompanionReady,
    WorkspaceReady,
    CompanionPillState {
        visible: bool,
        #[serde(default)]
        width: i32,
        #[serde(default)]
        height: i32,
    },
    CompanionHoverBar {
        visible: bool,
    },
    SetEdgeSnap {
        enabled: bool,
    },
    SnapCompanionEdge {
        edge: String,
    },
    PauseHotkeys,
    ResumeHotkeys,
}

struct AppState {
    hwnd: HWND,
    icon: HICON,
    webview_env: ICoreWebView2Environment,
    webview: Option<WebViewHost>,
    pending_ui_events: Vec<serde_json::Value>,
    workspace_show_pending: bool,
    lifecycle: LifecycleState,
    companion: Option<CompanionWindow>,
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
    companion_w: i32,
    companion_h: i32,
    pending_companion_req: Option<(Option<i32>, Option<i32>)>,
    edge_snap: bool,
    companion_click_through: bool,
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
    // Single-instance guard: prevent duplicate tray icons, stacked Companion windows,
    // duplicate audio streams, and WebView2 user-data-dir contention.
    let _instance_guard = match try_acquire_single_instance(SINGLE_INSTANCE_MUTEX)? {
        Some(g) => g,
        None => {
            let open_ws = args_request_workspace(std::env::args().skip(1));
            let class_name = HSTRING::from("WingsuitTrayWindow");
            unsafe {
                if let Ok(existing) = FindWindowW(&class_name, PCWSTR::null())
                    && !existing.0.is_null()
                {
                    let _ = PostMessageW(
                        Some(existing),
                        WM_APP_ACTIVATE_INSTANCE,
                        WPARAM(usize::from(open_ws)),
                        LPARAM(0),
                    );
                }
            }
            return Ok(());
        }
    };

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
        // Legacy pre-redesign configs defaulted to ~820x620; upgrade cleanly so the
        // 3-column Image 4 workspace opens spaciously (still clamped to monitor work area).
        if initial_cfg.window_width <= 860 && initial_cfg.window_height <= 660 {
            (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
        } else {
            config::clamp_window_dims(initial_cfg.window_width, initial_cfg.window_height)
        }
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

        // Main window hosts Workspace/Pill/Voice/Drawer via DWM glass framing; the floating
        // bubble companion runs in a dedicated DirectComposition window for true per-pixel alpha.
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

    // Hoist the single shared WebView2 environment so CompanionWindow boots independently
    // with ZERO Workspace WebView RAM or DOM parse overhead until Workspace is actually opened.
    let webview_env = super::webview::create_shared_environment()?;

    let init_comp_sz = config::clamp_companion_size(initial_cfg.companion_size);
    let init_comp_w = (init_comp_sz + 64).clamp(MIN_COMPANION_W, MAX_COMPANION_W);
    let init_comp_h = (init_comp_sz + 68).clamp(MIN_COMPANION_H, MAX_COMPANION_H);
    let mut lifecycle = LifecycleState::default();
    let _ = apply_lifecycle_event(&mut lifecycle, LifecycleEvent::Boot);

    STATE.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(AppState {
            hwnd,
            icon,
            webview_env,
            webview: None,
            pending_ui_events: Vec::new(),
            workspace_show_pending: false,
            lifecycle,
            companion: None,
            worker,
            events,
            expanded: true,
            shell_mode: ShellMode::Workspace,
            pill_w: PILL_W,
            pill_h: PILL_H,
            exec_w: EXEC_DRAWER_W,
            exec_h: EXEC_DRAWER_H,
            drawer_w: init_drawer_w,
            drawer_h: init_drawer_h,
            logical_w: init_drawer_w,
            logical_h: init_drawer_h,
            programmatic_resize: false,
            user_moved: false,
            anchor_cx: 0,
            anchor_bottom: 0,
            dragging: false,
            drag_cur_x: 0,
            drag_cur_y: 0,
            drag_win_x: 0,
            drag_win_y: 0,
            companion_w: init_comp_w,
            companion_h: init_comp_h,
            pending_companion_req: Some((None, None)),
            edge_snap: true,
            companion_click_through: false,
            dark_mode,
            always_on_top,
            hotkeys,
            status_prefix: "Ready".into(),
        }));
    });

    // Companion-first launch: open standalone Companion directly (Workspace WebView stays None).
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_COMPANION, WPARAM(0), LPARAM(0));
    }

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
            let is_companion = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .is_some_and(|st| st.shell_mode == ShellMode::Companion)
            });
            if is_companion {
                return LRESULT(HTCLIENT as isize);
            }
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
                let expanded = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.expanded));
                if expanded {
                    mmi.ptMaxPosition.x = wa.left - mr.left;
                    mmi.ptMaxPosition.y = wa.top - mr.top;
                    mmi.ptMaxSize.x = wa.right - wa.left;
                    mmi.ptMaxSize.y = wa.bottom - wa.top;
                } else {
                    // Never allow compact Pill / Voice / Drawer / Companion to maximize into a full-screen black slab.
                    mmi.ptMaxSize.x = max_w;
                    mmi.ptMaxSize.y = max_h;
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            let hdc = HDC(wparam.0 as *mut _);
            let mut rc = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
                let dark = STATE.with(|s| s.borrow().as_ref().is_none_or(|st| st.dark_mode));
                // Match active theme background (Win32 COLORREF is BGR):
                // dark RGB(5,11,31) -> 0x001F0B05, light RGB(238,244,255) -> 0x00FFF4EE.
                let color = if dark {
                    COLORREF(0x001F_0B05)
                } else {
                    COLORREF(0x00FF_F4EE)
                };
                unsafe {
                    let brush = CreateSolidBrush(color);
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
            // Guard: if a compact shell (Pill/Voice/Drawer) somehow lands in zoomed/maximized state,
            // restore it immediately so WebView2 never renders a giant black slab behind the pill.
            if zoomed {
                let compact_restore = STATE.with(|slot| {
                    let borrow = slot.borrow();
                    let st = borrow.as_ref()?;
                    (st.shell_mode != ShellMode::Workspace).then_some((st.logical_w, st.logical_h))
                });
                if let Some((rw, rh)) = compact_restore {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    resize_window(hwnd, rw, rh);
                    return LRESULT(0);
                }
            }
            // Always read the actual client rect so maximized/restored WebView2 bounds never
            // lag behind lparam and leave a stale 825x620 inner border rect.
            let (cw, ch) = unsafe {
                let mut rc = RECT::default();
                if GetClientRect(hwnd, &mut rc).is_ok() {
                    ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
                } else {
                    (width.max(1), height.max(1))
                }
            };
            if let Some(wv) = wv {
                wv.resize_bounds(0, 0, cw, ch);
            }
            unsafe {
                let _ = RedrawWindow(
                    Some(hwnd),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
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
        WM_APP_SHOW_COMPANION => {
            let (w, h) = STATE.with(|slot| {
                slot.borrow_mut()
                    .as_mut()
                    .and_then(|st| st.pending_companion_req.take())
                    .unwrap_or((None, None))
            });
            if !set_shell_mode_companion_or_fallback(hwnd, w, h) {
                set_shell_mode(hwnd, ShellMode::Workspace, None, None);
                show_window(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == WS_READY_FALLBACK_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), WS_READY_FALLBACK_TIMER_ID);
            }
            mark_workspace_ready_and_reveal(hwnd);
            LRESULT(0)
        }
        WM_APP_ACTIVATE_INSTANCE => {
            let open_ws = wparam.0 != 0;
            if open_ws {
                open_workspace(hwnd);
            } else {
                show_companion_only(hwnd);
                post_to_companion(&serde_json::json!({ "type": "companion_perk" }));
            }
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_LAUNCH_ID => {
            toggle_window(hwnd);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_VOICE_ID => {
            trigger_companion_voice(hwnd);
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
                IDM_OPEN => {
                    toggle_window(hwnd);
                }
                IDM_COMPANION => {
                    toggle_companion(hwnd);
                }
                IDM_COMPANION_CLICKTHROUGH => {
                    STATE.with(|s| {
                        let mut b = s.borrow_mut();
                        if let Some(st) = b.as_mut() {
                            st.companion_click_through = !st.companion_click_through;
                            let ct = st.companion_click_through;
                            if let Some(comp) = st.companion.as_mut() {
                                comp.set_click_through(ct);
                            }
                        }
                    });
                }
                IDM_VOICE => {
                    trigger_companion_voice(hwnd);
                }
                IDM_STOP => {
                    STATE.with(|slot| {
                        if let Some(st) = slot.borrow().as_ref() {
                            st.worker.dispatch(UiCommand::StopTask);
                        }
                    });
                }
                IDM_SETTINGS => {
                    open_workspace(hwnd);
                    post_to_ui(serde_json::json!({ "type": "navigate", "view": "settings" }));
                }
                IDM_HISTORY => {
                    open_workspace(hwnd);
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
                    if let Some(comp) = st.companion.as_ref() {
                        comp.clamp_to_work_area();
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(mut st) = STATE.with(|slot| slot.borrow_mut().take()) {
                st.worker.shared.stop_requested.store(true, Ordering::SeqCst);
                st.worker.shared.stop_wake_controller();
                crate::win::whisper_supervisor::shutdown();
                st.worker.shared.shutdown_overlay();
                st.worker.shared.cancel_prompts();
                if let Some(comp) = st.companion.take() {
                    comp.destroy();
                }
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
    let (shell_mode, expanded) = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .map_or((ShellMode::Pill, false), |st| (st.shell_mode, st.expanded))
    });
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
    } else if shell_mode == ShellMode::Companion {
        (
            (MIN_COMPANION_W as f64 * scale).round() as i32,
            (MIN_COMPANION_H as f64 * scale).round() as i32,
            (MAX_COMPANION_W as f64 * scale).round() as i32,
            (MAX_COMPANION_H as f64 * scale).round() as i32,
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
            UiEvent::CompanionPrefsUpdated {
                mascot,
                size,
                edge_snap,
                theme,
            } => {
                let clamped = config::clamp_companion_size(*size);
                let win_w = (clamped + 64).clamp(MIN_COMPANION_W, MAX_COMPANION_W);
                let win_h = (clamped + 68).clamp(MIN_COMPANION_H, MAX_COMPANION_H);
                STATE.with(|slot| {
                    if let Some(st) = slot.borrow_mut().as_mut() {
                        st.companion_w = win_w;
                        st.companion_h = win_h;
                        st.edge_snap = *edge_snap;
                        if let Some(comp) = st.companion.as_mut() {
                            comp.set_edge_snap(*edge_snap);
                            comp.resize(win_w, win_h);
                        }
                    }
                });
                post_to_companion(&serde_json::json!({
                    "type": "companion_prefs_updated",
                    "mascot": mascot,
                    "size": clamped,
                    "edge_snap": edge_snap,
                    "theme": theme,
                }));
                continue;
            }
            UiEvent::DisclosureNeeded { .. } => {
                // Privacy disclosures always open the full Workspace control center.
                let target_hwnd = STATE.with(|slot| slot.borrow().as_ref().map(|st| st.hwnd));
                if let Some(hwnd) = target_hwnd {
                    open_workspace(hwnd);
                }
            }
            UiEvent::ConfirmNeeded { .. } => {
                // Inline confirmation renders right beside the Companion orb when visible;
                // only fall back to opening Workspace if Companion is hidden.
                let (comp_vis, target_hwnd) = STATE.with(|slot| {
                    slot.borrow().as_ref().map_or((false, None), |st| {
                        (st.companion.as_ref().is_some_and(|c| c.is_visible()), Some(st.hwnd))
                    })
                });
                if !comp_vis && let Some(hwnd) = target_hwnd {
                    open_workspace(hwnd);
                }
            }
            UiEvent::TaskStarted { title, .. } => {
                set_status_prefix(&format!("Running: {}", truncate(title, 56)));
            }
            UiEvent::TaskFinished { landed, .. } => {
                let label = if *landed { "Ready" } else { "Attention needed" };
                set_status_prefix(label);
            }
            UiEvent::WakeAudioStateChanged {
                state: wstate, muted, ..
            } => {
                STATE.with(|slot| {
                    if let Some(st) = slot.borrow_mut().as_mut()
                        && let Some(comp) = st.companion.as_mut()
                    {
                        comp.set_mic_muted(*muted);
                    }
                });
                let tip = match wstate.as_str() {
                    "muted" => "Mic muted",
                    "standby_listening" => "Listening locally",
                    "active_capture" => "Listening...",
                    "processing" => "Processing voice...",
                    "permission_denied" => "Mic permission denied",
                    "no_device" => "No microphone",
                    "device_disconnected" => "Mic disconnected",
                    "engine_unavailable" => "Voice engine unavailable",
                    _ => "Ready",
                };
                set_status_prefix(tip);
            }
            _ => {}
        }
        if let Ok(val) = serde_json::to_value(&ev) {
            let forward_to_companion = matches!(
                ev,
                UiEvent::BrainState { .. }
                    | UiEvent::SpeechStateChanged { .. }
                    | UiEvent::SpeechAmplitude { .. }
                    | UiEvent::MicAmplitude { .. }
                    | UiEvent::WakeAudioStateChanged { .. }
                    | UiEvent::WakeTriggered { .. }
                    | UiEvent::VoiceTranscript { .. }
                    | UiEvent::StatusLabel { .. }
                    | UiEvent::Say { .. }
                    | UiEvent::RoutingResolved { .. }
                    | UiEvent::TaskStarted { .. }
                    | UiEvent::TaskFinished { .. }
                    | UiEvent::ConfirmNeeded { .. }
                    | UiEvent::DisclosureNeeded { .. }
                    | UiEvent::ErrorToast { .. }
                    | UiEvent::HotkeysStatusUpdated { .. }
            );
            if forward_to_companion {
                post_to_companion(&val);
            }
            post_to_ui(val);
        }
    }
}

fn apply_window_prefs(hwnd: HWND, theme: &str, always_on_top: bool) {
    let dark = resolve_dark_mode(theme);
    let (wv, comp_top) = STATE.with(|slot| {
        let mut b = slot.borrow_mut();
        let Some(st) = b.as_mut() else {
            return (None, always_on_top);
        };
        st.dark_mode = dark;
        st.always_on_top = always_on_top;
        if let Some(comp) = st.companion.as_mut() {
            comp.set_always_on_top(always_on_top);
        }
        (st.webview.clone(), always_on_top)
    });
    let _ = comp_top;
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

fn post_to_companion(val: &serde_json::Value) {
    STATE.with(|slot| {
        if let Some(st) = slot.borrow().as_ref()
            && let Some(comp) = st.companion.as_ref()
            && comp.is_visible()
        {
            comp.post_json(val);
        }
    });
}

fn post_to_ui(val: serde_json::Value) {
    let send = STATE.with(|slot| {
        let mut b = slot.borrow_mut();
        let st = b.as_mut()?;
        if st.lifecycle.workspace_ready {
            st.webview.clone().map(|wv| (wv, val))
        } else {
            // Queue events while lazy Workspace WebView is uncreated or still booting.
            if matches!(
                val.get("type").and_then(|v| v.as_str()),
                Some(
                    "navigate"
                        | "shell_mode_request"
                        | "disclosure_needed"
                        | "confirm_needed"
                        | "error_toast"
                        | "trigger_voice"
                )
            ) {
                push_pending_ui_event(&mut st.pending_ui_events, val);
            }
            None
        }
    });
    if let Some((wv, payload)) = send {
        wv.post_json(&payload);
    }
}

fn trigger_companion_voice(hwnd: HWND) {
    let fx = STATE.with(|slot| {
        let mut b = slot.borrow_mut();
        let st = b.as_mut()?;
        st.worker.shared.stop_speech();
        Some(apply_lifecycle_event(&mut st.lifecycle, LifecycleEvent::VoiceHotkey))
    });
    let Some(fx) = fx else { return };
    if fx.ensure_companion {
        let _ = ensure_companion(hwnd);
    }
    let wake_state = STATE.with(|slot| {
        let mut b = slot.borrow_mut();
        let st = b.as_mut()?;
        if fx.show_companion
            && let Some(comp) = st.companion.as_mut()
        {
            if !comp.is_visible() {
                comp.show(None, None);
            } else {
                comp.raise_no_activate();
            }
        }
        st.worker.shared.wake_controller().map(|ctl| {
            let st_now = ctl.state();
            if matches!(
                st_now,
                crate::win::mic_capture::WakeAudioState::StandbyListening
                    | crate::win::mic_capture::WakeAudioState::ActiveCapture
                    | crate::win::mic_capture::WakeAudioState::Processing
            ) {
                ctl.enter_active_capture();
            }
            st_now
        })
    });
    match wake_state {
        Some(crate::win::mic_capture::WakeAudioState::StandbyListening)
        | Some(crate::win::mic_capture::WakeAudioState::ActiveCapture)
        | Some(crate::win::mic_capture::WakeAudioState::Processing) => {
            post_to_companion(&serde_json::json!({
                "type": "wake_triggered",
                "command": null,
                "stayed_hidden": true,
                "native_capture": true
            }));
        }
        Some(other) => {
            post_to_companion(&serde_json::json!({
                "type": "wake_audio_state_changed",
                "state": other.as_str(),
                "message": "Enable Wake Word or unmute mic in Settings → Voice to use Ctrl+Alt+V.",
                "muted": other == crate::win::mic_capture::WakeAudioState::Muted,
                "native_active": true
            }));
            post_to_companion(&serde_json::json!({ "type": "companion_quick_type" }));
        }
        None => {
            post_to_companion(&serde_json::json!({ "type": "companion_quick_type" }));
        }
    }
}

fn show_companion_only(hwnd: HWND) {
    let fx = STATE.with(|slot| {
        let mut b = slot.borrow_mut();
        let st = b.as_mut()?;
        Some(apply_lifecycle_event(&mut st.lifecycle, LifecycleEvent::ShowCompanion))
    });
    if let Some(fx) = fx
        && fx.ensure_companion
        && ensure_companion(hwnd).is_some()
    {
        STATE.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut()
                && let Some(comp) = st.companion.as_mut()
            {
                if !comp.is_visible() {
                    comp.show(None, None);
                } else {
                    comp.raise_no_activate();
                }
            }
        });
    }
}

fn hide_companion_only() {
    STATE.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            let _ = apply_lifecycle_event(&mut st.lifecycle, LifecycleEvent::HideCompanion);
            if let Some(comp) = st.companion.as_mut() {
                comp.hide();
            }
        }
    });
}

fn ensure_workspace_webview(hwnd: HWND) -> bool {
    let already = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.webview.is_some()));
    if already {
        return true;
    }
    let Some((env, dark_mode, worker_msg)) = STATE.with(|s| {
        let b = s.borrow();
        let st = b.as_ref()?;
        Some((st.webview_env.clone(), st.dark_mode, st.worker.clone()))
    }) else {
        return false;
    };
    let res = WebViewHost::create_with_env(&env, hwnd, dark_mode, move |raw_json| {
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
                HostAction::WorkspaceReady => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), WS_READY_FALLBACK_TIMER_ID);
                    }
                    mark_workspace_ready_and_reveal(hwnd);
                }
                HostAction::SetView { .. } => {
                    open_workspace(hwnd);
                }
                HostAction::SetMode { mode, width, height } => {
                    if mode == "companion" {
                        if let Some(w) = width {
                            let clamped = config::clamp_companion_size(w - 64);
                            let rw = (clamped + 64).clamp(MIN_COMPANION_W, MAX_COMPANION_W);
                            let rh = (clamped + 68).clamp(MIN_COMPANION_H, MAX_COMPANION_H);
                            STATE.with(|slot| {
                                if let Some(st) = slot.borrow_mut().as_mut() {
                                    st.companion_w = rw;
                                    st.companion_h = rh;
                                    if let Some(comp) = st.companion.as_mut() {
                                        comp.resize(rw, rh);
                                    }
                                }
                            });
                            if let Some(p) = config::config_path() {
                                let mut cfg = config::load_config_from(&p);
                                cfg.companion_size = clamped;
                                let _ = config::save_config_to(&p, &cfg);
                            }
                        } else {
                            hide_window(hwnd);
                            show_companion_only(hwnd);
                        }
                    } else {
                        set_shell_mode(hwnd, ShellMode::Workspace, width, height);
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
                            let label = if phrase.trim().is_empty() {
                                "Hey Wingsuit"
                            } else {
                                phrase.trim()
                            };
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
                    trigger_companion_voice(hwnd);
                }
                HostAction::HideCompanion => {
                    hide_companion_only();
                }
                HostAction::ResetCompanionPosition => {
                    reset_companion_pos();
                }
                HostAction::CompanionReady
                | HostAction::CompanionPillState { .. }
                | HostAction::CompanionHoverBar { .. } => {}
                HostAction::SetEdgeSnap { enabled } => {
                    STATE.with(|slot| {
                        if let Some(st) = slot.borrow_mut().as_mut() {
                            st.edge_snap = enabled;
                            if let Some(comp) = st.companion.as_ref() {
                                comp.set_edge_snap(enabled);
                            }
                        }
                    });
                }
                HostAction::SnapCompanionEdge { edge } => {
                    snap_window_to_edge(hwnd, &edge);
                }
                HostAction::PauseHotkeys => pause_hotkeys(hwnd),
                HostAction::ResumeHotkeys => resume_hotkeys(hwnd),
            }
            return;
        }
        match serde_json::from_str::<UiCommand>(&raw_json) {
            Ok(cmd) => worker_msg.dispatch(cmd),
            Err(e) => {
                post_to_ui(serde_json::json!({
                    "type": "error_toast",
                    "message": format!("UI command error: {e}"),
                }));
            }
        }
    });
    match res {
        Ok(wv) => {
            eprintln!("[workspace] lazy WebViewHost created");
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    wv.set_opaque_background(true, st.dark_mode);
                    st.webview = Some(wv);
                    st.lifecycle.workspace_loaded = true;
                }
            });
            true
        }
        Err(e) => {
            eprintln!("[workspace] lazy WebViewHost init failed: {e}");
            post_to_companion(&serde_json::json!({
                "type": "error_toast",
                "message": format!("Could not open Workspace: {e}"),
            }));
            false
        }
    }
}

fn mark_workspace_ready_and_reveal(hwnd: HWND) {
    let (should_show, queued, wv) = STATE.with(|s| {
        let mut b = s.borrow_mut();
        let Some(st) = b.as_mut() else {
            return (false, Vec::new(), None);
        };
        st.lifecycle.workspace_ready = true;
        let show = st.workspace_show_pending;
        st.workspace_show_pending = false;
        let q: Vec<serde_json::Value> = std::mem::take(&mut st.pending_ui_events);
        (show, q, st.webview.clone())
    });
    if let Some(wv) = wv {
        for val in queued {
            wv.post_json(&val);
        }
    }
    if should_show {
        reveal_workspace_now(hwnd);
    }
}

fn reveal_workspace_now(hwnd: HWND) {
    unsafe {
        if !IsZoomed(hwnd).as_bool() {
            let (w, h) = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map_or((DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT), |st| {
                        (st.drawer_w, st.drawer_h)
                    })
            });
            resize_window(hwnd, w, h);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    STATE.with(|s| {
        if let Some(st) = s.borrow().as_ref()
            && let Some(comp) = st.companion.as_ref()
        {
            comp.raise_no_activate();
        }
    });
}

fn open_workspace(hwnd: HWND) {
    let fx = STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        Some(apply_lifecycle_event(&mut st.lifecycle, LifecycleEvent::OpenWorkspace))
    });
    let Some(fx) = fx else { return };
    if fx.ensure_workspace && !ensure_workspace_webview(hwnd) {
        return;
    }
    if fx.ensure_companion && ensure_companion(hwnd).is_some() {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut()
                && let Some(comp) = st.companion.as_mut()
                && !comp.is_visible()
            {
                comp.show(None, None);
            }
        });
    }
    set_shell_mode(hwnd, ShellMode::Workspace, None, None);
    let ready = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.lifecycle.workspace_ready));
    if ready {
        reveal_workspace_now(hwnd);
    } else {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.workspace_show_pending = true;
            }
        });
        unsafe {
            let _ = SetTimer(Some(hwnd), WS_READY_FALLBACK_TIMER_ID, WS_READY_FALLBACK_MS, None);
        }
    }
}

fn reset_companion_pos() {
    let pos = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .and_then(|st| st.companion.as_ref())
            .map(|c| c.reset_to_bottom_right())
    });
    if let Some((nx, ny)) = pos
        && let Some(p) = config::config_path()
    {
        let mut cfg = config::load_config_from(&p);
        cfg.companion_x = Some(nx);
        cfg.companion_y = Some(ny);
        let _ = config::save_config_to(&p, &cfg);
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
    let ws_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let (running, ct_enabled, comp_visible) = STATE.with(|slot| {
        slot.borrow().as_ref().map_or((false, false, false), |st| {
            (
                st.worker.running.load(Ordering::SeqCst),
                st.companion_click_through,
                st.companion.as_ref().is_some_and(|c| c.is_visible()),
            )
        })
    });
    // SAFETY: Win32 popup menu tied to tray right-click; destroyed immediately after tracking.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let ws_label = if ws_visible { "Hide Workspace" } else { "Open Workspace" };
        let comp_label = if comp_visible {
            "Hide Companion"
        } else {
            "Show Companion"
        };
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN, &HSTRING::from(ws_label));
        let _ = AppendMenuW(menu, MF_STRING, IDM_COMPANION, &HSTRING::from(comp_label));
        let ct_flags = if ct_enabled {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let _ = AppendMenuW(
            menu,
            ct_flags,
            IDM_COMPANION_CLICKTHROUGH,
            &HSTRING::from("Bubble Mouse Pass-Through"),
        );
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
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

fn toggle_companion(hwnd: HWND) {
    let fx = STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        Some(apply_lifecycle_event(
            &mut st.lifecycle,
            LifecycleEvent::ToggleCompanion,
        ))
    });
    let Some(fx) = fx else { return };
    if fx.hide_companion {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut()
                && let Some(comp) = st.companion.as_mut()
            {
                comp.hide();
            }
        });
    } else if fx.ensure_companion && ensure_companion(hwnd).is_some() {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut()
                && let Some(comp) = st.companion.as_mut()
            {
                comp.show(None, None);
            }
        });
    }
}

fn toggle_window(hwnd: HWND) {
    // SAFETY: querying visibility of our own popup window.
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            hide_window(hwnd);
        } else {
            open_workspace(hwnd);
            post_to_ui(serde_json::json!({ "type": "shell_mode_request", "mode": "workspace" }));
        }
    }
}

fn show_window(hwnd: HWND) {
    open_workspace(hwnd);
}

fn hide_window(hwnd: HWND) {
    let was_paused = STATE.with(|s| {
        let mut b = s.borrow_mut();
        if let Some(st) = b.as_mut() {
            let _ = apply_lifecycle_event(&mut st.lifecycle, LifecycleEvent::CloseWorkspace);
            st.workspace_show_pending = false;
            st.hotkeys.launcher.paused || st.hotkeys.voice.paused
        } else {
            false
        }
    });
    if was_paused {
        resume_hotkeys(hwnd);
    }
    unsafe {
        let _ = KillTimer(Some(hwnd), WS_READY_FALLBACK_TIMER_ID);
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

fn ensure_companion(main_hwnd: HWND) -> Option<HWND> {
    let existing = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .and_then(|st| st.companion.as_ref().map(|c| c.hwnd()))
    });
    if existing.is_some() {
        return existing;
    }
    let (env, always_on_top, worker_msg) = STATE.with(|s| {
        let b = s.borrow();
        let st = b.as_ref()?;
        Some((st.webview_env.clone(), st.always_on_top, st.worker.clone()))
    })?;
    let saved_cfg = config::config_path()
        .map(|p| config::load_config_from(&p))
        .unwrap_or_default();
    let saved_pos = match (saved_cfg.companion_x, saved_cfg.companion_y) {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    };
    let saved_sz = config::clamp_companion_size(saved_cfg.companion_size);
    let init_comp_size = (
        (saved_sz + 64).clamp(MIN_COMPANION_W, MAX_COMPANION_W),
        (saved_sz + 68).clamp(MIN_COMPANION_H, MAX_COMPANION_H),
    );

    let worker_mute = worker_msg.clone();
    let comp = CompanionWindow::create(
        &env,
        always_on_top,
        saved_pos,
        init_comp_size,
        move |raw_json| {
            let comp_hwnd = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .and_then(|st| st.companion.as_ref().map(|c| c.hwnd()))
            });
            if let Ok(action) = serde_json::from_str::<HostAction>(&raw_json) {
                match action {
                    HostAction::CompanionReady => {
                        STATE.with(|s| {
                            if let Some(st) = s.borrow_mut().as_mut() {
                                if let Some(comp) = st.companion.as_mut() {
                                    comp.mark_ready();
                                }
                            }
                        });
                        if let Some(p) = config::config_path() {
                            let cfg = config::load_config_from(&p);
                            post_to_companion(&serde_json::json!({
                                "type": "companion_prefs_updated",
                                "mascot": cfg.companion_mascot,
                                "size": cfg.companion_size,
                                "edge_snap": cfg.companion_edge_snap,
                                "theme": cfg.theme,
                            }));
                        }
                    }
                    HostAction::CompanionPillState { visible, width, height } => {
                        STATE.with(|s| {
                            if let Some(st) = s.borrow().as_ref()
                                && let Some(comp) = st.companion.as_ref()
                            {
                                comp.set_pill_layout(visible, width, height);
                            }
                        });
                    }
                    HostAction::CompanionHoverBar { visible } => {
                        STATE.with(|s| {
                            if let Some(st) = s.borrow().as_ref()
                                && let Some(comp) = st.companion.as_ref()
                            {
                                comp.set_hover_bar_open(visible);
                            }
                        });
                    }
                    HostAction::HideCompanion => hide_companion_only(),
                    HostAction::ResetCompanionPosition => reset_companion_pos(),
                    HostAction::HideToTray => hide_companion_only(),
                    HostAction::QuitApp => unsafe {
                        let _ = PostMessageW(Some(main_hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0));
                    },
                    HostAction::StartDrag => {
                        if let Some(ch) = comp_hwnd {
                            STATE.with(|s| {
                                if let Some(st) = s.borrow().as_ref()
                                    && let Some(comp) = st.companion.as_ref()
                                {
                                    comp.set_dragging(true);
                                }
                            });
                            start_window_drag(ch);
                        }
                    }
                    HostAction::DragMove { dx, dy } => {
                        if let Some(ch) = comp_hwnd {
                            drag_window_move(ch, dx, dy);
                        }
                    }
                    HostAction::EndDrag => {
                        if let Some(ch) = comp_hwnd {
                            end_window_drag(ch);
                        }
                    }
                    HostAction::SetMode { mode, width, height } => {
                        if mode == "companion" {
                            STATE.with(|s| {
                                if let Some(st) = s.borrow_mut().as_mut()
                                    && let Some(comp) = st.companion.as_mut()
                                    && let (Some(w), Some(h)) = (width, height)
                                {
                                    comp.resize(w, h);
                                }
                            });
                        } else {
                            let next = match mode.as_str() {
                                "workspace" => ShellMode::Workspace,
                                "voice" => ShellMode::Voice,
                                "drawer" => ShellMode::ExecDrawer,
                                _ => ShellMode::Pill,
                            };
                            set_shell_mode(main_hwnd, next, width, height);
                            show_window(main_hwnd);
                            post_to_ui(serde_json::json!({ "type": "shell_mode_request", "mode": mode }));
                        }
                    }
                    HostAction::SetView { view } => {
                        open_workspace(main_hwnd);
                        post_to_ui(serde_json::json!({ "type": "navigate", "view": view }));
                    }
                    HostAction::SetEdgeSnap { enabled } => {
                        STATE.with(|s| {
                            if let Some(st) = s.borrow_mut().as_mut() {
                                st.edge_snap = enabled;
                                if let Some(comp) = st.companion.as_ref() {
                                    comp.set_edge_snap(enabled);
                                }
                            }
                        });
                    }
                    HostAction::SnapCompanionEdge { edge } => {
                        if let Some(ch) = comp_hwnd {
                            snap_window_to_edge(ch, &edge);
                        }
                    }
                    _ => {}
                }
                return;
            }
            if let Ok(cmd) = serde_json::from_str::<UiCommand>(&raw_json) {
                worker_msg.dispatch(cmd);
            }
        },
        CompanionHooks {
            on_close_request: Box::new(move || hide_window(main_hwnd)),
            on_open_workspace: Box::new(move || {
                set_shell_mode(main_hwnd, ShellMode::Workspace, None, None);
                show_window(main_hwnd);
                post_to_ui(serde_json::json!({ "type": "shell_mode_request", "mode": "workspace" }));
            }),
            on_toggle_top: Box::new(move |next_top| {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.always_on_top = next_top;
                        if let Some(comp) = st.companion.as_mut() {
                            comp.set_always_on_top(next_top);
                        }
                    }
                });
                if let Some(p) = config::config_path() {
                    let mut cfg = config::load_config_from(&p);
                    cfg.always_on_top = next_top;
                    let _ = config::save_config_to(&p, &cfg);
                }
            }),
            on_toggle_mute: Box::new(move |next_muted| {
                worker_mute.dispatch(UiCommand::SetWakeMuted { muted: next_muted });
            }),
            on_reset_position: Box::new(move || {
                reset_companion_pos();
            }),
            on_hide_companion: Box::new(move || {
                hide_companion_only();
            }),
            on_quit: Box::new(move || unsafe {
                let _ = PostMessageW(Some(main_hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0));
            }),
            on_pos_changed: Box::new(move |nx, ny| {
                if let Some(p) = config::config_path() {
                    let mut cfg = config::load_config_from(&p);
                    cfg.companion_x = Some(nx);
                    cfg.companion_y = Some(ny);
                    let _ = config::save_config_to(&p, &cfg);
                }
            }),
        },
    );
    match comp {
        Ok(win) => {
            eprintln!("[companion] created hwnd={:?} pos/size ok", win.hwnd());
            let ch = win.hwnd();
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    let ct = st.companion_click_through;
                    let mut win = win;
                    win.set_click_through(ct);
                    st.companion = Some(win);
                }
            });
            Some(ch)
        }
        Err(e) => {
            eprintln!("[companion] Floating companion init failed: {e}");
            post_to_ui(serde_json::json!({
                "type": "error_toast",
                "message": format!("Floating companion init failed: {e}"),
            }));
            None
        }
    }
}

fn set_shell_mode_companion_or_fallback(hwnd: HWND, req_w: Option<i32>, req_h: Option<i32>) -> bool {
    if ensure_companion(hwnd).is_some() {
        let mut comp_ready_visible = false;
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.shell_mode = ShellMode::Companion;
                st.expanded = false;
                let w = req_w.unwrap_or(st.companion_w).clamp(MIN_COMPANION_W, MAX_COMPANION_W);
                let h = req_h.unwrap_or(st.companion_h).clamp(MIN_COMPANION_H, MAX_COMPANION_H);
                st.companion_w = w;
                st.companion_h = h;
                if let Some(comp) = st.companion.as_mut() {
                    comp.show(Some(w), Some(h));
                    comp_ready_visible = comp.is_visible();
                }
            }
        });
        // Persist companion size only if explicitly changed via resize/preset.
        if let Some(w) = req_w
            && let Some(p) = config::config_path()
        {
            let mut cfg = config::load_config_from(&p);
            let sz = config::clamp_companion_size(w - 64);
            if cfg.companion_size != sz {
                cfg.companion_size = sz;
                let _ = config::save_config_to(&p, &cfg);
            }
        }
        // Wait to hide main Workspace until CompanionReady fires on first boot so there is no blink.
        if comp_ready_visible {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        return true;
    }
    false
}

fn set_shell_mode(hwnd: HWND, mode: ShellMode, req_w: Option<i32>, req_h: Option<i32>) {
    if mode == ShellMode::Companion {
        let _ = set_shell_mode_companion_or_fallback(hwnd, req_w, req_h);
        return;
    }

    // Companion-first lifecycle: opening Workspace/Voice/Drawer/Pill keeps the floating
    // Companion visible and alive (users toggle it explicitly via Tray -> Hide Companion).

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
            ShellMode::Companion => {}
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
    STATE.with(|s| {
        if let Some(st) = s.borrow().as_ref()
            && let Some(wv) = &st.webview
        {
            wv.set_opaque_background(mode == ShellMode::Workspace, st.dark_mode);
        }
    });
    let round_val: i32 = 2;
    let margins = DwmMargins {
        left: -1,
        right: -1,
        top: -1,
        bottom: -1,
    };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
            &round_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
    if unsafe { IsZoomed(hwnd).as_bool() } {
        if mode != ShellMode::Workspace {
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
            resize_window(hwnd, target_w, target_h);
            // Force immediate client-rect sync so WebView2 collapses off the old maximized bounds.
            unsafe {
                let mut rc = RECT::default();
                if GetClientRect(hwnd, &mut rc).is_ok() {
                    let cw = (rc.right - rc.left).max(1);
                    let ch = (rc.bottom - rc.top).max(1);
                    STATE.with(|s| {
                        if let Some(st) = s.borrow().as_ref()
                            && let Some(wv) = &st.webview
                        {
                            wv.resize_bounds(0, 0, cw, ch);
                        }
                    });
                }
            }
        }
        return;
    }
    if changed {
        resize_window(hwnd, target_w, target_h);
    }
}

fn pick_executable_dialog(hwnd: HWND, title: Option<&str>) -> Option<String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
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
    let (mut nx, mut ny) = if let (Some(dx), Some(dy)) = (req_dx, req_dy) {
        (wx + dx, wy + dy)
    } else {
        let mut cur = POINT::default();
        if unsafe { GetCursorPos(&mut cur) }.is_err() {
            return;
        }
        (wx + (cur.x - cx), wy + (cur.y - cy))
    };
    // Clamp floating companion continuously inside the active monitor work area during drag
    // so the orb can never be pulled off-screen.
    let is_companion = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|st| st.shell_mode == ShellMode::Companion)
    });
    if is_companion {
        let mut wr = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok() {
            let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
            let margin = (8.0 * (dpi / 96.0)).round() as i32;
            let wa = current_monitor_work_area(hwnd);
            let (cx_pos, cy_pos) = super::companion_win::clamp_pos_to_rect(
                nx,
                ny,
                wr.right - wr.left,
                wr.bottom - wr.top,
                [wa.left, wa.top, wa.right, wa.bottom],
                margin,
            );
            nx = cx_pos;
            ny = cy_pos;
        }
    }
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
        if let Some(comp) = st.companion.as_ref() {
            comp.set_dragging(false);
        }
        prev
    });
    if was_dragging {
        let (is_companion, snap_on) = STATE.with(|s| {
            s.borrow().as_ref().map_or((false, false), |st| {
                (st.shell_mode == ShellMode::Companion, st.edge_snap)
            })
        });
        if is_companion && snap_on {
            maybe_snap_nearest_edge(hwnd);
        }
        capture_user_anchor(hwnd);
    }
}

fn current_monitor_work_area(hwnd: HWND) -> RECT {
    // Multi-monitor aware work area lookup based on the monitor hosting `hwnd`.
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            return mi.rcWork;
        }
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
        wa
    }
}

fn maybe_snap_nearest_edge(hwnd: HWND) {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
    let scale = dpi / 96.0;
    let snap = (EDGE_SNAP_DIP * scale).round() as i32;
    let margin = (10.0 * scale).round() as i32;
    let wa = current_monitor_work_area(hwnd);
    let w = r.right - r.left;
    let h = r.bottom - r.top;

    let mut nx = r.left;
    let mut ny = r.top;
    if (r.left - wa.left).abs() <= snap {
        nx = wa.left + margin;
    } else if (wa.right - r.right).abs() <= snap {
        nx = wa.right - w - margin;
    }
    if (r.top - wa.top).abs() <= snap {
        ny = wa.top + margin;
    } else if (wa.bottom - r.bottom).abs() <= snap {
        ny = wa.bottom - h - margin;
    }
    nx = nx.clamp(wa.left + margin, (wa.right - w - margin).max(wa.left + margin));
    ny = ny.clamp(wa.top + margin, (wa.bottom - h - margin).max(wa.top + margin));
    if nx != r.left || ny != r.top {
        unsafe {
            let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

fn snap_window_to_edge(hwnd: HWND, edge: &str) {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
    let scale = dpi / 96.0;
    let margin = (14.0 * scale).round() as i32;
    let wa = current_monitor_work_area(hwnd);
    let w = r.right - r.left;
    let h = r.bottom - r.top;

    let (nx, ny) = match edge.to_ascii_lowercase().as_str() {
        "left" => (
            wa.left + margin,
            r.top
                .clamp(wa.top + margin, (wa.bottom - h - margin).max(wa.top + margin)),
        ),
        "right" => (
            (wa.right - w - margin).max(wa.left + margin),
            r.top
                .clamp(wa.top + margin, (wa.bottom - h - margin).max(wa.top + margin)),
        ),
        "bottom-left" => (wa.left + margin, (wa.bottom - h - margin).max(wa.top + margin)),
        "top-right" => ((wa.right - w - margin).max(wa.left + margin), wa.top + margin),
        _ => (
            (wa.right - w - margin).max(wa.left + margin),
            (wa.bottom - h - margin).max(wa.top + margin),
        ),
    };
    unsafe {
        let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    capture_user_anchor(hwnd);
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
            ShellMode::Companion => (MIN_COMPANION_W, MAX_COMPANION_W, MIN_COMPANION_H, MAX_COMPANION_H),
            ShellMode::ExecDrawer => (360, 560, 220, 620),
            ShellMode::Voice => (520, MAX_PILL_W, 112, 240),
            ShellMode::Pill => (MIN_PILL_W, MAX_PILL_W, MIN_PILL_H, MAX_PILL_H),
        };
        let clamped_w = req_w.clamp(min_lw, max_lw);
        let clamped_h = req_h.clamp(min_lh, max_lh);
        let w = (clamped_w as f64 * scale).round() as i32;
        let h = (clamped_h as f64 * scale).round() as i32;
        let margin = (18.0 * scale).round() as i32;

        // Multi-monitor aware work area (keeps window on the active monitor).
        let wa = current_monitor_work_area(hwnd);
        let min_phys_w = (min_lw as f64 * scale).round() as i32;
        let min_phys_h = (min_lh as f64 * scale).round() as i32;
        let max_w = (wa.right - wa.left - margin * 2).max(min_phys_w);
        let max_h = (wa.bottom - wa.top - margin * 2).max(min_phys_h);
        let w = w.clamp(min_phys_w, max_w);
        let h = h.clamp(min_phys_h, max_h);

        let (raw_x, raw_y) =
            if (shell_mode == ShellMode::ExecDrawer || shell_mode == ShellMode::Companion) && !user_moved {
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
    // DWMWA_SYSTEMBACKDROP_TYPE = 38 (DWMSBT_NONE = 1; 0 is DWMSBT_AUTO which lets Win11
    // paint a stale 640x62 Acrylic/Mica frame over the expanded WS_POPUP header!)
    let dark_val: i32 = if dark_mode { 1 } else { 0 };
    let round_val: i32 = 2;
    let backdrop_val: i32 = 1;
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
    // Render a crisp 32x32 ARGB midnight-navy + electric-cyan glowing Wingsuit badge.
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
                let cx = fx - 16.0;
                let cy = fy - 16.0;
                let dist = cx.hypot(cy);
                if dist > 14.5 {
                    px[(y * SIZE + x) as usize] = 0x0000_0000;
                    continue;
                }
                // Iridescent cyan/violet bubble shell + dark visor + glowing pill eyes
                let visor_dx = cx / 8.8;
                let visor_dy = (cy - 0.5) / 6.6;
                let in_visor = (visor_dx * visor_dx + visor_dy * visor_dy) <= 1.0;
                let left_eye = (fx - 12.6).abs() < 1.6 && (fy - 16.5).abs() < 3.0;
                let right_eye = (fx - 19.4).abs() < 1.6 && (fy - 16.5).abs() < 3.0;
                px[(y * SIZE + x) as usize] = if left_eye || right_eye {
                    0xFFE8_FCFF
                } else if in_visor {
                    0xFF09_1230
                } else {
                    let t = ((fx + fy) / 64.0).clamp(0.0, 1.0);
                    let r = (182.0 * (1.0 - t) + 32.0 * t) as u32;
                    let g = (118.0 * (1.0 - t) + 224.0 * t) as u32;
                    let b = (252.0 * (1.0 - t) + 255.0 * t) as u32;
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
    fn lifecycle_fsm_enforces_companion_first_dual_surface_rules() {
        let mut st = LifecycleState::default();

        // Boot opens Companion only; Workspace stays hidden & uncreated.
        let fx_boot = apply_lifecycle_event(&mut st, LifecycleEvent::Boot);
        assert!(fx_boot.ensure_companion && fx_boot.show_companion);
        assert!(!fx_boot.ensure_workspace && !fx_boot.show_workspace);
        assert!(st.companion_visible && !st.workspace_visible && !st.workspace_loaded);

        // Opening Workspace keeps Companion visible.
        let fx_ws = apply_lifecycle_event(&mut st, LifecycleEvent::OpenWorkspace);
        assert!(fx_ws.ensure_workspace && fx_ws.show_workspace);
        assert!(st.companion_visible && st.workspace_visible && st.workspace_loaded);

        // Closing Workspace keeps Companion visible.
        let fx_close = apply_lifecycle_event(&mut st, LifecycleEvent::CloseWorkspace);
        assert!(fx_close.hide_workspace && !fx_close.hide_companion);
        assert!(st.companion_visible && !st.workspace_visible);

        // Hide Companion hides Companion ONLY (not Workspace).
        let fx_hide_c = apply_lifecycle_event(&mut st, LifecycleEvent::HideCompanion);
        assert!(fx_hide_c.hide_companion && !fx_hide_c.hide_workspace);
        assert!(!st.companion_visible && st.companion_user_hidden);

        // Voice hotkey triggers ActiveCapture on Companion without forcing Workspace open.
        let fx_voice = apply_lifecycle_event(&mut st, LifecycleEvent::VoiceHotkey);
        assert!(fx_voice.trigger_companion_voice && fx_voice.show_companion);
        assert!(!fx_voice.show_workspace && !st.workspace_visible);

        // Quit tears down both surfaces.
        let fx_quit = apply_lifecycle_event(&mut st, LifecycleEvent::Quit);
        assert!(fx_quit.quit && fx_quit.hide_companion && fx_quit.hide_workspace);
    }

    #[test]
    fn pending_ui_event_queue_dedupes_navigate_intents_without_dropping_latest() {
        let mut q = Vec::new();
        push_pending_ui_event(&mut q, serde_json::json!({ "type": "navigate", "view": "settings" }));
        push_pending_ui_event(&mut q, serde_json::json!({ "type": "error_toast", "message": "hi" }));
        push_pending_ui_event(&mut q, serde_json::json!({ "type": "navigate", "view": "history" }));
        assert_eq!(q.len(), 2);
        assert_eq!(q[0]["type"], "error_toast");
        assert_eq!(q[1]["view"], "history");
    }

    #[test]
    fn single_instance_mutex_blocks_second_holder_until_dropped() {
        let name = format!("Local\\WingsuitUnitTestMutex_{}", std::process::id());
        let first = try_acquire_single_instance(&name)
            .expect("create mutex")
            .expect("first holder acquires");
        let second = try_acquire_single_instance(&name).expect("probe second holder");
        assert!(second.is_none(), "second holder must detect ERROR_ALREADY_EXISTS");
        drop(first);
        let third = try_acquire_single_instance(&name)
            .expect("re-acquire mutex")
            .expect("re-acquires cleanly after release");
        drop(third);
    }

    #[test]
    fn args_request_workspace_detects_flag_case_insensitively() {
        assert!(!args_request_workspace(["--tray"]));
        assert!(args_request_workspace(["--workspace"]));
        assert!(args_request_workspace(["--foo", "--WORKSPACE"]));
    }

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
