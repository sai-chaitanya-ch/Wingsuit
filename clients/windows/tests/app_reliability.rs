//! Windows OS integration tests for single-instance mutex/activation and
//! global hotkey conflict detection + fallback registration.
#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    TranslateMessage, UnregisterClassW, WM_APP, WNDCLASSW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR};

use wingsuit_windows::app::hotkey::{MOD_NOREPEAT_FLAG, parse_hotkey, register_hwnd_hotkey, unregister_hwnd_hotkey};
use wingsuit_windows::app::instance::{AcquireResult, acquire_or_activate, instance_names};

const TEST_ACTIVATE_MSG: u32 = WM_APP + 3;
static ACTIVATED_SEEN: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn test_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == TEST_ACTIVATE_MSG {
        ACTIVATED_SEEN.store(true, Ordering::SeqCst);
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct TestWindow {
    hwnd: HWND,
    class_name: HSTRING,
    hinst: windows::Win32::Foundation::HINSTANCE,
}

impl TestWindow {
    fn create(class: &str) -> Self {
        unsafe {
            let hinst: windows::Win32::Foundation::HINSTANCE = GetModuleHandleW(None).expect("GetModuleHandleW").into();
            let class_name = HSTRING::from(class);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                Default::default(),
                &class_name,
                &HSTRING::from("WingsuitTestWindow"),
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW");
            Self {
                hwnd,
                class_name,
                hinst,
            }
        }
    }

    fn pump(&self) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(&self.class_name, Some(self.hinst));
        }
    }
}

#[test]
fn single_instance_mutex_blocks_duplicate_and_activates_existing_window() {
    ACTIVATED_SEEN.store(false, Ordering::SeqCst);
    let tag = format!("inst-test-{}", std::process::id());
    let names = instance_names(Some(&tag));

    let primary = acquire_or_activate(&names, TEST_ACTIVATE_MSG).expect("primary acquire");
    let guard = match primary {
        AcquireResult::Primary(g) => g,
        AcquireResult::AlreadyRunning { .. } => panic!("expected primary ownership"),
    };

    let win = TestWindow::create(&names.window_class);

    // Simulate a second process launching with the same instance name on a worker thread
    // while our primary UI thread pumps messages.
    let names_second = names.clone();
    let handle = std::thread::spawn(move || {
        acquire_or_activate(&names_second, TEST_ACTIVATE_MSG).map(|res| match res {
            AcquireResult::Primary(_) => (true, false),
            AcquireResult::AlreadyRunning { activated } => (false, activated),
        })
    });

    let deadline = Instant::now() + Duration::from_secs(3);
    while !ACTIVATED_SEEN.load(Ordering::SeqCst) && Instant::now() < deadline {
        win.pump();
        std::thread::sleep(Duration::from_millis(15));
    }
    let (is_primary, activated) = handle.join().expect("second thread").expect("second acquire");
    assert!(!is_primary, "duplicate instance should not acquire primary mutex");
    assert!(activated, "expected existing window activation to succeed");
    win.pump();
    assert!(
        ACTIVATED_SEEN.load(Ordering::SeqCst),
        "primary window did not receive WM_APP_ACTIVATE"
    );

    // Dropping the guard releases the mutex so a fresh launch can become primary again.
    drop(win);
    drop(guard);
    let third = acquire_or_activate(&names, TEST_ACTIVATE_MSG).expect("third acquire");
    assert!(
        matches!(third, AcquireResult::Primary(_)),
        "expected mutex to be acquirable after primary exit"
    );
}

#[test]
fn win32_hotkey_conflict_triggers_fallback_and_reclaims_when_freed() {
    let blocker = TestWindow::create(&format!("WingsuitHotKeyBlocker_{}", std::process::id()));
    let target = TestWindow::create(&format!("WingsuitHotKeyTarget_{}", std::process::id()));

    // Use a rarely bound chord so conflict/reclaim is deterministic on any Windows host.
    let preferred = "Ctrl+Alt+Shift+F11";
    let parsed = parse_hotkey(preferred).unwrap();
    let mods = HOT_KEY_MODIFIERS(parsed.modifiers | MOD_NOREPEAT_FLAG);
    unsafe {
        RegisterHotKey(Some(blocker.hwnd), 99, mods, parsed.vk).expect("blocker must register test shortcut");
    }

    let fb_status = register_hwnd_hotkey(target.hwnd, 1, preferred);
    assert_eq!(fb_status.preferred, preferred);
    assert_eq!(fb_status.state, "fallback", "{fb_status:?}");
    assert!(fb_status.active.is_some());
    assert_ne!(fb_status.active.as_deref(), Some(preferred));

    // Free the preferred shortcut, then confirm Wingsuit reclaims it cleanly.
    unsafe {
        let _ = UnregisterHotKey(Some(blocker.hwnd), 99);
    }
    let ok_status = register_hwnd_hotkey(target.hwnd, 1, preferred);
    assert_eq!(ok_status.preferred, preferred);
    assert_eq!(ok_status.state, "registered", "{ok_status:?}");
    assert_eq!(ok_status.active.as_deref(), Some(preferred));

    unregister_hwnd_hotkey(target.hwnd, 1);

    // Also test default Ctrl+Alt+Space conflict behavior whenever it is free on this desktop.
    let def = parse_hotkey("Ctrl+Alt+Space").unwrap();
    let def_mods = HOT_KEY_MODIFIERS(def.modifiers | MOD_NOREPEAT_FLAG);
    if unsafe { RegisterHotKey(Some(blocker.hwnd), 100, def_mods, def.vk) }.is_ok() {
        let def_fb = register_hwnd_hotkey(target.hwnd, 1, "Ctrl+Alt+Space");
        assert_eq!(def_fb.preferred, "Ctrl+Alt+Space");
        assert_eq!(def_fb.state, "fallback");
        assert_ne!(def_fb.active.as_deref(), Some("Ctrl+Alt+Space"));
        unregister_hwnd_hotkey(target.hwnd, 1);
        unsafe {
            let _ = UnregisterHotKey(Some(blocker.hwnd), 100);
        }
    }
}
