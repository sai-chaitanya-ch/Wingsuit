//! Non-secret GUI configuration (`~/.config/wingsuit/config.toml`) and
//! persistent task history (`~/.wingsuit/ui-history.json`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingsuit_client_core::consent;

use super::hotkey::{self, DEFAULT_HOTKEY};

const MAX_HISTORY: usize = 100;
pub const DEFAULT_OPENAI_COMPATIBLE_BASE_URL: &str = "http://localhost:8000/v1";

fn default_hotkey() -> String {
    DEFAULT_HOTKEY.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    pub provider: String,
    pub decider: String,
    pub stt: String,
    pub drive_allowed: bool,
    #[serde(default)]
    pub openai_compatible_base_url: String,
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            provider: "openrouter:anthropic/claude-haiku-5.5".into(),
            decider: "openai:gpt-6-luna".into(),
            stt: "openai:gpt-4o-mini-transcribe".into(),
            drive_allowed: false,
            openai_compatible_base_url: String::new(),
            hotkey: default_hotkey(),
        }
    }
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
                "drive_allowed" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.drive_allowed = b;
                    }
                }
                _ => {}
            }
        } else if section == "base_urls" && key == "openai-compatible" {
            if let Some(s) = parse_toml_string(val) {
                cfg.openai_compatible_base_url = s;
            }
        } else if section == "windows" && key == "hotkey" {
            if let Some(s) = parse_toml_string(val) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    cfg.hotkey = hotkey::normalize_hotkey(trimmed).unwrap_or_else(|_| trimmed.to_string());
                }
            }
        }
    }
    cfg
}

fn upsert_section_key(
    tail_lines: Vec<String>,
    target_section: &str,
    target_key: &str,
    new_value: Option<&str>,
) -> Vec<String> {
    let mut updated: Vec<String> = Vec::new();
    let mut current_sec = String::new();
    let mut saw_section = false;
    let mut wrote_key = false;

    for line in &tail_lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if current_sec == target_section
                && !wrote_key
                && let Some(val) = new_value
            {
                updated.push(format!("{target_key} = {}", format_toml_string(val)));
                wrote_key = true;
            }
            current_sec = trimmed[1..trimmed.len() - 1].trim().to_string();
            if current_sec == target_section {
                saw_section = true;
            }
            updated.push(line.clone());
            continue;
        }
        if current_sec == target_section
            && !trimmed.starts_with('#')
            && let Some((k, _)) = trimmed.split_once('=')
            && k.trim() == target_key
        {
            if let Some(val) = new_value
                && !wrote_key
            {
                updated.push(format!("{target_key} = {}", format_toml_string(val)));
                wrote_key = true;
            }
            continue;
        }
        updated.push(line.clone());
    }

    if current_sec == target_section
        && !wrote_key
        && let Some(val) = new_value
    {
        updated.push(format!("{target_key} = {}", format_toml_string(val)));
    }
    if !saw_section && let Some(val) = new_value {
        if !updated.is_empty() && !updated.last().is_some_and(|l| l.trim().is_empty()) {
            updated.push(String::new());
        }
        updated.push(format!("[{target_section}]"));
        updated.push(format!("{target_key} = {}", format_toml_string(val)));
    }

    updated
}

/// Update `provider`, `decider`, `stt`, `drive_allowed`, `[base_urls].openai-compatible`,
/// and `[windows].hotkey` in `config.toml` without clobbering user comments or other `[section]` tables.
pub fn save_config_to(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let normalized_base_url = validate_base_url(&cfg.openai_compatible_base_url)?;
    let normalized_hotkey = if cfg.hotkey.trim().is_empty() {
        DEFAULT_HOTKEY.to_string()
    } else {
        hotkey::normalize_hotkey(&cfg.hotkey)?
    };
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("cannot create config folder: {e}"))?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut header_lines: Vec<String> = Vec::new();
    let mut tail_lines: Vec<String> = Vec::new();
    let mut in_root = true;
    let managed = ["provider", "decider", "stt", "drive_allowed"];
    for line in existing.lines() {
        let trimmed = line.trim();
        if in_root && trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_root = false;
        }
        if in_root {
            if let Some((k, _)) = trimmed.split_once('=')
                && !trimmed.starts_with('#')
                && managed.contains(&k.trim())
            {
                continue;
            }
            header_lines.push(line.to_string());
        } else {
            tail_lines.push(line.to_string());
        }
    }

    let compat_opt = (!normalized_base_url.is_empty()).then_some(normalized_base_url.as_str());
    let updated_tail = upsert_section_key(tail_lines, "base_urls", "openai-compatible", compat_opt);
    let hotkey_opt = (normalized_hotkey != DEFAULT_HOTKEY).then_some(normalized_hotkey.as_str());
    let updated_tail = upsert_section_key(updated_tail, "windows", "hotkey", hotkey_opt);

    let mut out = Vec::new();
    out.push(format!("provider = {}", format_toml_string(&cfg.provider)));
    out.push(format!("decider = {}", format_toml_string(&cfg.decider)));
    out.push(format!("stt = {}", format_toml_string(&cfg.stt)));
    out.push(format!("drive_allowed = {}", cfg.drive_allowed));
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
        save_config_to(&path, &cfg).unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("ollama = \"http://localhost:11434/v1\""), "{saved}");
        assert!(
            saved.contains("openai-compatible = \"http://localhost:20128/v1\""),
            "{saved}"
        );
        let reloaded = load_config_from(&path);
        assert_eq!(reloaded.openai_compatible_base_url, "http://localhost:20128/v1");

        // Clearing removes only openai-compatible while preserving other [base_urls].
        cfg.openai_compatible_base_url = String::new();
        save_config_to(&path, &cfg).unwrap();
        let cleared = load_config_from(&path);
        assert_eq!(cleared.openai_compatible_base_url, "");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("ollama = \"http://localhost:11434/v1\"")
        );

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
    fn hotkey_round_trip_and_default_reset() {
        let dir = std::env::temp_dir().join(format!("wingsuit-hk-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();

        let mut cfg = load_config_from(&path);
        assert_eq!(cfg.hotkey, DEFAULT_HOTKEY);

        cfg.hotkey = "ctrl + shift + space".into();
        save_config_to(&path, &cfg).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("[windows]"), "{saved}");
        assert!(saved.contains("hotkey = \"Ctrl+Shift+Space\""), "{saved}");

        let reloaded = load_config_from(&path);
        assert_eq!(reloaded.hotkey, "Ctrl+Shift+Space");

        cfg.hotkey = DEFAULT_HOTKEY.into();
        save_config_to(&path, &cfg).unwrap();
        let reset = load_config_from(&path);
        assert_eq!(reset.hotkey, DEFAULT_HOTKEY);

        cfg.hotkey = "Space".into();
        assert!(save_config_to(&path, &cfg).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
