//! Native Win32 transparent, borderless, topmost, click-through overlay
//! window(s) — one per physical monitor — excluded from agent capture via
//! `WDA_EXCLUDEFROMCAPTURE` and rendered with `UpdateLayeredWindow` (`ULW_ALPHA`).
//!
//! Zero idle CPU/GPU usage: the repaint timer only runs while ripples or
//! timed fades are active and stops automatically once the scene is static.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW,
    EnumDisplayMonitors, FF_SWISS, FW_SEMIBOLD, FillRect, GetDC, GetMonitorInfoW, HBITMAP, HDC, HFONT, HMONITOR,
    MONITORINFO, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GetMessageW, GetWindowLongPtrW,
    HTTRANSPARENT, IsWindow, KillTimer, MONITORINFOF_PRIMARY, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_DESTROY, WM_NCHITTEST, WM_TIMER, WM_USER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, HSTRING, PCWSTR};
use wingsuit_client_core::plan::Mapping;

use crate::overlay::{
    COLOR_CANOPY, ConfirmAnchor, CursorCompanion, DrawCommand, OverlayCanvas, OverlayMonitor, OverlayRect,
    OverlayScene, TextBlitter, parse_draw_line,
};

const WM_OVERLAY_WAKE: u32 = WM_USER + 41;
const WM_OVERLAY_QUIT: u32 = WM_USER + 42;
const TIMER_ANIM_ID: usize = 1;
const ANIM_INTERVAL_MS: u32 = 16;
const PRUNE_TIMER_ID: usize = 2;
const PRUNE_INTERVAL_MS: u32 = 250;
const OVERLAY_CLASS: &str = "WingsuitVisualOverlay";

/// Current monotonic-ish wall timestamp in ms for TTL and animation timing.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Enumerate physical monitors matching `win::capture` ordering (1-indexed IDs).
pub fn enumerate_monitors() -> Vec<OverlayMonitor> {
    let mut raw: Vec<(HMONITOR, RECT, bool)> = Vec::new();
    unsafe extern "system" fn cb(hm: HMONITOR, _hdc: HDC, _rc: *mut RECT, data: LPARAM) -> BOOL {
        let out = unsafe { &mut *(data.0 as *mut Vec<(HMONITOR, RECT, bool)>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hm, &mut info) }.as_bool() {
            let primary = (info.dwFlags & MONITORINFOF_PRIMARY) != 0;
            out.push((hm, info.rcMonitor, primary));
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut raw as *mut _ as isize));
    }
    // Primary monitor first (id = 1), matching `win::capture::displays()`.
    raw.sort_by_key(|(_, _, p)| !*p);
    raw.into_iter()
        .enumerate()
        .map(|(idx, (hm, rc, is_primary))| {
            let mut dx = 96u32;
            let mut dy = 96u32;
            unsafe {
                let _ = GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            }
            let dpi = dx.max(72);
            OverlayMonitor {
                id: (idx + 1) as u32,
                left: rc.left,
                top: rc.top,
                width: (rc.right - rc.left).max(1),
                height: (rc.bottom - rc.top).max(1),
                dpi,
                scale: f64::from(dpi) / 96.0,
                is_primary,
            }
        })
        .collect()
}

/// GDI-backed grayscale anti-aliased text blitter producing crisp zero-halo Segoe UI glyphs.
pub struct GdiTextBlitter {
    hdc: HDC,
    hbmp: HBITMAP,
    bits: *mut u8,
    buf_w: i32,
    buf_h: i32,
}

impl GdiTextBlitter {
    pub fn new() -> Option<Self> {
        unsafe {
            let screen = GetDC(None);
            let hdc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            if hdc.0.is_null() {
                return None;
            }
            let (buf_w, buf_h) = (640i32, 80i32);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: buf_w,
                    biHeight: -buf_h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(hdc);
                return None;
            };
            if hbmp.0.is_null() || bits.is_null() {
                let _ = DeleteDC(hdc);
                return None;
            }
            SelectObject(hdc, hbmp.into());
            let _ = SetBkColor(hdc, COLORREF(0x000000));
            let _ = SetTextColor(hdc, COLORREF(0xFFFFFF));
            Some(Self {
                hdc,
                hbmp,
                bits: bits as *mut u8,
                buf_w,
                buf_h,
            })
        }
    }

    fn make_font(&self, font_px: f64) -> HFONT {
        let h = -(font_px.round().clamp(10.0, 48.0) as i32);
        let face = HSTRING::from("Segoe UI");
        unsafe {
            CreateFontW(
                h,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                &face,
            )
        }
    }
}

impl Drop for GdiTextBlitter {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.hbmp.into());
            let _ = DeleteDC(self.hdc);
        }
    }
}

impl TextBlitter for GdiTextBlitter {
    fn measure(&mut self, text: &str, font_px: f64) -> (i32, i32) {
        unsafe {
            let font = self.make_font(font_px);
            let prev = SelectObject(self.hdc, font.into());
            let mut rc = RECT::default();
            let mut utf16: Vec<u16> = text.encode_utf16().collect();
            let _ = DrawTextW(
                self.hdc,
                &mut utf16,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX | DT_LEFT,
            );
            SelectObject(self.hdc, prev);
            let _ = DeleteObject(font.into());
            (
                (rc.right - rc.left).clamp(1, self.buf_w - 4),
                (rc.bottom - rc.top).clamp(1, self.buf_h - 4),
            )
        }
    }

    fn draw(
        &mut self,
        pixels: &mut [u8],
        buf_w: i32,
        buf_h: i32,
        x: i32,
        y: i32,
        text: &str,
        font_px: f64,
        color: [u8; 4],
    ) {
        let (tw, th) = self.measure(text, font_px);
        let draw_w = tw.min(self.buf_w - 2);
        let draw_h = th.min(self.buf_h - 2);
        unsafe {
            let black = CreateSolidBrush(COLORREF(0x000000));
            let clear_rc = RECT {
                left: 0,
                top: 0,
                right: self.buf_w,
                bottom: self.buf_h,
            };
            let _ = FillRect(self.hdc, &clear_rc, black);
            let _ = DeleteObject(black.into());

            let font = self.make_font(font_px);
            let prev = SelectObject(self.hdc, font.into());
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: draw_w + 2,
                bottom: draw_h + 2,
            };
            let mut utf16: Vec<u16> = text.encode_utf16().collect();
            let _ = DrawTextW(self.hdc, &mut utf16, &mut rc, DT_SINGLELINE | DT_NOPREFIX | DT_LEFT);
            SelectObject(self.hdc, prev);
            let _ = DeleteObject(font.into());

            let sr_base = f64::from(color[0]);
            let sg_base = f64::from(color[1]);
            let sb_base = f64::from(color[2]);
            let ca = f64::from(color[3]) / 255.0;
            for gy in 0..draw_h {
                let dy = y + gy;
                if dy < 0 || dy >= buf_h {
                    continue;
                }
                for gx in 0..draw_w {
                    let dx = x + gx;
                    if dx < 0 || dx >= buf_w {
                        continue;
                    }
                    let sidx = ((gy as usize) * (self.buf_w as usize) + (gx as usize)) * 4;
                    let b = *self.bits.add(sidx);
                    let g = *self.bits.add(sidx + 1);
                    let r = *self.bits.add(sidx + 2);
                    let cov = f64::from(r.max(g).max(b)) / 255.0;
                    let sa = cov * ca;
                    if sa <= 0.008 {
                        continue;
                    }
                    let didx = ((dy as usize) * (buf_w as usize) + (dx as usize)) * 4;
                    let inv = 1.0 - sa;
                    pixels[didx] = (sb_base * sa + f64::from(pixels[didx]) * inv).clamp(0.0, 255.0) as u8;
                    pixels[didx + 1] = (sg_base * sa + f64::from(pixels[didx + 1]) * inv).clamp(0.0, 255.0) as u8;
                    pixels[didx + 2] = (sr_base * sa + f64::from(pixels[didx + 2]) * inv).clamp(0.0, 255.0) as u8;
                    pixels[didx + 3] = ((sa * 255.0) + f64::from(pixels[didx + 3]) * inv).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

struct MonitorSurface {
    monitor: OverlayMonitor,
    hwnd: HWND,
    mem_dc: HDC,
    hbmp: HBITMAP,
    bits: *mut u8,
    canvas: OverlayCanvas,
}

impl MonitorSurface {
    fn create(hinst: HINSTANCE, monitor: OverlayMonitor, interactive: bool) -> Result<Self, String> {
        let mut ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if !interactive {
            ex_style |= WS_EX_TRANSPARENT;
        }
        let class_name = HSTRING::from(OVERLAY_CLASS);
        let title = HSTRING::from("Wingsuit Overlay");
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                &class_name,
                &title,
                WS_POPUP,
                monitor.left,
                monitor.top,
                monitor.width,
                monitor.height,
                None,
                None,
                Some(hinst),
                None,
            )
        }
        .map_err(|e| format!("overlay CreateWindowExW: {e}"))?;

        // Exclude Wingsuit's own marks from screen captures (Win10 2004+); fail-safe if unsupported.
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }

        let (mem_dc, hbmp, bits) = unsafe {
            let screen = GetDC(None);
            let mem_dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            if mem_dc.0.is_null() {
                let _ = DestroyWindow(hwnd);
                return Err("overlay CreateCompatibleDC failed".into());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: monitor.width,
                    biHeight: -monitor.height, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut raw_bits: *mut c_void = ptr::null_mut();
            let hbmp = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) {
                Ok(h) if !h.0.is_null() && !raw_bits.is_null() => h,
                _ => {
                    let _ = DeleteDC(mem_dc);
                    let _ = DestroyWindow(hwnd);
                    return Err("overlay CreateDIBSection failed".into());
                }
            };
            SelectObject(mem_dc, hbmp.into());
            (mem_dc, hbmp, raw_bits as *mut u8)
        };

        let canvas = OverlayCanvas::new(monitor.width, monitor.height, monitor.left, monitor.top, monitor.scale);
        Ok(Self {
            monitor,
            hwnd,
            mem_dc,
            hbmp,
            bits,
            canvas,
        })
    }

    fn set_interactive(&self, interactive: bool) {
        unsafe {
            let cur = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let next = if interactive {
                cur & !(WS_EX_TRANSPARENT.0 as isize)
            } else {
                cur | (WS_EX_TRANSPARENT.0 as isize)
            };
            if next != cur {
                let _ = SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    self.hwnd,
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

    fn paint(&mut self, scene: &OverlayScene, now_ms: u64, blitter: Option<&mut GdiTextBlitter>) {
        if !scene.enabled || scene.is_empty() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }
        let tb: Option<&mut dyn TextBlitter> = blitter.map(|b| b as &mut dyn TextBlitter);
        self.canvas.render(scene, now_ms, tb);
        unsafe {
            let len = self.canvas.pixels.len();
            ptr::copy_nonoverlapping(self.canvas.pixels.as_ptr(), self.bits, len);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let dst = POINT {
                x: self.monitor.left,
                y: self.monitor.top,
            };
            let sz = SIZE {
                cx: self.monitor.width,
                cy: self.monitor.height,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst),
                Some(&sz),
                Some(self.mem_dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for MonitorSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.hbmp.into());
            let _ = DeleteDC(self.mem_dc);
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

enum OverlayMsg {
    Repaint,
    RefreshMonitors,
    SetInteractive(bool),
}

struct ThreadState {
    surfaces: Vec<MonitorSurface>,
    blitter: Option<GdiTextBlitter>,
    scene: Arc<Mutex<OverlayScene>>,
    queue: Arc<Mutex<VecDeque<OverlayMsg>>>,
    anim_timer_on: bool,
    prune_timer_on: bool,
    interactive: bool,
}

thread_local! {
    static OVERLAY_TLS: RefCell<Option<ThreadState>> = const { RefCell::new(None) };
    static INTERACTIVE_FLAG: AtomicBool = const { AtomicBool::new(false) };
}

fn ensure_class(hinst: HINSTANCE) {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let name = HSTRING::from(OVERLAY_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wndproc),
            hInstance: hinst,
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
    });
}

fn update_timers(st: &mut ThreadState, needs_anim: bool, needs_prune: bool) {
    let Some(first_hwnd) = st.surfaces.first().map(|s| s.hwnd) else {
        return;
    };
    unsafe {
        if needs_anim && !st.anim_timer_on {
            let _ = SetTimer(Some(first_hwnd), TIMER_ANIM_ID, ANIM_INTERVAL_MS, None);
            st.anim_timer_on = true;
        } else if !needs_anim && st.anim_timer_on {
            let _ = KillTimer(Some(first_hwnd), TIMER_ANIM_ID);
            st.anim_timer_on = false;
        }
        if needs_prune && !st.prune_timer_on {
            let _ = SetTimer(Some(first_hwnd), PRUNE_TIMER_ID, PRUNE_INTERVAL_MS, None);
            st.prune_timer_on = true;
        } else if !needs_prune && st.prune_timer_on {
            let _ = KillTimer(Some(first_hwnd), PRUNE_TIMER_ID);
            st.prune_timer_on = false;
        }
    }
}

fn repaint_all(st: &mut ThreadState) {
    let t = now_ms();
    let (needs_anim, needs_prune) = {
        let mut scene = st.scene.lock().unwrap_or_else(|e| e.into_inner());
        scene.prune(t);
        let anim = scene.enabled && scene.has_animation();
        let prune = scene.enabled && scene.items.iter().any(|it| it.expires_ms.is_some());
        for s in &mut st.surfaces {
            s.paint(&scene, t, st.blitter.as_mut());
        }
        (anim, prune)
    };
    update_timers(st, needs_anim, needs_prune);
}

unsafe extern "system" fn overlay_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            if INTERACTIVE_FLAG.with(|f| f.load(Ordering::SeqCst)) {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }
        WM_OVERLAY_WAKE => {
            OVERLAY_TLS.with(|slot| {
                let mut borrow = slot.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let msgs: Vec<OverlayMsg> = st.queue.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
                for m in msgs {
                    match m {
                        OverlayMsg::SetInteractive(on) => {
                            st.interactive = on;
                            INTERACTIVE_FLAG.with(|f| f.store(on, Ordering::SeqCst));
                            for s in &st.surfaces {
                                s.set_interactive(on);
                            }
                        }
                        OverlayMsg::RefreshMonitors => {
                            let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
                            st.surfaces.clear();
                            for mon in enumerate_monitors() {
                                if let Ok(s) = MonitorSurface::create(hinst, mon, st.interactive) {
                                    st.surfaces.push(s);
                                }
                            }
                            st.anim_timer_on = false;
                            st.prune_timer_on = false;
                        }
                        OverlayMsg::Repaint => {}
                    }
                }
                repaint_all(st);
            });
            LRESULT(0)
        }
        WM_TIMER => {
            OVERLAY_TLS.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    repaint_all(st);
                }
            });
            LRESULT(0)
        }
        WM_OVERLAY_QUIT => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Thread-safe handle owning the Win32 visual overlay thread.
/// If creation fails on any system, `available` is `false` and every call is a safe no-op.
#[derive(Clone)]
pub struct OverlayHandle {
    available: bool,
    hwnd_raw: isize,
    scene: Arc<Mutex<OverlayScene>>,
    queue: Arc<Mutex<VecDeque<OverlayMsg>>>,
}

impl OverlayHandle {
    /// Start the dedicated transparent click-through overlay thread.
    pub fn start(enabled: bool) -> Self {
        let scene = Arc::new(Mutex::new(OverlayScene::new(enabled)));
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (tx, rx) = mpsc::channel::<Result<isize, String>>();
        let scene_w = Arc::clone(&scene);
        let queue_w = Arc::clone(&queue);

        let spawned = std::thread::Builder::new()
            .name("wingsuit-overlay".into())
            .spawn(move || {
                unsafe {
                    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                }
                let hinst: HINSTANCE = match unsafe { GetModuleHandleW(None) } {
                    Ok(h) => h.into(),
                    Err(e) => {
                        let _ = tx.send(Err(format!("GetModuleHandleW: {e}")));
                        return;
                    }
                };
                ensure_class(hinst);
                let monitors = enumerate_monitors();
                if monitors.is_empty() {
                    let _ = tx.send(Err("No monitors found for overlay".into()));
                    return;
                }
                let mut surfaces = Vec::new();
                for mon in monitors {
                    match MonitorSurface::create(hinst, mon, false) {
                        Ok(s) => surfaces.push(s),
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    }
                }
                let first_raw = surfaces[0].hwnd.0 as isize;
                OVERLAY_TLS.with(|slot| {
                    *slot.borrow_mut() = Some(ThreadState {
                        surfaces,
                        blitter: GdiTextBlitter::new(),
                        scene: scene_w,
                        queue: queue_w,
                        anim_timer_on: false,
                        prune_timer_on: false,
                        interactive: false,
                    });
                });
                let _ = tx.send(Ok(first_raw));

                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                OVERLAY_TLS.with(|slot| {
                    let _ = slot.borrow_mut().take();
                });
            });

        match spawned {
            Ok(_) => match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(Ok(hwnd_raw)) => Self {
                    available: true,
                    hwnd_raw,
                    scene,
                    queue,
                },
                _ => Self::disabled(),
            },
            Err(_) => Self::disabled(),
        }
    }

    pub fn disabled() -> Self {
        Self {
            available: false,
            hwnd_raw: 0,
            scene: Arc::new(Mutex::new(OverlayScene::new(false))),
            queue: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    pub fn is_available(&self) -> bool {
        self.available
    }

    pub fn is_interactive(&self) -> bool {
        self.scene.lock().unwrap_or_else(|e| e.into_inner()).interactive
    }

    pub fn item_count(&self) -> usize {
        self.scene.lock().unwrap_or_else(|e| e.into_inner()).items.len()
    }

    fn wake(&self, msg: OverlayMsg) {
        if !self.available {
            return;
        }
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).push_back(msg);
        unsafe {
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = PostMessageW(Some(hwnd), WM_OVERLAY_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        {
            let mut sc = self.scene.lock().unwrap_or_else(|e| e.into_inner());
            sc.enabled = enabled;
            if !enabled {
                sc.items.clear();
                sc.cursor = None;
                sc.confirm_anchor = None;
            }
        }
        self.wake(OverlayMsg::Repaint);
    }

    pub fn set_interactive(&self, interactive: bool) {
        self.scene.lock().unwrap_or_else(|e| e.into_inner()).interactive = interactive;
        self.wake(OverlayMsg::SetInteractive(interactive));
    }

    pub fn refresh_monitors(&self) {
        self.wake(OverlayMsg::RefreshMonitors);
    }

    pub fn apply_draw_line(
        &self,
        cmd_id: &str,
        raw: &str,
        mapping: Option<&Mapping>,
        element_rect: Option<[f64; 4]>,
        clip_rect: Option<OverlayRect>,
    ) -> Result<(), String> {
        let next_id = {
            let mut sc = self.scene.lock().unwrap_or_else(|e| e.into_inner());
            sc.next_id += 1;
            sc.next_id
        };
        let cmd = parse_draw_line(cmd_id, raw, mapping, element_rect, clip_rect, now_ms(), next_id)?;
        {
            let mut sc = self.scene.lock().unwrap_or_else(|e| e.into_inner());
            sc.apply(cmd)?;
        }
        self.wake(OverlayMsg::Repaint);
        Ok(())
    }

    pub fn apply_command(&self, cmd: DrawCommand) -> Result<(), String> {
        {
            let mut sc = self.scene.lock().unwrap_or_else(|e| e.into_inner());
            sc.apply(cmd)?;
        }
        self.wake(OverlayMsg::Repaint);
        Ok(())
    }

    pub fn set_cursor(&self, cursor: Option<CursorCompanion>) {
        self.scene.lock().unwrap_or_else(|e| e.into_inner()).cursor = cursor;
        self.wake(OverlayMsg::Repaint);
    }

    pub fn set_confirm_anchor(&self, anchor: Option<ConfirmAnchor>) {
        self.scene.lock().unwrap_or_else(|e| e.into_inner()).confirm_anchor = anchor;
        self.wake(OverlayMsg::Repaint);
    }

    pub fn trigger_ripple(&self, x: f64, y: f64, clip_rect: Option<OverlayRect>) {
        {
            let mut sc = self.scene.lock().unwrap_or_else(|e| e.into_inner());
            sc.add_ripple(x, y, COLOR_CANOPY, now_ms(), clip_rect);
        }
        self.wake(OverlayMsg::Repaint);
    }

    pub fn clear_all(&self) {
        {
            let mut sc = self.scene.lock().unwrap_or_else(|e| e.into_inner());
            sc.items.clear();
            sc.cursor = None;
            sc.confirm_anchor = None;
        }
        self.wake(OverlayMsg::Repaint);
    }

    pub fn shutdown(&self) {
        if !self.available {
            return;
        }
        unsafe {
            let hwnd = HWND(self.hwnd_raw as *mut c_void);
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = PostMessageW(Some(hwnd), WM_OVERLAY_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{COLOR_CANOPY, OverlayItem, OverlayShape};

    #[test]
    fn overlay_creates_toggles_interactivity_and_shuts_down_cleanly() {
        let ov = OverlayHandle::start(true);
        assert!(ov.is_available(), "overlay should initialize on Windows desktop");
        assert!(!ov.is_interactive(), "overlay must be click-through by default");

        // Toggle temporary interactive mode on and back off.
        ov.set_interactive(true);
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(ov.is_interactive());
        ov.set_interactive(false);
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(!ov.is_interactive());

        // Check WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE.
        let hwnd = HWND(ov.hwnd_raw as *mut c_void);
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(ex & WS_EX_LAYERED.0, 0);
        assert_ne!(ex & WS_EX_TRANSPARENT.0, 0);
        assert_ne!(ex & WS_EX_TOPMOST.0, 0);
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
        assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);

        // Apply draw items and clear.
        let mons = enumerate_monitors();
        assert!(!mons.is_empty());
        let m = &mons[0];
        let map = Mapping {
            region: [
                f64::from(m.left),
                f64::from(m.top),
                f64::from(m.width),
                f64::from(m.height),
            ],
            frame: [m.width as u32, m.height as u32],
        };
        ov.apply_draw_line("1", r#"step 1 120 120 "Start here" keep"#, Some(&map), None, None)
            .unwrap();
        ov.apply_draw_line(
            "2",
            r#"highlight 100 180 240 60 "Target box" keep"#,
            Some(&map),
            None,
            None,
        )
        .unwrap();
        ov.set_confirm_anchor(Some(ConfirmAnchor {
            confirm_id: "c1".into(),
            x: f64::from(m.left + 200),
            y: f64::from(m.top + 300),
            summary: "click Save".into(),
            clip_rect: None,
        }));
        ov.trigger_ripple(f64::from(m.left + 200), f64::from(m.top + 200), None);
        assert!(ov.item_count() >= 2);
        std::thread::sleep(std::time::Duration::from_millis(80));

        ov.clear_all();
        assert_eq!(ov.item_count(), 0);
        ov.refresh_monitors();
        std::thread::sleep(std::time::Duration::from_millis(40));
        ov.shutdown();
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(
            !unsafe { IsWindow(Some(hwnd)).as_bool() },
            "overlay window must be destroyed on shutdown"
        );
    }

    #[test]
    fn gdi_text_blitter_renders_legible_pixels_onto_overlay_canvas() {
        let mut blitter = GdiTextBlitter::new().expect("create GDI text blitter");
        let (w, h) = blitter.measure("Step 1 · Click Save", 14.0);
        assert!(w > 20 && h > 8, "unexpected measure {w}x{h}");
        let mut canvas = OverlayCanvas::new(320, 120, 0, 0, 1.0);
        let mut scene = OverlayScene::new(true);
        scene.items.push_back(OverlayItem {
            id: "s1".into(),
            cmd_id: "1".into(),
            shape: OverlayShape::StepBadge {
                step: 1,
                x: 40.0,
                y: 40.0,
                label: Some("Click Save".into()),
            },
            color: COLOR_CANOPY,
            stroke_width: 3.0,
            keep: true,
            created_ms: 0,
            expires_ms: None,
            clip_rect: None,
        });
        scene.confirm_anchor = Some(ConfirmAnchor {
            confirm_id: "c1".into(),
            x: 60.0,
            y: 90.0,
            summary: "delete draft".into(),
            clip_rect: None,
        });
        canvas.render(&scene, 0, Some(&mut blitter));
        let amber_px = canvas
            .pixels
            .chunks_exact(4)
            .filter(|p| p[3] > 180 && p[2] > 200 && p[1] > 150 && p[0] < 80)
            .count();
        assert!(
            amber_px > 50,
            "expected visible amber confirm ring pixels, got {amber_px}"
        );
    }

    #[test]
    fn disabled_overlay_fails_safely() {
        let ov = OverlayHandle::disabled();
        assert!(!ov.is_available());
        ov.set_enabled(true);
        ov.clear_all();
        ov.shutdown();
    }
}
