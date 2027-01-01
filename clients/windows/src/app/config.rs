//! Non-secret GUI configuration (`~/.config/wingsuit/config.toml`) and
//! persistent task history (`~/.wingsuit/ui-history.json`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingsuit_client_core::consent;

use super::hotkey::{DEFAULT_HOTKEY, DEFAULT_VOICE_HOTKEY};

const MAX_HISTORY: usize = 100;
pub const MAX_SESSION_MEMORY_CHARS: usize = 2000;
pub const DEFAULT_OPENAI_COMPATIBLE_BASE_URL: &str = "http://localhost:8000/v1";
pub const DEFAULT_OMNIROUTE_BASE_URL: &str = "http://localhost:20128/v1";
pub const DEFAULT_OLLAMA_BASE_URL: &str = "http://localhost:11434/v1";
pub const DEFAULT_LMSTUDIO_BASE_URL: &str = "http://localhost:1234/v1";
pub const DEFAULT_WHISPER_LOCAL_BASE_URL: &str = "http://127.0.0.1:8178/v1";

pub const DEFAULT_HOTKEY_NOTE: &str = "Ctrl+Alt+Space";
pub const DEFAULT_WINDOW_WIDTH: i32 = 1240;
pub const DEFAULT_WINDOW_HEIGHT: i32 = 760;

fn default_hotkey() -> String {
    DEFAULT_HOTKEY.to_string()
}

fn default_voice_hotkey() -> String {
    DEFAULT_VOICE_HOTKEY.to_string()
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_true() -> bool {
    true
}

fn default_tts_rate_pct() -> u32 {
    100
}

fn default_tts_volume() -> u32 {
    100
}

fn default_window_width() -> i32 {
    DEFAULT_WINDOW_WIDTH
}

fn default_window_height() -> i32 {
    DEFAULT_WINDOW_HEIGHT
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    pub provider: String,
    pub decider: String,
    pub stt: String,
    #[serde(default)]
    pub stt_language: String,
    pub drive_allowed: bool,
    #[serde(default)]
    pub openai_compatible_base_url: String,
    #[serde(default)]
    pub omniroute_base_url: String,
    #[serde(default)]
    pub ollama_base_url: String,
    #[serde(default)]
    pub lmstudio_base_url: String,
    #[serde(default)]
    pub whisper_local_base_url: String,
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    #[serde(default = "default_voice_hotkey")]
    pub voice_hotkey: String,
    #[serde(default)]
    pub voice_auto_run: bool,
    #[serde(default)]
    pub speech_output: bool,
    #[serde(default)]
    pub tts_voice: String,
    #[serde(default = "default_tts_rate_pct")]
    pub tts_rate_pct: u32,
    #[serde(default = "default_tts_volume")]
    pub tts_volume: u32,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default = "default_true")]
    pub remember_window_size: bool,
    #[serde(default = "default_window_width")]
    pub window_width: i32,
    #[serde(default = "default_window_height")]
    pub window_height: i32,
    #[serde(default = "default_true")]
    pub app_launch_enabled: bool,
    #[serde(default)]
    pub confirm_app_launch: bool,
    #[serde(default = "default_true")]
    pub app_notes: bool,
    #[serde(default = "default_true")]
    pub overlay_enabled: bool,
    #[serde(default = "default_live_provider")]
    pub live_provider: String,
    #[serde(default = "default_true")]
    pub live_speak: bool,
    #[serde(default)]
    pub wake_word_enabled: bool,
    #[serde(default = "default_wake_phrase")]
    pub wake_phrase: String,
    #[serde(default = "default_true")]
    pub wake_stay_hidden: bool,
    #[serde(default)]
    pub companion_x: Option<i32>,
    #[serde(default)]
    pub companion_y: Option<i32>,
    #[serde(default = "default_companion_size")]
    pub companion_size: i32,
    #[serde(default = "default_companion_mascot")]
    pub companion_mascot: String,
    #[serde(default = "default_true")]
    pub companion_edge_snap: bool,
}

fn default_companion_size() -> i32 {
    144
}

fn default_companion_mascot() -> String {
    "wingsuit-orb".to_string()
}

pub fn normalize_companion_mascot(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "aurora-prism" => "aurora-prism".to_string(),
        "ember-spark" => "ember-spark".to_string(),
        _ => "wingsuit-orb".to_string(),
    }
}

pub fn clamp_companion_size(raw: i32) -> i32 {
    raw.clamp(96, 240)
}

fn default_live_provider() -> String {
    "gemini-live:gemini-live-1".to_string()
}

fn default_wake_phrase() -> String {
    "hey wingsuit".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            provider: "openrouter:anthropic/claude-haiku-5.5".into(),
            decider: "openai:gpt-6-luna".into(),
            stt: "windows-native:sapi".into(),
            stt_language: String::new(),
            drive_allowed: false,
            openai_compatible_base_url: String::new(),
            omniroute_base_url: String::new(),
            ollama_base_url: String::new(),
            lmstudio_base_url: String::new(),
            whisper_local_base_url: String::new(),
            hotkey: default_hotkey(),
            voice_hotkey: default_voice_hotkey(),
            voice_auto_run: false,
            speech_output: false,
            tts_voice: String::new(),
            tts_rate_pct: default_tts_rate_pct(),
            tts_volume: default_tts_volume(),
            theme: default_theme(),
            always_on_top: true,
            remember_window_size: true,
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            app_launch_enabled: true,
            confirm_app_launch: false,
            app_notes: true,
            overlay_enabled: true,
            live_provider: default_live_provider(),
            live_speak: true,
            wake_word_enabled: false,
            wake_phrase: default_wake_phrase(),
            wake_stay_hidden: true,
            companion_x: None,
            companion_y: None,
            companion_size: default_companion_size(),
            companion_mascot: default_companion_mascot(),
            companion_edge_snap: true,
        }
    }
}

/// Valid STT backend prefixes accepted by Wingsuit (`windows-native:sapi` runs
/// 100% locally in Rust/Win32; the rest are accepted by `src/wingsuit/audio/stt.py:make_stt`).
pub const VALID_STT_VENDORS: &[&str] = &[
    "windows-native",
    "openai",
    "gemini",
    "whisper-local",
    "whisper",
    "parakeet",
    "canary",
    "deepseek",
    "openai-compatible",
    "groq",
    "fake",
];

/// Normalize and auto-migrate legacy/invalid STT specs (such as `stt = "on"`).
pub fn normalize_stt_spec(raw: &str, _provider_hint: &str) -> String {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    if low == "off" {
        return "off".to_string();
    }
    if low == "windows-native" || low == "local" || low == "sapi" || low == "windows-native:sapi" {
        return "windows-native:sapi".to_string();
    }
    if let Some((vendor, model)) = trimmed.split_once(':') {
        let v = vendor.trim().to_ascii_lowercase();
        let m = model.trim();
        if VALID_STT_VENDORS.contains(&v.as_str()) && !m.is_empty() {
            return format!("{v}:{m}");
        }
    }
    // Default legacy/invalid values to 100% local offline Windows STT (zero quota / zero HTTP 429).
    "windows-native:sapi".to_string()
}

pub fn normalize_wake_phrase(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        default_wake_phrase()
    } else {
        cleaned.chars().take(48).collect()
    }
}

pub fn normalize_theme(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dark" => "dark".into(),
        "oled" => "oled".into(),
        "light" => "light".into(),
        _ => "system".into(),
    }
}

pub fn normalize_stt_language(raw: &str) -> String {
    let cleaned = raw.trim().replace('_', "-");
    let low = cleaned.to_ascii_lowercase();
    match low.as_str() {
        "" | "auto" | "detect" => String::new(),
        "hi-latn" | "hinglish" => "hi-Latn".into(),
        "en" | "en-us" | "en-gb" | "en-in" => "en".into(),
        "hi" | "hi-in" => "hi".into(),
        other => other
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(16)
            .collect(),
    }
}

pub fn clamp_tts_rate_pct(raw: u32) -> u32 {
    raw.clamp(50, 200)
}

pub fn clamp_tts_volume(raw: u32) -> u32 {
    raw.min(100)
}

pub fn clamp_window_dims(w: i32, h: i32) -> (i32, i32) {
    (w.clamp(540, 1600), h.clamp(420, 1200))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHttpUrl {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub base_path: String,
}

pub fn parse_http_url(raw: &str) -> Result<ParsedHttpUrl, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else if let Some((scheme, _)) = trimmed.split_once("://") {
        return Err(format!("Unsupported URL scheme '{scheme}'; use http:// or https://."));
    } else {
        return Err("Base URL must start with http:// or https://.".into());
    };
    let (authority, path_raw) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if path_raw.contains('?') || path_raw.contains('#') {
        return Err("Base URL cannot include a query string or fragment.".into());
    }
    if authority.is_empty() {
        return Err("Base URL is missing a host.".into());
    }
    if authority.contains('@') {
        return Err("Base URL must not contain embedded credentials.".into());
    }
    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((h, tail)) = after_open.split_once(']') else {
            return Err("Invalid IPv6 host in base URL.".into());
        };
        let p = if tail.is_empty() {
            if is_https { 443 } else { 80 }
        } else if let Some(port_s) = tail.strip_prefix(':') {
            port_s
                .parse::<u16>()
                .map_err(|_| "Invalid port in base URL.".to_string())?
        } else {
            return Err("Invalid host/port in base URL.".into());
        };
        (h.to_string(), p)
    } else if let Some((h, port_s)) = authority.rsplit_once(':') {
        let p = port_s
            .parse::<u16>()
            .map_err(|_| "Invalid port in base URL.".to_string())?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), if is_https { 443 } else { 80 })
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("Base URL has an invalid host.".into());
    }
    if port == 0 {
        return Err("Base URL port must be 1..65535.".into());
    }
    let cleartext_ok = std::env::var("WINGSUIT_ALLOW_CLEARTEXT_BASE_URL").is_ok_and(|v| v == "1");
    if !is_https && !is_loopback_host(&host) && !cleartext_ok {
        return Err(format!(
            "Cleartext http:// is only allowed for loopback hosts (localhost / 127.0.0.1); use https:// for '{host}'."
        ));
    }
    Ok(ParsedHttpUrl {
        is_https,
        host,
        port,
        base_path: path_raw.trim_end_matches('/').to_string(),
    })
}

pub fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let _ = parse_http_url(trimmed)?;
    Ok(trimmed.to_string())
}

pub fn is_loopback_url(raw: &str) -> bool {
    parse_http_url(raw).is_ok_and(|p| is_loopback_host(&p.host))
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_matches(|c| c == '[' || c == ']').trim_end_matches('.');
    h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepRecord {
    pub cmd_id: String,
    pub line: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskHistoryItem {
    pub id: String,
    pub title: String,
    pub mode: String,
    pub target_app: Option<String>,
    pub started_ms: u64,
    pub duration_ms: u64,
    pub landed: bool,
    #[serde(default)]
    pub outcome: String,
    pub summary: String,
    pub steps: Vec<StepRecord>,
}

pub fn config_path() -> Option<PathBuf> {
    Some(
        consent::home_dir()?
            .join(".config")
            .join("wingsuit")
            .join("config.toml"),
    )
}

pub fn history_path() -> Option<PathBuf> {
    Some(consent::home_dir()?.join(".wingsuit").join("ui-history.json"))
}

pub fn session_memory_path() -> Option<PathBuf> {
    Some(consent::home_dir()?.join(".wingsuit").join("session-memory.txt"))
}

pub fn readiness_path() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(local).join("Wingsuit").join("readiness.json"));
    }
    Some(
        consent::home_dir()?
            .join("AppData")
            .join("Local")
            .join("Wingsuit")
            .join("readiness.json"),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadinessReport {
    pub version: u32,
    pub platform: String,
    pub checked_at: String,
    pub app_path: String,
    pub capture_ready: bool,
    pub uia_ready: bool,
    pub microphone: String,
    pub brain_status: String,
    pub provider: String,
    pub model_key: String,
    pub app_notes_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talk_shortcut_problem: Option<String>,
    pub problems: Vec<String>,
}

pub fn write_readiness_to(path: &Path, report: &ReadinessReport) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("cannot create readiness folder: {e}"))?;
    }
    let json = serde_json::to_string_pretty(report).map_err(|e| format!("serialize readiness: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("write readiness: {e}"))
}

pub fn load_session_memory_from(path: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    text.trim().chars().take(MAX_SESSION_MEMORY_CHARS).collect()
}

pub fn save_session_memory_to(path: &Path, text: &str) -> Result<String, String> {
    let capped: String = text.trim().chars().take(MAX_SESSION_MEMORY_CHARS).collect();
    if capped.is_empty() {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(String::new()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
            Err(e) => return Err(format!("cannot clear session memory: {e}")),
        }
    }
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("cannot create data folder: {e}"))?;
    }
    std::fs::write(path, &capped).map_err(|e| format!("cannot save session memory: {e}"))?;
    Ok(capped)
}

pub fn load_config_from(path: &Path) -> AppConfig {
    let mut cfg = AppConfig::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return cfg;
    };
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = strip_inline_comment(v).trim();
        if section.is_empty() {
            match key {
                "provider" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.provider = s;
                    }
                }
                "decider" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.decider = s;
                    }
                }
                "stt" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.stt = s;
                    }
                }
                "stt_language" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.stt_language = normalize_stt_language(&s);
                    }
                }
                "live_provider" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.live_provider = s;
                    }
                }
                "drive_allowed" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.drive_allowed = b;
                    }
                }
                "app_notes" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.app_notes = b;
                    }
                }
                _ => {}
            }
        } else if section == "base_urls" {
            match key {
                "openai-compatible" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.openai_compatible_base_url = s;
                    }
                }
                "omniroute" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.omniroute_base_url = s;
                    }
                }
                "ollama" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.ollama_base_url = s;
                    }
                }
                "lmstudio" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.lmstudio_base_url = s;
                    }
                }
                "whisper-local" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.whisper_local_base_url = s;
                    }
                }
                _ => {}
            }
        } else if section == "windows_ui" {
            match key {
                "hotkey" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.hotkey = s;
                    }
                }
                "voice_hotkey" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.voice_hotkey = s;
                    }
                }
                "voice_auto_run" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.voice_auto_run = b;
                    }
                }
                "speech_output" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.speech_output = b;
                    }
                }
                "tts_voice" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.tts_voice = s;
                    }
                }
                "tts_rate_pct" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.tts_rate_pct = clamp_tts_rate_pct(n);
                    }
                }
                "tts_volume" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.tts_volume = clamp_tts_volume(n);
                    }
                }
                "theme" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.theme = normalize_theme(&s);
                    }
                }
                "always_on_top" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.always_on_top = b;
                    }
                }
                "remember_window_size" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.remember_window_size = b;
                    }
                }
                "window_width" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.window_width = n.clamp(540, 1600);
                    }
                }
                "window_height" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.window_height = n.clamp(420, 1200);
                    }
                }
                "app_launch_enabled" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.app_launch_enabled = b;
                    }
                }
                "confirm_app_launch" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.confirm_app_launch = b;
                    }
                }
                "overlay_enabled" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.overlay_enabled = b;
                    }
                }
                "live_speak" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.live_speak = b;
                    }
                }
                "wake_word_enabled" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.wake_word_enabled = b;
                    }
                }
                "wake_phrase" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.wake_phrase = normalize_wake_phrase(&s);
                    }
                }
                "wake_stay_hidden" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.wake_stay_hidden = b;
                    }
                }
                "companion_x" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.companion_x = Some(n);
                    }
                }
                "companion_y" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.companion_y = Some(n);
                    }
                }
                "companion_size" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.companion_size = clamp_companion_size(n);
                    }
                }
                "companion_mascot" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.companion_mascot = normalize_companion_mascot(&s);
                    }
                }
                "companion_edge_snap" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.companion_edge_snap = b;
                    }
                }
                _ => {}
            }
        }
    }
    // Auto-migrate legacy/invalid `stt` values (e.g. `stt = "on"`).
    cfg.stt = normalize_stt_spec(&cfg.stt, &cfg.provider);
    cfg.wake_phrase = normalize_wake_phrase(&cfg.wake_phrase);
    cfg
}

/// Update root config, `[base_urls]`, and `[windows_ui]` in `config.toml`
/// without clobbering user comments or unrelated `[section]` tables.
pub fn save_config_to(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let norm_compat = validate_base_url(&cfg.openai_compatible_base_url)?;
    let norm_omniroute = validate_base_url(&cfg.omniroute_base_url)?;
    let norm_ollama = validate_base_url(&cfg.ollama_base_url)?;
    let norm_lmstudio = validate_base_url(&cfg.lmstudio_base_url)?;
    let norm_whisper = validate_base_url(&cfg.whisper_local_base_url)?;
    let norm_theme = normalize_theme(&cfg.theme);
    let norm_lang = normalize_stt_language(&cfg.stt_language);
    let norm_stt = normalize_stt_spec(&cfg.stt, &cfg.provider);
    let norm_wake = normalize_wake_phrase(&cfg.wake_phrase);
    let norm_rate_pct = clamp_tts_rate_pct(cfg.tts_rate_pct);
    let norm_volume = clamp_tts_volume(cfg.tts_volume);
    let (norm_w, norm_h) = clamp_window_dims(cfg.window_width, cfg.window_height);
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("cannot create config folder: {e}"))?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut header_lines: Vec<String> = Vec::new();
    let mut tail_lines: Vec<String> = Vec::new();
    let mut in_root = true;
    let managed_root = [
        "provider",
        "decider",
        "stt",
        "stt_language",
        "live_provider",
        "drive_allowed",
        "app_notes",
    ];
    let managed_urls = ["openai-compatible", "omniroute", "ollama", "lmstudio", "whisper-local"];
    let managed_ui = [
        "hotkey",
        "voice_hotkey",
        "voice_auto_run",
        "speech_output",
        "tts_voice",
        "tts_rate_pct",
        "tts_volume",
        "theme",
        "always_on_top",
        "remember_window_size",
        "window_width",
        "window_height",
        "app_launch_enabled",
        "confirm_app_launch",
        "overlay_enabled",
        "live_speak",
        "wake_word_enabled",
        "wake_phrase",
        "wake_stay_hidden",
        "companion_x",
        "companion_y",
        "companion_size",
        "companion_mascot",
        "companion_edge_snap",
    ];
    for line in existing.lines() {
        let trimmed = line.trim();
        if in_root && trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_root = false;
        }
        if in_root {
            if let Some((k, _)) = trimmed.split_once('=')
                && !trimmed.starts_with('#')
                && managed_root.contains(&k.trim())
            {
                continue;
            }
            header_lines.push(line.to_string());
        } else {
            tail_lines.push(line.to_string());
        }
    }

    let emit_urls = |dst: &mut Vec<String>, wrote: &mut bool| {
        if *wrote {
            return;
        }
        for (k, v) in [
            ("openai-compatible", &norm_compat),
            ("omniroute", &norm_omniroute),
            ("ollama", &norm_ollama),
            ("lmstudio", &norm_lmstudio),
            ("whisper-local", &norm_whisper),
        ] {
            if !v.is_empty() {
                dst.push(format!("{k} = {}", format_toml_string(v)));
            }
        }
        *wrote = true;
    };

    let emit_ui = |dst: &mut Vec<String>, wrote: &mut bool| {
        if *wrote {
            return;
        }
        dst.push(format!("hotkey = {}", format_toml_string(&cfg.hotkey)));
        dst.push(format!("voice_hotkey = {}", format_toml_string(&cfg.voice_hotkey)));
        dst.push(format!("voice_auto_run = {}", cfg.voice_auto_run));
        dst.push(format!("speech_output = {}", cfg.speech_output));
        dst.push(format!("tts_voice = {}", format_toml_string(&cfg.tts_voice)));
        dst.push(format!("tts_rate_pct = {norm_rate_pct}"));
        dst.push(format!("tts_volume = {norm_volume}"));
        dst.push(format!("theme = {}", format_toml_string(&norm_theme)));
        dst.push(format!("always_on_top = {}", cfg.always_on_top));
        dst.push(format!("remember_window_size = {}", cfg.remember_window_size));
        dst.push(format!("window_width = {norm_w}"));
        dst.push(format!("window_height = {norm_h}"));
        dst.push(format!("app_launch_enabled = {}", cfg.app_launch_enabled));
        dst.push(format!("confirm_app_launch = {}", cfg.confirm_app_launch));
        dst.push(format!("overlay_enabled = {}", cfg.overlay_enabled));
        dst.push(format!("live_speak = {}", cfg.live_speak));
        dst.push(format!("wake_word_enabled = {}", cfg.wake_word_enabled));
        dst.push(format!("wake_phrase = {}", format_toml_string(&norm_wake)));
        dst.push(format!("wake_stay_hidden = {}", cfg.wake_stay_hidden));
        if let Some(cx) = cfg.companion_x {
            dst.push(format!("companion_x = {cx}"));
        }
        if let Some(cy) = cfg.companion_y {
            dst.push(format!("companion_y = {cy}"));
        }
        dst.push(format!("companion_size = {}", clamp_companion_size(cfg.companion_size)));
        dst.push(format!(
            "companion_mascot = {}",
            format_toml_string(&normalize_companion_mascot(&cfg.companion_mascot))
        ));
        dst.push(format!("companion_edge_snap = {}", cfg.companion_edge_snap));
        *wrote = true;
    };

    let mut updated_tail: Vec<String> = Vec::new();
    let mut current_sec = String::new();
    let mut saw_base_urls = false;
    let mut wrote_urls = false;
    let mut saw_ui = false;
    let mut wrote_ui = false;
    for line in &tail_lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if current_sec == "base_urls" {
                emit_urls(&mut updated_tail, &mut wrote_urls);
            } else if current_sec == "windows_ui" {
                emit_ui(&mut updated_tail, &mut wrote_ui);
            }
            current_sec = trimmed[1..trimmed.len() - 1].trim().to_string();
            if current_sec == "base_urls" {
                saw_base_urls = true;
            } else if current_sec == "windows_ui" {
                saw_ui = true;
            }
            updated_tail.push(line.clone());
            continue;
        }
        if !trimmed.starts_with('#')
            && let Some((k, _)) = trimmed.split_once('=')
        {
            if current_sec == "base_urls" && managed_urls.contains(&k.trim()) {
                continue;
            }
            if current_sec == "windows_ui" && managed_ui.contains(&k.trim()) {
                continue;
            }
        }
        updated_tail.push(line.clone());
    }
    if current_sec == "base_urls" {
        emit_urls(&mut updated_tail, &mut wrote_urls);
    } else if current_sec == "windows_ui" {
        emit_ui(&mut updated_tail, &mut wrote_ui);
    }
    let any_urls = [&norm_compat, &norm_ollama, &norm_lmstudio, &norm_whisper]
        .into_iter()
        .any(|s| !s.is_empty());
    if !saw_base_urls && any_urls {
        if !updated_tail.is_empty() && !updated_tail.last().is_some_and(|l| l.trim().is_empty()) {
            updated_tail.push(String::new());
        }
        updated_tail.push("[base_urls]".into());
        emit_urls(&mut updated_tail, &mut wrote_urls);
    }
    if !saw_ui {
        if !updated_tail.is_empty() && !updated_tail.last().is_some_and(|l| l.trim().is_empty()) {
            updated_tail.push(String::new());
        }
        updated_tail.push("[windows_ui]".into());
        emit_ui(&mut updated_tail, &mut wrote_ui);
    }

    let mut out = Vec::new();
    out.push(format!("provider = {}", format_toml_string(&cfg.provider)));
    out.push(format!("decider = {}", format_toml_string(&cfg.decider)));
    out.push(format!("stt = {}", format_toml_string(&norm_stt)));
    out.push(format!("stt_language = {}", format_toml_string(&norm_lang)));
    out.push(format!("live_provider = {}", format_toml_string(&cfg.live_provider)));
    out.push(format!("drive_allowed = {}", cfg.drive_allowed));
    out.push(format!("app_notes = {}", cfg.app_notes));
    for l in header_lines {
        if !(out.last().is_some_and(|x| x.is_empty()) && l.trim().is_empty()) {
            out.push(l);
        }
    }
    if !updated_tail.is_empty() {
        if !out.last().is_some_and(|l| l.trim().is_empty()) {
            out.push(String::new());
        }
        out.extend(updated_tail);
    }
    let mut text = out.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write config: {e}"))
}

pub fn load_history_from(path: &Path) -> Vec<TaskHistoryItem> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn append_history_to(path: &Path, item: TaskHistoryItem) -> Result<Vec<TaskHistoryItem>, String> {
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("cannot create data folder: {e}"))?;
    }
    let mut items = load_history_from(path);
    items.retain(|existing| existing.id != item.id);
    items.insert(0, item);
    items.truncate(MAX_HISTORY);
    let json = serde_json::to_string_pretty(&items).map_err(|e| format!("serialize history: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("write history: {e}"))?;
    Ok(items)
}

fn strip_inline_comment(s: &str) -> &str {
    let mut in_quote = None;
    let mut escaped = false;
    for (i, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        } else if ch == '#' {
            return &s[..i];
        }
    }
    s
}

fn parse_toml_string(val: &str) -> Option<String> {
    if let Some(inner) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return serde_json::from_str::<String>(&format!("\"{inner}\"")).ok();
    }
    if let Some(inner) = val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Some(inner.to_string());
    }
    None
}

fn format_toml_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oled_theme_and_companion_mascot_and_edge_snap_round_trip() {
        let dir = std::env::temp_dir().join(format!("wingsuit-cfg-p3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.companion_mascot, "wingsuit-orb");
        assert!(cfg.companion_edge_snap);

        cfg.theme = "oled".into();
        cfg.companion_mascot = "aurora-prism".into();
        cfg.companion_edge_snap = false;
        cfg.companion_size = 176;
        save_config_to(&path, &cfg).expect("save oled cfg");

        let loaded = load_config_from(&path);
        assert_eq!(loaded.theme, "oled");
        assert_eq!(loaded.companion_mascot, "aurora-prism");
        assert!(!loaded.companion_edge_snap);
        assert_eq!(loaded.companion_size, 176);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_legacy_stt_on_value_and_preserves_valid_specs() {
        assert_eq!(
            normalize_stt_spec("on", "gemini:gemini-3.5-flash-lite"),
            "windows-native:sapi"
        );
        assert_eq!(normalize_stt_spec("local", "openai:gpt-5.4"), "windows-native:sapi");
        assert_eq!(
            normalize_stt_spec("windows-native:sapi", "gemini:gemini-3.5-flash-lite"),
            "windows-native:sapi"
        );
        assert_eq!(normalize_stt_spec("off", "gemini:gemini-2.5-flash"), "off");
        assert_eq!(
            normalize_stt_spec("whisper-local:whisper-1", "gemini:gemini-2.5-flash"),
            "whisper-local:whisper-1"
        );
        assert_eq!(
            normalize_stt_spec("gemini:gemini-3.5-flash-lite", "gemini:gemini-3.5-flash-lite"),
            "gemini:gemini-3.5-flash-lite"
        );
        assert_eq!(
            normalize_stt_spec("invalid_garbage", "openai:gpt-5"),
            "windows-native:sapi"
        );
        assert_eq!(normalize_wake_phrase("  Hey, Wingsuit! "), "hey wingsuit");
        assert_eq!(normalize_wake_phrase(""), "hey wingsuit");
    }

    #[test]
    fn config_round_trip_preserves_other_keys_and_sections() {
        let dir = std::env::temp_dir().join(format!("wingsuit-cfg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            "# User comment\nprovider = \"openai:gpt-4o\"\nmax_turns = 8\n\n[ollama]\nthink = true\n",
        )
        .unwrap();

        let mut cfg = load_config_from(&path);
        assert_eq!(cfg.provider, "openai:gpt-4o");
        assert!(!cfg.drive_allowed);
        cfg.provider = "anthropic:claude-sonnet-4-5".into();
        cfg.decider = "local".into();
        cfg.drive_allowed = true;
        save_config_to(&path, &cfg).unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("max_turns = 8"), "{saved}");
        assert!(saved.contains("[ollama]\nthink = true"), "{saved}");
        assert!(saved.contains("# User comment"), "{saved}");

        let reloaded = load_config_from(&path);
        assert_eq!(reloaded, cfg);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn base_url_round_trip_and_validation() {
        let dir = std::env::temp_dir().join(format!("wingsuit-baseurl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            "provider = \"openai-compatible:claude-opus\"\n\n[base_urls]\nollama = \"http://localhost:11434/v1\"\n",
        )
        .unwrap();

        let mut cfg = load_config_from(&path);
        cfg.openai_compatible_base_url = "http://localhost:20128/v1/".into();
        cfg.hotkey = "Ctrl+Shift+Space".into();
        cfg.voice_hotkey = "Ctrl+Shift+V".into();
        cfg.voice_auto_run = true;
        cfg.stt_language = "hinglish".into();
        cfg.tts_voice = "Microsoft Heera".into();
        cfg.tts_rate_pct = 250; // clamps to 200
        cfg.tts_volume = 120; // clamps to 100
        cfg.overlay_enabled = false;
        cfg.live_provider = "gemini-live:gemini-4-live".into();
        cfg.live_speak = false;
        save_config_to(&path, &cfg).unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("ollama = \"http://localhost:11434/v1\""), "{saved}");
        assert!(
            saved.contains("openai-compatible = \"http://localhost:20128/v1\""),
            "{saved}"
        );
        assert!(saved.contains("stt_language = \"hi-Latn\""), "{saved}");
        assert!(saved.contains("tts_voice = \"Microsoft Heera\""), "{saved}");
        assert!(saved.contains("tts_rate_pct = 200"), "{saved}");
        assert!(saved.contains("tts_volume = 100"), "{saved}");
        assert!(saved.contains("overlay_enabled = false"), "{saved}");
        assert!(
            saved.contains("live_provider = \"gemini-live:gemini-4-live\""),
            "{saved}"
        );
        assert!(saved.contains("live_speak = false"), "{saved}");
        assert!(saved.contains("[windows_ui]"), "{saved}");
        let reloaded = load_config_from(&path);
        assert_eq!(reloaded.openai_compatible_base_url, "http://localhost:20128/v1");
        assert_eq!(reloaded.ollama_base_url, "http://localhost:11434/v1");
        assert_eq!(reloaded.hotkey, "Ctrl+Shift+Space");
        assert_eq!(reloaded.voice_hotkey, "Ctrl+Shift+V");
        assert!(reloaded.voice_auto_run);
        assert_eq!(reloaded.stt_language, "hi-Latn");
        assert_eq!(reloaded.tts_voice, "Microsoft Heera");
        assert_eq!(reloaded.tts_rate_pct, 200);
        assert_eq!(reloaded.tts_volume, 100);
        assert!(!reloaded.overlay_enabled);
        assert_eq!(reloaded.live_provider, "gemini-live:gemini-4-live");
        assert!(!reloaded.live_speak);

        // Clearing removes only openai-compatible while preserving other [base_urls].
        cfg.openai_compatible_base_url = String::new();
        save_config_to(&path, &cfg).unwrap();
        let cleared = load_config_from(&path);
        assert_eq!(cleared.openai_compatible_base_url, "");
        assert_eq!(cleared.ollama_base_url, "http://localhost:11434/v1");

        // Reject unsafe URLs cleanly.
        assert!(validate_base_url("http://user:pass@localhost:20128/v1").is_err());
        assert!(validate_base_url("http://example.com/v1").is_err());
        assert!(validate_base_url("ftp://localhost:20128/v1").is_err());
        assert!(validate_base_url("https://api.example.com/v1").is_ok());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn history_keeps_newest_first_and_caps_at_limit() {
        let dir = std::env::temp_dir().join(format!("wingsuit-hist-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("ui-history.json");

        for i in 0..(MAX_HISTORY + 5) {
            append_history_to(
                &path,
                TaskHistoryItem {
                    id: format!("t-{i}"),
                    title: format!("Task {i}"),
                    mode: "dry-run".into(),
                    target_app: None,
                    started_ms: i as u64,
                    duration_ms: 42,
                    landed: true,
                    outcome: "done".into(),
                    summary: "done".into(),
                    steps: vec![],
                },
            )
            .unwrap();
        }
        let items = load_history_from(&path);
        assert_eq!(items.len(), MAX_HISTORY);
        assert_eq!(items[0].id, format!("t-{}", MAX_HISTORY + 4));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn readiness_and_session_memory_round_trip_and_clear() {
        let dir = std::env::temp_dir().join(format!("wingsuit-mem-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let rpath = dir.join("readiness.json");
        let rep = ReadinessReport {
            version: 1,
            platform: "windows".into(),
            checked_at: "2026-12-24T15:00:00Z".into(),
            app_path: r"C:\Program Files\Wingsuit\bin\wingsuit-app.exe".into(),
            capture_ready: true,
            uia_ready: true,
            microphone: "not-asked".into(),
            brain_status: "connected".into(),
            provider: "fake:demo".into(),
            model_key: "not-needed".into(),
            app_notes_enabled: true,
            talk_shortcut_problem: None,
            problems: vec![],
        };
        write_readiness_to(&rpath, &rep).unwrap();
        let raw = std::fs::read_to_string(&rpath).unwrap();
        assert!(raw.contains("\"platform\": \"windows\""), "{raw}");
        assert!(!raw.to_ascii_lowercase().contains("api_key"), "{raw}");

        let mpath = dir.join("session-memory.txt");
        let long = "a".repeat(MAX_SESSION_MEMORY_CHARS + 50);
        let saved = save_session_memory_to(&mpath, &long).unwrap();
        assert_eq!(saved.len(), MAX_SESSION_MEMORY_CHARS);
        assert_eq!(load_session_memory_from(&mpath).len(), MAX_SESSION_MEMORY_CHARS);
        save_session_memory_to(&mpath, "   ").unwrap();
        assert!(!mpath.exists());
        assert_eq!(load_session_memory_from(&mpath), "");

        let cpath = dir.join("config.toml");
        let mut cfg = AppConfig::default();
        assert!(cfg.app_notes);
        cfg.app_notes = false;
        save_config_to(&cpath, &cfg).unwrap();
        assert!(!load_config_from(&cpath).app_notes);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
