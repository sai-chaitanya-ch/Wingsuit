//! Fast zero-LLM local voice mode switching, native Windows PC controls
//! (exact Core Audio volume/mute, SMTC media session, WMI panel brightness,
//! Win32 window focus/snap/minimize/maximize/restore), agenda queries, and
//! smart media/YouTube screen-observation auto-pause rules.

use std::os::windows::process::CommandExt;
use std::process::Command;

use super::{audio_ctl, brightness_ctl, media_ctl, window_ctl};
use crate::window_ctl::WindowOp;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickIntent {
    SetMode { mode: &'static str, label: &'static str },
    SetObserving { observing: bool, reason: &'static str },
    PcControl { action: PcAction },
    WindowControl { op: WindowOp, app: String },
    AgendaQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcAction {
    GetVolume,
    SetVolume(u8),
    AdjustVolume(i8),
    SetMuted(bool),
    GetBrightness,
    SetBrightness(u8),
    AdjustBrightness(i8),
    MediaPlay,
    MediaPause,
    MediaToggle,
    MediaNext,
    MediaPrev,
    MediaStatus,
    LockPc,
}

fn strip_wake_and_politeness(raw: &str) -> String {
    let lower = raw
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .to_string();
    let mut s = lower.as_str();
    for prefix in [
        "hey wingsuit",
        "ok wingsuit",
        "okay wingsuit",
        "hi wingsuit",
        "wingsuit",
        "please",
        "hey",
        "ok",
        "okay",
        "hi",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let trimmed = rest.trim_start_matches([' ', ',', ':']);
            if !trimmed.is_empty() {
                s = trimmed;
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_command(raw: &str) -> String {
    let base = strip_wake_and_politeness(raw);
    let mut s = base.as_str();
    for prefix in ["switch to", "change to", "go to", "turn on", "enable"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let trimmed = rest.trim_start_matches([' ', ',', ':']);
            if !trimmed.is_empty() {
                s = trimmed;
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_pct_value(raw: &str) -> Option<u8> {
    let cleaned = raw
        .trim()
        .trim_end_matches('%')
        .trim_end_matches("percent")
        .trim_end_matches("per cent")
        .trim();
    let val: u16 = cleaned.parse().ok()?;
    Some(val.min(100) as u8)
}

fn parse_delta_value(raw: &str, default: i8, negative: bool) -> Option<i8> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(if negative { -default } else { default });
    }
    let val = parse_pct_value(trimmed)?.min(100) as i8;
    Some(if negative { -val } else { val })
}

fn parse_volume_or_brightness(cmd: &str) -> Option<PcAction> {
    // Exact volume set: "set volume to 35%", "volume 35", "set the volume to 35 percent"
    for prefix in [
        "set system volume to ",
        "set master volume to ",
        "set the volume to ",
        "set volume to ",
        "set volume ",
        "volume to ",
        "volume ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix)
            && let Some(pct) = parse_pct_value(rest)
        {
            return Some(PcAction::SetVolume(pct));
        }
    }
    // Relative volume adjust: "increase volume by 10%", "decrease volume by 15", "turn volume up by 20"
    for prefix in [
        "increase the volume by ",
        "increase volume by ",
        "raise the volume by ",
        "raise volume by ",
        "turn volume up by ",
        "turn up volume by ",
        "volume up by ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix)
            && let Some(d) = parse_delta_value(rest, 10, false)
        {
            return Some(PcAction::AdjustVolume(d));
        }
    }
    for prefix in [
        "decrease the volume by ",
        "decrease volume by ",
        "lower the volume by ",
        "lower volume by ",
        "turn volume down by ",
        "turn down volume by ",
        "volume down by ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix)
            && let Some(d) = parse_delta_value(rest, 10, true)
        {
            return Some(PcAction::AdjustVolume(d));
        }
    }

    // Exact brightness set: "set brightness to 50%", "brightness 50"
    for prefix in [
        "set screen brightness to ",
        "set display brightness to ",
        "set the brightness to ",
        "set brightness to ",
        "set brightness ",
        "brightness to ",
        "brightness ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix)
            && let Some(pct) = parse_pct_value(rest)
        {
            return Some(PcAction::SetBrightness(pct));
        }
    }
    // Relative brightness adjust
    for prefix in [
        "increase the brightness by ",
        "increase brightness by ",
        "turn brightness up by ",
        "brightness up by ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix)
            && let Some(d) = parse_delta_value(rest, 10, false)
        {
            return Some(PcAction::AdjustBrightness(d));
        }
    }
    for prefix in [
        "decrease the brightness by ",
        "decrease brightness by ",
        "lower the brightness by ",
        "lower brightness by ",
        "turn brightness down by ",
        "brightness down by ",
    ] {
        if let Some(rest) = cmd.strip_prefix(prefix)
            && let Some(d) = parse_delta_value(rest, 10, true)
        {
            return Some(PcAction::AdjustBrightness(d));
        }
    }
    None
}

/// Match instant local mode-switch, observation toggle, native PC control,
/// non-destructive window management, or agenda voice commands.
/// Window `Close` is intentionally excluded here so it remains confirmation-gated.
pub fn parse_quick_intent(raw: &str) -> Option<QuickIntent> {
    let base = strip_wake_and_politeness(raw);
    let cmd = clean_command(raw);

    if let Some(intent) = match cmd.as_str() {
        "guide mode" | "guide" | "show me" => Some(QuickIntent::SetMode {
            mode: "guide",
            label: "Switched to Guide mode",
        }),
        "drive mode" | "drive" | "do it for me" | "take control" => Some(QuickIntent::SetMode {
            mode: "drive",
            label: "Switched to Drive mode",
        }),
        "background mode" | "background" | "do it silently" => Some(QuickIntent::SetMode {
            mode: "background",
            label: "Switched to Background mode",
        }),
        "dry run" | "dry run mode" | "dry-run" | "practice mode" => Some(QuickIntent::SetMode {
            mode: "dry-run",
            label: "Switched to Dry-run mode",
        }),
        "live mode" | "watch my screen" | "start observing" | "resume observing" => {
            Some(QuickIntent::SetObserving {
                observing: true,
                reason: "Screen observation resumed",
            })
        }
        "stop watching" | "pause observing" | "stop observing" => Some(QuickIntent::SetObserving {
            observing: false,
            reason: "Screen observation paused",
        }),
        // Idempotent volume / mute
        "mute" | "mute volume" | "mute my computer" | "mute audio" | "mute sound" | "mute pc" => {
            Some(QuickIntent::PcControl {
                action: PcAction::SetMuted(true),
            })
        }
        "unmute" | "unmute volume" | "unmute my computer" | "unmute audio" | "unmute sound" | "unmute pc" => {
            Some(QuickIntent::PcControl {
                action: PcAction::SetMuted(false),
            })
        }
        "volume up" | "increase volume" | "louder" => Some(QuickIntent::PcControl {
            action: PcAction::AdjustVolume(10),
        }),
        "volume down" | "decrease volume" | "lower volume" | "quieter" => Some(QuickIntent::PcControl {
            action: PcAction::AdjustVolume(-10),
        }),
        "what is the volume" | "whats the volume" | "what's the volume" | "get volume" | "check volume" => {
            Some(QuickIntent::PcControl {
                action: PcAction::GetVolume,
            })
        }
        // Brightness
        "brightness up" | "increase brightness" | "brighter" => Some(QuickIntent::PcControl {
            action: PcAction::AdjustBrightness(10),
        }),
        "brightness down" | "decrease brightness" | "lower brightness" | "dimmer" => {
            Some(QuickIntent::PcControl {
                action: PcAction::AdjustBrightness(-10),
            })
        }
        "what is the brightness"
        | "whats the brightness"
        | "what's the brightness"
        | "get brightness"
        | "check brightness" => Some(QuickIntent::PcControl {
            action: PcAction::GetBrightness,
        }),
        // Idempotent SMTC media session controls
        "pause"
        | "pause music"
        | "pause video"
        | "pause song"
        | "pause the song"
        | "pause the current song"
        | "pause playback"
        | "pause media" => Some(QuickIntent::PcControl {
            action: PcAction::MediaPause,
        }),
        "resume"
        | "resume music"
        | "resume video"
        | "resume song"
        | "resume the song"
        | "resume playback"
        | "resume media"
        | "unpause"
        | "play music"
        | "play video" => Some(QuickIntent::PcControl {
            action: PcAction::MediaPlay,
        }),
        "play pause" | "toggle playback" | "toggle media" => Some(QuickIntent::PcControl {
            action: PcAction::MediaToggle,
        }),
        "next track" | "next song" | "skip track" | "skip song" => Some(QuickIntent::PcControl {
            action: PcAction::MediaNext,
        }),
        "previous track" | "previous song" | "last track" | "last song" => Some(QuickIntent::PcControl {
            action: PcAction::MediaPrev,
        }),
        "whats playing"
        | "what's playing"
        | "what song is playing"
        | "what is playing"
        | "current song"
        | "now playing" => Some(QuickIntent::PcControl {
            action: PcAction::MediaStatus,
        }),
        "lock pc" | "lock screen" | "lock computer" => Some(QuickIntent::PcControl {
            action: PcAction::LockPc,
        }),
        "check my calendar"
        | "whats on my calendar"
        | "what's on my calendar"
        | "any reminders"
        | "check my reminders"
        | "check my agenda"
        | "check my mail"
        | "today schedule"
        | "todays schedule" => Some(QuickIntent::AgendaQuery),
        _ => None,
    } {
        return Some(intent);
    }

    if let Some(action) = parse_volume_or_brightness(&cmd) {
        return Some(QuickIntent::PcControl { action });
    }

    // Window management checked on `base` so "switch to chrome" keeps "switch to ".
    // Never auto-run `Close` without explicit confirmation.
    if let Some(wc) = crate::window_ctl::parse_window_command(&base)
        && !wc.requires_confirm
    {
        return Some(QuickIntent::WindowControl {
            op: wc.op,
            app: wc.app,
        });
    }
    None
}

/// Detect whether a user command starts watching media / YouTube so Wingsuit can
/// automatically pause screen observation (and resume when called again).
pub fn should_pause_observation_for_media(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    (low.contains("youtube") && (low.contains("play") || low.contains("watch") || low.contains("open")))
        || low.contains("play a video")
        || low.contains("watch a video")
        || low.contains("netflix")
        || low.contains("prime video")
}

/// Execute a native Windows PC control and return a human-readable verified status message.
pub fn execute_pc_control(action: PcAction) -> Result<String, String> {
    match action {
        PcAction::GetVolume => {
            let (vol, muted) = audio_ctl::get_volume()?;
            Ok(if muted {
                format!("Volume is {vol}% (muted).")
            } else {
                format!("Volume is {vol}%.")
            })
        }
        PcAction::SetVolume(pct) => {
            let actual = audio_ctl::set_volume(pct)?;
            Ok(format!("Volume set to {actual}%."))
        }
        PcAction::AdjustVolume(delta) => {
            let actual = audio_ctl::adjust_volume(delta)?;
            Ok(if delta >= 0 {
                format!("Volume increased to {actual}%.")
            } else {
                format!("Volume decreased to {actual}%.")
            })
        }
        PcAction::SetMuted(muted) => {
            let actual = audio_ctl::set_muted(muted)?;
            Ok(if actual {
                "Audio muted.".into()
            } else {
                "Audio unmuted.".into()
            })
        }
        PcAction::GetBrightness => {
            let level = brightness_ctl::get_brightness()?;
            Ok(format!("Brightness is {level}%."))
        }
        PcAction::SetBrightness(pct) => {
            let actual = brightness_ctl::set_brightness(pct)?;
            Ok(format!("Brightness set to {actual}%."))
        }
        PcAction::AdjustBrightness(delta) => {
            let actual = brightness_ctl::adjust_brightness(delta)?;
            Ok(if delta >= 0 {
                format!("Brightness increased to {actual}%.")
            } else {
                format!("Brightness decreased to {actual}%.")
            })
        }
        PcAction::MediaPlay => media_ctl::control(media_ctl::MediaCmd::Play),
        PcAction::MediaPause => media_ctl::control(media_ctl::MediaCmd::Pause),
        PcAction::MediaToggle => media_ctl::control(media_ctl::MediaCmd::Toggle),
        PcAction::MediaNext => media_ctl::control(media_ctl::MediaCmd::Next),
        PcAction::MediaPrev => media_ctl::control(media_ctl::MediaCmd::Previous),
        PcAction::MediaStatus => Ok(media_ctl::describe_now_playing()),
        PcAction::LockPc => {
            Command::new("rundll32.exe")
                .args(["user32.dll,LockWorkStation"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("LockWorkStation failed: {e}"))?;
            Ok("Locked PC.".into())
        }
    }
}

/// Execute a non-destructive native Win32 window action.
pub fn execute_window_control(op: WindowOp, app: &str) -> Result<String, String> {
    if op.requires_confirm() {
        return Err("Closing a window requires explicit confirmation.".into());
    }
    window_ctl::execute(app, op)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_voice_mode_switches_and_controls() {
        assert_eq!(
            parse_quick_intent("Hey Wingsuit, switch to drive mode."),
            Some(QuickIntent::SetMode {
                mode: "drive",
                label: "Switched to Drive mode"
            })
        );
        assert_eq!(
            parse_quick_intent("pause observing"),
            Some(QuickIntent::SetObserving {
                observing: false,
                reason: "Screen observation paused"
            })
        );
        assert_eq!(
            parse_quick_intent("mute volume"),
            Some(QuickIntent::PcControl {
                action: PcAction::SetMuted(true),
            })
        );
        assert_eq!(
            parse_quick_intent("unmute my computer"),
            Some(QuickIntent::PcControl {
                action: PcAction::SetMuted(false),
            })
        );
        assert_eq!(
            parse_quick_intent("check my calendar"),
            Some(QuickIntent::AgendaQuery)
        );
    }

    #[test]
    fn parses_parameterized_volume_brightness_media_and_windows() {
        assert_eq!(
            parse_quick_intent("Set volume to 35%."),
            Some(QuickIntent::PcControl {
                action: PcAction::SetVolume(35),
            })
        );
        assert_eq!(
            parse_quick_intent("increase volume by 10 percent"),
            Some(QuickIntent::PcControl {
                action: PcAction::AdjustVolume(10),
            })
        );
        assert_eq!(
            parse_quick_intent("decrease volume by 15%"),
            Some(QuickIntent::PcControl {
                action: PcAction::AdjustVolume(-15),
            })
        );
        assert_eq!(
            parse_quick_intent("Set brightness to 50%"),
            Some(QuickIntent::PcControl {
                action: PcAction::SetBrightness(50),
            })
        );
        assert_eq!(
            parse_quick_intent("brightness down by 20"),
            Some(QuickIntent::PcControl {
                action: PcAction::AdjustBrightness(-20),
            })
        );
        assert_eq!(
            parse_quick_intent("Pause the current song"),
            Some(QuickIntent::PcControl {
                action: PcAction::MediaPause,
            })
        );
        assert_eq!(
            parse_quick_intent("switch to chrome"),
            Some(QuickIntent::WindowControl {
                op: WindowOp::Focus,
                app: "chrome".into(),
            })
        );
        assert_eq!(
            parse_quick_intent("Hey Wingsuit, snap edge to the left side"),
            Some(QuickIntent::WindowControl {
                op: WindowOp::SnapLeft,
                app: "edge".into(),
            })
        );
        // Close must NEVER auto-execute through quick_ctl (remains confirmation-gated).
        assert_eq!(parse_quick_intent("close chrome"), None);
        assert_eq!(parse_quick_intent("notepad band karo"), None);
    }

    #[test]
    fn detects_media_pause_triggers() {
        assert!(should_pause_observation_for_media("play a lo-fi mix on YouTube"));
        assert!(should_pause_observation_for_media("open youtube"));
        assert!(!should_pause_observation_for_media("open notepad"));
    }
}
