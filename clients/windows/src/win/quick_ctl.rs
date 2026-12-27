//! Fast zero-LLM local voice mode switching, PC quick controls, agenda queries,
//! and smart media/YouTube screen-observation auto-pause rules (`< 1ms`).

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_VOLUME_DOWN, VK_VOLUME_MUTE,
    VK_VOLUME_UP, keybd_event,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickIntent {
    SetMode { mode: &'static str, label: &'static str },
    SetObserving { observing: bool, reason: &'static str },
    PcControl { action: PcAction, label: &'static str },
    AgendaQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcAction {
    MuteToggle,
    VolumeUp,
    VolumeDown,
    PlayPause,
    NextTrack,
    PrevTrack,
    LockPc,
}

fn clean_command(raw: &str) -> String {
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
        "switch to",
        "change to",
        "go to",
        "turn on",
        "enable",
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

/// Match instant local mode-switch, observation toggle, PC control, or agenda voice commands.
pub fn parse_quick_intent(raw: &str) -> Option<QuickIntent> {
    let cmd = clean_command(raw);
    match cmd.as_str() {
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
        "mute" | "mute volume" | "unmute" | "unmute volume" => Some(QuickIntent::PcControl {
            action: PcAction::MuteToggle,
            label: "Toggled system mute",
        }),
        "volume up" | "louder" => Some(QuickIntent::PcControl {
            action: PcAction::VolumeUp,
            label: "Volume increased",
        }),
        "volume down" | "quieter" => Some(QuickIntent::PcControl {
            action: PcAction::VolumeDown,
            label: "Volume decreased",
        }),
        "play pause" | "pause video" | "resume video" | "play video" | "pause music" => {
            Some(QuickIntent::PcControl {
                action: PcAction::PlayPause,
                label: "Toggled media playback",
            })
        }
        "next track" | "next song" | "skip track" => Some(QuickIntent::PcControl {
            action: PcAction::NextTrack,
            label: "Skipped to next track",
        }),
        "previous track" | "previous song" | "last track" => Some(QuickIntent::PcControl {
            action: PcAction::PrevTrack,
            label: "Went to previous track",
        }),
        "lock pc" | "lock screen" | "lock computer" => Some(QuickIntent::PcControl {
            action: PcAction::LockPc,
            label: "Locked PC",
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
    }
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

fn tap_vk(vk: u8) {
    // SAFETY: sends a single standard media/volume virtual key press + release.
    unsafe {
        keybd_event(vk, 0, Default::default(), 0);
        keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
    }
}

pub fn execute_pc_control(action: PcAction) -> Result<(), String> {
    match action {
        PcAction::MuteToggle => tap_vk(VK_VOLUME_MUTE.0 as u8),
        PcAction::VolumeUp => {
            tap_vk(VK_VOLUME_UP.0 as u8);
            tap_vk(VK_VOLUME_UP.0 as u8);
        }
        PcAction::VolumeDown => {
            tap_vk(VK_VOLUME_DOWN.0 as u8);
            tap_vk(VK_VOLUME_DOWN.0 as u8);
        }
        PcAction::PlayPause => tap_vk(VK_MEDIA_PLAY_PAUSE.0 as u8),
        PcAction::NextTrack => tap_vk(VK_MEDIA_NEXT_TRACK.0 as u8),
        PcAction::PrevTrack => tap_vk(VK_MEDIA_PREV_TRACK.0 as u8),
        PcAction::LockPc => {
            Command::new("rundll32.exe")
                .args(["user32.dll,LockWorkStation"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("LockWorkStation failed: {e}"))?;
        }
    }
    Ok(())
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
                action: PcAction::MuteToggle,
                label: "Toggled system mute"
            })
        );
        assert_eq!(
            parse_quick_intent("check my calendar"),
            Some(QuickIntent::AgendaQuery)
        );
    }

    #[test]
    fn detects_media_pause_triggers() {
        assert!(should_pause_observation_for_media("play a lo-fi mix on YouTube"));
        assert!(should_pause_observation_for_media("open youtube"));
        assert!(!should_pause_observation_for_media("open notepad"));
    }
}
