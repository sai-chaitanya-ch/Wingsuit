//! Auto Wi-Fi Detection & Multi-Network Captive Portal Auto-Login (`~/.wingsuit/wifi_portal.json`).
//!
//! Features:
//! 1. Supports **multiple Wi-Fi network configs** in priority order (e.g. campus captive portal
//!    networks like `MB-University`, regular WPA networks like `MB University`, and mobile hotspots
//!    like `OPPO Reno15 5G 405A`).
//! 2. Each network can independently enable/disable captive portal login, choose whether a portal
//!    password is required, and pick its login mode:
//!    - `auto` (default): detects Sophos/Cyberoam portals (`httpclient.html`) and logs in directly
//!      via `POST /login.xml` (instant, zero browser/Selenium/ChromeDriver required); otherwise opens
//!      the resolved browser + profile and runs sequential autofill.
//!    - `sophos`: direct HTTP POST to Sophos/Cyberoam `login.xml`.
//!    - `browser`: opens the resolved browser + profile and runs sequential autofill.
//! 3. Fixes browser executable resolution by merging `win::routing::get_discovered(false)` and
//!    checking standard Windows install paths (never tries to spawn literal `"auto-detected"`).
//! 4. Security: portal passwords are stored per-network in Windows Credential Manager
//!    (`Wingsuit:WIFI_PORTAL_PW_<id>`), never plaintext in JSON and never logged.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::app::creds;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const PORTAL_CRED_ACCOUNT: &str = "WIFI_PORTAL_PASSWORD";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Password,
    Button,
    WaitMs,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortalStep {
    pub order: u32,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default)]
    pub css_selector: String,
    /// Value for non-sensitive text fields (e.g., username). Leave empty when using `use_secret`.
    #[serde(default)]
    pub value: String,
    /// If true, pulls the password from Windows Credential Manager so it is never stored plaintext.
    #[serde(default)]
    pub use_secret: bool,
    #[serde(default)]
    pub tab_presses_before: u32,
    #[serde(default)]
    pub press_enter_after: bool,
}

pub fn default_portal_steps() -> Vec<PortalStep> {
    vec![
        PortalStep {
            order: 1,
            label: "Username / Roll No".into(),
            kind: FieldKind::Text,
            css_selector: "input[type=text], input[name*=user i]".into(),
            value: String::new(),
            use_secret: false,
            tab_presses_before: 0,
            press_enter_after: false,
        },
        PortalStep {
            order: 2,
            label: "Password".into(),
            kind: FieldKind::Password,
            css_selector: "input[type=password]".into(),
            value: String::new(),
            use_secret: true,
            tab_presses_before: 1,
            press_enter_after: false,
        },
        PortalStep {
            order: 3,
            label: "Connect / Login Button".into(),
            kind: FieldKind::Button,
            css_selector: "button[type=submit], input[type=submit]".into(),
            value: String::new(),
            use_secret: false,
            tab_presses_before: 1,
            press_enter_after: true,
        },
    ]
}

fn default_browser() -> String {
    "chrome".into()
}
fn default_profile() -> String {
    "Default".into()
}
fn default_true() -> bool {
    true
}
fn default_verify_timeout() -> u32 {
    12
}
fn default_portal_mode() -> String {
    "auto".into()
}

pub fn normalize_network_id(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if matches!(ch, '-' | '_' | ' ') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').chars().take(48).collect::<String>();
    if out.is_empty() { "network".into() } else { out }
}

pub fn normalize_portal_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "sophos" | "http" | "direct" => "sophos".into(),
        "browser" | "autofill" => "browser".into(),
        _ => "auto".into(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WifiNetworkConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub ssid: String,
    #[serde(default = "default_one")]
    pub priority: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// True when this Wi-Fi network redirects to a web captive portal after connecting.
    /// False for normal WPA/hotspot networks that provide internet directly.
    #[serde(default)]
    pub has_portal: bool,
    #[serde(default)]
    pub portal_url: String,
    /// `"auto"` | `"sophos"` | `"browser"`.
    #[serde(default = "default_portal_mode")]
    pub portal_mode: String,
    /// True when the captive portal login requires a password in addition to (or instead of) username.
    /// False for username-only or click-through portals.
    #[serde(default = "default_true")]
    pub portal_requires_password: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default = "default_browser")]
    pub browser_id: String,
    #[serde(default = "default_profile")]
    pub browser_profile: String,
    #[serde(default = "default_true")]
    pub close_tab_after_login: bool,
    #[serde(default = "default_verify_timeout")]
    pub verify_timeout_sec: u32,
    #[serde(default)]
    pub steps: Vec<PortalStep>,
}

fn default_one() -> u32 {
    1
}

impl Default for WifiNetworkConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            ssid: String::new(),
            priority: 1,
            enabled: true,
            has_portal: false,
            portal_url: String::new(),
            portal_mode: default_portal_mode(),
            portal_requires_password: true,
            username: String::new(),
            browser_id: default_browser(),
            browser_profile: default_profile(),
            close_tab_after_login: true,
            verify_timeout_sec: default_verify_timeout(),
            steps: default_portal_steps(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WifiPortalConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub networks: Vec<WifiNetworkConfig>,
    // Legacy single-network fields kept for automatic read-only migration.
    #[serde(default, skip_serializing)]
    pub preferred_ssids: Vec<String>,
    #[serde(default, skip_serializing)]
    pub portal_url: String,
    #[serde(default, skip_serializing)]
    pub browser_id: String,
    #[serde(default, skip_serializing)]
    pub browser_profile: String,
    #[serde(default = "default_true", skip_serializing)]
    pub close_tab_after_login: bool,
    #[serde(default = "default_verify_timeout", skip_serializing)]
    pub verify_timeout_sec: u32,
    #[serde(default, skip_serializing)]
    pub steps: Vec<PortalStep>,
}

impl Default for WifiPortalConfig {
    fn default() -> Self {
        WifiPortalConfig {
            enabled: false,
            networks: Vec::new(),
            preferred_ssids: Vec::new(),
            portal_url: String::new(),
            browser_id: default_browser(),
            browser_profile: default_profile(),
            close_tab_after_login: true,
            verify_timeout_sec: default_verify_timeout(),
            steps: default_portal_steps(),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WifiStatus {
    pub connected: bool,
    pub ssid: String,
    pub signal: String,
    pub internet_ok: bool,
    pub portal_suspected: bool,
    pub message: String,
}

pub fn config_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".wingsuit").join("wifi_portal.json"))
}

/// Migrate a legacy single-network `wifi_portal.json` into `networks`, returning any
/// plaintext step passwords discovered so they can be moved safely into Credential Manager.
pub fn migrate_legacy_config(cfg: &mut WifiPortalConfig) -> Vec<(String, String)> {
    let mut migrated_secrets = Vec::new();
    if cfg.networks.is_empty() && (!cfg.preferred_ssids.is_empty() || !cfg.portal_url.trim().is_empty()) {
        let mut sorted_steps = cfg.steps.clone();
        sorted_steps.sort_by_key(|s| s.order);
        let legacy_user = sorted_steps
            .iter()
            .find(|s| s.kind == FieldKind::Text && !s.value.trim().is_empty())
            .map(|s| s.value.trim().to_string())
            .unwrap_or_default();
        let legacy_pw = sorted_steps
            .iter()
            .find(|s| s.kind == FieldKind::Password && !s.value.trim().is_empty())
            .map(|s| s.value.clone())
            .unwrap_or_default();
        // Scrub plaintext password from migrated steps.
        for s in &mut sorted_steps {
            if s.kind == FieldKind::Password {
                s.value.clear();
                s.use_secret = true;
            }
        }
        let ssids = if cfg.preferred_ssids.is_empty() {
            vec![String::new()]
        } else {
            cfg.preferred_ssids.clone()
        };
        let has_portal = !cfg.portal_url.trim().is_empty();
        for (idx, ssid) in ssids.into_iter().enumerate() {
            let ssid_clean = ssid.trim().to_string();
            let id = if ssid_clean.is_empty() {
                format!("network-{}", idx + 1)
            } else {
                normalize_network_id(&ssid_clean)
            };
            let net = WifiNetworkConfig {
                id: id.clone(),
                ssid: ssid_clean,
                priority: (idx as u32) + 1,
                enabled: true,
                has_portal: idx == 0 && has_portal,
                portal_url: if idx == 0 {
                    cfg.portal_url.trim().to_string()
                } else {
                    String::new()
                },
                portal_mode: "auto".into(),
                portal_requires_password: true,
                username: if idx == 0 { legacy_user.clone() } else { String::new() },
                browser_id: if cfg.browser_id.trim().is_empty() {
                    default_browser()
                } else {
                    cfg.browser_id.trim().to_string()
                },
                browser_profile: if cfg.browser_profile.trim().is_empty() {
                    default_profile()
                } else {
                    cfg.browser_profile.trim().to_string()
                },
                close_tab_after_login: cfg.close_tab_after_login,
                verify_timeout_sec: cfg.verify_timeout_sec.clamp(3, 45),
                steps: if sorted_steps.is_empty() {
                    default_portal_steps()
                } else {
                    sorted_steps.clone()
                },
            };
            if idx == 0 && !legacy_pw.is_empty() {
                migrated_secrets.push((id, legacy_pw.clone()));
            }
            cfg.networks.push(net);
        }
    }

    // Scrub any plaintext password values inside `networks[i].steps` too.
    for net in &mut cfg.networks {
        if net.id.trim().is_empty() {
            net.id = normalize_network_id(&net.ssid);
        }
        net.portal_mode = normalize_portal_mode(&net.portal_mode);
        net.steps.sort_by_key(|s| s.order);
        for s in &mut net.steps {
            if s.kind == FieldKind::Password && !s.value.trim().is_empty() {
                migrated_secrets.push((net.id.clone(), s.value.clone()));
                s.value.clear();
                s.use_secret = true;
            }
        }
    }

    // Ensure unique IDs and sequential priorities.
    let mut seen = std::collections::HashSet::new();
    for (idx, net) in cfg.networks.iter_mut().enumerate() {
        let base = if net.id.trim().is_empty() {
            normalize_network_id(&net.ssid)
        } else {
            normalize_network_id(&net.id)
        };
        let mut candidate = base.clone();
        let mut n = 2u32;
        while !seen.insert(candidate.clone()) {
            candidate = format!("{base}-{n}");
            n += 1;
        }
        net.id = candidate;
        if net.priority == 0 {
            net.priority = (idx as u32) + 1;
        }
    }
    cfg.networks.sort_by_key(|n| n.priority);
    for (idx, net) in cfg.networks.iter_mut().enumerate() {
        net.priority = (idx as u32) + 1;
    }

    migrated_secrets
}

pub fn load_config() -> WifiPortalConfig {
    let Some(p) = config_path() else {
        return WifiPortalConfig::default();
    };
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return WifiPortalConfig::default();
    };
    let had_legacy = !raw.contains("\"networks\"");
    let mut cfg: WifiPortalConfig = serde_json::from_str(&raw).unwrap_or_default();
    let migrated_secrets = migrate_legacy_config(&mut cfg);
    let had_plaintext_pw = !migrated_secrets.is_empty();
    for (net_id, pw) in migrated_secrets {
        if !creds::has_wifi_secret(&net_id) {
            let _ = creds::save_wifi_secret(&net_id, &pw);
        }
        if !creds::has_custom(PORTAL_CRED_ACCOUNT) {
            let _ = creds::save_custom(PORTAL_CRED_ACCOUNT, &pw);
        }
    }
    // Persist scrubbed multi-network format automatically once migrated.
    if (had_legacy || had_plaintext_pw) && !cfg.networks.is_empty() {
        let _ = save_config(&mut cfg);
    }
    cfg
}

pub fn save_config(cfg: &mut WifiPortalConfig) -> Result<(), String> {
    let migrated_secrets = migrate_legacy_config(cfg);
    for (net_id, pw) in migrated_secrets {
        let _ = creds::save_wifi_secret(&net_id, &pw);
    }
    for net in &mut cfg.networks {
        net.ssid = net.ssid.trim().to_string();
        net.portal_url = net.portal_url.trim().to_string();
        net.username = net.username.trim().to_string();
        net.browser_profile = net.browser_profile.trim().to_string();
        net.verify_timeout_sec = net.verify_timeout_sec.clamp(3, 45);
        if net.has_portal && !net.portal_url.is_empty() {
            let u = net.portal_url.as_str();
            if !u.starts_with("http://") && !u.starts_with("https://") {
                return Err(format!(
                    "Portal URL for '{}' must start with http:// or https://",
                    if net.ssid.is_empty() { &net.id } else { &net.ssid }
                ));
            }
        }
        net.steps.sort_by_key(|s| s.order);
        for (i, s) in net.steps.iter_mut().enumerate() {
            s.order = (i as u32) + 1;
        }
    }
    let p = config_path().ok_or("Cannot determine user profile directory")?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    let data = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    if let Err(err) = std::fs::rename(&tmp, &p) {
        let _ = std::fs::remove_file(&p);
        std::fs::rename(&tmp, &p).map_err(|e2| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not save wifi_portal.json: {err}; retry: {e2}")
        })?;
    }
    Ok(())
}

/// Store legacy portal password in Windows Credential Manager (never plaintext in JSON).
pub fn save_portal_secret(password: &str) -> Result<(), String> {
    creds::save_custom(PORTAL_CRED_ACCOUNT, password)
}

pub fn has_portal_secret() -> bool {
    creds::has_custom(PORTAL_CRED_ACCOUNT)
}

pub fn read_network_password(net: &WifiNetworkConfig) -> Option<String> {
    if !net.portal_requires_password {
        return None;
    }
    creds::read_wifi_secret(&net.id).or_else(|| creds::read_custom(PORTAL_CRED_ACCOUNT))
}

pub fn network_ids_with_secrets(cfg: &WifiPortalConfig) -> Vec<String> {
    let has_legacy = creds::has_custom(PORTAL_CRED_ACCOUNT);
    cfg.networks
        .iter()
        .filter(|n| creds::has_wifi_secret(&n.id) || (n.has_portal && has_legacy && n.priority == 1))
        .map(|n| n.id.clone())
        .collect()
}

pub fn parse_netsh_interfaces(output: &str) -> (bool, String, String) {
    let mut connected = false;
    let mut ssid = String::new();
    let mut signal = String::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "state" && val.eq_ignore_ascii_case("connected") {
                connected = true;
            } else if key == "ssid" && !val.is_empty() && ssid.is_empty() {
                ssid = val.to_string();
            } else if key == "signal" && !val.is_empty() {
                signal = val.to_string();
            }
        }
    }
    (connected, ssid, signal)
}

pub fn parse_netsh_profiles(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().to_ascii_lowercase().contains("user profile")
        {
            let name = v.trim();
            if !name.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(name)) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// List saved Windows Wi-Fi profiles (`netsh wlan show profiles`).
pub fn list_saved_profiles() -> Vec<String> {
    let out = Command::new("netsh.exe")
        .args(["wlan", "show", "profiles"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(o) => parse_netsh_profiles(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => Vec::new(),
    }
}

/// Quick HTTP connectivity check matching Windows NCSI (`Microsoft Connect Test`).
pub fn check_internet_ok() -> bool {
    let Ok(mut addrs) = ("www.msftconnecttest.com", 80u16).to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(1800)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(1800)));
    let req = "GET /connecttest.txt HTTP/1.1\r\nHost: www.msftconnecttest.com\r\nConnection: close\r\n\r\n";
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let body = std::str::from_utf8(&buf[..n]).unwrap_or("");
    body.contains("Microsoft Connect Test")
}

pub fn check_status() -> WifiStatus {
    let out = Command::new("netsh.exe")
        .args(["wlan", "show", "interfaces"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let (connected, ssid, signal) = match out {
        Ok(o) => parse_netsh_interfaces(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => (false, String::new(), String::new()),
    };
    let internet_ok = check_internet_ok();
    let portal_suspected = connected && !internet_ok;
    let message = if internet_ok {
        if connected {
            format!("Connected to {ssid} ({signal}) · Internet OK")
        } else {
            "Internet OK (wired / non-Wi-Fi)".into()
        }
    } else if portal_suspected {
        format!("Connected to {ssid}, but captive portal login may be required.")
    } else {
        "Wi-Fi disconnected.".into()
    };
    WifiStatus {
        connected,
        ssid,
        signal,
        internet_ok,
        portal_suspected,
        message,
    }
}

pub fn connect_ssid(ssid: &str) -> Result<(), String> {
    let clean = ssid.trim();
    if clean.is_empty() {
        return Err("Empty SSID".into());
    }
    let out = Command::new("netsh.exe")
        .args(["wlan", "connect", &format!("name={clean}")])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("netsh wlan connect failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Could not connect to '{clean}': {}",
            String::from_utf8_lossy(&out.stdout).trim()
        ));
    }
    Ok(())
}

// ============================================================================
// Browser Executable Resolution (Fixes `"auto-detected": program not found`)
// ============================================================================

fn standard_browser_paths(browser_id: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    let add = |list: &mut Vec<PathBuf>, base: &Option<PathBuf>, rel: &str| {
        if let Some(b) = base {
            list.push(b.join(rel));
        }
    };

    match browser_id.to_ascii_lowercase().as_str() {
        "chrome" => {
            add(&mut paths, &pf, r"Google\Chrome\Application\chrome.exe");
            add(&mut paths, &pf86, r"Google\Chrome\Application\chrome.exe");
            add(&mut paths, &local, r"Google\Chrome\Application\chrome.exe");
        }
        "brave" => {
            add(&mut paths, &pf, r"BraveSoftware\Brave-Browser\Application\brave.exe");
            add(&mut paths, &pf86, r"BraveSoftware\Brave-Browser\Application\brave.exe");
            add(&mut paths, &local, r"BraveSoftware\Brave-Browser\Application\brave.exe");
        }
        "edge" => {
            add(&mut paths, &pf86, r"Microsoft\Edge\Application\msedge.exe");
            add(&mut paths, &pf, r"Microsoft\Edge\Application\msedge.exe");
        }
        "firefox" => {
            add(&mut paths, &pf, r"Mozilla Firefox\firefox.exe");
            add(&mut paths, &pf86, r"Mozilla Firefox\firefox.exe");
        }
        _ => {}
    }
    paths
}

fn is_valid_exe_path(raw: &str) -> bool {
    let t = raw.trim();
    !t.is_empty() && !t.eq_ignore_ascii_case("auto-detected") && Path::new(t).is_file()
}

/// Resolve the real on-disk browser executable path, merging discovery cache and
/// falling back to standard Windows install locations (and any installed browser).
pub fn resolve_browser_executable(browser_id: &str) -> Result<(String, PathBuf), String> {
    let wanted = browser_id.trim().to_ascii_lowercase();
    let base_prefs = crate::routing::preferences_path()
        .map(|p| crate::routing::load_or_init_preferences(&p))
        .unwrap_or_default();
    let cache = crate::win::routing::get_discovered(false);
    let merged = crate::routing::merge_discovered_browsers(&base_prefs, &cache);

    // 1. Requested browser from merged discovery preferences.
    if let Some(b) = merged.browsers.iter().find(|b| b.id.eq_ignore_ascii_case(&wanted))
        && is_valid_exe_path(&b.executable_path)
    {
        return Ok((b.name.clone(), PathBuf::from(b.executable_path.trim())));
    }
    // 2. Requested browser from standard Windows install paths.
    for p in standard_browser_paths(&wanted) {
        if p.is_file() {
            let label = match wanted.as_str() {
                "chrome" => "Google Chrome",
                "brave" => "Brave Browser",
                "edge" => "Microsoft Edge",
                "firefox" => "Mozilla Firefox",
                _ => browser_id,
            };
            return Ok((label.to_string(), p));
        }
    }
    // 3. Any discovered valid browser.
    for b in &merged.browsers {
        if is_valid_exe_path(&b.executable_path) {
            return Ok((b.name.clone(), PathBuf::from(b.executable_path.trim())));
        }
    }
    // 4. Any standard installed browser.
    for (id, label) in [
        ("chrome", "Google Chrome"),
        ("brave", "Brave Browser"),
        ("edge", "Microsoft Edge"),
        ("firefox", "Mozilla Firefox"),
    ] {
        for p in standard_browser_paths(id) {
            if p.is_file() {
                return Ok((label.to_string(), p));
            }
        }
    }
    Err(format!(
        "Could not locate {browser_id} or any installed browser executable on this PC."
    ))
}

// ============================================================================
// Direct Sophos / Cyberoam HTTP Captive Portal Login (Zero Browser / Zero Selenium)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct PortalUrlParts {
    is_https: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_portal_url(raw: &str) -> Result<PortalUrlParts, String> {
    let trimmed = raw.trim();
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("Portal URL must start with http:// or https://".into());
    };
    let (authority, path_raw) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("Invalid captive portal URL host.".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port_num = p.parse::<u16>().map_err(|_| "Invalid captive portal port.")?;
        (h.to_string(), port_num)
    } else {
        (authority.to_string(), if is_https { 443 } else { 80 })
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) || port == 0 {
        return Err("Invalid captive portal URL.".into());
    }
    Ok(PortalUrlParts {
        is_https,
        host,
        port,
        path: if path_raw.is_empty() {
            "/".into()
        } else {
            path_raw.into()
        },
    })
}

fn form_urlencode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

pub fn build_sophos_login_body(username: &str, password: &str, timestamp_ms: u128) -> String {
    let user_sql_escaped = username.replace('\'', "''");
    format!(
        "mode=191&username={}&password={}&a={timestamp_ms}&producttype=0",
        form_urlencode(&user_sql_escaped),
        form_urlencode(password),
    )
}

pub fn parse_sophos_xml_response(xml: &str) -> (String, String) {
    let tag_val = |tag: &str| -> String {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        let Some(start) = xml.find(&open) else {
            return String::new();
        };
        let rest = &xml[start + open.len()..];
        let Some(end) = rest.find(&close) else {
            return String::new();
        };
        rest[..end]
            .replace("<![CDATA[", "")
            .replace("]]>", "")
            .trim()
            .to_string()
    };
    (tag_val("status"), tag_val("message"))
}

fn winhttp_portal_request(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    content_type: Option<&str>,
    secret_to_scrub: Option<&str>,
) -> Result<(u32, String), String> {
    use std::ffi::c_void;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpenRequest,
        WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    };
    use windows::core::{HSTRING, PCWSTR};

    struct Guard(*mut c_void);
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    let scrub = |msg: String| -> String {
        match secret_to_scrub.filter(|s| !s.is_empty()) {
            Some(s) => msg.replace(s, "[REDACTED]"),
            None => msg,
        }
    };

    let parsed = parse_portal_url(url)?;
    let session_ptr = super::http::shared_session(true)?;
    let host = HSTRING::from(parsed.host);
    let verb = HSTRING::from(method);
    let path = HSTRING::from(parsed.path);

    unsafe {
        let connect = Guard(WinHttpConnect(session_ptr, &host, parsed.port, 0));
        if connect.0.is_null() {
            return Err("Could not reach captive portal host.".into());
        }
        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let req = Guard(WinHttpOpenRequest(
            connect.0,
            &verb,
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ));
        if req.0.is_null() {
            return Err("Could not create captive portal HTTP request.".into());
        }
        let _ = WinHttpSetTimeouts(req.0, 4000, 4000, 5000, 6000);
        if let Some(ct) = content_type {
            let hdr: Vec<u16> = format!("Content-Type: {ct}\r\n").encode_utf16().collect();
            let _ = WinHttpAddRequestHeaders(req.0, &hdr, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE);
        }
        let (opt_ptr, opt_len) = match body {
            Some(b) if !b.is_empty() => (Some(b.as_ptr() as *const c_void), b.len() as u32),
            _ => (None, 0),
        };
        WinHttpSendRequest(req.0, None, opt_ptr, opt_len, opt_len, 0)
            .map_err(|e| scrub(format!("Portal request send failed: {e}")))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| scrub(format!("Portal response failed: {e}")))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        );

        let mut resp = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let mut read: u32 = 0;
            if WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read).is_err() || read == 0 {
                break;
            }
            let take = (read as usize).min(256 * 1024 - resp.len());
            resp.extend_from_slice(&chunk[..take]);
            if resp.len() >= 256 * 1024 {
                break;
            }
        }
        Ok((status, String::from_utf8_lossy(&resp).to_string()))
    }
}

fn portal_origin(url: &str) -> Result<String, String> {
    let p = parse_portal_url(url)?;
    let scheme = if p.is_https { "https" } else { "http" };
    let default_port = if p.is_https { 443 } else { 80 };
    if p.port == default_port {
        Ok(format!("{scheme}://{}", p.host))
    } else {
        Ok(format!("{scheme}://{}:{}", p.host, p.port))
    }
}

fn looks_like_sophos_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    low.contains("httpclient.html") || low.contains(":8090") || low.contains("login.xml")
}

fn try_sophos_login(net: &WifiNetworkConfig) -> Result<Option<String>, String> {
    let url = net.portal_url.trim();
    let mode = normalize_portal_mode(&net.portal_mode);
    if mode == "browser" {
        return Ok(None);
    }
    let mut is_sophos = mode == "sophos" || looks_like_sophos_url(url);
    if !is_sophos && mode == "auto" {
        // Quick probe for Sophos/Cyberoam markup.
        if let Ok((200, html)) = winhttp_portal_request(url, "GET", None, None, None) {
            let low = html.to_ascii_lowercase();
            is_sophos = low.contains("cyberoamajax") || low.contains("submitrequest()") || low.contains("login.xml");
        }
    }
    if !is_sophos {
        return Ok(None);
    }

    let username = if !net.username.trim().is_empty() {
        net.username.trim().to_string()
    } else {
        net.steps
            .iter()
            .find(|s| s.kind == FieldKind::Text && !s.value.trim().is_empty())
            .map(|s| s.value.trim().to_string())
            .unwrap_or_default()
    };
    if username.is_empty() {
        return Err(format!(
            "Enter a portal username for '{}' before running login.",
            if net.ssid.is_empty() { &net.id } else { &net.ssid }
        ));
    }

    let password = if net.portal_requires_password {
        read_network_password(net).unwrap_or_default()
    } else {
        String::new()
    };
    if net.portal_requires_password && password.is_empty() {
        return Err(format!(
            "No portal password saved for '{}'. Enter it and click Save Wi-Fi Settings (or turn off 'Password required').",
            if net.ssid.is_empty() { &net.id } else { &net.ssid }
        ));
    }

    let origin = portal_origin(url)?;
    let login_url = format!("{origin}/login.xml");
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let body = build_sophos_login_body(&username, &password, ts);
    let (status_code, xml) = winhttp_portal_request(
        &login_url,
        "POST",
        Some(body.as_bytes()),
        Some("application/x-www-form-urlencoded"),
        Some(&password),
    )?;
    if status_code >= 400 {
        return Err(format!("Portal login HTTP error ({status_code})."));
    }
    let (portal_status, portal_msg) = parse_sophos_xml_response(&xml);
    let net_label = if net.ssid.is_empty() { &net.id } else { &net.ssid };

    if portal_status.eq_ignore_ascii_case("LIVE") || check_internet_ok() {
        let detail = if portal_msg.is_empty() {
            format!("Logged in to {net_label} directly (no browser needed).")
        } else {
            format!("Logged in to {net_label}: {portal_msg}")
        };
        return Ok(Some(detail));
    }
    if !portal_msg.is_empty() {
        return Err(format!("Portal login rejected ({net_label}): {portal_msg}"));
    }
    Err(format!(
        "Portal login for '{net_label}' did not complete (status: {}).",
        if portal_status.is_empty() {
            "unknown"
        } else {
            &portal_status
        }
    ))
}

/// Open the captive portal URL in the resolved browser + profile, then run ordered autofill.
pub fn open_portal_and_autofill_network(net: &WifiNetworkConfig) -> Result<String, String> {
    let url = net.portal_url.trim();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("Configure a valid captive portal URL (http:// or https://) first.".into());
    }

    // Fast path: direct HTTP login for Sophos / Cyberoam portals (instant, zero browser/driver).
    if let Some(msg) = try_sophos_login(net)? {
        return Ok(msg);
    }

    let (browser_name, exe_path) = resolve_browser_executable(&net.browser_id)?;
    let mut args = vec![url.to_string()];
    let profile = net.browser_profile.trim();
    if !profile.is_empty() {
        args.insert(0, format!("--profile-directory={profile}"));
    }
    Command::new(&exe_path)
        .args(&args)
        .spawn()
        .map_err(|e| format!("Failed to open portal in {browser_name} ({}): {e}", exe_path.display()))?;

    let effective_steps: Vec<PortalStep> = if net.steps.is_empty() {
        default_portal_steps()
    } else {
        net.steps.clone()
    };

    let secret = read_network_password(net).unwrap_or_default();
    let mut script = String::from("Add-Type -AssemblyName System.Windows.Forms; Start-Sleep -Milliseconds 2200;\n");
    let mut env_vars: Vec<(String, String)> = Vec::new();
    let mut ran_any_action = false;
    for (idx, step) in effective_steps.iter().enumerate() {
        for _ in 0..step.tab_presses_before {
            script.push_str("[System.Windows.Forms.SendKeys]::SendWait('{TAB}'); Start-Sleep -Milliseconds 90;\n");
        }
        match step.kind {
            FieldKind::WaitMs => {
                let ms = step.value.parse::<u64>().unwrap_or(500).clamp(50, 10_000);
                script.push_str(&format!("Start-Sleep -Milliseconds {ms};\n"));
            }
            FieldKind::Text => {
                let val = if !step.value.trim().is_empty() {
                    step.value.trim()
                } else {
                    net.username.trim()
                };
                let escaped = sendkeys_escape(val);
                if !escaped.is_empty() {
                    ran_any_action = true;
                    let var_name = format!("WS_PORTAL_STEP_{idx}");
                    script.push_str(&format!(
                        "$sv = [Environment]::GetEnvironmentVariable('{var_name}'); if ($sv) {{ [System.Windows.Forms.SendKeys]::SendWait($sv) }}; Start-Sleep -Milliseconds 90;\n"
                    ));
                    env_vars.push((var_name, escaped));
                }
            }
            FieldKind::Password => {
                if net.portal_requires_password && !secret.is_empty() {
                    ran_any_action = true;
                    script.push_str(
                        "$pw = $env:WS_PORTAL_PW; if ($pw) { [System.Windows.Forms.SendKeys]::SendWait($pw) }; Start-Sleep -Milliseconds 90;\n",
                    );
                }
            }
            FieldKind::Button => {
                ran_any_action = true;
                script
                    .push_str("[System.Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 120;\n");
            }
        }
        if step.press_enter_after && step.kind != FieldKind::Button {
            ran_any_action = true;
            script.push_str("[System.Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 120;\n");
        }
    }

    if !ran_any_action {
        return Ok(format!("Opened {url} in {browser_name}."));
    }

    let escaped_pw = sendkeys_escape(&secret);
    let mut ps_cmd = Command::new("powershell.exe");
    ps_cmd
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .env("WS_PORTAL_PW", escaped_pw)
        .creation_flags(CREATE_NO_WINDOW);
    for (k, v) in env_vars {
        ps_cmd.env(k, v);
    }
    let _ = ps_cmd.status();

    let deadline = Instant::now() + Duration::from_secs(net.verify_timeout_sec.clamp(3, 45) as u64);
    let mut online = false;
    while Instant::now() < deadline {
        if check_internet_ok() {
            online = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(800));
    }

    if online && net.close_tab_after_login {
        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('^w')",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        return Ok(format!("Portal login succeeded in {browser_name} · portal tab closed."));
    }
    if online {
        Ok(format!("Portal login succeeded in {browser_name}."))
    } else {
        Ok(format!(
            "Submitted portal form in {browser_name}; internet verification timed out (check tab)."
        ))
    }
}

/// Escape special WinForms `SendKeys` metacharacters (`+^%~(){}[]`).
pub fn sendkeys_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '+' | '^' | '%' | '~' | '(' | ')' | '{' | '}' | '[' | ']' => {
                out.push('{');
                out.push(ch);
                out.push('}');
            }
            '\r' | '\n' => {}
            _ => out.push(ch),
        }
    }
    out
}

fn wait_for_wifi_connected(target_ssid: &str, timeout_secs: u64) -> WifiStatus {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        let st = check_status();
        if st.internet_ok || (st.connected && st.ssid.eq_ignore_ascii_case(target_ssid)) {
            return st;
        }
        if Instant::now() >= deadline {
            return st;
        }
        std::thread::sleep(Duration::from_millis(600));
    }
}

/// Connect (if needed) and authenticate a single configured Wi-Fi network by ID.
pub fn run_network_by_id(network_id: &str) -> Result<String, String> {
    let cfg = load_config();
    let net = cfg
        .networks
        .iter()
        .find(|n| n.id == network_id)
        .ok_or_else(|| format!("Wi-Fi network '{network_id}' not found. Save settings first."))?;

    let st = check_status();
    let already_on_target = !net.ssid.is_empty() && st.connected && st.ssid.eq_ignore_ascii_case(&net.ssid);
    if !already_on_target && !net.ssid.is_empty() {
        connect_ssid(&net.ssid)?;
        let after = wait_for_wifi_connected(&net.ssid, 6);
        if after.internet_ok {
            return Ok(format!("Connected to {} · Internet OK", net.ssid));
        }
    } else if st.internet_ok && !net.has_portal {
        return Ok(st.message);
    }

    if net.has_portal && !net.portal_url.trim().is_empty() {
        return open_portal_and_autofill_network(net);
    }
    let after = check_status();
    if after.internet_ok {
        Ok(after.message)
    } else {
        Err(format!(
            "Connected to '{}', but no internet detected (enable captive portal if this network requires web login).",
            if net.ssid.is_empty() { &net.id } else { &net.ssid }
        ))
    }
}

/// Full multi-network sequence:
/// 1. If already online, return immediately.
/// 2. If connected to a configured network with a captive portal, try its portal login first.
/// 3. Otherwise try enabled configured networks in priority order until one gets internet access.
pub fn run_auto_connect_and_portal() -> Result<String, String> {
    let st = check_status();
    if st.internet_ok {
        return Ok(st.message);
    }
    let cfg = load_config();
    let enabled: Vec<&WifiNetworkConfig> = cfg.networks.iter().filter(|n| n.enabled).collect();
    if enabled.is_empty() {
        return Err("No Wi-Fi networks configured. Add your networks in Settings → Startup, Wi-Fi & Mail.".into());
    }

    let mut last_err = String::new();

    // If currently connected to one of the configured networks with a portal, try it first.
    if st.connected
        && !st.ssid.is_empty()
        && let Some(cur) = enabled
            .iter()
            .find(|n| !n.ssid.is_empty() && n.ssid.eq_ignore_ascii_case(&st.ssid))
        && cur.has_portal
        && !cur.portal_url.trim().is_empty()
    {
        match open_portal_and_autofill_network(cur) {
            Ok(msg) => {
                if check_internet_ok() {
                    return Ok(msg);
                }
                last_err = msg;
            }
            Err(e) => last_err = e,
        }
    }

    // Try enabled networks in priority order.
    for net in enabled {
        let on_this = st.connected && !net.ssid.is_empty() && st.ssid.eq_ignore_ascii_case(&net.ssid);
        if !on_this && !net.ssid.is_empty() {
            if let Err(e) = connect_ssid(&net.ssid) {
                last_err = e;
                continue;
            }
            let after = wait_for_wifi_connected(&net.ssid, 6);
            if after.internet_ok {
                return Ok(format!("Connected to {} · Internet OK", net.ssid));
            }
            if !after.connected {
                continue;
            }
        }
        if net.has_portal && !net.portal_url.trim().is_empty() {
            match open_portal_and_autofill_network(net) {
                Ok(msg) => {
                    if check_internet_ok() {
                        return Ok(msg);
                    }
                    last_err = msg;
                }
                Err(e) => last_err = e,
            }
        }
    }

    if !last_err.is_empty() {
        Err(last_err)
    } else {
        Err("Wi-Fi has no internet and none of the configured networks could connect.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_netsh_connected_output() {
        let sample = "\r\nName : Wi-Fi\r\nState : connected\r\nSSID : CampusWiFi\r\nSignal : 84%\r\n";
        let (ok, ssid, sig) = parse_netsh_interfaces(sample);
        assert!(ok);
        assert_eq!(ssid, "CampusWiFi");
        assert_eq!(sig, "84%");
    }

    #[test]
    fn parses_netsh_profiles_list() {
        let sample = "User profiles\r\n-------------\r\n    All User Profile     : MB-University\r\n    All User Profile     : MB University\r\n    All User Profile     : OPPO Reno15 5G 405A\r\n";
        let profs = parse_netsh_profiles(sample);
        assert_eq!(profs, vec!["MB-University", "MB University", "OPPO Reno15 5G 405A"]);
    }

    #[test]
    fn migrates_legacy_single_config_and_scrubs_plaintext_password() {
        let mut cfg = WifiPortalConfig {
            enabled: true,
            networks: Vec::new(),
            preferred_ssids: vec!["MB-University".into(), "OPPO Reno15".into()],
            portal_url: "http://10.9.0.1:8090/httpclient.html".into(),
            browser_id: "chrome".into(),
            browser_profile: "Default".into(),
            close_tab_after_login: true,
            verify_timeout_sec: 12,
            steps: vec![
                PortalStep {
                    order: 1,
                    label: "Username".into(),
                    kind: FieldKind::Text,
                    css_selector: String::new(),
                    value: "student123".into(),
                    use_secret: false,
                    tab_presses_before: 0,
                    press_enter_after: false,
                },
                PortalStep {
                    order: 2,
                    label: "Password".into(),
                    kind: FieldKind::Password,
                    css_selector: String::new(),
                    value: "secret-should-be-scrubbed".into(),
                    use_secret: true,
                    tab_presses_before: 1,
                    press_enter_after: false,
                },
            ],
        };
        let secrets = migrate_legacy_config(&mut cfg);
        assert_eq!(cfg.networks.len(), 2);
        assert_eq!(cfg.networks[0].ssid, "MB-University");
        assert!(cfg.networks[0].has_portal);
        assert_eq!(cfg.networks[0].username, "student123");
        assert!(!cfg.networks[1].has_portal);
        assert_eq!(
            secrets,
            vec![("mb-university".to_string(), "secret-should-be-scrubbed".to_string())]
        );
        assert!(cfg.networks[0].steps[1].value.is_empty());
    }

    #[test]
    fn builds_and_parses_sophos_protocol() {
        let body = build_sophos_login_body("24102A001", "p@ss+w&1", 123456);
        assert!(body.contains("mode=191"));
        assert!(body.contains("username=24102A001"));
        assert!(body.contains("password=p%40ss%2Bw%261"));
        assert!(body.contains("a=123456"));
        assert!(body.contains("producttype=0"));

        let xml =
            "<requestresponse><status>LIVE</status><message><![CDATA[You are signed in]]></message></requestresponse>";
        let (st, msg) = parse_sophos_xml_response(xml);
        assert_eq!(st, "LIVE");
        assert_eq!(msg, "You are signed in");
    }

    #[test]
    fn escapes_sendkeys_metacharacters() {
        assert_eq!(sendkeys_escape("p@ss+w(0)rd!"), "p@ss{+}w{(}0{)}rd!");
    }

    #[cfg(windows)]
    #[test]
    fn resolves_real_browser_executable_never_auto_detected() {
        let res = resolve_browser_executable("chrome");
        assert!(res.is_ok(), "Expected browser to resolve: {res:?}");
        let (_name, path) = res.unwrap();
        assert!(path.is_file(), "Resolved path must exist: {}", path.display());
    }
}
