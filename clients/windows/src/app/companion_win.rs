//! Dedicated DirectComposition-backed transparent floating desktop companion window.
//! Uses `ICoreWebView2CompositionController` + `IDCompositionDevice` + `WS_EX_NOREDIRECTIONBITMAP`
//! so the floating Wingsuit bubble composites true 32-bit per-pixel alpha directly over the
//! Windows desktop (no black rectangle, no dark color-key fringe, no clipped holographic glow).

use std::cell::RefCell;
use std::ptr;
use std::sync::mpsc;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CoTaskMemPWSTR, CreateCoreWebView2CompositionControllerCompletedHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler, pwstr_from_str,
};
use windows::Win32::Foundation::{COLORREF, E_POINTER, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, GWL_EXSTYLE,
    GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect, HTCLIENT, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST,
    IDC_ARROW, KillTimer, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCHITTEST, WM_NULL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

use super::webview;

const COMPANION_URL: &str = "https://wingsuit.local/companion.html";
// Win32 WM_MOUSELEAVE (0x02A3) lives in Win32::UI::Controls which isn't a feature dep.
const WM_MOUSELEAVE: u32 = 0x02A3;
const HITTEST_TIMER_ID: usize = 1;
const HITTEST_INTERVAL_MS: u32 = 40;
const READY_FALLBACK_TIMER_ID: usize = 2;
const READY_FALLBACK_MS: u32 = 4000;
const EDGE_SNAP_DIP: f64 = 28.0;
const PILL_GAP_DIP: i32 = 10;

/// Click-vs-drag disambiguation threshold in physical pixels (scaled cleanly with DPI).
pub const DRAG_THRESHOLD_DIP: f64 = 5.0;

const MENU_OPEN_WORKSPACE: usize = 2001;
const MENU_TOGGLE_TOP: usize = 2002;
const MENU_TOGGLE_MUTE: usize = 2003;
const MENU_QUIT: usize = 2004;
const MENU_RESET_POS: usize = 2005;
const MENU_HIDE_COMPANION: usize = 2006;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillSide {
    Left,
    Right,
}

impl PillSide {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PillLayout {
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
    pub pill_side: PillSide,
    pub orb_offset_x: i32,
}

/// Pure orb-anchored micro-pill layout math.
/// Invariant: when opening or flipping sides inside `wa`, `win_x + orb_offset_x == orb_x`
/// (unless the entire monitor work area is narrower than `orb_w + pill_w`).
pub fn compute_pill_window_rect(
    orb_x: i32,
    orb_y: i32,
    orb_w: i32,
    orb_h: i32,
    pill_w: i32,
    wa: [i32; 4],
    margin: i32,
) -> PillLayout {
    let [left, top, right, bottom] = wa;
    let total_w = orb_w + pill_w;
    let max_y = (bottom - orb_h - margin).max(top + margin);
    let win_y = orb_y.clamp(top + margin, max_y);
    if pill_w <= 0 {
        let max_x = (right - orb_w - margin).max(left + margin);
        return PillLayout {
            win_x: orb_x.clamp(left + margin, max_x),
            win_y,
            win_w: orb_w,
            win_h: orb_h,
            pill_side: PillSide::Right,
            orb_offset_x: 0,
        };
    }

    let fits_right = orb_x + total_w <= right - margin;
    let fits_left = orb_x - pill_w >= left + margin;
    if fits_right || !fits_left {
        let max_x = (right - total_w - margin).max(left + margin);
        PillLayout {
            win_x: orb_x.clamp(left + margin, max_x),
            win_y,
            win_w: total_w,
            win_h: orb_h,
            pill_side: PillSide::Right,
            orb_offset_x: 0,
        }
    } else {
        PillLayout {
            win_x: orb_x - pill_w,
            win_y,
            win_w: total_w,
            win_h: orb_h,
            pill_side: PillSide::Left,
            orb_offset_x: pill_w,
        }
    }
}

/// Magnetic screen-edge snapping helper inside monitor work area `wa`.
pub fn snap_rect_to_edges(x: i32, y: i32, w: i32, h: i32, wa: [i32; 4], snap_px: i32, margin: i32) -> (i32, i32) {
    let [left, top, right, bottom] = wa;
    let mut nx = x;
    let mut ny = y;
    if (x - left).abs() <= snap_px {
        nx = left + margin;
    } else if (right - (x + w)).abs() <= snap_px {
        nx = right - w - margin;
    }
    if (y - top).abs() <= snap_px {
        ny = top + margin;
    } else if (bottom - (y + h)).abs() <= snap_px {
        ny = bottom - h - margin;
    }
    clamp_pos_to_rect(nx, ny, w, h, wa, margin)
}

/// Window/orb/pill hit-test geometry in physical window-local pixels.
pub struct CompanionSurfaceGeometry {
    pub win_w: i32,
    pub win_h: i32,
    pub orb_offset_x: i32,
    pub orb_w: i32,
    pub orb_h: i32,
    pub hover_bar_open: bool,
    pub pill_rect: Option<[i32; 4]>,
}

/// True when local cursor `(x, y)` sits inside the orb (shifted by `orb_offset_x`),
/// the 2-button hover bar (when visible), or the anchored micro-pill (when open).
pub fn is_point_in_companion_surface(x: i32, y: i32, geom: &CompanionSurfaceGeometry) -> bool {
    if geom.win_w <= 0 || geom.win_h <= 0 || x < 0 || y < 0 || x >= geom.win_w || y >= geom.win_h {
        return false;
    }
    let lx = x - geom.orb_offset_x;
    if is_point_in_companion_hit_zone(lx, y, geom.orb_w, geom.orb_h, geom.hover_bar_open) {
        return true;
    }
    if let Some([pl, pt, pr, pb]) = geom.pill_rect
        && x >= pl
        && x < pr
        && y >= pt
        && y < pb
    {
        return true;
    }
    false
}

/// True once pointer travel from button-down meets or exceeds the drag threshold.
pub fn is_drag_threshold_met(dx: i32, dy: i32, threshold_px: i32) -> bool {
    let t = threshold_px.max(1);
    dx.abs() >= t || dy.abs() >= t
}

/// Pure hit-zone check for OS-level transparent corner pass-through:
/// returns `true` only over the circular orb itself or (when active/hovered) the bottom toolbar pill.
pub fn is_point_in_companion_hit_zone(x: i32, y: i32, w: i32, h: i32, controls_open: bool) -> bool {
    if w <= 0 || h <= 0 || x < 0 || y < 0 || x >= w || y >= h {
        return false;
    }
    let min_dim = w.min(h) as f64;
    let cx = w as f64 * 0.50;
    let cy = h as f64 * 0.48;
    let orb_r = min_dim * 0.30;
    let dx = x as f64 - cx;
    let dy = y as f64 - cy;
    if dx * dx + dy * dy <= orb_r * orb_r {
        return true;
    }
    if controls_open {
        // Generous bottom pill zone covering the hover toolbar and corridor from the orb down to it
        let pill_half_w = (w as f64 * 0.44).max(76.0);
        let top = cy + orb_r * 0.35;
        if (x as f64 - cx).abs() <= pill_half_w && (y as f64) >= top && y < h {
            return true;
        }
    }
    false
}

/// Clamp a window rectangle strictly inside the monitor work area with margin.
pub fn clamp_pos_to_rect(x: i32, y: i32, w: i32, h: i32, wa: [i32; 4], margin: i32) -> (i32, i32) {
    let [left, top, right, bottom] = wa;
    let max_x = (right - w - margin).max(left + margin);
    let max_y = (bottom - h - margin).max(top + margin);
    (x.clamp(left + margin, max_x), y.clamp(top + margin, max_y))
}

struct CompanionComState {
    comp_controller: ICoreWebView2CompositionController,
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    _d3d_device: ID3D11Device,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    tracking_leave: bool,
    user_click_through: bool,
    dragging: bool,
    lbutton_down: bool,
    down_cursor_x: i32,
    down_cursor_y: i32,
    down_win_x: i32,
    down_win_y: i32,
    controls_hot: bool,
    dynamic_transparent: bool,
    always_on_top: bool,
    mic_muted: bool,
    edge_snap: bool,
    content_ready: bool,
    show_pending: bool,
    is_shown: bool,
    orb_x: i32,
    orb_y: i32,
    orb_dip_w: i32,
    orb_dip_h: i32,
    orb_offset_x: i32,
    pill_open: bool,
    pill_dip_w: i32,
    pill_dip_h: i32,
    pill_side: PillSide,
    hover_bar_open: bool,
}

#[derive(Default)]
struct CompanionCallbacks {
    on_close_request: Option<Box<dyn Fn()>>,
    on_open_workspace: Option<Box<dyn Fn()>>,
    on_toggle_top: Option<Box<dyn Fn(bool)>>,
    on_toggle_mute: Option<Box<dyn Fn(bool)>>,
    on_reset_position: Option<Box<dyn Fn()>>,
    on_hide_companion: Option<Box<dyn Fn()>>,
    on_quit: Option<Box<dyn Fn()>>,
    on_pos_changed: Option<Box<dyn Fn(i32, i32)>>,
}

thread_local! {
    static COMP_COM: RefCell<Option<CompanionComState>> = const { RefCell::new(None) };
    static COMP_CBS: RefCell<CompanionCallbacks> = RefCell::new(CompanionCallbacks::default());
}

pub struct CompanionWindow {
    hwnd: HWND,
    width: i32,
    height: i32,
    visible: bool,
    always_on_top: bool,
    click_through: bool,
}

pub struct CompanionHooks {
    pub on_close_request: Box<dyn Fn()>,
    pub on_open_workspace: Box<dyn Fn()>,
    pub on_toggle_top: Box<dyn Fn(bool)>,
    pub on_toggle_mute: Box<dyn Fn(bool)>,
    pub on_reset_position: Box<dyn Fn()>,
    pub on_hide_companion: Box<dyn Fn()>,
    pub on_quit: Box<dyn Fn()>,
    pub on_pos_changed: Box<dyn Fn(i32, i32)>,
}

impl CompanionWindow {
    pub fn create(
        env: &ICoreWebView2Environment,
        always_on_top: bool,
        saved_pos: Option<(i32, i32)>,
        initial_size: (i32, i32),
        on_message: impl Fn(String) + 'static,
        hooks: CompanionHooks,
    ) -> Result<Self, String> {
        let init_w = initial_size.0.clamp(152, 320);
        let init_h = initial_size.1.clamp(156, 324);
        let hwnd = create_companion_hwnd(always_on_top, init_w, init_h)?;
        // Destroy hwnd automatically if any COM/DComp/WebView2 init step fails below.
        struct HwndCleanup(HWND);
        impl Drop for HwndCleanup {
            fn drop(&mut self) {
                if !self.0.0.is_null() {
                    unsafe {
                        let _ = DestroyWindow(self.0);
                    }
                }
            }
        }
        let guard = HwndCleanup(hwnd);

        // Minimal BGRA-enabled D3D11 device strictly to drive DirectComposition.
        let mut d3d_device: Option<ID3D11Device> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HINSTANCE::default().into(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )
            .map_err(|e| format!("D3D11CreateDevice (companion): {e}"))?;
        }
        let d3d_device = d3d_device.ok_or_else(|| "D3D11CreateDevice returned null".to_string())?;
        let dxgi_device: IDXGIDevice = d3d_device
            .cast()
            .map_err(|e| format!("IDXGIDevice cast (companion): {e}"))?;

        let dcomp_device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(&dxgi_device).map_err(|e| format!("DCompositionCreateDevice: {e}"))? };
        let dcomp_target: IDCompositionTarget = unsafe {
            dcomp_device
                .CreateTargetForHwnd(hwnd, true)
                .map_err(|e| format!("CreateTargetForHwnd: {e}"))?
        };
        let dcomp_visual: IDCompositionVisual =
            unsafe { dcomp_device.CreateVisual().map_err(|e| format!("CreateVisual: {e}"))? };
        unsafe {
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| format!("dcomp_target.SetRoot: {e}"))?;
        }

        let env3: ICoreWebView2Environment3 = env.cast().map_err(|e| format!("ICoreWebView2Environment3 cast: {e}"))?;

        let comp_controller = {
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| unsafe {
                    env3.CreateCoreWebView2CompositionController(hwnd, &handler)
                        .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |error_code, ctrl| {
                    error_code?;
                    tx.send(ctrl.ok_or_else(|| windows::core::Error::from(E_POINTER)))
                        .map_err(|_| windows::core::Error::from(E_POINTER))?;
                    Ok(())
                }),
            )
            .map_err(|e| format!("CreateCoreWebView2CompositionController: {e}"))?;
            rx.recv()
                .map_err(|_| "CompositionController channel closed".to_string())?
                .map_err(|e| format!("CompositionController error: {e}"))?
        };

        let controller: ICoreWebView2Controller = comp_controller
            .cast()
            .map_err(|e| format!("ICoreWebView2Controller cast: {e}"))?;

        unsafe {
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 });
            }
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let _ = controller.SetBounds(rc);
            let _ = controller.SetIsVisible(true);
            let _ = comp_controller.SetRootVisualTarget(&dcomp_visual);
            let _ = dcomp_device.Commit();

            let wv = controller
                .CoreWebView2()
                .map_err(|e| format!("companion CoreWebView2: {e}"))?;
            if let Ok(settings) = wv.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                    let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                }
            }

            let _ = wv.AddWebResourceRequestedFilter(
                &HSTRING::from("https://wingsuit.local/*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            );
            let mut res_token = 0i64;
            let env_res = env.clone();
            let _ = wv.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_sender, args| {
                    if let Some(args) = args
                        && let Ok(req) = args.Request()
                    {
                        let mut uri = PWSTR(ptr::null_mut());
                        let target = if req.Uri(&mut uri).is_ok() {
                            CoTaskMemPWSTR::from(uri).to_string()
                        } else {
                            String::new()
                        };
                        if let Some((bytes, mime)) = webview::embedded_asset(&target) {
                            if let Some(stream) = webview::html_mem_stream(bytes)
                                && let Ok(resp) = env_res.CreateWebResourceResponse(
                                    &stream,
                                    200,
                                    &HSTRING::from("OK"),
                                    &HSTRING::from(format!("Content-Type: {mime}\r\nCache-Control: no-store")),
                                )
                            {
                                let _ = args.SetResponse(&resp);
                            }
                        } else if let Ok(resp) = env_res.CreateWebResourceResponse(
                            None,
                            404,
                            &HSTRING::from("Not Found"),
                            &HSTRING::from(""),
                        ) {
                            let _ = args.SetResponse(&resp);
                        }
                    }
                    Ok(())
                })),
                &mut res_token,
            );

            let mut nav_token = 0i64;
            let _ = wv.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let mut uri = PWSTR(ptr::null_mut());
                        if args.Uri(&mut uri).is_ok() {
                            let s = CoTaskMemPWSTR::from(uri).to_string();
                            if !webview::is_embedded_origin_uri(&s) {
                                let _ = args.SetCancel(true);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut nav_token,
            );

            let mut win_token = 0i64;
            let _ = wv.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let _ = args.SetHandled(true);
                    }
                    Ok(())
                })),
                &mut win_token,
            );

            let mut perm_token = 0i64;
            let _ = wv.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
                        let mut uri = PWSTR(ptr::null_mut());
                        let _ = args.PermissionKind(&mut kind);
                        let origin_ok = if args.Uri(&mut uri).is_ok() {
                            webview::is_embedded_origin_uri(&CoTaskMemPWSTR::from(uri).to_string())
                        } else {
                            false
                        };
                        let state = if webview::is_microphone_permission_allowed(
                            kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
                            origin_ok,
                        ) {
                            COREWEBVIEW2_PERMISSION_STATE_ALLOW
                        } else {
                            COREWEBVIEW2_PERMISSION_STATE_DENY
                        };
                        let _ = args.SetState(state);
                    }
                    Ok(())
                })),
                &mut perm_token,
            );

            let mut msg_token = 0i64;
            wv.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
                    if let Some(args) = args {
                        let mut msg = PWSTR(ptr::null_mut());
                        if args.WebMessageAsJson(&mut msg).is_ok() {
                            on_message(CoTaskMemPWSTR::from(msg).to_string());
                        }
                    }
                    Ok(())
                })),
                &mut msg_token,
            )
            .map_err(|e| format!("companion WebMessageReceived: {e}"))?;

            wv.Navigate(&HSTRING::from(COMPANION_URL))
                .map_err(|e| format!("companion Navigate: {e}"))?;

            COMP_COM.with(|slot| {
                *slot.borrow_mut() = Some(CompanionComState {
                    comp_controller,
                    controller,
                    webview: wv,
                    _d3d_device: d3d_device,
                    dcomp_device,
                    _dcomp_target: dcomp_target,
                    _dcomp_visual: dcomp_visual,
                    tracking_leave: false,
                    user_click_through: false,
                    dragging: false,
                    lbutton_down: false,
                    down_cursor_x: 0,
                    down_cursor_y: 0,
                    down_win_x: 0,
                    down_win_y: 0,
                    controls_hot: false,
                    dynamic_transparent: false,
                    always_on_top,
                    mic_muted: false,
                    edge_snap: true,
                    content_ready: false,
                    show_pending: false,
                    is_shown: false,
                    orb_x: 0,
                    orb_y: 0,
                    orb_dip_w: init_w,
                    orb_dip_h: init_h,
                    orb_offset_x: 0,
                    pill_open: false,
                    pill_dip_w: 0,
                    pill_dip_h: 0,
                    pill_side: PillSide::Right,
                    hover_bar_open: false,
                });
            });
            COMP_CBS.with(|slot| {
                *slot.borrow_mut() = CompanionCallbacks {
                    on_close_request: Some(hooks.on_close_request),
                    on_open_workspace: Some(hooks.on_open_workspace),
                    on_toggle_top: Some(hooks.on_toggle_top),
                    on_toggle_mute: Some(hooks.on_toggle_mute),
                    on_reset_position: Some(hooks.on_reset_position),
                    on_hide_companion: Some(hooks.on_hide_companion),
                    on_quit: Some(hooks.on_quit),
                    on_pos_changed: Some(hooks.on_pos_changed),
                };
            });
        }

        std::mem::forget(guard);
        let win = Self {
            hwnd,
            width: init_w,
            height: init_h,
            visible: false,
            always_on_top,
            click_through: false,
        };
        if let Some((sx, sy)) = saved_pos {
            win.restore_pos(sx, sy);
        } else {
            win.position_bottom_right();
        }
        Ok(win)
    }

    /// Reveal the Companion window once WebView2 has applied `data-shell="companion"`
    /// and painted its first transparent frame (prevents any pill/dark startup flash).
    pub fn mark_ready(&mut self) {
        let should_reveal = COMP_COM.with(|slot| {
            let mut b = slot.borrow_mut();
            let Some(st) = b.as_mut() else { return false };
            st.content_ready = true;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), READY_FALLBACK_TIMER_ID);
                let _ = st.controller.SetIsVisible(true);
                let _ = st.dcomp_device.Commit();
            }
            if st.show_pending {
                st.show_pending = false;
                true
            } else {
                false
            }
        });
        sync_bounds(self.hwnd);
        push_layout_to_ui(self.hwnd);
        eprintln!(
            "[companion] mark_ready should_reveal={should_reveal} already_shown={}",
            self.is_visible()
        );
        if should_reveal {
            self.reveal_now();
        }
    }

    pub fn set_edge_snap(&self, enabled: bool) {
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.edge_snap = enabled;
            }
        });
    }

    pub fn set_hover_bar_open(&self, open: bool) {
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.hover_bar_open = open;
            }
        });
    }

    pub fn set_pill_layout(&self, open: bool, pill_dip_w: i32, pill_dip_h: i32) {
        let layout_opt = COMP_COM.with(|slot| {
            let mut b = slot.borrow_mut();
            let st = b.as_mut()?;
            st.pill_open = open && pill_dip_w > 0;
            st.pill_dip_w = if st.pill_open { pill_dip_w.clamp(160, 340) } else { 0 };
            st.pill_dip_h = if st.pill_open { pill_dip_h.clamp(56, 220) } else { 0 };
            let dpi = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f64;
            let scale = dpi / 96.0;
            let margin = (8.0 * scale).round() as i32;
            let orb_px_w = (st.orb_dip_w as f64 * scale).round() as i32;
            let orb_px_h = (st.orb_dip_h as f64 * scale).round() as i32;
            let extra_px_w = if st.pill_open {
                ((st.pill_dip_w + PILL_GAP_DIP) as f64 * scale).round() as i32
            } else {
                0
            };
            let wa = monitor_work_area(self.hwnd);
            let lay = compute_pill_window_rect(st.orb_x, st.orb_y, orb_px_w, orb_px_h, extra_px_w, wa, margin);
            st.orb_offset_x = lay.orb_offset_x;
            st.pill_side = lay.pill_side;
            Some(lay)
        });
        if let Some(lay) = layout_opt {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    lay.win_x,
                    lay.win_y,
                    lay.win_w,
                    lay.win_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            sync_bounds(self.hwnd);
            push_layout_to_ui(self.hwnd);
        }
    }

    pub fn reset_to_bottom_right(&self) -> (i32, i32) {
        self.position_bottom_right();
        COMP_COM.with(|slot| slot.borrow().as_ref().map_or((0, 0), |st| (st.orb_x, st.orb_y)))
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_mic_muted(&mut self, muted: bool) {
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.mic_muted = muted;
            }
        });
    }

    pub fn is_visible(&self) -> bool {
        COMP_COM.with(|slot| slot.borrow().as_ref().is_some_and(|st| st.is_shown))
    }

    pub fn show(&mut self, req_w: Option<i32>, req_h: Option<i32>) {
        if let (Some(w), Some(h)) = (req_w, req_h) {
            self.resize(w, h);
        }
        sync_bounds(self.hwnd);
        let ready = COMP_COM.with(|slot| {
            let mut b = slot.borrow_mut();
            let Some(st) = b.as_mut() else { return true };
            unsafe {
                let _ = st.controller.SetIsVisible(true);
                let _ = st.dcomp_device.Commit();
            }
            if st.content_ready {
                st.show_pending = false;
                true
            } else {
                st.show_pending = true;
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), READY_FALLBACK_TIMER_ID, READY_FALLBACK_MS, None);
                }
                false
            }
        });
        if ready {
            self.reveal_now();
        }
    }

    fn reveal_now(&mut self) {
        self.visible = true;
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.is_shown = true;
                unsafe {
                    let _ = st.controller.SetIsVisible(true);
                    let _ = st.dcomp_device.Commit();
                }
            }
        });
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let insert_after = if self.always_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(
                self.hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = SetTimer(Some(self.hwnd), HITTEST_TIMER_ID, HITTEST_INTERVAL_MS, None);
        }
        sync_bounds(self.hwnd);
        self.clamp_to_work_area();
    }

    pub fn restore_pos(&self, sx: i32, sy: i32) {
        unsafe {
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f64;
            let scale = dpi / 96.0;
            let w = (self.width as f64 * scale).round() as i32;
            let h = (self.height as f64 * scale).round() as i32;
            let margin = (8.0 * scale).round() as i32;
            let wa = monitor_work_area(self.hwnd);
            let (nx, ny) = clamp_pos_to_rect(sx, sy, w, h, wa, margin);
            let _ = SetWindowPos(self.hwnd, None, nx, ny, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.orb_x = nx;
                    st.orb_y = ny;
                    st.orb_dip_w = self.width;
                    st.orb_dip_h = self.height;
                    st.orb_offset_x = 0;
                }
            });
            sync_bounds(self.hwnd);
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HITTEST_TIMER_ID);
            let _ = KillTimer(Some(self.hwnd), READY_FALLBACK_TIMER_ID);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.controls_hot = false;
                st.dragging = false;
                st.lbutton_down = false;
                st.show_pending = false;
                st.is_shown = false;
                unsafe {
                    let _ = st.controller.SetIsVisible(false);
                }
            }
        });
    }

    pub fn set_dragging(&self, dragging: bool) {
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.dragging = dragging;
                if dragging && st.dynamic_transparent && !st.user_click_through {
                    st.dynamic_transparent = false;
                    set_ex_transparent(self.hwnd, false);
                }
            }
        });
    }

    pub fn clamp_to_work_area(&self) {
        unsafe {
            let mut wr = RECT::default();
            if GetWindowRect(self.hwnd, &mut wr).is_err() {
                return;
            }
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f64;
            let margin = (8.0 * (dpi / 96.0)).round() as i32;
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let wa = [mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom];
                let w = wr.right - wr.left;
                let h = wr.bottom - wr.top;
                let (nx, ny) = clamp_pos_to_rect(wr.left, wr.top, w, h, wa, margin);
                if nx != wr.left || ny != wr.top {
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        nx,
                        ny,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    pub fn resize(&mut self, req_w: i32, req_h: i32) {
        self.width = req_w.clamp(152, 320);
        self.height = req_h.clamp(156, 324);
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.orb_dip_w = self.width;
                st.orb_dip_h = self.height;
            }
        });
        unsafe {
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f64;
            let scale = dpi / 96.0;
            let pw = (self.width as f64 * scale).round() as i32;
            let ph = (self.height as f64 * scale).round() as i32;
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                pw,
                ph,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            sync_bounds(self.hwnd);
        }
        self.clamp_to_work_area();
        push_layout_to_ui(self.hwnd);
    }

    pub fn set_always_on_top(&mut self, on_top: bool) {
        self.always_on_top = on_top;
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.always_on_top = on_top;
            }
        });
        unsafe {
            let insert_after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let _ = SetWindowPos(
                self.hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// Re-assert Companion above Workspace without stealing keyboard focus (handles the
    /// Win32 topmost-band promotion when `SetForegroundWindow(workspace)` runs).
    pub fn raise_no_activate(&self) {
        if !self.is_visible() {
            return;
        }
        unsafe {
            let insert_after = if self.always_on_top { HWND_TOPMOST } else { HWND_TOP };
            let _ = SetWindowPos(
                self.hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_click_through(&mut self, enabled: bool) {
        self.click_through = enabled;
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.user_click_through = enabled;
                if enabled {
                    st.dynamic_transparent = true;
                }
            }
        });
        set_ex_transparent(self.hwnd, enabled);
    }

    pub fn position_bottom_right(&self) {
        unsafe {
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f64;
            let scale = dpi / 96.0;
            let w = (self.width as f64 * scale).round() as i32;
            let h = (self.height as f64 * scale).round() as i32;
            let margin = (20.0 * scale).round() as i32;
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (x, y) = if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let wa = mi.rcWork;
                (
                    (wa.right - w - margin).max(wa.left + margin),
                    (wa.bottom - h - margin).max(wa.top + margin),
                )
            } else {
                (980, 500)
            };
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.orb_x = x;
                    st.orb_y = y;
                    st.orb_dip_w = self.width;
                    st.orb_dip_h = self.height;
                    st.orb_offset_x = 0;
                    st.pill_open = false;
                    st.pill_dip_w = 0;
                    st.pill_dip_h = 0;
                }
            });
            sync_bounds(self.hwnd);
            push_layout_to_ui(self.hwnd);
        }
    }

    pub fn post_json(&self, value: &Value) {
        if let Ok(json) = serde_json::to_string(value) {
            let msg = pwstr_from_str(&json);
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow().as_ref() {
                    unsafe {
                        let _ = st.webview.PostWebMessageAsJson(PCWSTR(msg.as_ptr()));
                    }
                }
            });
            unsafe {
                windows::Win32::System::Com::CoTaskMemFree(Some(msg.as_ptr() as *const _));
            }
        }
    }

    pub fn destroy(self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HITTEST_TIMER_ID);
            let _ = KillTimer(Some(self.hwnd), READY_FALLBACK_TIMER_ID);
        }
        COMP_COM.with(|slot| {
            drop(slot.borrow_mut().take());
        });
        COMP_CBS.with(|slot| {
            *slot.borrow_mut() = CompanionCallbacks::default();
        });
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn set_ex_transparent(hwnd: HWND, enabled: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        let next = if enabled { ex | bit } else { ex & !bit };
        if next != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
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
}

fn monitor_work_area(hwnd: HWND) -> [i32; 4] {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            [mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom]
        } else {
            [0, 0, 1280, 800]
        }
    }
}

fn push_layout_to_ui(hwnd: HWND) {
    let payload = COMP_COM.with(|slot| {
        let b = slot.borrow();
        let st = b.as_ref()?;
        let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
        let scale = dpi / 96.0;
        let orb_w_dip = st.orb_dip_w;
        let orb_h_dip = st.orb_dip_h;
        let orb_off_dip = (st.orb_offset_x as f64 / scale).round() as i32;
        Some(serde_json::json!({
            "type": "companion_layout",
            "pill_side": st.pill_side.as_str(),
            "orb_w": orb_w_dip,
            "orb_h": orb_h_dip,
            "orb_offset_x": orb_off_dip,
            "orb_size": (orb_w_dip - 64).clamp(96, 240),
        }))
    });
    if let Some(val) = payload
        && let Ok(json) = serde_json::to_string(&val)
    {
        let msg = pwstr_from_str(&json);
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow().as_ref() {
                unsafe {
                    let _ = st.webview.PostWebMessageAsJson(PCWSTR(msg.as_ptr()));
                }
            }
        });
        unsafe {
            windows::Win32::System::Com::CoTaskMemFree(Some(msg.as_ptr() as *const _));
        }
    }
}

fn current_pill_rect_px(st: &CompanionComState, win_w: i32, win_h: i32, scale: f64) -> Option<[i32; 4]> {
    if !st.pill_open || st.pill_dip_w <= 0 {
        return None;
    }
    let pw = (st.pill_dip_w as f64 * scale).round() as i32;
    let ph = (st.pill_dip_h as f64 * scale).round() as i32;
    let py = ((win_h - ph) / 2).max(0);
    let left = match st.pill_side {
        PillSide::Right => (st.orb_offset_x + (st.orb_dip_w as f64 * scale).round() as i32).min(win_w),
        PillSide::Left => 0,
    };
    Some([
        left,
        py,
        (left + pw + (12.0 * scale).round() as i32).min(win_w),
        (py + ph).min(win_h),
    ])
}

fn update_dynamic_hit_passthrough(hwnd: HWND) {
    let should_apply = COMP_COM.with(|slot| {
        let mut b = slot.borrow_mut();
        let st = b.as_mut()?;
        if st.user_click_through || st.dragging {
            return None;
        }
        let mut pt = POINT::default();
        let mut wr = RECT::default();
        if unsafe { GetCursorPos(&mut pt).is_err() || GetWindowRect(hwnd, &mut wr).is_err() } {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
        let scale = dpi / 96.0;
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let lx = pt.x - wr.left;
        let ly = pt.y - wr.top;
        let orb_pw = (st.orb_dip_w as f64 * scale).round() as i32;
        let orb_ph = (st.orb_dip_h as f64 * scale).round() as i32;
        let pill_rect = current_pill_rect_px(st, w, h, scale);
        let inside = is_point_in_companion_surface(
            lx,
            ly,
            &CompanionSurfaceGeometry {
                win_w: w,
                win_h: h,
                orb_offset_x: st.orb_offset_x,
                orb_w: orb_pw,
                orb_h: orb_ph,
                hover_bar_open: st.controls_hot || st.hover_bar_open,
                pill_rect,
            },
        );
        st.controls_hot = inside;
        let want_transparent = !inside;
        if want_transparent != st.dynamic_transparent {
            st.dynamic_transparent = want_transparent;
            Some(want_transparent)
        } else {
            None
        }
    });
    if let Some(trans) = should_apply {
        set_ex_transparent(hwnd, trans);
    }
}

fn create_companion_hwnd(always_on_top: bool, w: i32, h: i32) -> Result<HWND, String> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("GetModuleHandleW: {e}"))?
            .into();
        let class_name = HSTRING::from("WingsuitCompanionWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(companion_wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: Default::default(), // NULL brush: zero erase flash
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let base = WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let ex_style = if always_on_top { base | WS_EX_TOPMOST } else { base };
        let title = HSTRING::from("Wingsuit Companion");
        let hwnd = CreateWindowExW(
            ex_style,
            &class_name,
            &title,
            WS_POPUP,
            0,
            0,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
        .map_err(|e| format!("CreateWindowExW (companion): {e}"))?;
        // Required so WS_EX_LAYERED + WS_EX_TRANSPARENT enables true cross-process OS click-through
        // while keeping DirectComposition 32-bit per-pixel alpha & soft glow intact.
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        Ok(hwnd)
    }
}

fn sync_bounds(hwnd: HWND) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
        COMP_COM.with(|slot| {
            if let Some(st) = slot.borrow().as_ref() {
                unsafe {
                    let _ = st.controller.SetBounds(rc);
                    let _ = st.controller.NotifyParentWindowPositionChanged();
                    let _ = st.dcomp_device.Commit();
                }
            }
        });
    }
}

fn mouse_virtual_keys(wparam: WPARAM) -> COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS {
    let raw = (wparam.0 & 0xffff) as i32;
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(raw)
}

fn mouse_point(lparam: LPARAM) -> POINT {
    POINT {
        x: (lparam.0 & 0xffff) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xffff) as i16 as i32,
    }
}

fn show_companion_context_menu(hwnd: HWND) {
    let (on_top, mic_muted) = COMP_COM.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or((true, false), |st| (st.always_on_top, st.mic_muted))
    });
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN_WORKSPACE, &HSTRING::from("Open Workspace"));
        let top_flags = if on_top {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let _ = AppendMenuW(menu, top_flags, MENU_TOGGLE_TOP, &HSTRING::from("Always on Top"));
        let mute_label = if mic_muted { "Unmute Mic" } else { "Mute Mic" };
        let mute_flags = if mic_muted {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let _ = AppendMenuW(menu, mute_flags, MENU_TOGGLE_MUTE, &HSTRING::from(mute_label));
        let _ = AppendMenuW(menu, MF_STRING, MENU_RESET_POS, &HSTRING::from("Reset Orb Position"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_HIDE_COMPANION, &HSTRING::from("Hide Companion"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, &HSTRING::from("Quit Wingsuit"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Classic WS_EX_NOACTIVATE + TrackPopupMenu dismissal fix:
        // SetForegroundWindow before TrackPopupMenu and PostMessage(WM_NULL) after
        // so clicking anywhere outside always dismisses the menu cleanly.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        match cmd.0 as usize {
            MENU_OPEN_WORKSPACE => COMP_CBS.with(|c| {
                if let Some(cb) = c.borrow().on_open_workspace.as_ref() {
                    cb();
                }
            }),
            MENU_TOGGLE_TOP => {
                let next = !on_top;
                COMP_COM.with(|slot| {
                    if let Some(st) = slot.borrow_mut().as_mut() {
                        st.always_on_top = next;
                    }
                });
                let insert_after = if next { HWND_TOPMOST } else { HWND_NOTOPMOST };
                let _ = SetWindowPos(
                    hwnd,
                    Some(insert_after),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                COMP_CBS.with(|c| {
                    if let Some(cb) = c.borrow().on_toggle_top.as_ref() {
                        cb(next);
                    }
                });
            }
            MENU_TOGGLE_MUTE => {
                let next_muted = !mic_muted;
                COMP_COM.with(|slot| {
                    if let Some(st) = slot.borrow_mut().as_mut() {
                        st.mic_muted = next_muted;
                    }
                });
                COMP_CBS.with(|c| {
                    if let Some(cb) = c.borrow().on_toggle_mute.as_ref() {
                        cb(next_muted);
                    }
                });
            }
            MENU_RESET_POS => COMP_CBS.with(|c| {
                if let Some(cb) = c.borrow().on_reset_position.as_ref() {
                    cb();
                }
            }),
            MENU_HIDE_COMPANION => COMP_CBS.with(|c| {
                if let Some(cb) = c.borrow().on_hide_companion.as_ref() {
                    cb();
                }
            }),
            MENU_QUIT => COMP_CBS.with(|c| {
                if let Some(cb) = c.borrow().on_quit.as_ref() {
                    cb();
                }
            }),
            _ => {}
        }
    }
}

unsafe extern "system" fn companion_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DPICHANGED => {
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    (suggested.right - suggested.left).max(152),
                    (suggested.bottom - suggested.top).max(156),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            sync_bounds(hwnd);
            LRESULT(0)
        }
        WM_SIZE => {
            sync_bounds(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            let vk = mouse_virtual_keys(wparam);
            let mut drag_move_to: Option<(i32, i32)> = None;
            let mut cur = POINT::default();
            let have_cur = unsafe { GetCursorPos(&mut cur).is_ok() };
            let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
            let thresh = (DRAG_THRESHOLD_DIP * (dpi / 96.0)).round() as i32;
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if st.lbutton_down && have_cur {
                        let dx = cur.x - st.down_cursor_x;
                        let dy = cur.y - st.down_cursor_y;
                        if !st.dragging && is_drag_threshold_met(dx, dy, thresh) {
                            st.dragging = true;
                            if st.dynamic_transparent && !st.user_click_through {
                                st.dynamic_transparent = false;
                                set_ex_transparent(hwnd, false);
                            }
                        }
                        if st.dragging {
                            drag_move_to = Some((st.down_win_x + dx, st.down_win_y + dy));
                            return;
                        }
                    }
                    if !st.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                        st.tracking_leave = true;
                    }
                    unsafe {
                        let _ = st
                            .comp_controller
                            .SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, vk, 0, pt);
                    }
                }
            });
            if let Some((nx, ny)) = drag_move_to {
                unsafe {
                    let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.tracking_leave = false;
                    unsafe {
                        let _ = st.comp_controller.SendMouseInput(
                            COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
                            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                            0,
                            POINT { x: 0, y: 0 },
                        );
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = mouse_point(lparam);
            let vk = mouse_virtual_keys(wparam);
            let mut cur = POINT::default();
            let mut wr = RECT::default();
            let ok_pos = unsafe { GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut wr).is_ok() };
            let orb_hit = COMP_COM.with(|slot| {
                let b = slot.borrow();
                let Some(st) = b.as_ref() else { return false };
                let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
                let scale = dpi / 96.0;
                let orb_pw = (st.orb_dip_w as f64 * scale).round() as i32;
                let orb_ph = (st.orb_dip_h as f64 * scale).round() as i32;
                is_point_in_companion_hit_zone(pt.x - st.orb_offset_x, pt.y, orb_pw, orb_ph, false)
            });
            unsafe {
                let _ = SetCapture(hwnd);
            }
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if ok_pos && orb_hit {
                        st.lbutton_down = true;
                        st.dragging = false;
                        st.down_cursor_x = cur.x;
                        st.down_cursor_y = cur.y;
                        st.down_win_x = wr.left;
                        st.down_win_y = wr.top;
                    }
                    unsafe {
                        let _ = st.comp_controller.SendMouseInput(
                            COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
                            vk,
                            0,
                            pt,
                        );
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let pt = mouse_point(lparam);
            let vk = mouse_virtual_keys(wparam);
            let (was_orb_down, was_drag) = COMP_COM.with(|slot| {
                let mut b = slot.borrow_mut();
                let Some(st) = b.as_mut() else {
                    return (false, false);
                };
                let down = st.lbutton_down;
                let dragged = st.dragging;
                st.lbutton_down = false;
                st.dragging = false;
                unsafe {
                    let _ = st
                        .comp_controller
                        .SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, vk, 0, pt);
                }
                (down, dragged)
            });
            unsafe {
                let _ = ReleaseCapture();
            }
            if was_drag {
                // Magnetic screen-edge snap + clamp to nearest monitor rcWork and persist orb (x, y).
                let mut wr = RECT::default();
                if unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok() {
                    let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f64;
                    let scale = dpi / 96.0;
                    let margin = (8.0 * scale).round() as i32;
                    let snap_px = (EDGE_SNAP_DIP * scale).round() as i32;
                    let wa = monitor_work_area(hwnd);
                    let w = wr.right - wr.left;
                    let h = wr.bottom - wr.top;
                    let snap_on = COMP_COM.with(|slot| slot.borrow().as_ref().is_some_and(|st| st.edge_snap));
                    let (nx, ny) = if snap_on {
                        snap_rect_to_edges(wr.left, wr.top, w, h, wa, snap_px, margin)
                    } else {
                        clamp_pos_to_rect(wr.left, wr.top, w, h, wa, margin)
                    };
                    if nx != wr.left || ny != wr.top {
                        unsafe {
                            let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                    }
                    let (orb_x, orb_y) = COMP_COM.with(|slot| {
                        let mut b = slot.borrow_mut();
                        if let Some(st) = b.as_mut() {
                            st.orb_x = nx + st.orb_offset_x;
                            st.orb_y = ny;
                            (st.orb_x, st.orb_y)
                        } else {
                            (nx, ny)
                        }
                    });
                    COMP_CBS.with(|c| {
                        if let Some(cb) = c.borrow().on_pos_changed.as_ref() {
                            cb(orb_x, orb_y);
                        }
                    });
                }
            } else if was_orb_down {
                COMP_CBS.with(|c| {
                    if let Some(cb) = c.borrow().on_open_workspace.as_ref() {
                        cb();
                    }
                });
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.lbutton_down = false;
                    st.dragging = false;
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONDOWN => LRESULT(0),
        WM_RBUTTONUP => {
            show_companion_context_menu(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xffff) as i16 as i32 as u32;
            let pt = mouse_point(lparam);
            let vk = mouse_virtual_keys(wparam);
            COMP_COM.with(|slot| {
                if let Some(st) = slot.borrow().as_ref() {
                    unsafe {
                        let _ = st
                            .comp_controller
                            .SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, vk, delta, pt);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == HITTEST_TIMER_ID => {
            update_dynamic_hit_passthrough(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == READY_FALLBACK_TIMER_ID => {
            unsafe {
                let _ = KillTimer(Some(hwnd), READY_FALLBACK_TIMER_ID);
            }
            let reveal_on_top = COMP_COM.with(|slot| {
                let mut b = slot.borrow_mut();
                let st = b.as_mut()?;
                if st.show_pending {
                    st.show_pending = false;
                    st.content_ready = true;
                    st.is_shown = true;
                    unsafe {
                        let _ = st.controller.SetIsVisible(true);
                        let _ = st.dcomp_device.Commit();
                    }
                    Some(st.always_on_top)
                } else {
                    None
                }
            });
            if let Some(on_top) = reveal_on_top {
                eprintln!("[companion] READY_FALLBACK_TIMER fired -> revealing hwnd={hwnd:?}");
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNA);
                    let insert_after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
                    let _ = SetWindowPos(
                        hwnd,
                        Some(insert_after),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    let _ = SetTimer(Some(hwnd), HITTEST_TIMER_ID, HITTEST_INTERVAL_MS, None);
                }
                sync_bounds(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            COMP_CBS.with(|slot| {
                if let Some(cb) = slot.borrow().on_close_request.as_ref() {
                    cb();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orb_anchor_micro_pill_flips_cleanly_without_shifting_orb() {
        let wa = [0, 0, 1920, 1140];
        let orb_w = 208;
        let orb_h = 212;
        let pill_w = 292;

        // Near left side: opens right, orb_x stays pinned at 120
        let right = compute_pill_window_rect(120, 400, orb_w, orb_h, pill_w, wa, 8);
        assert_eq!(right.pill_side, PillSide::Right);
        assert_eq!(right.win_x + right.orb_offset_x, 120);
        assert_eq!(right.win_w, orb_w + pill_w);

        // Near right edge: flips left, orb_x STILL pinned at 1690!
        let left = compute_pill_window_rect(1690, 880, orb_w, orb_h, pill_w, wa, 8);
        assert_eq!(left.pill_side, PillSide::Left);
        assert_eq!(left.win_x + left.orb_offset_x, 1690);
        assert_eq!(left.win_x, 1690 - pill_w);
        assert_eq!(left.win_w, orb_w + pill_w);

        // Closing pill restores exact orb origin & size
        let closed = compute_pill_window_rect(1690, 880, orb_w, orb_h, 0, wa, 8);
        assert_eq!(closed.win_x, 1690);
        assert_eq!(closed.orb_offset_x, 0);
        assert_eq!(closed.win_w, orb_w);
    }

    #[test]
    fn magnetic_edge_snap_snaps_within_threshold_and_respects_work_area() {
        let wa = [0, 0, 1920, 1140];
        assert_eq!(snap_rect_to_edges(18, 200, 208, 212, wa, 28, 8), (8, 200));
        assert_eq!(snap_rect_to_edges(1695, 910, 208, 212, wa, 28, 8), (1704, 920));
        assert_eq!(snap_rect_to_edges(600, 400, 208, 212, wa, 28, 8), (600, 400));
    }

    #[test]
    fn hit_zone_matches_circular_orb_and_passes_through_outer_corners() {
        let (w, h) = (228, 232);
        // Center of orb is interactive
        assert!(is_point_in_companion_hit_zone(114, 111, w, h, false));
        // Transparent outer corners MUST pass through even when controls are hot
        assert!(!is_point_in_companion_hit_zone(4, 4, w, h, false));
        assert!(!is_point_in_companion_hit_zone(220, 4, w, h, true));
        assert!(!is_point_in_companion_hit_zone(4, 226, w, h, true));
        assert!(!is_point_in_companion_hit_zone(224, 226, w, h, false));
        // Bottom toolbar band is interactive only when controls_open is true
        assert!(!is_point_in_companion_hit_zone(114, 214, w, h, false));
        assert!(is_point_in_companion_hit_zone(114, 214, w, h, true));
    }

    #[test]
    fn clamp_pos_keeps_companion_strictly_inside_work_area() {
        let wa = [0, 0, 1280, 760];
        assert_eq!(clamp_pos_to_rect(-120, -40, 228, 232, wa, 8), (8, 8));
        assert_eq!(clamp_pos_to_rect(2000, 1200, 228, 232, wa, 8), (1044, 520));
        assert_eq!(clamp_pos_to_rect(400, 250, 228, 232, wa, 8), (400, 250));
    }

    #[test]
    fn drag_threshold_disambiguates_clean_click_from_drag() {
        assert!(!is_drag_threshold_met(0, 0, 5));
        assert!(!is_drag_threshold_met(4, 3, 5));
        assert!(!is_drag_threshold_met(-4, -4, 5));
        assert!(is_drag_threshold_met(5, 0, 5));
        assert!(is_drag_threshold_met(0, -5, 5));
        assert!(is_drag_threshold_met(-8, 2, 5));
    }
}
