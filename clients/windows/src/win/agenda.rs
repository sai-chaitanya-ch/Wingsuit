//! Read-Only Google Calendar (Zero-GCP secret `.ics` URL) & Gmail Assistant Config.
//!
//! Stores fetched event headers locally in `~/.wingsuit/agenda_cache.json`.
//! Calendar `.ics` URLs and Gmail credentials live exclusively in Windows Credential
//! Manager (never plaintext in JSON or uploaded to any AI model).

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::app::creds;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const ICAL_URL_ACCOUNT: &str = "GOOGLE_CALENDAR_ICAL_URL";
pub const GMAIL_APP_PASSWORD_ACCOUNT: &str = "GMAIL_APP_PASSWORD";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgendaEvent {
    pub summary: String,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub meet_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AgendaConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub gmail_address: String,
    #[serde(default = "default_remind_min")]
    pub reminder_lead_min: u32,
    #[serde(default)]
    pub calendar_browser_id: String,
}

fn default_remind_min() -> u32 {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AgendaSnapshot {
    pub events: Vec<AgendaEvent>,
    pub updated_at: String,
    pub calendar_configured: bool,
    pub gmail_configured: bool,
    pub note: String,
}

pub fn config_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".wingsuit").join("agenda_config.json"))
}

pub fn cache_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".wingsuit").join("agenda_cache.json"))
}

pub fn load_config() -> AgendaConfig {
    let Some(p) = config_path() else {
        return AgendaConfig::default();
    };
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return AgendaConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_config(cfg: &AgendaConfig) -> Result<(), String> {
    let p = config_path().ok_or("Cannot determine user profile directory")?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    let data = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_cached() -> AgendaSnapshot {
    let mut snap: AgendaSnapshot = cache_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    snap.calendar_configured = creds::has_custom(ICAL_URL_ACCOUNT);
    snap.gmail_configured = creds::has_custom(GMAIL_APP_PASSWORD_ACCOUNT);
    snap
}

/// Minimal RFC 5545 `.ics` VEVENT parser (handles line unfolding, SUMMARY, DTSTART, DTEND, LOCATION, Meet/Zoom links).
pub fn parse_ics_events(ics: &str, max_items: usize) -> Vec<AgendaEvent> {
    // Unfold RFC 5545 continuation lines (CRLF/LF followed by space or tab).
    let mut unfolded = Vec::<String>::new();
    for raw in ics.lines() {
        let line = raw.trim_end_matches('\r');
        if (line.starts_with(' ') || line.starts_with('\t')) && !unfolded.is_empty() {
            if let Some(last) = unfolded.last_mut() {
                last.push_str(line.trim_start());
            }
        } else {
            unfolded.push(line.to_string());
        }
    }

    let mut events = Vec::new();
    let mut cur: Option<AgendaEvent> = None;
    for line in unfolded {
        if line == "BEGIN:VEVENT" {
            cur = Some(AgendaEvent {
                summary: String::new(),
                start: String::new(),
                end: String::new(),
                location: String::new(),
                meet_url: String::new(),
            });
            continue;
        }
        if line == "END:VEVENT" {
            if let Some(ev) = cur.take()
                && !ev.summary.is_empty()
            {
                events.push(ev);
                if events.len() >= max_items {
                    break;
                }
            }
            continue;
        }
        if let Some(ev) = cur.as_mut()
            && let Some((k, v)) = line.split_once(':')
        {
            let key = k.split(';').next().unwrap_or(k).to_ascii_uppercase();
            let val = v.replace("\\,", ",").replace("\\n", " ").trim().to_string();
            match key.as_str() {
                "SUMMARY" => ev.summary = val,
                "DTSTART" => ev.start = format_ics_dt(&val),
                "DTEND" => ev.end = format_ics_dt(&val),
                "LOCATION" => {
                    if is_safe_meeting_url(&val) {
                        ev.meet_url = val.clone();
                    }
                    ev.location = val;
                }
                "DESCRIPTION" | "URL" if ev.meet_url.is_empty() => {
                    for tok in val.split_whitespace() {
                        if is_safe_meeting_url(tok) {
                            ev.meet_url = tok.to_string();
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    events
}

fn format_ics_dt(raw: &str) -> String {
    // e.g. `20261227T143000Z` -> `2026-12-27 14:30Z`, `20261227` -> `2026-12-27`
    let b = raw.as_bytes();
    if b.len() >= 13 && b[8] == b'T' {
        let suffix = if raw.ends_with('Z') { "Z" } else { "" };
        format!(
            "{}-{}-{} {}:{}{}",
            &raw[0..4],
            &raw[4..6],
            &raw[6..8],
            &raw[9..11],
            &raw[11..13],
            suffix
        )
    } else if b.len() >= 8 {
        format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8])
    } else {
        raw.to_string()
    }
}

/// Fetch Google Calendar `.ics` feed securely using PowerShell Invoke-RestMethod (system TLS).
pub fn refresh_cached_agenda() -> Result<AgendaSnapshot, String> {
    let cal_ok = creds::has_custom(ICAL_URL_ACCOUNT);
    let gmail_ok = creds::has_custom(GMAIL_APP_PASSWORD_ACCOUNT);
    let mut events = Vec::new();
    let note;

    if let Some(url) = creds::read_custom(ICAL_URL_ACCOUNT) {
        if !url.starts_with("https://") {
            return Err("Google Calendar iCal URL must start with https://".into());
        }
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "$u = $env:WS_ICAL_URL; (Invoke-RestMethod -Uri $u -TimeoutSec 12)",
            ])
            .env("WS_ICAL_URL", &url)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Calendar fetch failed: {e}"))?;
        if !out.status.success() {
            return Err("Could not fetch Google Calendar feed (check secret .ics URL).".into());
        }
        let body = String::from_utf8_lossy(&out.stdout);
        events = parse_ics_events(&body, 15);
        note = format!("Loaded {} calendar event(s) (read-only).", events.len());
    } else {
        note = "Add your secret Google Calendar .ics URL in Settings → Connected Accounts.".into();
    }

    let snap = AgendaSnapshot {
        events,
        updated_at: format!("{:?}", std::time::SystemTime::now()),
        calendar_configured: cal_ok,
        gmail_configured: gmail_ok,
        note,
    };
    if let Some(p) = cache_path() {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(data) = serde_json::to_string_pretty(&snap) {
            let _ = std::fs::write(&p, data);
        }
    }
    Ok(snap)
}

/// Format a crisp spoken/toast summary for voice queries like "Check my calendar".
pub fn spoken_summary(snap: &AgendaSnapshot) -> String {
    if !snap.calendar_configured {
        return "Google Calendar is not connected yet. Add your secret .ics URL in Settings → Connected Accounts."
            .into();
    }
    if snap.events.is_empty() {
        return "You have no upcoming calendar events cached right now.".into();
    }
    let first = &snap.events[0];
    if snap.events.len() == 1 {
        format!("You have 1 upcoming event: {} at {}.", first.summary, first.start)
    } else {
        format!(
            "You have {} upcoming events. Next: {} at {}.",
            snap.events.len(),
            first.summary,
            first.start
        )
    }
}

/// Accept only `https://` Google Meet or Zoom links (blocks `javascript:` / fake hosts / quotes).
pub fn is_safe_meeting_url(raw: &str) -> bool {
    let Ok(clean) = crate::routing::sanitize_url(raw) else {
        return false;
    };
    let low = clean.to_ascii_lowercase();
    if low.starts_with("https://meet.google.com/") {
        return true;
    }
    if let Some(host) = crate::routing::extract_host(&clean)
        && low.starts_with("https://")
        && (host == "zoom.us" || host.ends_with(".zoom.us"))
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_folded_ics_vevent_and_meet_url() {
        let sample = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Weekly Sync\r\n with Team\r\nDTSTART:20261228T093000Z\r\nDTEND:20261228T100000Z\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let evs = parse_ics_events(sample, 10);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].summary, "Weekly Syncwith Team");
        assert_eq!(evs[0].start, "2026-12-28 09:30Z");
        assert_eq!(evs[0].meet_url, "https://meet.google.com/abc-defg-hij");
    }

    #[test]
    fn rejects_unsafe_or_spoofed_meeting_urls() {
        assert!(is_safe_meeting_url("https://meet.google.com/abc-defg-hij"));
        assert!(is_safe_meeting_url("https://us02web.zoom.us/j/123456789"));
        assert!(!is_safe_meeting_url("javascript://zoom.us/%0aalert(1)"));
        assert!(!is_safe_meeting_url("https://evil.com/zoom.us/j/123"));
        assert!(!is_safe_meeting_url("https://meet.google.com/a');alert(1)//"));
        assert!(!is_safe_meeting_url("http://zoom.us/j/123"));
    }
}
