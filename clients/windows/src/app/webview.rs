//! Edge WebView2 host locked to the embedded Wingsuit UI and typed JSON IPC.

use std::path::PathBuf;
use std::ptr;
use std::sync::mpsc;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CoTaskMemPWSTR, CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    WebMessageReceivedEventHandler, WebResourceRequestedEventHandler, pwstr_from_str,
};
use windows::Win32::Foundation::{E_POINTER, HWND, RECT};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

const UI_HTML: &str = include_str!("ui.html");
const UI_COMPANION_HTML: &str = include_str!("ui/companion.html");
const UI_DESIGN_SYSTEM_CSS: &str = include_str!("ui/design-system.css");
const UI_MASCOT_JS: &str = include_str!("ui/mascot.js");
const UI_COMPANION_JS: &str = include_str!("ui/companion.js");
const UI_AUDIO_WORKLET_JS: &str = include_str!("ui/audio-worklet.js");
const EMBEDDED_URL: &str = "https://wingsuit.local/";
const EMBEDDED_COMPANION_URL: &str = "https://wingsuit.local/?mode=companion";
pub(crate) const EMBEDDED_COMPANION_PAGE_URL: &str = "https://wingsuit.local/companion.html";

pub(crate) fn embedded_asset(uri: &str) -> Option<(&'static [u8], &'static str)> {
    let base = uri.split('?').next().unwrap_or(uri);
    match base {
        EMBEDDED_URL => Some((UI_HTML.as_bytes(), "text/html; charset=utf-8")),
        EMBEDDED_COMPANION_PAGE_URL => Some((UI_COMPANION_HTML.as_bytes(), "text/html; charset=utf-8")),
        "https://wingsuit.local/ui/design-system.css" => {
            Some((UI_DESIGN_SYSTEM_CSS.as_bytes(), "text/css; charset=utf-8"))
        }
        "https://wingsuit.local/ui/mascot.js" => {
            Some((UI_MASCOT_JS.as_bytes(), "application/javascript; charset=utf-8"))
        }
        "https://wingsuit.local/ui/companion.js" => {
            Some((UI_COMPANION_JS.as_bytes(), "application/javascript; charset=utf-8"))
        }
        "https://wingsuit.local/ui/audio-worklet.js" => {
            Some((UI_AUDIO_WORKLET_JS.as_bytes(), "application/javascript; charset=utf-8"))
        }
        _ => None,
    }
}

#[derive(Clone)]
pub struct WebViewHost {
    env: ICoreWebView2Environment,
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
}

/// Create the shared `ICoreWebView2Environment` once at app startup so both
/// `CompanionWindow` and the lazy Workspace `WebViewHost` share one runtime environment.
pub(crate) fn create_shared_environment() -> Result<ICoreWebView2Environment, String> {
    let user_data = webview_data_dir()?;
    let _ = std::fs::create_dir_all(&user_data);
    let user_data_w = HSTRING::from(user_data.as_os_str());
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &user_data_w, None, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error_code, env| {
            error_code?;
            tx.send(env.ok_or_else(|| windows::core::Error::from(E_POINTER)))
                .map_err(|_| windows::core::Error::from(E_POINTER))?;
            Ok(())
        }),
    )
    .map_err(|e| format!("WebView2 environment failed (is Edge WebView2 Runtime installed?): {e}"))?;
    rx.recv()
        .map_err(|_| "WebView2 environment channel closed".to_string())?
        .map_err(|e| format!("WebView2 environment error: {e}"))
}

impl WebViewHost {
    pub fn create(parent: HWND, dark_mode: bool, on_message: impl Fn(String) + 'static) -> Result<Self, String> {
        let env = create_shared_environment()?;
        Self::create_with_env(&env, parent, dark_mode, on_message)
    }

    pub fn create_with_env(
        env: &ICoreWebView2Environment,
        parent: HWND,
        dark_mode: bool,
        on_message: impl Fn(String) + 'static,
    ) -> Result<Self, String> {
        let env = env.clone();

        let env_for_ctrl = env.clone();
        let controller = {
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| unsafe {
                    env_for_ctrl
                        .CreateCoreWebView2Controller(parent, &handler)
                        .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |error_code, ctrl| {
                    error_code?;
                    tx.send(ctrl.ok_or_else(|| windows::core::Error::from(E_POINTER)))
                        .map_err(|_| windows::core::Error::from(E_POINTER))?;
                    Ok(())
                }),
            )
            .map_err(|e| format!("WebView2 controller failed: {e}"))?;
            rx.recv()
                .map_err(|_| "WebView2 controller channel closed".to_string())?
                .map_err(|e| format!("WebView2 controller error: {e}"))?
        };

        // SAFETY: valid controller created on this STA thread for `parent`.
        unsafe {
            let mut rect = RECT::default();
            let _ = GetClientRect(parent, &mut rect);
            let _ = controller.SetBounds(rect);
            let _ = controller.SetIsVisible(true);

            // Enable transparent WebView2 surface so Windows 11 DWM Acrylic/Mica
            // shows cleanly behind Wingsuit's smoked-glass UI panels.
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 });
            }

            let webview = controller.CoreWebView2().map_err(|e| format!("CoreWebView2: {e}"))?;
            if let Ok(settings) = webview.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                    let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                }
            }
            if let Ok(wv13) = webview.cast::<ICoreWebView2_13>()
                && let Ok(profile) = wv13.Profile()
                && let Ok(p2) = profile.cast::<ICoreWebView2Profile2>()
            {
                let scheme = if dark_mode {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
                } else {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
                };
                let _ = p2.SetPreferredColorScheme(scheme);
            }

            // Serve embedded UI on a secure local HTTPS virtual origin so Web Audio
            // and navigator.mediaDevices.getUserMedia work without opening a port or writing files.
            let _ = webview.AddWebResourceRequestedFilter(
                &HSTRING::from("https://wingsuit.local/*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            );
            let mut res_token = 0i64;
            let env_for_res = env.clone();
            let _ = webview.add_WebResourceRequested(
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
                        if let Some((bytes, mime)) = embedded_asset(&target) {
                            if let Some(stream) = html_mem_stream(bytes)
                                && let Ok(resp) = env_for_res.CreateWebResourceResponse(
                                    &stream,
                                    200,
                                    &HSTRING::from("OK"),
                                    &HSTRING::from(format!("Content-Type: {mime}\r\nCache-Control: no-store")),
                                )
                            {
                                let _ = args.SetResponse(&resp);
                            }
                        } else if let Ok(resp) = env_for_res.CreateWebResourceResponse(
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

            // Block any external navigation or popup windows outside the embedded document.
            let mut nav_token = 0i64;
            let _ = webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let mut uri = PWSTR(ptr::null_mut());
                        if args.Uri(&mut uri).is_ok() {
                            let s = CoTaskMemPWSTR::from(uri).to_string();
                            if !is_embedded_origin_uri(&s) {
                                let _ = args.SetCancel(true);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut nav_token,
            );

            let mut win_token = 0i64;
            let _ = webview.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let _ = args.SetHandled(true);
                    }
                    Ok(())
                })),
                &mut win_token,
            );

            // Allow microphone access strictly for the embedded Wingsuit UI origin;
            // deny camera, location, clipboard, notifications, or external URLs.
            let mut perm_token = 0i64;
            let _ = webview.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
                        let mut uri = PWSTR(ptr::null_mut());
                        let _ = args.PermissionKind(&mut kind);
                        let origin_ok = if args.Uri(&mut uri).is_ok() {
                            let s = CoTaskMemPWSTR::from(uri).to_string();
                            is_embedded_origin_uri(&s)
                        } else {
                            false
                        };
                        let state = if is_microphone_permission_allowed(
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
            webview
                .add_WebMessageReceived(
                    &WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
                        if let Some(args) = args {
                            let mut msg = PWSTR(ptr::null_mut());
                            if args.WebMessageAsJson(&mut msg).is_ok() {
                                let text = CoTaskMemPWSTR::from(msg).to_string();
                                on_message(text);
                            }
                        }
                        Ok(())
                    })),
                    &mut msg_token,
                )
                .map_err(|e| format!("WebMessageReceived: {e}"))?;

            webview
                .Navigate(&HSTRING::from(EMBEDDED_URL))
                .map_err(|e| format!("Navigate: {e}"))?;

            Ok(Self {
                env,
                controller,
                webview,
            })
        }
    }

    pub fn env(&self) -> ICoreWebView2Environment {
        self.env.clone()
    }

    pub fn resize_bounds(&self, left: i32, top: i32, right: i32, bottom: i32) {
        // SAFETY: updating controller bounds inside the parent client rect and notifying
        // WebView2 so its DComp swapchain never retains a stale Pill/Workspace frame.
        unsafe {
            let _ = self.controller.SetBounds(RECT {
                left: left.max(0),
                top: top.max(0),
                right: right.max(left + 1),
                bottom: bottom.max(top + 1),
            });
            let _ = self.controller.NotifyParentWindowPositionChanged();
        }
    }

    pub fn set_opaque_background(&self, opaque: bool, dark_mode: bool) {
        // Workspace uses an opaque swapchain background so DWM never shows a stale
        // inner border rect when maximizing/resizing; Pill/Voice/Drawer keep A=0 for glass.
        unsafe {
            if let Ok(c2) = self.controller.cast::<ICoreWebView2Controller2>() {
                let bg = if opaque {
                    if dark_mode {
                        COREWEBVIEW2_COLOR {
                            A: 255,
                            R: 5,
                            G: 11,
                            B: 31,
                        }
                    } else {
                        COREWEBVIEW2_COLOR {
                            A: 255,
                            R: 238,
                            G: 244,
                            B: 255,
                        }
                    }
                } else {
                    COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 }
                };
                let _ = c2.SetDefaultBackgroundColor(bg);
            }
        }
    }

    pub fn set_dark_mode(&self, dark_mode: bool) {
        // SAFETY: update WebView2 profile color scheme live when Appearance theme changes.
        unsafe {
            if let Ok(wv13) = self.webview.cast::<ICoreWebView2_13>()
                && let Ok(profile) = wv13.Profile()
                && let Ok(p2) = profile.cast::<ICoreWebView2Profile2>()
            {
                let scheme = if dark_mode {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
                } else {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
                };
                let _ = p2.SetPreferredColorScheme(scheme);
            }
        }
    }

    pub fn post_json(&self, value: &Value) {
        if let Ok(json) = serde_json::to_string(value) {
            let msg = pwstr_from_str(&json);
            // SAFETY: PostWebMessageAsJson copies `msg` synchronously on the UI STA thread.
            unsafe {
                let _ = self.webview.PostWebMessageAsJson(PCWSTR(msg.as_ptr()));
                windows::Win32::System::Com::CoTaskMemFree(Some(msg.as_ptr() as *const _));
            }
        }
    }
}

pub(crate) unsafe fn html_mem_stream(bytes: &[u8]) -> Option<windows::Win32::System::Com::IStream> {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            return None;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(hmem);
        CreateStreamOnHGlobal(hmem, true).ok()
    }
}

pub(crate) fn is_embedded_origin_uri(uri: &str) -> bool {
    uri == EMBEDDED_URL || uri == EMBEDDED_COMPANION_URL || uri == EMBEDDED_COMPANION_PAGE_URL
}

pub(crate) fn is_microphone_permission_allowed(is_microphone: bool, origin_ok: bool) -> bool {
    is_microphone && origin_ok
}

fn webview_data_dir() -> Result<PathBuf, String> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(local).join("Wingsuit").join("WebView2"));
    }
    Ok(std::env::temp_dir().join("Wingsuit").join("WebView2"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_permission_is_scoped_strictly_to_embedded_origins() {
        assert!(is_microphone_permission_allowed(
            true,
            is_embedded_origin_uri("https://wingsuit.local/")
        ));
        assert!(!is_microphone_permission_allowed(
            false,
            is_embedded_origin_uri("https://wingsuit.local/")
        ));
        assert!(!is_microphone_permission_allowed(
            true,
            is_embedded_origin_uri("https://wingsuit.local/other")
        ));
        assert!(!is_microphone_permission_allowed(
            true,
            is_embedded_origin_uri("https://example.com")
        ));
        assert!(!is_microphone_permission_allowed(
            true,
            is_embedded_origin_uri("http://localhost:20128")
        ));
        assert!(!is_microphone_permission_allowed(
            true,
            is_embedded_origin_uri("about:blank")
        ));
    }

    #[test]
    fn embedded_asset_allowlist_serves_only_known_local_ui_files() {
        assert!(embedded_asset("https://wingsuit.local/").is_some());
        assert!(embedded_asset("https://wingsuit.local/companion.html").is_some());
        assert!(embedded_asset("https://wingsuit.local/ui/design-system.css").is_some());
        assert!(embedded_asset("https://wingsuit.local/ui/mascot.js").is_some());
        assert!(embedded_asset("https://wingsuit.local/ui/companion.js").is_some());
        assert!(embedded_asset("https://wingsuit.local/ui/audio-worklet.js").is_some());
        assert!(embedded_asset("https://wingsuit.local/ui/../secret").is_none());
        assert!(embedded_asset("https://wingsuit.local/other.js").is_none());
        assert!(embedded_asset("https://example.com/ui/mascot.js").is_none());
    }
}
