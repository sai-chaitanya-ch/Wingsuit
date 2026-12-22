//! Global shortcut parsing, validation, fallback ordering, and Win32 registration.

use serde::{Deserialize, Serialize};

pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";

pub const FALLBACK_HOTKEYS: &[&str] = &["Ctrl+Alt+Space", "Ctrl+Shift+Space", "Alt+Shift+Space", "Ctrl+Space"];

// Win32 RegisterHotKey modifier flags (defined unconditionally so unit tests work on all OSes).
pub const MOD_ALT_FLAG: u32 = 0x0001;
pub const MOD_CONTROL_FLAG: u32 = 0x0002;
pub const MOD_SHIFT_FLAG: u32 = 0x0004;
pub const MOD_WIN_FLAG: u32 = 0x0008;
pub const MOD_NOREPEAT_FLAG: u32 = 0x4000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHotkey {
    pub modifiers: u32,
    pub vk: u32,
    pub canonical: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HotkeyStatus {
    pub preferred: String,
    pub active: Option<String>,
    /// `"registered"` | `"fallback"` | `"unavailable"`
    pub state: String,
    pub paused: bool,
    pub message: String,
}

impl Default for HotkeyStatus {
    fn default() -> Self {
        Self {
            preferred: DEFAULT_HOTKEY.to_string(),
            active: None,
            state: "unavailable".to_string(),
            paused: false,
            message: "Global shortcut has not been registered yet.".to_string(),
        }
    }
}

/// Normalize a shortcut string to its canonical form (`Ctrl+Alt+Space`), or validate it.
pub fn normalize_hotkey(raw: &str) -> Result<String, String> {
    Ok(parse_hotkey(raw)?.canonical)
}

/// Parse and validate a global shortcut string like `"Ctrl+Alt+Space"` or `"ctrl+shift+k"`.
pub fn parse_hotkey(raw: &str) -> Result<ParsedHotkey, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Global shortcut cannot be empty (for example, Ctrl+Alt+Space).".into());
    }

    let mut modifiers: u32 = 0;
    let mut key: Option<(u32, String)> = None;

    for part in trimmed.split('+') {
        let token = part.trim();
        if token.is_empty() {
            return Err(format!(
                "Invalid global shortcut '{trimmed}': remove extra '+' separators."
            ));
        }
        let lower = token.to_ascii_lowercase();
        let mod_flag = match lower.as_str() {
            "ctrl" | "control" | "ctl" => Some(MOD_CONTROL_FLAG),
            "alt" | "option" | "opt" => Some(MOD_ALT_FLAG),
            "shift" => Some(MOD_SHIFT_FLAG),
            "win" | "windows" | "meta" | "super" => Some(MOD_WIN_FLAG),
            _ => None,
        };
        if let Some(flag) = mod_flag {
            if (modifiers & flag) != 0 {
                return Err(format!("Duplicate modifier '{token}' in shortcut '{trimmed}'."));
            }
            modifiers |= flag;
            continue;
        }

        if key.is_some() {
            return Err(format!(
                "Shortcut '{trimmed}' must have exactly one trigger key after its modifiers."
            ));
        }
        key = Some(parse_trigger_key(&lower, token)?);
    }

    let (vk, key_label) =
        key.ok_or_else(|| format!("Shortcut '{trimmed}' is missing a trigger key (for example, Space or K)."))?;

    if modifiers == 0 {
        return Err(format!(
            "Global shortcut '{trimmed}' must include at least one modifier (Ctrl, Alt, Shift, or Win)."
        ));
    }

    let canonical = format_canonical(modifiers, &key_label);
    if is_reserved_combo(modifiers, vk) {
        return Err(format!(
            "'{canonical}' is reserved by Windows or Wingsuit; choose another shortcut."
        ));
    }

    Ok(ParsedHotkey {
        modifiers,
        vk,
        canonical,
    })
}

fn parse_trigger_key(lower: &str, original: &str) -> Result<(u32, String), String> {
    if lower == "esc" || lower == "escape" {
        return Err("Escape cannot be used as a global shortcut (Esc x2 is Wingsuit's emergency stop).".into());
    }
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            let upper = (b as char).to_ascii_uppercase();
            return Ok((upper as u32, upper.to_string()));
        }
        if b.is_ascii_digit() {
            return Ok((b as u32, (b as char).to_string()));
        }
    }
    if let Some(num_str) = lower.strip_prefix('f')
        && let Ok(n) = num_str.parse::<u32>()
        && (1..=12).contains(&n)
    {
        return Ok((0x6F + n, format!("F{n}")));
    }
    match lower {
        "space" | "spacebar" => Ok((0x20, "Space".into())),
        "enter" | "return" => Ok((0x0D, "Enter".into())),
        "tab" => Ok((0x09, "Tab".into())),
        "backspace" => Ok((0x08, "Backspace".into())),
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
        _ => Err(format!(
            "Unsupported key '{original}'. Use Space, A-Z, 0-9, F1-F12, arrows, or navigation keys."
        )),
    }
}

fn format_canonical(modifiers: u32, key_label: &str) -> String {
    let mut parts = Vec::with_capacity(5);
    if (modifiers & MOD_CONTROL_FLAG) != 0 {
        parts.push("Ctrl");
    }
    if (modifiers & MOD_ALT_FLAG) != 0 {
        parts.push("Alt");
    }
    if (modifiers & MOD_SHIFT_FLAG) != 0 {
        parts.push("Shift");
    }
    if (modifiers & MOD_WIN_FLAG) != 0 {
        parts.push("Win");
    }
    parts.push(key_label);
    parts.join("+")
}

fn is_reserved_combo(modifiers: u32, vk: u32) -> bool {
    // Ctrl+Alt+Delete
    if modifiers == (MOD_CONTROL_FLAG | MOD_ALT_FLAG) && vk == 0x2E {
        return true;
    }
    // Alt+Tab or Alt+Shift+Tab
    if (modifiers & !MOD_SHIFT_FLAG) == MOD_ALT_FLAG && vk == 0x09 {
        return true;
    }
    // Alt+F4 (window close)
    if modifiers == MOD_ALT_FLAG && vk == 0x73 {
        return true;
    }
    // Win+L (lock workstation) or Win+Space (IME switch)
    if modifiers == MOD_WIN_FLAG && matches!(vk, 0x4C | 0x20) {
        return true;
    }
    false
}

/// Ordered deduplicated list of shortcut candidates starting with `preferred` (if valid),
/// followed by the built-in fallback chain.
pub fn candidates_for(preferred: &str) -> (Result<ParsedHotkey, String>, Vec<ParsedHotkey>) {
    let parsed_preferred = parse_hotkey(preferred);
    let mut candidates = Vec::new();
    if let Ok(pref) = &parsed_preferred {
        candidates.push(pref.clone());
    }
    for &fallback in FALLBACK_HOTKEYS {
        if let Ok(fb) = parse_hotkey(fallback)
            && !candidates.iter().any(|existing| existing.canonical == fb.canonical)
        {
            candidates.push(fb);
        }
    }
    (parsed_preferred, candidates)
}

/// Attempt to register `preferred` using `try_register`, falling through `FALLBACK_HOTKEYS`
/// if `preferred` is occupied or invalid. Always preserves `preferred` in the returned status.
pub fn register_with_fallback<F>(preferred: &str, mut try_register: F) -> HotkeyStatus
where
    F: FnMut(&ParsedHotkey) -> Result<(), String>,
{
    let (parsed_preferred, candidates) = candidates_for(preferred);
    let preferred_label = match &parsed_preferred {
        Ok(p) => p.canonical.clone(),
        Err(_) => {
            let trimmed = preferred.trim();
            if trimmed.is_empty() {
                DEFAULT_HOTKEY.to_string()
            } else {
                trimmed.to_string()
            }
        }
    };

    let mut first_err: Option<String> = parsed_preferred.as_ref().err().cloned();
    let mut last_err: Option<String> = None;

    for (idx, candidate) in candidates.iter().enumerate() {
        match try_register(candidate) {
            Ok(()) => {
                if idx == 0 && parsed_preferred.is_ok() {
                    return HotkeyStatus {
                        preferred: preferred_label.clone(),
                        active: Some(candidate.canonical.clone()),
                        state: "registered".into(),
                        paused: false,
                        message: format!("Global shortcut {} is active.", candidate.canonical),
                    };
                }
                let reason = first_err.as_deref().unwrap_or("already in use by another app");
                return HotkeyStatus {
                    preferred: preferred_label,
                    active: Some(candidate.canonical.clone()),
                    state: "fallback".into(),
                    paused: false,
                    message: format!(
                        "Preferred shortcut could not be used ({reason}). Using fallback {}.",
                        candidate.canonical
                    ),
                };
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err.clone());
                }
                last_err = Some(err);
            }
        }
    }

    let detail = first_err
        .or(last_err)
        .unwrap_or_else(|| "shortcut unavailable".to_string());
    HotkeyStatus {
        preferred: preferred_label.clone(),
        active: None,
        state: "unavailable".into(),
        paused: false,
        message: format!(
            "Could not register {preferred_label} or any fallback shortcut ({detail}). Open Wingsuit from the tray or choose a different shortcut."
        ),
    }
}

#[cfg(windows)]
pub fn register_hwnd_hotkey(hwnd: windows::Win32::Foundation::HWND, hotkey_id: i32, preferred: &str) -> HotkeyStatus {
    use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};

    // SAFETY: unregistering any previously registered hotkey for `hwnd` before re-trying candidates.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), hotkey_id);
    }

    register_with_fallback(preferred, |parsed| {
        let mods = HOT_KEY_MODIFIERS(parsed.modifiers | MOD_NOREPEAT_FLAG);
        // SAFETY: registering global hotkey on UI thread window handle `hwnd`.
        unsafe { RegisterHotKey(Some(hwnd), hotkey_id, mods, parsed.vk) }.map_err(|e| {
            let code = e.code().0 as u32 & 0xffff;
            if code == 1409 {
                format!("{} is already registered by another app", parsed.canonical)
            } else {
                format!("Windows rejected {}: {e}", parsed.canonical)
            }
        })
    })
}

#[cfg(windows)]
pub fn unregister_hwnd_hotkey(hwnd: windows::Win32::Foundation::HWND, hotkey_id: i32) {
    use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
    // SAFETY: unregistering hotkey owned by `hwnd` on the UI thread.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), hotkey_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_and_normalizes_aliases_and_modifier_order() {
        let def = parse_hotkey(DEFAULT_HOTKEY).unwrap();
        assert_eq!(def.canonical, "Ctrl+Alt+Space");
        assert_eq!(def.modifiers, MOD_CONTROL_FLAG | MOD_ALT_FLAG);
        assert_eq!(def.vk, 0x20);

        let mixed = parse_hotkey(" shift + alt + control + k ").unwrap();
        assert_eq!(mixed.canonical, "Ctrl+Alt+Shift+K");
        assert_eq!(mixed.modifiers, MOD_CONTROL_FLAG | MOD_ALT_FLAG | MOD_SHIFT_FLAG);
        assert_eq!(mixed.vk, b'K' as u32);

        assert_eq!(normalize_hotkey("win+f9").unwrap(), "Win+F9");
        assert_eq!(normalize_hotkey("ctrl+pgup").unwrap(), "Ctrl+PageUp");
    }

    #[test]
    fn rejects_invalid_missing_modifier_and_reserved_shortcuts() {
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("Space").is_err());
        assert!(parse_hotkey("Ctrl+").is_err());
        assert!(parse_hotkey("Ctrl++Space").is_err());
        assert!(parse_hotkey("Ctrl+Ctrl+Space").is_err());
        assert!(parse_hotkey("Ctrl+Alt+Esc").is_err());
        assert!(parse_hotkey("Ctrl+Alt+Delete").is_err());
        assert!(parse_hotkey("Alt+Tab").is_err());
        assert!(parse_hotkey("Alt+F4").is_err());
        assert!(parse_hotkey("Win+Space").is_err());
        assert!(parse_hotkey("Ctrl+A+B").is_err());
    }

    #[test]
    fn candidate_chain_puts_preferred_first_without_duplicates() {
        let (_, cands) = candidates_for("Ctrl+Alt+Space");
        let labels: Vec<&str> = cands.iter().map(|c| c.canonical.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Ctrl+Alt+Space", "Ctrl+Shift+Space", "Alt+Shift+Space", "Ctrl+Space"]
        );

        let (_, custom) = candidates_for("ctrl+shift+k");
        let custom_labels: Vec<&str> = custom.iter().map(|c| c.canonical.as_str()).collect();
        assert_eq!(
            custom_labels,
            vec![
                "Ctrl+Shift+K",
                "Ctrl+Alt+Space",
                "Ctrl+Shift+Space",
                "Alt+Shift+Space",
                "Ctrl+Space",
            ]
        );
    }

    #[test]
    fn fallback_registration_detects_conflicts_and_exhaustion() {
        let ok = register_with_fallback("Ctrl+Alt+Space", |_| Ok(()));
        assert_eq!(ok.state, "registered");
        assert_eq!(ok.preferred, "Ctrl+Alt+Space");
        assert_eq!(ok.active.as_deref(), Some("Ctrl+Alt+Space"));

        let fb = register_with_fallback("Ctrl+Alt+Space", |cand| {
            if cand.canonical == "Ctrl+Alt+Space" {
                Err("occupied".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(fb.state, "fallback");
        assert_eq!(fb.preferred, "Ctrl+Alt+Space");
        assert_eq!(fb.active.as_deref(), Some("Ctrl+Shift+Space"));
        assert!(fb.message.contains("fallback"), "{}", fb.message);

        let none = register_with_fallback("Ctrl+Alt+Space", |_| Err("occupied".into()));
        assert_eq!(none.state, "unavailable");
        assert_eq!(none.preferred, "Ctrl+Alt+Space");
        assert_eq!(none.active, None);

        let invalid = register_with_fallback("Space", |_| Ok(()));
        assert_eq!(invalid.state, "fallback");
        assert_eq!(invalid.preferred, "Space");
        assert_eq!(invalid.active.as_deref(), Some("Ctrl+Alt+Space"));
    }
}
