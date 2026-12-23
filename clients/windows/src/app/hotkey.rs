//! Configurable Windows global hotkeys (launcher toggle + voice activation)
//! with fallback registration and conflict reporting.

use serde::Serialize;

pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";
pub const DEFAULT_VOICE_HOTKEY: &str = "Ctrl+Alt+V";

pub const FALLBACK_LAUNCH_HOTKEYS: &[&str] = &["Ctrl+Alt+Space", "Ctrl+Shift+Space", "Alt+Shift+Space", "Ctrl+Alt+W"];

pub const FALLBACK_VOICE_HOTKEYS: &[&str] = &["Ctrl+Alt+V", "Ctrl+Shift+V", "Ctrl+Alt+M", "Ctrl+Shift+M"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedHotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct HotkeyStatus {
    pub preferred: String,
    pub active: Option<String>,
    /// `"registered"` | `"fallback"` | `"unavailable"`
    pub state: String,
    pub paused: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct HotkeysState {
    pub launcher: HotkeyStatus,
    pub voice: HotkeyStatus,
}

pub fn parse_hotkey(raw: &str) -> Result<(ParsedHotkey, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Shortcut cannot be empty.".into());
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut key_name: Option<String> = None;

    for part in trimmed.split('+') {
        let tok = part.trim();
        if tok.is_empty() {
            return Err("Shortcut contains an empty key token.".into());
        }
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "menu" => alt = true,
            "shift" => shift = true,
            "win" | "super" | "meta" | "cmd" => win = true,
            other => {
                if key_name.is_some() {
                    return Err("Shortcut can only contain modifier keys plus one primary key.".into());
                }
                let (_, canon) = key_vk_and_name(other)?;
                key_name = Some(canon);
            }
        }
    }

    if !(ctrl || alt || shift || win) {
        return Err("Shortcut must include at least one modifier key (Ctrl, Alt, Shift, or Win).".into());
    }
    let canon_key = key_name.ok_or_else(|| "Shortcut must include a non-modifier primary key.".to_string())?;
    let (vk, _) = key_vk_and_name(&canon_key.to_ascii_lowercase())?;

    let mut label = Vec::new();
    if ctrl {
        label.push("Ctrl".to_string());
    }
    if alt {
        label.push("Alt".to_string());
    }
    if shift {
        label.push("Shift".to_string());
    }
    if win {
        label.push("Win".to_string());
    }
    label.push(canon_key);

    Ok((
        ParsedHotkey {
            ctrl,
            alt,
            shift,
            win,
            vk,
        },
        label.join("+"),
    ))
}

pub fn normalize_hotkey(raw: &str) -> Result<String, String> {
    parse_hotkey(raw).map(|(_, canon)| canon)
}

fn key_vk_and_name(lower: &str) -> Result<(u32, String), String> {
    if lower.len() == 1 {
        let ch = lower.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let up = ch.to_ascii_uppercase();
            return Ok((up as u32, up.to_string()));
        }
        if ch.is_ascii_digit() {
            return Ok((ch as u32, ch.to_string()));
        }
    }
    if let Some(num) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&num)
    {
        return Ok((0x6F + num, format!("F{num}")));
    }
    match lower {
        "space" | "spacebar" => Ok((0x20, "Space".into())),
        "enter" | "return" => Ok((0x0D, "Enter".into())),
        "tab" => Ok((0x09, "Tab".into())),
        "backspace" | "bksp" => Ok((0x08, "Backspace".into())),
        "insert" | "ins" => Ok((0x2D, "Insert".into())),
        "delete" | "del" => Ok((0x2E, "Delete".into())),
        "home" => Ok((0x24, "Home".into())),
        "end" => Ok((0x23, "End".into())),
        "pageup" | "pgup" => Ok((0x21, "PageUp".into())),
        "pagedown" | "pgdn" => Ok((0x22, "PageDown".into())),
        "up" | "arrowup" => Ok((0x26, "Up".into())),
        "down" | "arrowdown" => Ok((0x28, "Down".into())),
        "left" | "arrowleft" => Ok((0x25, "Left".into())),
        "right" | "arrowright" => Ok((0x27, "Right".into())),
        _ => Err(format!("Unsupported shortcut key: '{lower}'.")),
    }
}

pub fn candidate_chain(preferred: &str, fallbacks: &[&str], default_key: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(norm) = normalize_hotkey(preferred) {
        out.push(norm);
    }
    for &fb in fallbacks {
        if let Ok(norm) = normalize_hotkey(fb)
            && !out.contains(&norm)
        {
            out.push(norm);
        }
    }
    if let Ok(norm) = normalize_hotkey(default_key)
        && !out.contains(&norm)
    {
        out.push(norm);
    }
    out
}

pub fn register_with_probe<F>(preferred: &str, fallbacks: &[&str], default_key: &str, mut try_reg: F) -> HotkeyStatus
where
    F: FnMut(ParsedHotkey) -> Result<(), String>,
{
    let pref_canon = normalize_hotkey(preferred).unwrap_or_else(|_| default_key.to_string());
    let chain = candidate_chain(&pref_canon, fallbacks, default_key);
    let mut first_err = None;
    for (idx, cand) in chain.iter().enumerate() {
        let Ok((parsed, canon)) = parse_hotkey(cand) else {
            continue;
        };
        match try_reg(parsed) {
            Ok(()) => {
                if idx == 0 {
                    return HotkeyStatus {
                        preferred: pref_canon,
                        active: Some(canon.clone()),
                        state: "registered".into(),
                        paused: false,
                        message: format!("Active shortcut: {canon}"),
                    };
                }
                return HotkeyStatus {
                    preferred: pref_canon.clone(),
                    active: Some(canon.clone()),
                    state: "fallback".into(),
                    paused: false,
                    message: format!("{pref_canon} was occupied; using {canon} instead."),
                };
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    HotkeyStatus {
        preferred: pref_canon,
        active: None,
        state: "unavailable".into(),
        paused: false,
        message: first_err.unwrap_or_else(|| "Could not register global shortcut.".into()),
    }
}

#[cfg(windows)]
pub fn register_hwnd_hotkey(
    hwnd: windows::Win32::Foundation::HWND,
    hotkey_id: i32,
    preferred: &str,
    fallbacks: &[&str],
    default_key: &str,
) -> HotkeyStatus {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    };

    // SAFETY: unregistering our own `hotkey_id` before re-registering.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), hotkey_id);
    }

    register_with_probe(preferred, fallbacks, default_key, |parsed| {
        let mut mods = MOD_NOREPEAT;
        if parsed.ctrl {
            mods |= MOD_CONTROL;
        }
        if parsed.alt {
            mods |= MOD_ALT;
        }
        if parsed.shift {
            mods |= MOD_SHIFT;
        }
        if parsed.win {
            mods |= MOD_WIN;
        }
        // SAFETY: valid owned `hwnd` on UI thread.
        unsafe { RegisterHotKey(Some(hwnd), hotkey_id, HOT_KEY_MODIFIERS(mods.0), parsed.vk) }
            .map_err(|e| format!("RegisterHotKey failed: {e}"))
    })
}

#[cfg(windows)]
pub fn unregister_hwnd_hotkey(hwnd: windows::Win32::Foundation::HWND, hotkey_id: i32) {
    use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
    // SAFETY: owned `hwnd` and `hotkey_id`.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), hotkey_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_shortcuts() {
        assert_eq!(normalize_hotkey("control + alt + space").unwrap(), "Ctrl+Alt+Space");
        assert_eq!(normalize_hotkey("alt+ctrl+v").unwrap(), "Ctrl+Alt+V");
        assert_eq!(normalize_hotkey("shift+ctrl+f9").unwrap(), "Ctrl+Shift+F9");
        assert!(normalize_hotkey("").is_err());
        assert!(normalize_hotkey("Space").is_err());
        assert!(normalize_hotkey("Ctrl+Alt").is_err());
        assert!(normalize_hotkey("Ctrl+A+B").is_err());
    }

    #[test]
    fn fallback_registers_when_preferred_conflicts() {
        let status = register_with_probe("Ctrl+Alt+Space", FALLBACK_LAUNCH_HOTKEYS, DEFAULT_HOTKEY, |p| {
            if p.ctrl && p.alt && p.vk == 0x20 {
                Err("occupied".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(status.state, "fallback");
        assert_eq!(status.active.as_deref(), Some("Ctrl+Shift+Space"));
        assert!(status.message.contains("occupied"));
    }
}
