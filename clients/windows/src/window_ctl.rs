//! OS-neutral window management command parser, app-alias mapping, and
//! work-area snap geometry (Syam Skydive `window-control` parity).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowOp {
    Focus,
    Minimize,
    Maximize,
    Restore,
    SnapLeft,
    SnapRight,
    Close,
}

impl WindowOp {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "focus" | "switch" | "focus_window" | "activate" => Some(Self::Focus),
            "minimize" | "minimize_window" | "minimise" => Some(Self::Minimize),
            "maximize" | "maximize_window" | "maximise" => Some(Self::Maximize),
            "restore" | "restore_window" => Some(Self::Restore),
            "snap_left" | "snap-left" | "left" => Some(Self::SnapLeft),
            "snap_right" | "snap-right" | "right" => Some(Self::SnapRight),
            "close" | "close_window" => Some(Self::Close),
            _ => None,
        }
    }

    pub fn requires_confirm(self) -> bool {
        matches!(self, Self::Close)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Restore => "restore",
            Self::SnapLeft => "snap_left",
            Self::SnapRight => "snap_right",
            Self::Close => "close",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCommand {
    pub op: WindowOp,
    pub app: String,
    pub exe_name: &'static str,
    pub requires_confirm: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Known desktop application aliases -> Windows executable names (lowercase).
pub fn resolve_app_exe(alias: &str) -> Option<(&'static str, &'static str)> {
    let low = alias
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_string();
    Some(match low.as_str() {
        "chrome" | "google chrome" => ("chrome", "chrome.exe"),
        "edge" | "msedge" | "microsoft edge" | "browser" => ("edge", "msedge.exe"),
        "firefox" | "mozilla firefox" => ("firefox", "firefox.exe"),
        "brave" | "brave browser" => ("brave", "brave.exe"),
        "notepad" => ("notepad", "notepad.exe"),
        "calculator" | "calc" => ("calculator", "calculatorapp.exe"),
        "files" | "explorer" | "file explorer" => ("explorer", "explorer.exe"),
        "vscode" | "vs code" | "code" | "visual studio code" => ("vscode", "code.exe"),
        "word" | "winword" | "microsoft word" => ("word", "winword.exe"),
        "excel" | "microsoft excel" => ("excel", "excel.exe"),
        "slack" => ("slack", "slack.exe"),
        "spotify" => ("spotify", "spotify.exe"),
        _ => return None,
    })
}

/// Compute target physical bounds for `SnapLeft` / `SnapRight` inside a monitor work area.
pub fn snap_bounds(op: WindowOp, area: WorkArea) -> Option<WorkArea> {
    let half = area.width / 2;
    match op {
        WindowOp::SnapLeft => Some(WorkArea {
            left: area.left,
            top: area.top,
            width: half.max(200),
            height: area.height.max(200),
        }),
        WindowOp::SnapRight => Some(WorkArea {
            left: area.left + half,
            top: area.top,
            width: (area.width - half).max(200),
            height: area.height.max(200),
        }),
        _ => None,
    }
}

/// Parse English or Roman Hinglish window control commands cleanly.
/// Never targets `wingsuit` itself.
pub fn parse_window_command(input: &str) -> Option<WindowCommand> {
    let cleaned = input
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return None;
    }

    // English: "switch to chrome", "focus notepad", "minimize notepad", "maximize the chrome window", "close edge"
    for (prefix, op) in [
        ("switch to ", WindowOp::Focus),
        ("focus ", WindowOp::Focus),
        ("bring ", WindowOp::Focus),
        ("activate ", WindowOp::Focus),
        ("minimize ", WindowOp::Minimize),
        ("minimise ", WindowOp::Minimize),
        ("maximize ", WindowOp::Maximize),
        ("maximise ", WindowOp::Maximize),
        ("restore ", WindowOp::Restore),
        ("close ", WindowOp::Close),
    ] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            let name = rest
                .trim_start_matches("the ")
                .trim_end_matches(" to the front")
                .trim_end_matches(" to front")
                .trim_end_matches(" window")
                .trim();
            if let Some((canonical, exe)) = resolve_app_exe(name) {
                return Some(WindowCommand {
                    op,
                    app: canonical.into(),
                    exe_name: exe,
                    requires_confirm: op.requires_confirm(),
                });
            }
        }
    }

    // Snap: "snap edge left", "move chrome to the right side", "put notepad left"
    for prefix in ["snap ", "move ", "put "] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            let rest = rest.trim_start_matches("the ");
            for (suffix, op) in [
                (" to the left side", WindowOp::SnapLeft),
                (" to the right side", WindowOp::SnapRight),
                (" to the left half", WindowOp::SnapLeft),
                (" to the right half", WindowOp::SnapRight),
                (" to the left", WindowOp::SnapLeft),
                (" to the right", WindowOp::SnapRight),
                (" to left", WindowOp::SnapLeft),
                (" to right", WindowOp::SnapRight),
                (" left side", WindowOp::SnapLeft),
                (" right side", WindowOp::SnapRight),
                (" left half", WindowOp::SnapLeft),
                (" right half", WindowOp::SnapRight),
                (" left", WindowOp::SnapLeft),
                (" right", WindowOp::SnapRight),
            ] {
                if let Some(app_raw) = rest.strip_suffix(suffix) {
                    let app_clean = app_raw.trim().trim_end_matches(" window").trim();
                    if let Some((canonical, exe)) = resolve_app_exe(app_clean) {
                        return Some(WindowCommand {
                            op,
                            app: canonical.into(),
                            exe_name: exe,
                            requires_confirm: false,
                        });
                    }
                }
            }
        }
    }

    // Hinglish: "notepad band karo", "chrome ko minimize karo", "edge left mein lagao"
    for (suffix, op) in [
        (" band kar do", WindowOp::Close),
        (" band karo", WindowOp::Close),
        (" close karo", WindowOp::Close),
        (" minimize karo", WindowOp::Minimize),
        (" maximize karo", WindowOp::Maximize),
        (" restore karo", WindowOp::Restore),
        (" par jao", WindowOp::Focus),
        (" pe jao", WindowOp::Focus),
        (" focus karo", WindowOp::Focus),
        (" left mein lagao", WindowOp::SnapLeft),
        (" right mein lagao", WindowOp::SnapRight),
        (" left me lagao", WindowOp::SnapLeft),
        (" right me lagao", WindowOp::SnapRight),
        (" left karo", WindowOp::SnapLeft),
        (" right karo", WindowOp::SnapRight),
    ] {
        if let Some(raw_app) = cleaned.strip_suffix(suffix) {
            let app_clean = raw_app.trim().trim_end_matches(" ko").trim();
            if let Some((canonical, exe)) = resolve_app_exe(app_clean) {
                return Some(WindowCommand {
                    op,
                    app: canonical.into(),
                    exe_name: exe,
                    requires_confirm: op.requires_confirm(),
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_english_and_hinglish_window_commands() {
        let m = parse_window_command("Minimize Notepad").unwrap();
        assert_eq!(m.op, WindowOp::Minimize);
        assert_eq!(m.exe_name, "notepad.exe");
        assert!(!m.requires_confirm);

        let c = parse_window_command("close the Google Chrome window").unwrap();
        assert_eq!(c.op, WindowOp::Close);
        assert_eq!(c.exe_name, "chrome.exe");
        assert!(c.requires_confirm, "close must always require confirmation");

        let sl = parse_window_command("Snap Edge to the left side").unwrap();
        assert_eq!(sl.op, WindowOp::SnapLeft);
        assert_eq!(sl.exe_name, "msedge.exe");

        let hi_c = parse_window_command("notepad band karo").unwrap();
        assert_eq!(hi_c.op, WindowOp::Close);
        assert!(hi_c.requires_confirm);

        let hi_s = parse_window_command("chrome ko right mein lagao").unwrap();
        assert_eq!(hi_s.op, WindowOp::SnapRight);

        let f = parse_window_command("switch to chrome").unwrap();
        assert_eq!(f.op, WindowOp::Focus);
        assert_eq!(f.exe_name, "chrome.exe");
        assert!(!f.requires_confirm);

        let fb = parse_window_command("bring notepad to front").unwrap();
        assert_eq!(fb.op, WindowOp::Focus);
        assert_eq!(fb.exe_name, "notepad.exe");

        let hi_f = parse_window_command("notepad par jao").unwrap();
        assert_eq!(hi_f.op, WindowOp::Focus);

        // Wingsuit itself and unknown apps are never matched.
        assert!(parse_window_command("close wingsuit").is_none());
        assert!(parse_window_command("minimize unknownapp").is_none());
    }

    #[test]
    fn snap_bounds_split_work_area_accurately() {
        let area = WorkArea {
            left: -1920,
            top: 0,
            width: 1921,
            height: 1040,
        };
        let left = snap_bounds(WindowOp::SnapLeft, area).unwrap();
        let right = snap_bounds(WindowOp::SnapRight, area).unwrap();
        assert_eq!(left.left, -1920);
        assert_eq!(left.width, 960);
        assert_eq!(right.left, -960);
        assert_eq!(right.width, 961);
        assert_eq!(left.height, 1040);
        assert_eq!(right.height, 1040);
        assert!(snap_bounds(WindowOp::Minimize, area).is_none());
    }
}
