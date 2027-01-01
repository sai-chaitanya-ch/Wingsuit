//! Local Intelligent Application & Website Routing Engine (OS-neutral core).
//!
//! Stores personal routing preferences in `~/.wingsuit/routing_preferences.json`
//! and cached discovery data in `~/.wingsuit/app_discovery_cache.json`.
//!
//! Privacy & security guarantees:
//! - 100% local only: preferences, executable paths, and discovered apps are
//!   never uploaded to any AI provider.
//! - Never stores API keys, passwords, cookies, or browser History/Web Data.
//! - Explicit user mappings ALWAYS override `learned` suggestions and defaults.
//! - URLs are restricted to `http://` / `https://` with no embedded credentials
//!   or control/shell characters; executables reuse `launcher` deny lists.
//! - Atomic file writes (`.tmp` + rename) with safe fallback on missing or
//!   corrupted files.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingsuit_client_core::consent;

use crate::launcher;

pub const PREFERENCES_VERSION: u32 = 1;
pub const DISCOVERY_CACHE_VERSION: u32 = 1;
pub const PREFERENCES_FILE: &str = "routing_preferences.json";
pub const DISCOVERY_CACHE_FILE: &str = "app_discovery_cache.json";
pub const MAX_DISAMBIGUATION_CANDIDATES: usize = 3;
pub const MAX_URL_CHARS: usize = 2048;
pub const MAX_AUMID_CHARS: usize = 256;

// ============================================================================
// Preferences Store Schema (`~/.wingsuit/routing_preferences.json`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutingPreferences {
    #[serde(default = "default_prefs_version")]
    pub version: u32,
    #[serde(default = "default_browser_id")]
    pub default_browser_id: String,
    #[serde(default)]
    pub browsers: Vec<BrowserPreference>,
    #[serde(default)]
    pub website_mappings: Vec<WebsiteMapping>,
    #[serde(default)]
    pub app_mappings: Vec<AppMapping>,
}

fn default_prefs_version() -> u32 {
    PREFERENCES_VERSION
}

fn default_browser_id() -> String {
    "brave".to_string()
}

fn default_profile_name() -> String {
    "Default".to_string()
}

fn default_profiles() -> Vec<String> {
    vec!["Default".to_string()]
}

fn default_true() -> bool {
    true
}

fn default_source_explicit() -> String {
    "explicit".to_string()
}

fn default_source_auto() -> String {
    "auto".to_string()
}

fn default_launch_type() -> String {
    "exe_or_aumid".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPreference {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub executable_path: String,
    #[serde(default = "default_profile_name")]
    pub default_profile: String,
    #[serde(default = "default_profiles")]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub usage_tag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteMapping {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub browser_id: String,
    #[serde(default = "default_profile_name")]
    pub profile: String,
    #[serde(default = "default_true")]
    pub reuse_existing_window: bool,
    #[serde(default = "default_source_explicit")]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppMapping {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default = "default_launch_type")]
    pub launch_type: String,
    #[serde(default)]
    pub executable_path: String,
    #[serde(default)]
    pub aumid: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(default = "default_source_auto")]
    pub source: String,
}

impl Default for RoutingPreferences {
    fn default() -> Self {
        default_preferences()
    }
}

pub fn default_preferences() -> RoutingPreferences {
    RoutingPreferences {
        version: PREFERENCES_VERSION,
        default_browser_id: "brave".to_string(),
        browsers: vec![
            BrowserPreference {
                id: "brave".to_string(),
                name: "Brave Browser".to_string(),
                executable_path: "auto-detected".to_string(),
                default_profile: "Default".to_string(),
                profiles: vec!["Default".to_string()],
                usage_tag: "primary".to_string(),
            },
            BrowserPreference {
                id: "chrome".to_string(),
                name: "Google Chrome".to_string(),
                executable_path: "auto-detected".to_string(),
                default_profile: "Default".to_string(),
                profiles: vec!["Default".to_string()],
                usage_tag: "secondary".to_string(),
            },
            BrowserPreference {
                id: "edge".to_string(),
                name: "Microsoft Edge".to_string(),
                executable_path: "auto-detected".to_string(),
                default_profile: "Default".to_string(),
                profiles: vec!["Default".to_string()],
                usage_tag: "rarely_used".to_string(),
            },
        ],
        website_mappings: vec![
            WebsiteMapping {
                id: "youtube".to_string(),
                name: "YouTube".to_string(),
                url: "https://www.youtube.com".to_string(),
                domains: vec!["youtube.com".to_string(), "youtu.be".to_string()],
                aliases: vec!["youtube".to_string(), "yt".to_string()],
                browser_id: "brave".to_string(),
                profile: "Default".to_string(),
                reuse_existing_window: true,
                source: "explicit".to_string(),
            },
            WebsiteMapping {
                id: "instagram".to_string(),
                name: "Instagram".to_string(),
                url: "https://www.instagram.com".to_string(),
                domains: vec!["instagram.com".to_string()],
                aliases: vec!["instagram".to_string(), "insta".to_string(), "ig".to_string()],
                browser_id: "brave".to_string(),
                profile: "Default".to_string(),
                reuse_existing_window: true,
                source: "explicit".to_string(),
            },
            WebsiteMapping {
                id: "whatsapp".to_string(),
                name: "WhatsApp Web".to_string(),
                url: "https://web.whatsapp.com".to_string(),
                domains: vec!["web.whatsapp.com".to_string(), "whatsapp.com".to_string()],
                aliases: vec!["whatsapp".to_string(), "whatsapp web".to_string(), "wa".to_string()],
                browser_id: "chrome".to_string(),
                profile: "Default".to_string(),
                reuse_existing_window: true,
                source: "explicit".to_string(),
            },
        ],
        app_mappings: vec![AppMapping {
            id: "notepad".to_string(),
            display_name: "Notepad".to_string(),
            aliases: vec!["notepad".to_string(), "notes".to_string()],
            launch_type: "exe_or_aumid".to_string(),
            executable_path: String::new(),
            aumid: String::new(),
            arguments: Vec::new(),
            source: "auto".to_string(),
        }],
    }
}

pub fn preferences_path() -> Option<PathBuf> {
    Some(consent::home_dir()?.join(".wingsuit").join(PREFERENCES_FILE))
}

pub fn discovery_cache_path() -> Option<PathBuf> {
    Some(consent::home_dir()?.join(".wingsuit").join(DISCOVERY_CACHE_FILE))
}

fn source_rank(source: &str) -> u8 {
    match source.trim().to_ascii_lowercase().as_str() {
        "explicit" => 3,
        "learned" => 2,
        _ => 1,
    }
}

fn normalize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if matches!(ch, '-' | '_' | ' ') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Normalize query text for alias/name comparisons.
pub fn norm_token(s: &str) -> String {
    let low = s.trim().to_ascii_lowercase();
    let stripped = low
        .strip_suffix(".exe")
        .or_else(|| low.strip_suffix(".lnk"))
        .unwrap_or(&low);
    stripped
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Atomic JSON write via `.tmp` + rename (with Windows overwrite handling).
fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("Could not create preferences folder: {e}"))?;
    }
    let json = serde_json::to_string_pretty(value).map_err(|e| format!("Could not serialize JSON: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("Could not write temporary file: {e}"))?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        // On Windows, `rename` can fail if the target exists depending on FS quirks; remove and retry once.
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path).map_err(|e2| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not commit {}: {err}; retry failed: {e2}", path.display())
        })?;
    }
    Ok(())
}

/// Load preferences from disk, falling back cleanly to defaults if missing or corrupted.
pub fn load_preferences_from(path: &Path) -> RoutingPreferences {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return default_preferences();
    };
    let Ok(mut prefs) = serde_json::from_str::<RoutingPreferences>(&raw) else {
        return default_preferences();
    };
    if prefs.version == 0 {
        prefs.version = PREFERENCES_VERSION;
    }
    if prefs.browsers.is_empty() {
        prefs.browsers = default_preferences().browsers;
    }
    if prefs.default_browser_id.trim().is_empty() {
        prefs.default_browser_id = prefs
            .browsers
            .first()
            .map(|b| b.id.clone())
            .unwrap_or_else(|| "brave".to_string());
    }
    prefs
}

pub fn save_preferences_to(path: &Path, prefs: &RoutingPreferences) -> Result<(), String> {
    atomic_write_json(path, prefs)
}

/// Load preferences if present, or persist defaults on first read.
pub fn load_or_init_preferences(path: &Path) -> RoutingPreferences {
    if !path.is_file() {
        let defs = default_preferences();
        let _ = save_preferences_to(path, &defs);
        return defs;
    }
    load_preferences_from(path)
}

pub fn reset_preferences_at(path: &Path) -> Result<RoutingPreferences, String> {
    let defs = default_preferences();
    save_preferences_to(path, &defs)?;
    Ok(defs)
}

// ============================================================================
// Discovery Cache Schema (`~/.wingsuit/app_discovery_cache.json`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredBrowser {
    pub id: String,
    pub name: String,
    pub executable_path: String,
    #[serde(default)]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub profile_labels: Vec<BrowserProfileInfo>,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserProfileInfo {
    pub directory: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredApp {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// `"exe"`, `"shortcut"`, `"aumid"`, or `"system"`.
    pub launch_type: String,
    #[serde(default)]
    pub executable_path: String,
    #[serde(default)]
    pub shortcut_path: String,
    #[serde(default)]
    pub aumid: String,
    /// Origin of discovery: `"system32"`, `"app_paths"`, `"start_menu"`, `"uwp"`.
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppDiscoveryCache {
    #[serde(default = "default_cache_version")]
    pub version: u32,
    #[serde(default)]
    pub updated_ms: u64,
    #[serde(default)]
    pub browsers: Vec<DiscoveredBrowser>,
    #[serde(default)]
    pub apps: Vec<DiscoveredApp>,
}

fn default_cache_version() -> u32 {
    DISCOVERY_CACHE_VERSION
}

impl Default for AppDiscoveryCache {
    fn default() -> Self {
        Self {
            version: DISCOVERY_CACHE_VERSION,
            updated_ms: 0,
            browsers: Vec::new(),
            apps: Vec::new(),
        }
    }
}

pub fn load_discovery_cache_from(path: &Path) -> AppDiscoveryCache {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return AppDiscoveryCache::default();
    };
    serde_json::from_str::<AppDiscoveryCache>(&raw).unwrap_or_default()
}

pub fn save_discovery_cache_to(path: &Path, cache: &AppDiscoveryCache) -> Result<(), String> {
    atomic_write_json(path, cache)
}

/// Read-only parser for Chromium `Local State` JSON (`profile.info_cache` only).
/// Never reads `History`, `Cookies`, `Login Data`, or `Web Data`.
pub fn parse_chromium_local_state_profiles(json_text: &str) -> Vec<BrowserProfileInfo> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_text) else {
        return Vec::new();
    };
    let Some(info_cache) = val
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (dir_name, meta) in info_cache {
        let dir = dir_name.trim();
        if dir.is_empty() || dir.contains(['\\', '/', '"', '\0']) {
            continue;
        }
        let label = meta
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(dir)
            .to_string();
        out.push(BrowserProfileInfo {
            directory: dir.to_string(),
            name: label,
        });
    }
    out.sort_by(|a, b| {
        if a.directory == "Default" {
            std::cmp::Ordering::Less
        } else if b.directory == "Default" {
            std::cmp::Ordering::Greater
        } else {
            a.directory.cmp(&b.directory)
        }
    });
    out
}

/// Overlay auto-detected browser paths and profiles onto saved preferences
/// without overwriting explicit user executable paths or default profile choices.
pub fn merge_discovered_browsers(prefs: &RoutingPreferences, cache: &AppDiscoveryCache) -> RoutingPreferences {
    let mut merged = prefs.clone();
    for disc in &cache.browsers {
        if let Some(existing) = merged.browsers.iter_mut().find(|b| b.id.eq_ignore_ascii_case(&disc.id)) {
            let needs_exe = existing.executable_path.trim().is_empty()
                || existing.executable_path.eq_ignore_ascii_case("auto-detected");
            if needs_exe && !disc.executable_path.is_empty() {
                existing.executable_path = disc.executable_path.clone();
            }
            if !disc.profiles.is_empty() {
                existing.profiles = disc.profiles.clone();
            }
        } else {
            merged.browsers.push(BrowserPreference {
                id: disc.id.clone(),
                name: disc.name.clone(),
                executable_path: disc.executable_path.clone(),
                default_profile: disc.profiles.first().cloned().unwrap_or_else(|| "Default".to_string()),
                profiles: if disc.profiles.is_empty() {
                    vec!["Default".to_string()]
                } else {
                    disc.profiles.clone()
                },
                usage_tag: "secondary".to_string(),
            });
        }
    }
    merged
}

// ============================================================================
// Security & Validation Helpers
// ============================================================================

/// Validate and normalize an `http://` or `https://` URL.
/// Refuses non-HTTP schemes, control chars, whitespace, backslashes, quotes,
/// angle brackets, and embedded credentials.
pub fn sanitize_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_CHARS {
        return Err("Invalid URL: must be non-empty and under 2048 characters.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Invalid URL: contains whitespace or control characters.".to_string());
    }
    if trimmed.contains(['\\', '"', '\'', '<', '>', '`', '&', '|', ';', '$', '(', ')']) {
        return Err("Invalid URL: contains unsafe characters.".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        let _ = r;
        &trimmed[8..]
    } else if let Some(r) = lower.strip_prefix("http://") {
        let _ = r;
        &trimmed[7..]
    } else {
        return Err("Only http:// and https:// URLs are allowed.".to_string());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("Invalid URL: missing host name.".to_string());
    }
    if authority.contains('@') {
        return Err("Invalid URL: embedded credentials are not allowed.".to_string());
    }
    if authority.ends_with(':') {
        return Err("Invalid URL: empty port number.".to_string());
    }
    Ok(trimmed.to_string())
}

/// Normalize a domain name for comparison (strips scheme, `www.`, path/query/port).
pub fn extract_host(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    let no_scheme = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(&s);
    let authority = no_scheme.split(['/', '?', '#']).next()?;
    let host = if authority.starts_with('[') {
        return None;
    } else {
        authority.split(':').next()?
    };
    let host = host.trim_end_matches('.');
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    Some(host.to_string())
}

/// True when `raw` looks like a bare domain (e.g. `youtube.com`, `docs.github.com/rust`).
pub fn looks_like_domain(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.chars().any(char::is_whitespace) || s.contains(['\\', '"', '\'', '<', '>', '`', '&', '|', ';'])
    {
        return false;
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return sanitize_url(s).is_ok();
    }
    if s.contains("://") {
        return false;
    }
    let Some(host) = extract_host(s) else {
        return false;
    };
    if host.ends_with(".exe") || host.ends_with(".lnk") || host.ends_with(".bat") || host.ends_with(".cmd") {
        return false;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    let tld = parts.last().copied().unwrap_or("");
    tld.len() >= 2
        && tld.len() <= 24
        && tld.bytes().all(|b| b.is_ascii_alphabetic())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// Validate a local executable path syntax (non-empty, non-UNC, no traversal, not denied).
pub fn validate_executable_path_syntax(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("Executable path cannot be empty.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Executable path contains control characters.".to_string());
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("UNC network paths are not allowed.".to_string());
    }
    if trimmed.split(['\\', '/']).any(|seg| seg == "..") {
        return Err("Relative path traversal is not allowed.".to_string());
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, '&' | '|' | ';' | '<' | '>' | '`' | '$'))
    {
        return Err("Executable path contains unsafe shell characters.".to_string());
    }
    if launcher::is_denied_binary_or_ext(trimmed) {
        return Err(format!("Launching '{trimmed}' is blocked by Wingsuit safety rules."));
    }
    Ok(trimmed.to_string())
}

/// Validate a Windows AppUserModelId (AUMID) such as `Microsoft.WindowsNotepad_8wekyb3d8bbwe!App`.
pub fn is_safe_aumid(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > MAX_AUMID_CHARS {
        return false;
    }
    if !s.contains('!') && !s.contains('.') {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'!'))
}

/// Sanitize Chromium `--profile-directory` name.
pub fn sanitize_profile_name(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || t.contains(['\\', '/', '"', '\'', '\0', '\r', '\n', '&', '|', ';']) || t.starts_with('-') {
        return "Default".to_string();
    }
    t.chars().take(64).collect()
}

/// Check if an argument is safe to pass directly (no shell interpolation occurs,
/// but reject control chars/nulls).
fn sanitize_args(args: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        if a.chars().any(|c| c.is_control()) {
            return Err("Launch arguments cannot contain control characters.".to_string());
        }
        out.push(a.clone());
    }
    Ok(out)
}

// ============================================================================
// Preferences CRUD Helpers
// ============================================================================

pub fn validate_website_mapping(mut m: WebsiteMapping) -> Result<WebsiteMapping, String> {
    m.name = m.name.trim().to_string();
    if m.name.is_empty() {
        return Err("Website name cannot be empty.".to_string());
    }
    m.url = sanitize_url(&m.url)?;
    m.id = if m.id.trim().is_empty() {
        normalize_id(&m.name)
    } else {
        normalize_id(&m.id)
    };
    if m.id.is_empty() {
        return Err("Website id cannot be empty.".to_string());
    }
    m.browser_id = normalize_id(&m.browser_id);
    if m.browser_id.is_empty() {
        return Err("Browser id cannot be empty.".to_string());
    }
    m.profile = sanitize_profile_name(&m.profile);
    if m.domains.is_empty()
        && let Some(host) = extract_host(&m.url)
    {
        let bare = host.strip_prefix("www.").unwrap_or(&host).to_string();
        m.domains.push(bare);
    }
    m.domains = m.domains.into_iter().filter_map(|d| extract_host(&d)).collect();
    m.aliases = m
        .aliases
        .into_iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
        .collect();
    if m.aliases.is_empty() {
        m.aliases.push(m.name.to_ascii_lowercase());
    }
    m.source = match m.source.trim().to_ascii_lowercase().as_str() {
        "learned" => "learned".to_string(),
        "auto" => "auto".to_string(),
        _ => "explicit".to_string(),
    };
    Ok(m)
}

pub fn validate_app_mapping(mut m: AppMapping) -> Result<AppMapping, String> {
    m.display_name = m.display_name.trim().to_string();
    if m.display_name.is_empty() {
        return Err("App display name cannot be empty.".to_string());
    }
    m.id = if m.id.trim().is_empty() {
        normalize_id(&m.display_name)
    } else {
        normalize_id(&m.id)
    };
    if m.id.is_empty() {
        return Err("App id cannot be empty.".to_string());
    }
    m.executable_path = m.executable_path.trim().to_string();
    if !m.executable_path.is_empty() {
        m.executable_path = validate_executable_path_syntax(&m.executable_path)?;
    }
    m.aumid = m.aumid.trim().to_string();
    if !m.aumid.is_empty() && !is_safe_aumid(&m.aumid) {
        return Err(format!("Invalid Windows AppID/AUMID: '{}'.", m.aumid));
    }
    m.arguments = sanitize_args(&m.arguments)?;
    m.aliases = m
        .aliases
        .into_iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
        .collect();
    if m.aliases.is_empty() {
        m.aliases.push(m.display_name.to_ascii_lowercase());
    }
    if m.launch_type.trim().is_empty() {
        m.launch_type = default_launch_type();
    }
    m.source = match m.source.trim().to_ascii_lowercase().as_str() {
        "learned" => "learned".to_string(),
        "auto" => "auto".to_string(),
        _ => "explicit".to_string(),
    };
    Ok(m)
}

pub fn upsert_website_mapping_at(path: &Path, mapping: WebsiteMapping) -> Result<RoutingPreferences, String> {
    let clean = validate_website_mapping(mapping)?;
    let mut prefs = load_or_init_preferences(path);
    if let Some(existing) = prefs.website_mappings.iter_mut().find(|w| w.id == clean.id) {
        *existing = clean;
    } else {
        prefs.website_mappings.push(clean);
    }
    save_preferences_to(path, &prefs)?;
    Ok(prefs)
}

pub fn delete_website_mapping_at(path: &Path, id: &str) -> Result<RoutingPreferences, String> {
    let mut prefs = load_or_init_preferences(path);
    let before = prefs.website_mappings.len();
    prefs.website_mappings.retain(|w| w.id != id);
    if prefs.website_mappings.len() == before {
        return Err(format!("Website mapping '{id}' not found."));
    }
    save_preferences_to(path, &prefs)?;
    Ok(prefs)
}

pub fn upsert_app_mapping_at(path: &Path, mapping: AppMapping) -> Result<RoutingPreferences, String> {
    let clean = validate_app_mapping(mapping)?;
    let mut prefs = load_or_init_preferences(path);
    if let Some(existing) = prefs.app_mappings.iter_mut().find(|a| a.id == clean.id) {
        *existing = clean;
    } else {
        prefs.app_mappings.push(clean);
    }
    save_preferences_to(path, &prefs)?;
    Ok(prefs)
}

pub fn delete_app_mapping_at(path: &Path, id: &str) -> Result<RoutingPreferences, String> {
    let mut prefs = load_or_init_preferences(path);
    let before = prefs.app_mappings.len();
    prefs.app_mappings.retain(|a| a.id != id);
    if prefs.app_mappings.len() == before {
        return Err(format!("App mapping '{id}' not found."));
    }
    save_preferences_to(path, &prefs)?;
    Ok(prefs)
}

pub fn set_default_browser_at(
    path: &Path,
    browser_id: &str,
    profile: Option<&str>,
) -> Result<RoutingPreferences, String> {
    let target_id = normalize_id(browser_id);
    if target_id.is_empty() {
        return Err("Browser id cannot be empty.".to_string());
    }
    let mut prefs = load_or_init_preferences(path);
    let Some(browser) = prefs
        .browsers
        .iter_mut()
        .find(|b| b.id.eq_ignore_ascii_case(&target_id))
    else {
        return Err(format!("Browser '{browser_id}' is not configured."));
    };
    if let Some(p) = profile.map(str::trim).filter(|s| !s.is_empty()) {
        browser.default_profile = sanitize_profile_name(p);
    }
    prefs.default_browser_id = browser.id.clone();
    save_preferences_to(path, &prefs)?;
    Ok(prefs)
}

// ============================================================================
// Fast Zero-LLM Intent Router
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SessionContext {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub target_app: Option<String>,
}

/// Minimal, privacy-safe hint passed to the existing AI agent planner on `pass_to_agent`.
/// NEVER includes local executable paths, AUMIDs, or full preferences.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutingHint {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DisambiguationCandidate {
    pub id: String,
    pub display_name: String,
    pub launch_type: String,
    #[serde(default)]
    pub executable_path: String,
    #[serde(default)]
    pub aumid: String,
    #[serde(default)]
    pub shortcut_path: String,
    pub score: u32,
}

/// Concrete launch plan produced by the router for the Windows process launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    Website {
        id: String,
        target_name: String,
        url: String,
        browser_id: String,
        browser_name: String,
        executable_path: String,
        profile: String,
        reuse_existing_window: bool,
    },
    Browser {
        browser_id: String,
        browser_name: String,
        executable_path: String,
        profile: String,
        reuse_existing_window: bool,
    },
    App {
        id: String,
        target_name: String,
        launch_type: String,
        executable_path: String,
        aumid: String,
        shortcut_path: String,
        arguments: Vec<String>,
    },
}

impl LaunchPlan {
    pub fn target_name(&self) -> &str {
        match self {
            LaunchPlan::Website { target_name, .. } => target_name,
            LaunchPlan::Browser { browser_name, .. } => browser_name,
            LaunchPlan::App { target_name, .. } => target_name,
        }
    }

    pub fn browser_name(&self) -> Option<&str> {
        match self {
            LaunchPlan::Website { browser_name, .. } | LaunchPlan::Browser { browser_name, .. } => {
                Some(browser_name.as_str())
            }
            LaunchPlan::App { .. } => None,
        }
    }
}

/// Pure routing decision before OS process execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    Launch(LaunchPlan),
    NeedsDisambiguation {
        suggested_alias: String,
        candidates: Vec<DisambiguationCandidate>,
        message: String,
    },
    PassToAgent {
        routing_hints: Option<RoutingHint>,
        reason: String,
    },
    BlockedByScope {
        bound_app: String,
        requested_target: String,
        message: String,
    },
    Error {
        message: String,
    },
}

/// Clean IPC/API response shape for `routing.resolveAndRun`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutingResult {
    /// `"executed"`, `"needs_disambiguation"`, `"pass_to_agent"`, `"blocked_by_scope"`, or `"error"`.
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reused_window: Option<bool>,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<DisambiguationCandidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_hints: Option<RoutingHint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Result shape for `routing.testLaunch`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TestLaunchResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub reused_window: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedOpenIntent {
    target: String,
    browser_override: Option<String>,
    trailing_clause: Option<String>,
}

fn strip_leading_fillers(mut s: String) -> String {
    let fillers = [
        "hey wingsuit",
        "hey wing suit",
        "hi wingsuit",
        "ok wingsuit",
        "okay wingsuit",
        "wingsuit",
        "can you please",
        "could you please",
        "would you please",
        "can you",
        "could you",
        "would you",
        "go ahead and",
        "please",
        "just",
        "alright",
        "hello",
        "okay",
        "hey",
        "hi",
        "ok",
        "yo",
    ];
    loop {
        let trimmed_start = s.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        if trimmed_start.len() != s.len() {
            s = trimmed_start.to_string();
        }
        let low = s.to_ascii_lowercase();
        let mut matched = false;
        for f in fillers {
            if let Some(after) = low.strip_prefix(f)
                && (after.is_empty() || after.starts_with(|c: char| !c.is_ascii_alphanumeric()))
            {
                s = s[f.len()..]
                    .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
                    .to_string();
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    s
}

fn strip_trailing_fillers(mut s: String) -> String {
    let tails = [" for me please", " right now", " please", " for me", " now"];
    loop {
        let low = s.to_ascii_lowercase();
        let mut matched = false;
        for t in tails {
            if low.ends_with(t) && s.len() > t.len() {
                s = s[..s.len() - t.len()].trim_end().to_string();
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    s
}

fn parse_open_intent(raw: &str) -> Option<ParsedOpenIntent> {
    let trimmed = raw.trim().trim_end_matches(['.', '!', '?', ',']).trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = strip_trailing_fillers(strip_leading_fillers(trimmed.to_string()));
    let low = clean.to_ascii_lowercase();
    let verbs = [
        "open up ",
        "bring up ",
        "navigate to ",
        "switch to ",
        "go to ",
        "launch ",
        "start ",
        "open ",
    ];
    let after_verb = verbs
        .iter()
        .find_map(|v| low.strip_prefix(v).map(|_| clean[v.len()..].trim()))?;
    if after_verb.is_empty() {
        return None;
    }

    // Split off multi-step clause if present (e.g. "WhatsApp and message Nana I'll call later").
    let after_low = after_verb.to_ascii_lowercase();
    let clause_markers = [
        " and ",
        " then ",
        " so i can ",
        " to send ",
        " to message ",
        " to check ",
        " to search ",
        " to play ",
        " to watch ",
        " to write ",
        " to read ",
        " to call ",
        ", then ",
        ", and ",
    ];
    let mut split_at: Option<(usize, usize)> = None;
    for marker in clause_markers {
        if let Some(pos) = after_low.find(marker)
            && split_at.is_none_or(|(best, _)| pos < best)
        {
            split_at = Some((pos, marker.len()));
        }
    }
    let (head_raw, trailing_clause) = match split_at {
        Some((pos, _len)) => (
            after_verb[..pos].trim().trim_end_matches(',').trim(),
            Some(after_verb[pos..].trim().to_string()),
        ),
        None => (after_verb, None),
    };

    // Strip optional leading article ("the notepad" -> "notepad").
    let head = {
        let h_low = head_raw.to_ascii_lowercase();
        if let Some(rest) = h_low.strip_prefix("the ") {
            let _ = rest;
            head_raw[4..].trim()
        } else {
            head_raw
        }
    };
    if head.is_empty() {
        return None;
    }

    // Check explicit one-off browser override: "<target> in <browser>" / "<target> using <browser>" / "<target> on <browser>".
    let h_low = head.to_ascii_lowercase();
    for sep in [" in ", " using ", " with ", " on "] {
        if let Some(pos) = h_low.rfind(sep) {
            let lhs = head[..pos].trim();
            let rhs = head[pos + sep.len()..].trim();
            let rhs_clean = {
                let rl = rhs.to_ascii_lowercase();
                if rl.starts_with("the ") { rhs[4..].trim() } else { rhs }
            };
            if !lhs.is_empty() && !rhs_clean.is_empty() {
                return Some(ParsedOpenIntent {
                    target: lhs.to_string(),
                    browser_override: Some(rhs_clean.to_string()),
                    trailing_clause,
                });
            }
        }
    }

    Some(ParsedOpenIntent {
        target: head.to_string(),
        browser_override: None,
        trailing_clause,
    })
}

/// Resolve a browser preference by id, name, or common alias (`brave`, `chrome`, `edge`, `msedge`).
pub fn resolve_browser<'a>(prefs: &'a RoutingPreferences, query: &str) -> Option<&'a BrowserPreference> {
    let q = norm_token(query);
    if q.is_empty() {
        return None;
    }
    let mapped_id = match q.as_str() {
        "brave" | "brave browser" => Some("brave"),
        "chrome" | "google chrome" | "google" => Some("chrome"),
        "edge" | "microsoft edge" | "msedge" | "ms edge" => Some("edge"),
        "firefox" | "mozilla firefox" => Some("firefox"),
        _ => None,
    };
    if let Some(id) = mapped_id
        && let Some(b) = prefs.browsers.iter().find(|b| b.id.eq_ignore_ascii_case(id))
    {
        return Some(b);
    }
    // Exact id or display name match.
    if let Some(b) = prefs
        .browsers
        .iter()
        .find(|b| norm_token(&b.id) == q || norm_token(&b.name) == q)
    {
        return Some(b);
    }
    // Word prefix match when unambiguous (`"brave"` -> `"Brave Browser"`).
    if q.len() >= 3 {
        return prefs.browsers.iter().find(|b| norm_token(&b.name).starts_with(&q));
    }
    None
}

fn default_browser(prefs: &RoutingPreferences) -> Option<&BrowserPreference> {
    prefs
        .browsers
        .iter()
        .find(|b| b.id.eq_ignore_ascii_case(&prefs.default_browser_id))
        .or_else(|| prefs.browsers.first())
}

/// Match a website mapping with strict precedence: `explicit` > `learned` > `auto`.
fn match_website<'a>(prefs: &'a RoutingPreferences, target: &str) -> Option<&'a WebsiteMapping> {
    let q_norm = norm_token(target);
    let q_host = extract_host(target).map(|h| h.strip_prefix("www.").unwrap_or(&h).to_string());
    let mut best: Option<(u8, u8, &WebsiteMapping)> = None;
    for wm in &prefs.website_mappings {
        let mut match_quality = 0u8;
        if norm_token(&wm.id) == q_norm
            || norm_token(&wm.name) == q_norm
            || wm.aliases.iter().any(|a| norm_token(a) == q_norm)
        {
            match_quality = 3;
        } else if let Some(ref host) = q_host
            && wm.domains.iter().any(|d| {
                let dl = d.trim().to_ascii_lowercase();
                let d_bare = dl.strip_prefix("www.").unwrap_or(&dl);
                host == d_bare || host.ends_with(&format!(".{d_bare}"))
            })
        {
            match_quality = 2;
        }
        if match_quality == 0 {
            continue;
        }
        let rank = source_rank(&wm.source);
        // Precedence: explicit > learned > auto, then match quality.
        let better = match best {
            None => true,
            Some((best_rank, best_qual, _)) => rank > best_rank || (rank == best_rank && match_quality > best_qual),
        };
        if better {
            best = Some((rank, match_quality, wm));
        }
    }
    best.map(|(_, _, wm)| wm)
}

/// Match an explicit/learned/auto app mapping with strict precedence.
fn match_app_mapping<'a>(prefs: &'a RoutingPreferences, target: &str) -> Option<&'a AppMapping> {
    let q_norm = norm_token(target);
    let mut best: Option<(u8, &AppMapping)> = None;
    for am in &prefs.app_mappings {
        let matches = norm_token(&am.id) == q_norm
            || norm_token(&am.display_name) == q_norm
            || am.aliases.iter().any(|a| norm_token(a) == q_norm);
        if !matches {
            continue;
        }
        let rank = source_rank(&am.source);
        if best.is_none_or(|(best_rank, _)| rank > best_rank) {
            best = Some((rank, am));
        }
    }
    best.map(|(_, am)| am)
}

fn find_discovered_app<'a>(cache: &'a AppDiscoveryCache, query: &str) -> Option<&'a DiscoveredApp> {
    let q = norm_token(query);
    if q.is_empty() {
        return None;
    }
    // Pass 1: exact display name or alias match (prefer exe/system/uwp over duplicate shortcuts).
    let mut exact: Vec<&DiscoveredApp> = cache
        .apps
        .iter()
        .filter(|a| {
            norm_token(&a.display_name) == q || norm_token(&a.id) == q || a.aliases.iter().any(|al| norm_token(al) == q)
        })
        .collect();
    if !exact.is_empty() {
        exact.sort_by_key(|a| match a.launch_type.as_str() {
            "exe" | "system" => 0,
            "aumid" => 1,
            _ => 2,
        });
        return Some(exact[0]);
    }
    // Pass 2: prefix match when query is specific enough.
    if q.len() >= 3 {
        let mut pref: Vec<&DiscoveredApp> = cache
            .apps
            .iter()
            .filter(|a| norm_token(&a.display_name).starts_with(&q))
            .collect();
        if pref.len() == 1 {
            return Some(pref[0]);
        }
        if !pref.is_empty() {
            pref.sort_by_key(|a| a.display_name.len());
            // Only auto-pick if unambiguous prefix match starts cleanly as a word.
            let first = norm_token(&pref[0].display_name);
            if first == q || first.starts_with(&format!("{q} ")) {
                return Some(pref[0]);
            }
        }
    }
    None
}

/// Check if the requested target is blocked by `Private App` scope.
fn check_private_scope(session: &SessionContext, target_name: &str, is_website: bool) -> Option<RouteDecision> {
    let bound = session.target_app.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    let bound_norm = norm_token(bound);
    let target_norm = norm_token(target_name);
    let same = !is_website
        && !bound_norm.is_empty()
        && (target_norm == bound_norm
            || target_norm.starts_with(&format!("{bound_norm} "))
            || bound_norm.starts_with(&format!("{target_norm} ")));
    if same {
        return None;
    }
    Some(RouteDecision::BlockedByScope {
        bound_app: bound.to_string(),
        requested_target: target_name.to_string(),
        message: format!(
            "Blocked by Private App mode: this session is locked to '{bound}', so Wingsuit cannot open '{target_name}'. Switch scope to Whole Screen to open other apps or websites."
        ),
    })
}

/// Score discovered apps for disambiguation prompts (e.g. `"Open my coding app"`).
pub fn find_disambiguation_candidates(
    query: &str,
    cache: &AppDiscoveryCache,
    limit: usize,
) -> Vec<DisambiguationCandidate> {
    let q_norm = norm_token(query);
    let q_clean = q_norm
        .strip_prefix("my ")
        .or_else(|| q_norm.strip_prefix("a "))
        .or_else(|| q_norm.strip_prefix("an "))
        .unwrap_or(&q_norm)
        .trim();

    let category_keywords: &[(&[&str], &[&str])] = &[
        (
            &["coding", "code", "ide", "editor", "programming", "dev", "developer"],
            &[
                "visual studio code",
                "vs code",
                "vscode",
                "cursor",
                "windsurf",
                "antigravity",
                "pycharm",
                "intellij",
                "webstorm",
                "goland",
                "clion",
                "rider",
                "neovim",
                "vim",
                "sublime",
                "zed",
                "notepad++",
                "visual studio",
                "android studio",
                "eclipse",
                "code",
            ],
        ),
        (
            &["music", "audio", "song", "songs", "player"],
            &[
                "spotify",
                "apple music",
                "itunes",
                "vlc",
                "foobar",
                "winamp",
                "media player",
                "youtube music",
            ],
        ),
        (
            &["chat", "messaging", "messenger", "im"],
            &["whatsapp", "discord", "slack", "teams", "telegram", "signal", "zoom"],
        ),
        (
            &["mail", "email", "inbox"],
            &["outlook", "thunderbird", "mail", "spark", "gmail"],
        ),
        (
            &["notes", "note", "writing", "journal"],
            &[
                "notion",
                "obsidian",
                "onenote",
                "notepad",
                "typora",
                "logseq",
                "word",
                "libreoffice writer",
            ],
        ),
        (
            &["browser", "web", "internet"],
            &["brave", "chrome", "edge", "firefox", "opera", "vivaldi", "arc"],
        ),
        (
            &["design", "image", "photo", "paint", "draw", "graphics"],
            &[
                "figma",
                "photoshop",
                "gimp",
                "inkscape",
                "paint",
                "canva",
                "blender",
                "illustrator",
            ],
        ),
        (
            &["spreadsheet", "sheet", "sheets"],
            &["excel", "libreoffice calc", "calc"],
        ),
        (
            &["video", "movie", "movies", "media"],
            &["vlc", "mpv", "media player", "obs", "premiere", "davinci"],
        ),
    ];

    let q_words: Vec<&str> = q_clean
        .split_whitespace()
        .filter(|w| !matches!(*w, "app" | "application" | "program" | "tool" | "software"))
        .collect();

    let mut boosted_terms: Vec<&str> = Vec::new();
    for (triggers, targets) in category_keywords {
        if q_words.iter().any(|w| triggers.contains(w)) || triggers.iter().any(|t| q_clean.contains(t)) {
            boosted_terms.extend_from_slice(targets);
        }
    }

    let mut seen_names = std::collections::HashSet::new();
    let mut scored: Vec<DisambiguationCandidate> = Vec::new();

    for app in &cache.apps {
        let name_norm = norm_token(&app.display_name);
        if name_norm.is_empty()
            || launcher::is_denied_binary_or_ext(&app.executable_path) && !app.executable_path.is_empty()
        {
            continue;
        }
        let mut score = 0u32;

        // Category keyword match (highest signal for generic requests like "my coding app").
        for (idx, term) in boosted_terms.iter().enumerate() {
            if name_norm == *term {
                score = score.max(120u32.saturating_sub(idx as u32));
            } else if name_norm.contains(term) {
                score = score.max(95u32.saturating_sub(idx as u32));
            }
        }

        // Direct token overlap against display name and aliases.
        for w in &q_words {
            if w.len() < 2 {
                continue;
            }
            if name_norm == *w {
                score += 80;
            } else if name_norm.split_whitespace().any(|nw| nw == *w) {
                score += 45;
            } else if name_norm.contains(w) {
                score += 25;
            } else if app.aliases.iter().any(|al| norm_token(al).contains(w)) {
                score += 18;
            }
        }

        // Prefer real executables and AUMIDs over duplicate shortcuts when tied.
        if score > 0 {
            match app.launch_type.as_str() {
                "exe" | "system" => score += 3,
                "aumid" => score += 2,
                _ => score += 1,
            }
            let dedup_key = name_norm;
            if let Some(existing) = scored.iter_mut().find(|c| norm_token(&c.display_name) == dedup_key) {
                if score > existing.score {
                    *existing = DisambiguationCandidate {
                        id: app.id.clone(),
                        display_name: app.display_name.clone(),
                        launch_type: app.launch_type.clone(),
                        executable_path: app.executable_path.clone(),
                        aumid: app.aumid.clone(),
                        shortcut_path: app.shortcut_path.clone(),
                        score,
                    };
                }
            } else {
                seen_names.insert(dedup_key);
                scored.push(DisambiguationCandidate {
                    id: app.id.clone(),
                    display_name: app.display_name.clone(),
                    launch_type: app.launch_type.clone(),
                    executable_path: app.executable_path.clone(),
                    aumid: app.aumid.clone(),
                    shortcut_path: app.shortcut_path.clone(),
                    score,
                });
            }
        }
    }

    scored.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.display_name.cmp(&b.display_name)));
    scored.truncate(limit);
    scored
}

fn build_hint_for_website(wm: &WebsiteMapping, browser_override: Option<&BrowserPreference>) -> RoutingHint {
    let browser = browser_override
        .map(|b| b.id.clone())
        .unwrap_or_else(|| wm.browser_id.clone());
    let profile = browser_override
        .map(|b| b.default_profile.clone())
        .unwrap_or_else(|| wm.profile.clone());
    RoutingHint {
        app: Some(wm.id.clone()),
        display_name: Some(wm.name.clone()),
        url: Some(wm.url.clone()),
        browser: Some(browser),
        profile: Some(profile),
    }
}

// ============================================================================
// Wake-Word Phrase Stripping & Compound Multi-App Command Splitting
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeParse {
    NotWake,
    WakeOnly,
    Command(String),
}

/// Detect and strip a leading wake phrase (e.g. `"Hey Wingsuit, open YouTube"`).
/// Tolerates punctuation, casing, and common ASR variations (`"hey wing suit"`,
/// `"hi wingsuit"`, `"ok wingsuit"`, or bare `"wingsuit"`).
pub fn strip_wake_phrase(raw: &str, configured_phrase: &str) -> WakeParse {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return WakeParse::NotWake;
    }
    let clean_norm = |s: &str| -> String {
        s.to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let custom = clean_norm(configured_phrase);
    let mut candidates: Vec<String> = Vec::new();
    if !custom.is_empty() {
        candidates.push(custom.clone());
    }
    for alias in [
        "hey wingsuit",
        "hey wing suit",
        "hi wingsuit",
        "ok wingsuit",
        "okay wingsuit",
        "wingsuit",
        "wing suit",
    ] {
        if !candidates.iter().any(|c| c == alias) {
            candidates.push(alias.to_string());
        }
    }
    // Match longest phrase first so `"hey wingsuit"` consumes both words before `"wingsuit"`.
    candidates.sort_by_key(|b| std::cmp::Reverse(b.len()));

    let norm_input = clean_norm(trimmed);
    for phrase in candidates {
        if norm_input == phrase {
            return WakeParse::WakeOnly;
        }
        if norm_input.starts_with(&format!("{phrase} ")) {
            // Slice original text after the matching words to preserve casing/URLs in command.
            let phrase_words = phrase.split_whitespace().count();
            let mut count = 0usize;
            let mut in_word = false;
            let mut cut_idx = trimmed.len();
            for (i, ch) in trimmed.char_indices() {
                let is_alnum = ch.is_ascii_alphanumeric();
                if is_alnum && !in_word {
                    in_word = true;
                } else if !is_alnum && in_word {
                    in_word = false;
                    count += 1;
                    if count == phrase_words {
                        cut_idx = i;
                        break;
                    }
                }
            }
            let rest = trimmed[cut_idx..]
                .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
                .trim_end_matches(['.', '!', '?', ',', ';', ':'])
                .trim();
            if rest.is_empty() {
                return WakeParse::WakeOnly;
            }
            return WakeParse::Command(rest.to_string());
        }
    }
    WakeParse::NotWake
}

/// Split compound open commands such as `"Open Brave, Open Chrome, Open Edge"` or
/// `"Open Chrome and Notepad"` into individual simple open commands.
/// Returns `None` for single commands or genuine multi-step agent prompts like
/// `"Open WhatsApp and message Nana I'll call later"`.
pub fn split_compound_open_commands(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim().trim_end_matches(['.', '!', '?']).trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = strip_trailing_fillers(strip_leading_fillers(trimmed.to_string()));
    let low = clean.to_ascii_lowercase();
    let has_open_verb = ["open up ", "launch ", "start ", "open "]
        .iter()
        .any(|v| low.starts_with(v));
    if !has_open_verb {
        return None;
    }

    // Refuse splitting if any non-open action verb appears (multi-step task for AI planner).
    let action_verbs = [
        " message ",
        " send ",
        " write ",
        " type ",
        " search ",
        " find ",
        " check ",
        " call ",
        " reply ",
        " play ",
        " summarize ",
        " draft ",
        " click ",
        " scroll ",
        " explain ",
        " read ",
        " watch ",
        " create ",
        " delete ",
        " close ",
        " tell ",
        " email ",
        " ask ",
        " show ",
        " compose ",
        " download ",
        " upload ",
    ];
    let padded = format!(" {low} ");
    if action_verbs.iter().any(|v| padded.contains(v)) {
        return None;
    }

    // Split by commas, semicolons, and ` and ` / ` then `.
    let normalized = clean
        .replace(';', ",")
        .replace(" AND ", ", ")
        .replace(" And ", ", ")
        .replace(" and ", ", ")
        .replace(" then ", ", ");
    let parts: Vec<&str> = normalized.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }

    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let p_low = part.to_ascii_lowercase();
        let starts_verb = ["open up ", "launch ", "start ", "go to ", "open "]
            .iter()
            .any(|v| p_low.starts_with(v));
        let cmd = if starts_verb {
            part.to_string()
        } else {
            // Keep target concise (1-4 words max) so conversational sentences fall back to planner.
            if part.split_whitespace().count() > 4 {
                return None;
            }
            format!("Open {part}")
        };
        if parse_open_intent(&cmd).is_some() {
            out.push(cmd);
        } else {
            return None;
        }
    }
    if out.len() >= 2 { Some(out) } else { None }
}

/// Pure zero-LLM command router. Runs in `< 1ms` purely in memory.
pub fn route_command(
    command_text: &str,
    prefs: &RoutingPreferences,
    cache: &AppDiscoveryCache,
    session: &SessionContext,
) -> RouteDecision {
    let merged_prefs = merge_discovered_browsers(prefs, cache);
    let Some(intent) = parse_open_intent(command_text) else {
        return RouteDecision::PassToAgent {
            routing_hints: None,
            reason: "Not a direct open/launch command.".to_string(),
        };
    };

    // Multi-step command (e.g. "Open WhatsApp and message Nana I'll call later"):
    // attach minimal routing hints (NO local paths!) and pass to the existing AI agent planner.
    if intent.trailing_clause.is_some() {
        let override_browser = intent
            .browser_override
            .as_deref()
            .and_then(|q| resolve_browser(&merged_prefs, q));
        let hint = if let Some(wm) = match_website(&merged_prefs, &intent.target) {
            Some(build_hint_for_website(wm, override_browser))
        } else if let Some(am) = match_app_mapping(&merged_prefs, &intent.target) {
            Some(RoutingHint {
                app: Some(am.id.clone()),
                display_name: Some(am.display_name.clone()),
                url: None,
                browser: None,
                profile: None,
            })
        } else if let Some(b) = resolve_browser(&merged_prefs, &intent.target) {
            Some(RoutingHint {
                app: Some(b.id.clone()),
                display_name: Some(b.name.clone()),
                url: None,
                browser: Some(b.id.clone()),
                profile: Some(b.default_profile.clone()),
            })
        } else if looks_like_domain(&intent.target) {
            let full_url = if intent.target.starts_with("http://") || intent.target.starts_with("https://") {
                intent.target.clone()
            } else {
                format!("https://{}", intent.target)
            };
            let b = override_browser.or_else(|| default_browser(&merged_prefs));
            Some(RoutingHint {
                app: None,
                display_name: extract_host(&full_url),
                url: sanitize_url(&full_url).ok(),
                browser: b.map(|x| x.id.clone()),
                profile: b.map(|x| x.default_profile.clone()),
            })
        } else {
            None
        };
        return RouteDecision::PassToAgent {
            routing_hints: hint,
            reason: "Multi-step command forwarded to agent planner with routing hints.".to_string(),
        };
    }

    let is_personal_generic = intent.target.to_ascii_lowercase().starts_with("my ");

    // Resolve optional browser override ("open YouTube in Chrome").
    let browser_override = if let Some(ref bq) = intent.browser_override {
        match resolve_browser(&merged_prefs, bq) {
            Some(b) => Some(b),
            None => {
                // Unknown target after "in" might actually be a multi-word app name,
                // only error if target matches a known website or domain.
                if match_website(&merged_prefs, &intent.target).is_some() || looks_like_domain(&intent.target) {
                    return RouteDecision::Error {
                        message: format!(
                            "Could not find a configured browser matching '{bq}'. Available browsers: {}.",
                            merged_prefs
                                .browsers
                                .iter()
                                .map(|b| b.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    };
                }
                None
            }
        }
    } else {
        None
    };

    // 1. Website mappings (explicit > learned > auto).
    if let Some(wm) = match_website(&merged_prefs, &intent.target) {
        if let Some(blocked) = check_private_scope(session, &wm.name, true) {
            return blocked;
        }
        let clean_url = match sanitize_url(&wm.url) {
            Ok(u) => u,
            Err(e) => {
                return RouteDecision::Error {
                    message: format!("Invalid URL configured for {}: {e}", wm.name),
                };
            }
        };
        let browser = browser_override
            .or_else(|| {
                merged_prefs
                    .browsers
                    .iter()
                    .find(|b| b.id.eq_ignore_ascii_case(&wm.browser_id))
            })
            .or_else(|| default_browser(&merged_prefs));
        let Some(browser) = browser else {
            return RouteDecision::Error {
                message: format!("No browser is configured to open {}.", wm.name),
            };
        };
        let profile = if browser_override.is_some() || wm.profile.trim().is_empty() {
            sanitize_profile_name(&browser.default_profile)
        } else {
            sanitize_profile_name(&wm.profile)
        };
        return RouteDecision::Launch(LaunchPlan::Website {
            id: wm.id.clone(),
            target_name: wm.name.clone(),
            url: clean_url,
            browser_id: browser.id.clone(),
            browser_name: browser.name.clone(),
            executable_path: browser.executable_path.clone(),
            profile,
            reuse_existing_window: wm.reuse_existing_window,
        });
    }

    // 2. Direct URL or domain (e.g. "open github.com" or "open https://example.com").
    if looks_like_domain(&intent.target) {
        let candidate_url = if intent.target.starts_with("http://") || intent.target.starts_with("https://") {
            intent.target.clone()
        } else {
            format!("https://{}", intent.target)
        };
        let clean_url = match sanitize_url(&candidate_url) {
            Ok(u) => u,
            Err(e) => return RouteDecision::Error { message: e },
        };
        let label = extract_host(&clean_url).unwrap_or_else(|| clean_url.clone());
        if let Some(blocked) = check_private_scope(session, &label, true) {
            return blocked;
        }
        let Some(browser) = browser_override.or_else(|| default_browser(&merged_prefs)) else {
            return RouteDecision::Error {
                message: format!("No default browser is configured to open {label}."),
            };
        };
        return RouteDecision::Launch(LaunchPlan::Website {
            id: normalize_id(&label),
            target_name: label,
            url: clean_url,
            browser_id: browser.id.clone(),
            browser_name: browser.name.clone(),
            executable_path: browser.executable_path.clone(),
            profile: sanitize_profile_name(&browser.default_profile),
            reuse_existing_window: true,
        });
    }

    // 3. Refuse dangerous schemes explicitly if user tried "open file://..." or "open javascript:...".
    if intent.target.contains("://") || intent.target.to_ascii_lowercase().starts_with("javascript:") {
        return RouteDecision::Error {
            message: format!(
                "Refused unsafe URL '{}'. Only http:// and https:// websites can be opened.",
                intent.target
            ),
        };
    }

    // 4. Direct browser launch ("Open Brave", "Open Chrome", "Open Edge").
    if !is_personal_generic
        && intent.browser_override.is_none()
        && let Some(browser) = resolve_browser(&merged_prefs, &intent.target)
    {
        if let Some(blocked) = check_private_scope(session, &browser.name, false) {
            return blocked;
        }
        return RouteDecision::Launch(LaunchPlan::Browser {
            browser_id: browser.id.clone(),
            browser_name: browser.name.clone(),
            executable_path: browser.executable_path.clone(),
            profile: sanitize_profile_name(&browser.default_profile),
            reuse_existing_window: true,
        });
    }

    // 5. Explicit/learned/auto app mappings (precedence: explicit > learned > auto).
    if let Some(am) = match_app_mapping(&merged_prefs, &intent.target) {
        if let Some(blocked) = check_private_scope(session, &am.display_name, false) {
            return blocked;
        }
        let mut exe = am.executable_path.clone();
        let mut aumid = am.aumid.clone();
        let mut shortcut = String::new();
        let mut ltype = am.launch_type.clone();
        if exe.is_empty() && aumid.is_empty() {
            if let Some(disc) =
                find_discovered_app(cache, &am.display_name).or_else(|| find_discovered_app(cache, &am.id))
            {
                exe = disc.executable_path.clone();
                aumid = disc.aumid.clone();
                shortcut = disc.shortcut_path.clone();
                ltype = disc.launch_type.clone();
            }
        }
        return RouteDecision::Launch(LaunchPlan::App {
            id: am.id.clone(),
            target_name: am.display_name.clone(),
            launch_type: ltype,
            executable_path: exe,
            aumid,
            shortcut_path: shortcut,
            arguments: am.arguments.clone(),
        });
    }

    // 6. Denied binaries safety check (e.g. "open cmd", "open powershell").
    if launcher::is_denied_binary_or_ext(&intent.target) {
        return RouteDecision::Error {
            message: format!(
                "Wingsuit refused to launch '{}' directly for safety reasons.",
                intent.target
            ),
        };
    }

    // 7. Discovered installed app match (skip auto-match for "my ..." phrases so they disambiguate cleanly).
    if !is_personal_generic && let Some(disc) = find_discovered_app(cache, &intent.target) {
        if let Some(blocked) = check_private_scope(session, &disc.display_name, false) {
            return blocked;
        }
        return RouteDecision::Launch(LaunchPlan::App {
            id: disc.id.clone(),
            target_name: disc.display_name.clone(),
            launch_type: disc.launch_type.clone(),
            executable_path: disc.executable_path.clone(),
            aumid: disc.aumid.clone(),
            shortcut_path: disc.shortcut_path.clone(),
            arguments: Vec::new(),
        });
    }

    // 8. Disambiguation for unmatched app/alias requests (e.g. "Open my coding app").
    let candidates = find_disambiguation_candidates(&intent.target, cache, MAX_DISAMBIGUATION_CANDIDATES);
    let suggested_alias = intent.target.trim().to_ascii_lowercase();
    let message = if candidates.is_empty() {
        format!(
            "Could not find an app or website matching '{}'. You can add a mapping in Personal Computer Preferences.",
            intent.target
        )
    } else {
        let names = candidates
            .iter()
            .map(|c| c.display_name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "No saved mapping for '{}'. Closest matches: {names}. Pick one to save as an alias.",
            intent.target
        )
    };
    RouteDecision::NeedsDisambiguation {
        suggested_alias,
        candidates,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cache() -> AppDiscoveryCache {
        AppDiscoveryCache {
            version: DISCOVERY_CACHE_VERSION,
            updated_ms: 1000,
            browsers: vec![
                DiscoveredBrowser {
                    id: "brave".into(),
                    name: "Brave Browser".into(),
                    executable_path: r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe".into(),
                    profiles: vec!["Default".into(), "Profile 1".into()],
                    profile_labels: vec![
                        BrowserProfileInfo {
                            directory: "Default".into(),
                            name: "Personal".into(),
                        },
                        BrowserProfileInfo {
                            directory: "Profile 1".into(),
                            name: "Work".into(),
                        },
                    ],
                    source: "registry".into(),
                },
                DiscoveredBrowser {
                    id: "chrome".into(),
                    name: "Google Chrome".into(),
                    executable_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
                    profiles: vec!["Default".into()],
                    profile_labels: vec![],
                    source: "registry".into(),
                },
                DiscoveredBrowser {
                    id: "edge".into(),
                    name: "Microsoft Edge".into(),
                    executable_path: r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".into(),
                    profiles: vec!["Default".into()],
                    profile_labels: vec![],
                    source: "standard_path".into(),
                },
            ],
            apps: vec![
                DiscoveredApp {
                    id: "notepad".into(),
                    display_name: "Notepad".into(),
                    aliases: vec!["notepad".into(), "notepad.exe".into()],
                    launch_type: "system".into(),
                    executable_path: r"C:\Windows\System32\notepad.exe".into(),
                    shortcut_path: String::new(),
                    aumid: String::new(),
                    source: "system32".into(),
                },
                DiscoveredApp {
                    id: "vscode".into(),
                    display_name: "Visual Studio Code".into(),
                    aliases: vec!["code".into(), "vs code".into()],
                    launch_type: "exe".into(),
                    executable_path: r"C:\Users\runneradmin\AppData\Local\Programs\Microsoft VS Code\Code.exe".into(),
                    shortcut_path: String::new(),
                    aumid: String::new(),
                    source: "app_paths".into(),
                },
                DiscoveredApp {
                    id: "cursor".into(),
                    display_name: "Cursor".into(),
                    aliases: vec!["cursor".into()],
                    launch_type: "exe".into(),
                    executable_path: r"C:\Users\runneradmin\AppData\Local\Programs\cursor\Cursor.exe".into(),
                    shortcut_path: String::new(),
                    aumid: String::new(),
                    source: "start_menu".into(),
                },
                DiscoveredApp {
                    id: "pycharm".into(),
                    display_name: "PyCharm Community".into(),
                    aliases: vec!["pycharm".into()],
                    launch_type: "shortcut".into(),
                    executable_path: String::new(),
                    shortcut_path: r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\PyCharm.lnk".into(),
                    aumid: String::new(),
                    source: "start_menu".into(),
                },
                DiscoveredApp {
                    id: "spotify".into(),
                    display_name: "Spotify".into(),
                    aliases: vec!["spotify".into()],
                    launch_type: "aumid".into(),
                    executable_path: String::new(),
                    shortcut_path: String::new(),
                    aumid: "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into(),
                    source: "uwp".into(),
                },
            ],
        }
    }

    #[test]
    fn routes_default_websites_and_filler_variants() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext::default();

        for (cmd, expected_browser, expected_url) in [
            ("Open YouTube", "brave", "https://www.youtube.com"),
            ("please launch yt", "brave", "https://www.youtube.com"),
            ("Open Instagram", "brave", "https://www.instagram.com"),
            ("go to insta please", "brave", "https://www.instagram.com"),
            ("Open WhatsApp", "chrome", "https://web.whatsapp.com"),
            ("start whatsapp web", "chrome", "https://web.whatsapp.com"),
            ("can you open wa", "chrome", "https://web.whatsapp.com"),
        ] {
            match route_command(cmd, &prefs, &cache, &ctx) {
                RouteDecision::Launch(LaunchPlan::Website {
                    browser_id,
                    url,
                    reuse_existing_window,
                    ..
                }) => {
                    assert_eq!(browser_id, expected_browser, "for '{cmd}'");
                    assert_eq!(url, expected_url, "for '{cmd}'");
                    assert!(reuse_existing_window, "for '{cmd}'");
                }
                other => panic!("unexpected route for '{cmd}': {other:?}"),
            }
        }
    }

    #[test]
    fn supports_one_off_browser_override() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext::default();

        match route_command("Open YouTube in Chrome", &prefs, &cache, &ctx) {
            RouteDecision::Launch(LaunchPlan::Website {
                browser_id,
                url,
                browser_name,
                ..
            }) => {
                assert_eq!(browser_id, "chrome");
                assert_eq!(browser_name, "Google Chrome");
                assert_eq!(url, "https://www.youtube.com");
            }
            other => panic!("expected chrome override, got {other:?}"),
        }

        match route_command("Open github.com in Edge", &prefs, &cache, &ctx) {
            RouteDecision::Launch(LaunchPlan::Website { browser_id, url, .. }) => {
                assert_eq!(browser_id, "edge");
                assert_eq!(url, "https://github.com");
            }
            other => panic!("expected edge domain override, got {other:?}"),
        }
    }

    #[test]
    fn explicit_mapping_overrides_learned_and_default() {
        let mut prefs = default_preferences();
        prefs.website_mappings = vec![
            WebsiteMapping {
                id: "yt-learned".into(),
                name: "YouTube Learned".into(),
                url: "https://www.youtube.com".into(),
                domains: vec!["youtube.com".into()],
                aliases: vec!["youtube".into()],
                browser_id: "edge".into(),
                profile: "Default".into(),
                reuse_existing_window: true,
                source: "learned".into(),
            },
            WebsiteMapping {
                id: "yt-explicit".into(),
                name: "YouTube".into(),
                url: "https://www.youtube.com".into(),
                domains: vec!["youtube.com".into()],
                aliases: vec!["youtube".into()],
                browser_id: "brave".into(),
                profile: "Profile 1".into(),
                reuse_existing_window: true,
                source: "explicit".into(),
            },
        ];
        let cache = sample_cache();
        let ctx = SessionContext::default();

        match route_command("Open YouTube", &prefs, &cache, &ctx) {
            RouteDecision::Launch(LaunchPlan::Website {
                browser_id, profile, ..
            }) => {
                assert_eq!(browser_id, "brave");
                assert_eq!(profile, "Profile 1");
            }
            other => panic!("expected explicit mapping to win, got {other:?}"),
        }
    }

    #[test]
    fn routes_browsers_and_apps_directly() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext::default();

        for (cmd, expected_id) in [
            ("Open Brave", "brave"),
            ("Open Chrome", "chrome"),
            ("Open Edge", "edge"),
        ] {
            match route_command(cmd, &prefs, &cache, &ctx) {
                RouteDecision::Launch(LaunchPlan::Browser { browser_id, .. }) => {
                    assert_eq!(browser_id, expected_id, "for '{cmd}'");
                }
                other => panic!("unexpected route for '{cmd}': {other:?}"),
            }
        }

        match route_command("Open Notepad", &prefs, &cache, &ctx) {
            RouteDecision::Launch(LaunchPlan::App {
                target_name,
                executable_path,
                ..
            }) => {
                assert_eq!(target_name, "Notepad");
                assert!(executable_path.to_ascii_lowercase().ends_with("notepad.exe"));
            }
            other => panic!("expected Notepad launch, got {other:?}"),
        }
    }

    #[test]
    fn coding_app_returns_disambiguation_with_ide_candidates() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext::default();

        match route_command("Open my coding app", &prefs, &cache, &ctx) {
            RouteDecision::NeedsDisambiguation {
                suggested_alias,
                candidates,
                ..
            } => {
                assert_eq!(suggested_alias, "my coding app");
                assert!(!candidates.is_empty());
                assert!(candidates.len() <= 3);
                let names: Vec<&str> = candidates.iter().map(|c| c.display_name.as_str()).collect();
                assert!(names.contains(&"Visual Studio Code"), "got {names:?}");
                assert!(names.contains(&"Cursor"), "got {names:?}");
            }
            other => panic!("expected NeedsDisambiguation, got {other:?}"),
        }
    }

    #[test]
    fn multi_step_prompt_passes_to_agent_with_privacy_safe_hints() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext::default();

        match route_command("Open WhatsApp and message Nana I'll call later", &prefs, &cache, &ctx) {
            RouteDecision::PassToAgent { routing_hints, .. } => {
                let hint = routing_hints.expect("should include whatsapp hint");
                assert_eq!(hint.app.as_deref(), Some("whatsapp"));
                assert_eq!(hint.url.as_deref(), Some("https://web.whatsapp.com"));
                assert_eq!(hint.browser.as_deref(), Some("chrome"));
                let serialized = serde_json::to_string(&hint).unwrap();
                assert!(!serialized.contains("Program Files"), "must never leak exe paths");
            }
            other => panic!("expected PassToAgent, got {other:?}"),
        }

        // Non-open command passes through untouched.
        match route_command("Summarize what is on my screen", &prefs, &cache, &ctx) {
            RouteDecision::PassToAgent { routing_hints, .. } => assert!(routing_hints.is_none()),
            other => panic!("expected PassToAgent without hints, got {other:?}"),
        }
    }

    #[test]
    fn private_app_scope_blocks_other_apps_and_websites_clearly() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext {
            mode: "background".into(),
            target_app: Some("Notepad".into()),
        };

        match route_command("Open YouTube", &prefs, &cache, &ctx) {
            RouteDecision::BlockedByScope { bound_app, message, .. } => {
                assert_eq!(bound_app, "Notepad");
                assert!(message.contains("Whole Screen"), "{message}");
                assert!(!message.contains("bad_command"), "{message}");
            }
            other => panic!("expected BlockedByScope, got {other:?}"),
        }

        match route_command("Open Notepad", &prefs, &cache, &ctx) {
            RouteDecision::Launch(LaunchPlan::App { target_name, .. }) => assert_eq!(target_name, "Notepad"),
            other => panic!("same bound app should be allowed, got {other:?}"),
        }
    }

    #[test]
    fn sanitizes_urls_paths_and_aumids() {
        assert!(sanitize_url("https://www.youtube.com/watch?v=123").is_ok());
        assert!(sanitize_url("http://localhost:3000").is_ok());
        assert!(sanitize_url("javascript:alert(1)").is_err());
        assert!(sanitize_url("file:///C:/Windows/win.ini").is_err());
        assert!(sanitize_url("https://user:pass@example.com").is_err());
        assert!(sanitize_url("https://example.com & calc").is_err());

        assert!(validate_executable_path_syntax(r"C:\Program Files\Brave\brave.exe").is_ok());
        assert!(validate_executable_path_syntax(r"C:\Windows\System32\cmd.exe").is_err());
        assert!(validate_executable_path_syntax(r"\\server\share\evil.exe").is_err());
        assert!(validate_executable_path_syntax(r"C:\Apps\..\..\Windows\System32\powershell.exe").is_err());

        assert!(is_safe_aumid("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"));
        assert!(!is_safe_aumid("cmd.exe /c dir"));
        assert!(!is_safe_aumid(""));
    }

    #[test]
    fn preferences_round_trip_and_corrupt_fallback() {
        let dir = std::env::temp_dir().join(format!("wingsuit-routing-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(PREFERENCES_FILE);

        let initial = load_or_init_preferences(&path);
        assert_eq!(initial.default_browser_id, "brave");
        assert!(path.is_file());

        let updated = set_default_browser_at(&path, "chrome", Some("Profile 2")).unwrap();
        assert_eq!(updated.default_browser_id, "chrome");

        let reloaded = load_preferences_from(&path);
        assert_eq!(reloaded.default_browser_id, "chrome");
        assert_eq!(
            reloaded
                .browsers
                .iter()
                .find(|b| b.id == "chrome")
                .unwrap()
                .default_profile,
            "Profile 2"
        );

        let after_reset = reset_preferences_at(&path).unwrap();
        assert_eq!(after_reset.default_browser_id, "brave");

        // Corrupt file falls back cleanly to defaults.
        std::fs::write(&path, b"{not valid json!!!").unwrap();
        let fallback = load_preferences_from(&path);
        assert_eq!(fallback.version, PREFERENCES_VERSION);
        assert_eq!(fallback.default_browser_id, "brave");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strips_conversational_greetings_and_punctuation_for_fast_routing() {
        let prefs = default_preferences();
        let cache = sample_cache();
        let ctx = SessionContext::default();

        for (cmd, expected_browser, expected_url) in [
            ("Hey open Instagram.", "brave", "https://www.instagram.com"),
            ("Hi, open YouTube!", "brave", "https://www.youtube.com"),
            ("Okay, open WhatsApp.", "chrome", "https://web.whatsapp.com"),
            ("Hello please launch yt?", "brave", "https://www.youtube.com"),
            ("Ok just open insta.", "brave", "https://www.instagram.com"),
            ("Hey, could you open wa please!", "chrome", "https://web.whatsapp.com"),
        ] {
            match route_command(cmd, &prefs, &cache, &ctx) {
                RouteDecision::Launch(LaunchPlan::Website { browser_id, url, .. }) => {
                    assert_eq!(browser_id, expected_browser, "for '{cmd}'");
                    assert_eq!(url, expected_url, "for '{cmd}'");
                }
                other => panic!("expected fast website route for '{cmd}', got {other:?}"),
            }
        }
    }

    #[test]
    fn sanitize_url_rejects_shell_metacharacters_and_keeps_normal_query_params() {
        assert!(sanitize_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ").is_ok());
        assert!(sanitize_url("https://example.com/path/to/page?tab=settings").is_ok());
        for bad in [
            "https://example.com/?a=1&whoami",
            "https://example.com/foo|calc",
            "https://example.com/foo;notepad",
            "https://example.com/$(id)",
            "https://example.com/`whoami`",
            "https://example.com/a\r\nb",
        ] {
            assert!(sanitize_url(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn parses_wake_phrase_and_strips_command() {
        assert_eq!(strip_wake_phrase("Hey Wingsuit", "hey wingsuit"), WakeParse::WakeOnly);
        assert_eq!(strip_wake_phrase("hey, wingsuit!", "hey wingsuit"), WakeParse::WakeOnly);
        assert_eq!(
            strip_wake_phrase("Hey Wingsuit, open YouTube", "hey wingsuit"),
            WakeParse::Command("open YouTube".to_string())
        );
        assert_eq!(
            strip_wake_phrase("Hey wing suit open Instagram.", "hey wingsuit"),
            WakeParse::Command("open Instagram".to_string())
        );
        assert_eq!(
            strip_wake_phrase("Wingsuit, open WhatsApp", "hey wingsuit"),
            WakeParse::Command("open WhatsApp".to_string())
        );
        assert_eq!(strip_wake_phrase("Open YouTube", "hey wingsuit"), WakeParse::NotWake);
        assert_eq!(
            strip_wake_phrase("good morning everyone", "hey wingsuit"),
            WakeParse::NotWake
        );
    }

    #[test]
    fn splits_compound_open_commands_without_breaking_multi_step_prompts() {
        assert_eq!(
            split_compound_open_commands("Open Brave, Open Chrome, Open Edge"),
            Some(vec!["Open Brave".into(), "Open Chrome".into(), "Open Edge".into()])
        );
        assert_eq!(
            split_compound_open_commands("Open Chrome and Notepad"),
            Some(vec!["Open Chrome".into(), "Open Notepad".into()])
        );
        assert_eq!(
            split_compound_open_commands("Open YouTube, Instagram and WhatsApp"),
            Some(vec![
                "Open YouTube".into(),
                "Open Instagram".into(),
                "Open WhatsApp".into()
            ])
        );
        // Must NOT split real multi-step prompts meant for the AI agent planner.
        assert_eq!(
            split_compound_open_commands("Open WhatsApp and message Nana I'll call later"),
            None
        );
        assert_eq!(
            split_compound_open_commands("Open Notepad and write meeting notes"),
            None
        );
        assert_eq!(split_compound_open_commands("Open YouTube"), None);
    }

    #[test]
    fn parses_chromium_local_state_profiles_read_only() {
        let raw = r#"{
            "profile": {
                "info_cache": {
                    "Profile 2": { "name": "Work" },
                    "Default": { "name": "Personal" },
                    "../Evil": { "name": "Bad" }
                }
            }
        }"#;
        let profiles = parse_chromium_local_state_profiles(raw);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].directory, "Default");
        assert_eq!(profiles[0].name, "Personal");
        assert_eq!(profiles[1].directory, "Profile 2");
        assert_eq!(profiles[1].name, "Work");
    }
}
