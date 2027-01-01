//! Input. Background mode: window messages posted to the bound target only
//! (the window under the point, or the target's focused window), checked
//! against the target's pid and start time; the pointer never moves.
//! Drive mode: SendInput records tagged with EVENT_TAG in dwExtraInfo,
//! refused while the user holds a modifier (keys the agent holds aside), kept
//! on the target's window in Private mode; what the agent holds is tracked
//! and released (`keys::drive`, `Input::release_all`).

use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, IsWindowEnabled,
    KEYBD_EVENT_FLAGS, KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW, SendInput,
    VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GW_CHILD, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindow,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW,
    WM_GETTEXTLENGTH, WM_NULL, WindowFromPoint,
};
use wingsuit_client_core::backend::Input;
use wingsuit_client_core::plan::{Held, PlannedEvent};
use wingsuit_client_core::privacy::TargetBinding;
use wingsuit_client_core::protocol::Mode;

use super::{monitor, probe};
use crate::background::{self, Msg};
use crate::keys::{self, EXTRA_INFO, Record};
use crate::winlist;

/// Holds what the agent holds down in drive mode, so the modifier guard
/// skips it and `release_all` lets go of it.
#[derive(Default)]
pub struct WinInput {
    held: Held,
    /// The layout the keys in `held` went down with (public #1561).
    held_layout: keys::HeldLayout<HKL>,
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("input: {what}: {e}")
}

/// The window is the bound instance's (same pid, same start time).
fn owned_by(h: HWND, target: TargetBinding) -> bool {
    !h.0.is_null() && probe::pid_of(h) == target.pid && probe::start_time(target.pid) == Some(target.start_time)
}

/// Check that `h` is a live, visible, enabled window owned by `target` and
/// that its top-level frame is not minimized.
fn ensure_background_window(h: HWND, top: Option<HWND>, target: TargetBinding) -> Result<(), String> {
    if !owned_by(h, target) {
        return Err("off_target_window".into());
    }
    // SAFETY: read-only window state queries on a validated target handle.
    unsafe {
        if let Some(root) = top
            && IsIconic(root).as_bool()
        {
            return Err("background_unavailable: target window is minimized".into());
        }
        if !IsWindow(Some(h)).as_bool() || !IsWindowVisible(h).as_bool() || !IsWindowEnabled(h).as_bool() {
            return Err("background_unavailable: target control is hidden or disabled".into());
        }
    }
    Ok(())
}

/// Ping the target window's message loop after `PostMessageW` so a hung or
/// unresponsive window cannot look like delivered input.
fn flush_background_queue(h: HWND) -> Result<(), String> {
    let mut result = 0usize;
    // SAFETY: WM_NULL is a no-op probe with a bounded 500 ms abort-if-hung timeout.
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            500,
            Some(&mut result),
        )
    };
    if ok.0 == 0 {
        return Err("background_input_unresponsive: target window did not process background input".into());
    }
    Ok(())
}

/// Inter-character pacing for `PostMessageW` text delivery so rich-edit
/// controls (e.g. Windows 11 Notepad `RichEditD2DPT`) do not drop bursts.
const BG_CHAR_GAP_MS: u64 = 10;

/// Read text length from controls supporting `WM_GETTEXTLENGTH` (`Edit`,
/// `RichEdit*`), or `None` if unsupported/timed out.
fn control_text_len(h: HWND) -> Option<usize> {
    let mut len_res = 0usize;
    // SAFETY: read-only WM_GETTEXTLENGTH probe with abort-if-hung timeout (no pointers marshaled).
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            WM_GETTEXTLENGTH,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            300,
            Some(&mut len_res),
        )
    };
    (ok.0 != 0).then_some(len_res)
}

/// The target's control that takes keys: only the thread's active `hwndFocus`
/// or `hwndCaret`, never falling back blindly to an outer top-level frame window
/// when the app is unfocused in the background.
fn focus_window(target: TargetBinding) -> Result<HWND, String> {
    let windows = probe::windows();
    let top = winlist::paint_order(&windows, target)
        .last()
        .map(|(h, _)| probe::hwnd(*h))
        .ok_or("off_target_window")?;
    // A Store app's input thread is its CoreWindow's, not the frame host's.
    let top = probe::hwnd(probe::owner_of(top).1);
    ensure_background_window(top, Some(top), target)?;
    // SAFETY: plain queries on a window of the target.
    unsafe {
        let thread = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let (focus_h, caret_h) = if GetGUIThreadInfo(thread, &mut gui).is_ok() {
            (gui.hwndFocus.0 as isize, gui.hwndCaret.0 as isize)
        } else {
            (0, 0)
        };
        let cand = winlist::background_focus_target(focus_h, caret_h).ok_or_else(|| {
            "background_no_focus: target window is unfocused and has no active input control; use UIA element typing (type #N) or Drive mode".to_string()
        })?;
        let h = probe::hwnd(cand);
        ensure_background_window(h, Some(top), target)?;
        // Never treat an outer container frame with child windows as a direct key sink
        // unless it explicitly owns the caret without children.
        if h == top && GetWindow(top, GW_CHILD).is_ok() && caret_h == 0 {
            return Err(
                "background_no_focus: focus is on an outer frame rather than an input control; use type #N or Drive mode"
                    .into(),
            );
        }
        Ok(h)
    }
}

fn post(h: HWND, msg: u32, wparam: usize, lparam: isize) -> Result<(), String> {
    // SAFETY: PostMessageW copies the values; the window was checked to be the target's.
    unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam)) }.map_err(err("post"))
}

fn background(events: &[PlannedEvent], target: TargetBinding) -> Result<&'static str, String> {
    let msgs = background::messages(events)?;
    let mut focus: Option<HWND> = None;
    let mut touched: Vec<HWND> = Vec::new();
    let mut text_before: Option<(HWND, usize, usize)> = None;
    let mut char_count = 0usize;

    for m in msgs {
        match m {
            Msg::Mouse { msg, x, y, wparam } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                // SAFETY: plain queries; the result is checked before use.
                let h = unsafe { WindowFromPoint(screen) };
                ensure_background_window(h, None, target)?;
                let mut client = screen;
                // SAFETY: valid window and out pointer.
                unsafe {
                    let _ = ScreenToClient(h, &mut client);
                }
                post(h, msg, wparam, background::point_lparam(client.x, client.y))?;
                if !touched.contains(&h) {
                    touched.push(h);
                }
            }
            Msg::Wheel { msg, x, y, delta } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                // SAFETY: as above.
                let h = unsafe { WindowFromPoint(screen) };
                ensure_background_window(h, None, target)?;
                post(
                    h,
                    msg,
                    ((delta as u16) as usize) << 16,
                    background::point_lparam(screen.x, screen.y),
                )?;
                if !touched.contains(&h) {
                    touched.push(h);
                }
            }
            Msg::Key { msg, vk } => {
                let h = match focus {
                    Some(h) => h,
                    None => *focus.insert(focus_window(target)?),
                };
                // SAFETY: a pure mapping call.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                let extended = keys::EXTENDED_VKS.contains(&vk);
                post(h, msg, vk as usize, background::key_lparam(msg, scan, extended))?;
                if !touched.contains(&h) {
                    touched.push(h);
                }
            }
            Msg::Char { unit } => {
                let h = match focus {
                    Some(h) => h,
                    None => *focus.insert(focus_window(target)?),
                };
                if text_before.is_none()
                    && let Some(len) = control_text_len(h)
                {
                    text_before = Some((h, len, 0));
                }
                if let Some((_, _, count)) = text_before.as_mut()
                    && let Some(c) = char::from_u32(unit as u32)
                    && !c.is_control()
                {
                    *count += 1;
                }
                if char_count > 0 {
                    std::thread::sleep(Duration::from_millis(BG_CHAR_GAP_MS));
                }
                char_count += 1;
                post(h, background::WM_CHAR, unit as usize, 1)?;
                if !touched.contains(&h) {
                    touched.push(h);
                }
            }
            Msg::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
        }
    }
    for h in touched {
        flush_background_queue(h)?;
    }
    if let Some((h, before_len, printable_count)) = text_before
        && printable_count > 0
    {
        std::thread::sleep(Duration::from_millis(25));
        flush_background_queue(h)?;
        if let Some(after_len) = control_text_len(h)
            && after_len <= before_len
        {
            return Err(
                "background_input_ignored: target control ignored background keyboard input; focus the editor or use Drive mode"
                    .into(),
            );
        }
    }
    Ok("pid-events")
}

fn input(r: &Record) -> Option<INPUT> {
    Some(match *r {
        Record::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Sleep { .. } => return None,
    })
}

/// One SendInput call; returns how many records Windows accepted.
fn send(records: &[Record]) -> usize {
    let inputs: Vec<INPUT> = records.iter().filter_map(input).collect();
    if inputs.is_empty() {
        return records.len();
    }
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
}

/// The virtual screen and the foreground thread's keyboard layout.
fn screen_and_layout() -> (keys::VirtualScreen, HKL) {
    // SAFETY: system metrics and the foreground thread's layout are plain reads.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ];
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        (screen, GetKeyboardLayout(thread))
    }
}

fn layout_fn(layout: HKL) -> impl Fn(char) -> Option<i16> {
    move |c| {
        let mut units = [0u16; 2];
        // SAFETY: VkKeyScanExW is a pure lookup in the layout.
        (c.encode_utf16(&mut units).len() == 1).then(|| unsafe { VkKeyScanExW(units[0], layout) })
    }
}

impl WinInput {
    fn drive(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        // SAFETY: GetAsyncKeyState only reads key state.
        keys::modifier_guard(
            &|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0,
            &keys::held_vks(&self.held),
        )?;
        if let Some(target) = target {
            // Private mode: the pointer and the keys stay on the bound app,
            // as in background mode. Checked before anything is sent.
            let mut cursor = POINT::default();
            // SAFETY: plain reads; results are checked before use.
            let (cursor, front) = unsafe {
                let _ = GetCursorPos(&mut cursor);
                (cursor, GetForegroundWindow())
            };
            let on_target = |x: f64, y: f64| {
                // SAFETY: a plain query; the window is checked against the target.
                owned_by(
                    unsafe {
                        WindowFromPoint(POINT {
                            x: x.floor() as i32,
                            y: y.floor() as i32,
                        })
                    },
                    target,
                )
            };
            keys::require_on_target(
                events,
                (cursor.x as f64, cursor.y as f64),
                &on_target,
                owned_by(front, target),
            )?;
        }
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_batch(front_layout);
        // Checked again before each typed character after the first (#939
        // review): Esc, a takeover, a held modifier or another window in
        // front stops the line within one pause.
        let user_input = monitor::user_input_count;
        // SAFETY: GetAsyncKeyState only reads key state.
        let modifiers =
            |held: &Held| keys::modifier_guard(&|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0, &keys::held_vks(held));
        // SAFETY: a plain read.
        let front = || unsafe { GetForegroundWindow() }.0 as isize;
        let on_target = |w: isize| target.is_none_or(|t| owned_by(HWND(w as *mut _), t));
        let mut watch = keys::TypingWatch::new(&user_input, &modifiers, &front, &on_target);
        let driven = keys::drive(
            events,
            screen,
            &layout_fn(layout),
            &mut self.held,
            &mut send,
            &mut |ms| std::thread::sleep(Duration::from_millis(ms)),
            &mut |ms, held| {
                std::thread::sleep(Duration::from_millis(ms));
                watch.check(held)
            },
        );
        self.held_layout.after_batch(&self.held, layout);
        driven?;
        Ok("hid-events")
    }
}

impl Input for WinInput {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match mode {
            Mode::Background => background(events, target.ok_or("no_target_app")?),
            Mode::Drive => self.drive(events, target),
            Mode::DryRun | Mode::Guide => Err("bad_command: nothing is posted in this mode".into()),
        }
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::release_records)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::let_go_records)
    }
}

type Records = fn(&Held, keys::VirtualScreen, &dyn Fn(char) -> Option<i16>) -> Vec<keys::Record>;

impl WinInput {
    fn release_with(&mut self, records_for: Records) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.held.names();
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_release(front_layout);
        let records = records_for(&self.held, screen, &layout_fn(layout));
        // Forget them either way: retrying a blocked release would only repeat.
        self.held.clear();
        if send(&records) < records.len() {
            return Err(format!("input: Windows blocked releasing {}", names.join(", ")));
        }
        Ok(names)
    }
}
