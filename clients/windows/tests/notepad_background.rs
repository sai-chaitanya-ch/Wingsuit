//! Regression tests reproducing real Notepad Background-mode typing behavior.
//! Requires an interactive Windows desktop (`WINGSUIT_WINDOWS_E2E=1`).
#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_MINIMIZE, SW_RESTORE, SendMessageTimeoutW,
    SetForegroundWindow, ShowWindow, WM_GETTEXTLENGTH,
};
use wingsuit_client_core::backend::Input;
use wingsuit_client_core::plan::PlannedEvent;
use wingsuit_client_core::privacy::TargetBinding;
use wingsuit_client_core::protocol::Mode;
use wingsuit_windows::win;
use wingsuit_windows::win::input::WinInput;

fn enabled() -> bool {
    if std::env::var("WINGSUIT_WINDOWS_E2E").as_deref() != Ok("1") {
        eprintln!("skipped: set WINGSUIT_WINDOWS_E2E=1 to run real Notepad Background-mode tests");
        return false;
    }
    true
}

struct NotepadGuard {
    starter: Child,
    pid: u32,
    temp_file: PathBuf,
}

impl Drop for NotepadGuard {
    fn drop(&mut self) {
        let _ = self.starter.kill();
        let _ = self.starter.wait();
        let _ = Command::new("taskkill")
            .args(["/PID", &self.pid.to_string(), "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_file(&self.temp_file);
    }
}

struct ProcGuard(Child);

impl Drop for ProcGuard {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_notepad(tag: &str) -> (NotepadGuard, TargetBinding) {
    let temp_file = std::env::temp_dir().join(format!("wingsuit-notepad-{tag}-{}.txt", std::process::id()));
    std::fs::write(&temp_file, "").expect("create empty temp txt");
    let starter = Command::new("notepad.exe")
        .arg(&temp_file)
        .spawn()
        .expect("launch notepad.exe");
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("notepad") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("notepad window never appeared: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(120)),
        }
    };
    (
        NotepadGuard {
            starter,
            pid: target.pid,
            temp_file,
        },
        target,
    )
}

fn notepad_top_hwnd(target: TargetBinding) -> HWND {
    let windows = win::probe::windows();
    let &(h, _) = wingsuit_windows::winlist::paint_order(&windows, target)
        .last()
        .expect("notepad top window");
    HWND(h as *mut _)
}

fn find_notepad_editor(top: HWND) -> Option<HWND> {
    let mut rich = HWND::default();
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let mut buf = [0u16; 64];
        // SAFETY: `hwnd` is enumerated for `top`; `buf` is a stack buffer.
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        let cls = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if (cls == "RichEditD2DPT" || cls == "Edit")
            && unsafe { IsWindowVisible(hwnd).as_bool() && IsWindowEnabled(hwnd).as_bool() }
        {
            // SAFETY: valid pointer passed via LPARAM from `find_notepad_editor`.
            let out = unsafe { &mut *(lparam.0 as *mut HWND) };
            *out = hwnd;
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }
    // SAFETY: `enum_cb` only reads class names and writes `rich`.
    unsafe {
        let _ = EnumChildWindows(Some(top), Some(enum_cb), LPARAM(&mut rich as *mut HWND as isize));
    }
    (!rich.0.is_null()).then_some(rich)
}

fn read_text_len(editor: HWND) -> usize {
    let mut len = 0usize;
    // SAFETY: bounded read-only WM_GETTEXTLENGTH query.
    let ok = unsafe {
        SendMessageTimeoutW(
            editor,
            WM_GETTEXTLENGTH,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            500,
            Some(&mut len),
        )
    };
    assert_ne!(ok.0, 0, "WM_GETTEXTLENGTH timed out");
    len
}

fn focus_other_window_via_fixture(notepad_top: HWND) -> ProcGuard {
    let fixture = Command::new(env!("CARGO_BIN_EXE_wingsuit-fixture"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start wingsuit-fixture to take foreground");
    let guard = ProcGuard(fixture);
    let deadline = Instant::now() + Duration::from_secs(6);
    // Allow Notepad's initial activation to settle, then confirm another window holds foreground.
    std::thread::sleep(Duration::from_millis(500));
    while Instant::now() < deadline {
        // SAFETY: plain read-only foreground & GUI thread queries.
        let fg = unsafe { GetForegroundWindow() };
        let tid = unsafe { GetWindowThreadProcessId(notepad_top, None) };
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let has_focus = unsafe { GetGUIThreadInfo(tid, &mut gui).is_ok() } && !gui.hwndFocus.0.is_null();
        if !fg.0.is_null() && fg != notepad_top && !has_focus {
            return guard;
        }
        if let Ok(fx) = win::find_target("wingsuit-fixture") {
            let fx_top = notepad_top_hwnd(fx);
            unsafe {
                let _ = SetForegroundWindow(fx_top);
            }
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    guard
}

#[test]
fn unfocused_and_invalid_background_notepad_targets_fail_honestly() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let (_guard, target) = spawn_notepad("unfocused");
    let top = notepad_top_hwnd(target);
    let _other = focus_other_window_via_fixture(top);
    std::thread::sleep(Duration::from_millis(400));

    let mut input = WinInput::default();
    let events = [PlannedEvent::Unicode {
        text: "unfocused-should-fail".into(),
    }];

    let editor = find_notepad_editor(top);
    let before_len = editor.map(read_text_len);

    // 1. Unfocused Notepad: Background typing must NOT queue WM_CHAR to frame HWND and succeed.
    let res = input.post(&events, Mode::Background, Some(target));
    assert!(
        res.is_err(),
        "expected honest failure for unfocused Background target, got {res:?}"
    );
    let err = res.unwrap_err();
    assert!(
        err.contains("background_no_focus") || err.contains("background_input_ignored"),
        "unexpected error: {err}"
    );
    if let (Some(ed), Some(prev)) = (editor, before_len) {
        assert_eq!(read_text_len(ed), prev, "unfocused Notepad buffer must not change");
    }

    // 2. Minimized Notepad: invalid Background target must fail honestly.
    // SAFETY: minimizing the Notepad window we spawned.
    unsafe {
        let _ = ShowWindow(top, SW_MINIMIZE);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        // SAFETY: read-only iconic query.
        if unsafe { IsIconic(top).as_bool() } {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(unsafe { IsIconic(top).as_bool() }, "Notepad did not minimize in time");
    let min_res = input.post(&events, Mode::Background, Some(target));
    assert!(min_res.is_err(), "expected error for minimized target, got {min_res:?}");

    // 3. Invalid PID/start_time: must fail with off_target_window.
    let bogus = TargetBinding {
        pid: u32::MAX - 1,
        start_time: 1,
    };
    let bad_res = input.post(&events, Mode::Background, Some(bogus));
    assert!(bad_res.is_err(), "expected error for bogus target, got {bad_res:?}");
}

#[test]
fn focused_editor_in_background_mode_verifies_real_text_delivery() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let (_guard, target) = spawn_notepad("focused");
    let top = notepad_top_hwnd(target);

    // Wait for Notepad's editor child control to mount.
    let deadline = Instant::now() + Duration::from_secs(5);
    let editor = loop {
        if let Some(ed) = find_notepad_editor(top) {
            break ed;
        }
        assert!(Instant::now() < deadline, "RichEditD2DPT/Edit child did not mount");
        std::thread::sleep(Duration::from_millis(80));
    };

    // Bring Notepad forward and explicitly focus its editor control so GUIThreadInfo has focus.
    // SAFETY: targeting the Notepad window and child editor created by this test.
    unsafe {
        if !IsWindowVisible(top).as_bool() {
            let _ = ShowWindow(top, SW_RESTORE);
        }
        let _ = SetForegroundWindow(top);
        let tid_self = windows::Win32::System::Threading::GetCurrentThreadId();
        let tid_target = GetWindowThreadProcessId(top, None);
        if tid_target != 0 && tid_target != tid_self {
            let _ = windows::Win32::System::Threading::AttachThreadInput(tid_self, tid_target, true);
            let _ = SetFocus(Some(editor));
            let _ = windows::Win32::System::Threading::AttachThreadInput(tid_self, tid_target, false);
        }
    }
    std::thread::sleep(Duration::from_millis(350));
    // Re-read the active thread focus after Notepad settles so multi-tab initialization cannot skew the handle.
    let editor = unsafe {
        let tid_target = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(tid_target, &mut gui).is_ok() && !gui.hwndFocus.0.is_null() {
            gui.hwndFocus
        } else {
            editor
        }
    };

    let before_len = read_text_len(editor);
    let mut input = WinInput::default();
    let events = [PlannedEvent::Unicode {
        text: "wingsuit-ok".into(),
    }];
    let res = input.post(&events, Mode::Background, Some(target));
    assert_eq!(
        res,
        Ok("pid-events"),
        "focused child control should accept input cleanly"
    );

    let after_len = read_text_len(editor);
    assert!(
        after_len >= before_len + 11,
        "expected buffer growth by 11 chars in Notepad ({before_len} -> {after_len})"
    );
}
