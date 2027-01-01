//! Native Windows GlobalSystemMediaTransportControls (SMTC) integration for
//! idempotent Pause/Play/Next/Previous and now-playing inspection. Falls back
//! to `VK_MEDIA_*` only when no active SMTC session accepts the action.

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, keybd_event,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    pub app_id: String,
    pub title: String,
    pub artist: String,
    pub status: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCmd {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
}

fn status_label(status: PlaybackStatus) -> &'static str {
    match status {
        PlaybackStatus::Playing => "Playing",
        PlaybackStatus::Paused => "Paused",
        PlaybackStatus::Stopped => "Stopped",
        PlaybackStatus::Changing => "Changing",
        PlaybackStatus::Opened => "Opened",
        PlaybackStatus::Closed => "Closed",
        _ => "Unknown",
    }
}

fn short_app(app_id: &str) -> String {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return "media player".into();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("brave") {
        "Brave".into()
    } else if lower.contains("chrome") {
        "Chrome".into()
    } else if lower.contains("msedge") || lower.contains("edge") {
        "Edge".into()
    } else if lower.contains("spotify") {
        "Spotify".into()
    } else if lower.contains("firefox") {
        "Firefox".into()
    } else {
        trimmed
            .rsplit(['\\', '/', '.'])
            .find(|p| !p.is_empty() && !p.eq_ignore_ascii_case("exe"))
            .unwrap_or(trimmed)
            .to_string()
    }
}

fn session_manager() -> Result<GlobalSystemMediaTransportControlsSessionManager, String> {
    let op = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .map_err(|e| format!("Media session manager unavailable: {e}"))?;
    op.join().map_err(|e| format!("Media session query failed: {e}"))
}

/// Inspect the current active Windows media session (app, track, artist, status).
pub fn current_session() -> Option<MediaInfo> {
    let mgr = session_manager().ok()?;
    let session = mgr.GetCurrentSession().ok()?;
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| short_app(&s.to_string()))
        .unwrap_or_else(|_| "media player".into());
    let status = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(status_label)
        .unwrap_or("Unknown");
    let (title, artist) = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .map(|props| {
            let t = props.Title().map(|s| s.to_string()).unwrap_or_default();
            let a = props.Artist().map(|s| s.to_string()).unwrap_or_default();
            (t.trim().to_string(), a.trim().to_string())
        })
        .unwrap_or_default();
    Some(MediaInfo {
        app_id,
        title,
        artist,
        status,
    })
}

pub fn describe_now_playing() -> String {
    match current_session() {
        Some(info) if !info.title.is_empty() && !info.artist.is_empty() => {
            format!("{} '{}' by {} ({}).", info.status, info.title, info.artist, info.app_id)
        }
        Some(info) if !info.title.is_empty() => {
            format!("{} '{}' ({}).", info.status, info.title, info.app_id)
        }
        Some(info) => format!("Media status: {} ({}).", info.status, info.app_id),
        None => "No active media session.".into(),
    }
}

fn tap_vk(vk: u8) {
    // SAFETY: sends one standard hardware media virtual key press + release.
    unsafe {
        keybd_event(vk, 0, Default::default(), 0);
        keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
    }
}

/// Control playback idempotently through SMTC; falls back to `VK_MEDIA_*` only if no session handles it.
pub fn control(cmd: MediaCmd) -> Result<String, String> {
    if let Ok(mgr) = session_manager()
        && let Ok(session) = mgr.GetCurrentSession()
    {
        let app = session
            .SourceAppUserModelId()
            .map(|s| short_app(&s.to_string()))
            .unwrap_or_else(|_| "media player".into());
        let status = session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).ok();
        let track = session
            .TryGetMediaPropertiesAsync()
            .and_then(|op| op.join())
            .and_then(|p| p.Title())
            .map(|s| s.to_string().trim().to_string())
            .unwrap_or_default();
        let track_suffix = if track.is_empty() {
            format!(" ({app})")
        } else {
            format!(" '{track}' ({app})")
        };

        // Already in the desired state -> true idempotency!
        if cmd == MediaCmd::Pause && status == Some(PlaybackStatus::Paused) {
            return Ok(format!("Already paused{track_suffix}."));
        }
        if cmd == MediaCmd::Play && status == Some(PlaybackStatus::Playing) {
            return Ok(format!("Already playing{track_suffix}."));
        }

        let ok = match cmd {
            MediaCmd::Play => session.TryPlayAsync().and_then(|op| op.join()).unwrap_or(false),
            MediaCmd::Pause => session.TryPauseAsync().and_then(|op| op.join()).unwrap_or(false),
            MediaCmd::Toggle => session
                .TryTogglePlayPauseAsync()
                .and_then(|op| op.join())
                .unwrap_or(false),
            MediaCmd::Next => session.TrySkipNextAsync().and_then(|op| op.join()).unwrap_or(false),
            MediaCmd::Previous => session.TrySkipPreviousAsync().and_then(|op| op.join()).unwrap_or(false),
        };
        if ok {
            let verb = match cmd {
                MediaCmd::Play => "Resumed",
                MediaCmd::Pause => "Paused",
                MediaCmd::Toggle => "Toggled playback for",
                MediaCmd::Next => "Skipped to next track in",
                MediaCmd::Previous => "Went to previous track in",
            };
            return match cmd {
                MediaCmd::Next | MediaCmd::Previous => Ok(format!("{verb} {app}.")),
                _ => Ok(format!("{verb}{track_suffix}.")),
            };
        }
    }

    // Fallback when no SMTC session exists or player ignores SMTC commands.
    match cmd {
        MediaCmd::Play | MediaCmd::Pause | MediaCmd::Toggle => {
            tap_vk(VK_MEDIA_PLAY_PAUSE.0 as u8);
            Ok("Sent media play/pause key (no active media session reported).".into())
        }
        MediaCmd::Next => {
            tap_vk(VK_MEDIA_NEXT_TRACK.0 as u8);
            Ok("Sent next track key.".into())
        }
        MediaCmd::Previous => {
            tap_vk(VK_MEDIA_PREV_TRACK.0 as u8);
            Ok("Sent previous track key.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_app_formats_common_aumids() {
        assert_eq!(short_app("Brave.exe"), "Brave");
        assert_eq!(short_app("Chrome._crx_abc"), "Chrome");
        assert_eq!(short_app("MSEdge"), "Edge");
        assert_eq!(short_app("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(short_app(""), "media player");
    }
}
