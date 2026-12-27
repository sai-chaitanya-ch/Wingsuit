//! Auto Wi-Fi Detection & Captive Portal Auto-Login (`~/.wingsuit/wifi_portal.json`).
//!
//! Flow:
//! 1. Check Windows WLAN interface state (`netsh wlan show interfaces`) and real internet
//!    connectivity (`http://www.msftconnecttest.com/connecttest.txt`).
//! 2. If disconnected, try user-defined preferred SSIDs in priority order.
//! 3. If connected to Wi-Fi without internet (captive portal), open the user's static portal URL
//!    in the user's chosen browser + profile (reusing Phase 1 browser registry).
//! 4. Fill required form fields **in exact sequential user-defined order** using values or
//!    Windows Credential Manager secrets (`secret_account`), click Connect/Login, verify
//!    connectivity, and close only the portal tab.
//!
//! Security: passwords are stored in Windows Credential Manager (never plaintext in JSON or
//! uploaded to any AI model), while Wingsuit can read them locally at runtime automatically.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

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
    /// If true, pulls the password from Windows Credential Manager (`Wingsuit:WIFI_PORTAL_PASSWORD`)
    /// so it is never stored plaintext in JSON while remaining locally accessible at runtime.
    #[serde(default)]
    pub use_secret: bool,
    #[serde(default)]
    pub tab_presses_before: u32,
    #[serde(default)]
    pub press_enter_after: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WifiPortalConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub preferred_ssids: Vec<String>,
    #[serde(default)]
    pub portal_url: String,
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

fn default_browser() -> String {
    "brave".into()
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

impl Default for WifiPortalConfig {
    fn default() -> Self {
        WifiPortalConfig {
            enabled: false,
            preferred_ssids: Vec::new(),
            portal_url: String::new(),
            browser_id: default_browser(),
            browser_profile: default_profile(),
            close_tab_after_login: true,
            verify_timeout_sec: default_verify_timeout(),
            steps: vec![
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
            ],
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

pub fn load_config() -> WifiPortalConfig {
    let Some(p) = config_path() else {
        return WifiPortalConfig::default();
    };
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return WifiPortalConfig::default();
    };
    let mut cfg: WifiPortalConfig = serde_json::from_str(&raw).unwrap_or_default();
    cfg.steps.sort_by_key(|s| s.order);
    cfg
}

pub fn save_config(cfg: &mut WifiPortalConfig) -> Result<(), String> {
    cfg.steps.sort_by_key(|s| s.order);
    for (i, s) in cfg.steps.iter_mut().enumerate() {
        s.order = (i as u32) + 1;
    }
    if !cfg.portal_url.trim().is_empty() {
        let u = cfg.portal_url.trim();
        if !u.starts_with("http://") && !u.starts_with("https://") {
            return Err("Portal URL must start with http:// or https://".into());
        }
    }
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

/// Store portal password in Windows Credential Manager (never plaintext in wifi_portal.json).
pub fn save_portal_secret(password: &str) -> Result<(), String> {
    creds::save_custom(PORTAL_CRED_ACCOUNT, password)
}

pub fn has_portal_secret() -> bool {
    creds::has_custom(PORTAL_CRED_ACCOUNT)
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

/// Open the static captive portal URL in the user's chosen browser + profile, then run
/// the ordered sequential field-by-field autofill via `SendKeys` / Tab navigation.
pub fn open_portal_and_autofill(cfg: &WifiPortalConfig) -> Result<String, String> {
    let url = cfg.portal_url.trim();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("Configure a valid captive portal URL (http:// or https://) first.".into());
    }

    // Launch portal URL in chosen browser + profile via Phase 1 routing preferences.
    let prefs = crate::routing::preferences_path()
        .map(|p| crate::routing::load_or_init_preferences(&p))
        .unwrap_or_default();
    let browser = prefs
        .browsers
        .iter()
        .find(|b| b.id.eq_ignore_ascii_case(&cfg.browser_id))
        .or_else(|| prefs.browsers.iter().find(|b| b.id == prefs.default_browser_id))
        .or_else(|| prefs.browsers.first())
        .ok_or("No browser detected in routing preferences.")?;

    let mut args = vec![url.to_string()];
    let profile = cfg.browser_profile.trim();
    if !profile.is_empty() {
        args.insert(0, format!("--profile-directory={profile}"));
    }
    Command::new(&browser.executable_path)
        .args(&args)
        .spawn()
        .map_err(|e| format!("Failed to open portal in {}: {e}", browser.name))?;

    if cfg.steps.is_empty() {
        return Ok(format!("Opened {url} in {}.", browser.name));
    }

    // Build a clean hidden PowerShell script to type ordered fields after the portal loads.
    // Secrets are injected directly via stdin/env — never embedded in command-line args.
    let secret = creds::read_custom(PORTAL_CRED_ACCOUNT).unwrap_or_default();
    let mut script = String::from(
        "Add-Type -AssemblyName System.Windows.Forms; Start-Sleep -Milliseconds 2200;\n",
    );
    for step in &cfg.steps {
        for _ in 0..step.tab_presses_before {
            script.push_str("[System.Windows.Forms.SendKeys]::SendWait('{TAB}'); Start-Sleep -Milliseconds 90;\n");
        }
        match step.kind {
            FieldKind::WaitMs => {
                let ms = step.value.parse::<u64>().unwrap_or(500).clamp(50, 10_000);
                script.push_str(&format!("Start-Sleep -Milliseconds {ms};\n"));
            }
            FieldKind::Text => {
                let escaped = sendkeys_escape(&step.value);
                if !escaped.is_empty() {
                    script.push_str(&format!(
                        "[System.Windows.Forms.SendKeys]::SendWait('{}'); Start-Sleep -Milliseconds 90;\n",
                        escaped.replace('\'', "''")
                    ));
                }
            }
            FieldKind::Password => {
                if step.use_secret && !secret.is_empty() {
                    script.push_str(
                        "$pw = $env:WS_PORTAL_PW; if ($pw) { [System.Windows.Forms.SendKeys]::SendWait($pw) }; Start-Sleep -Milliseconds 90;\n",
                    );
                } else if !step.value.is_empty() {
                    let escaped = sendkeys_escape(&step.value);
                    script.push_str(&format!(
                        "[System.Windows.Forms.SendKeys]::SendWait('{}'); Start-Sleep -Milliseconds 90;\n",
                        escaped.replace('\'', "''")
                    ));
                }
            }
            FieldKind::Button => {
                script.push_str("[System.Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 120;\n");
            }
        }
        if step.press_enter_after && step.kind != FieldKind::Button {
            script.push_str("[System.Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 120;\n");
        }
    }

    let escaped_pw = sendkeys_escape(&secret);
    let _ = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .env("WS_PORTAL_PW", escaped_pw)
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    // Poll internet connectivity briefly after submitting portal credentials.
    let deadline = Instant::now() + Duration::from_secs(cfg.verify_timeout_sec.clamp(3, 45) as u64);
    let mut online = false;
    while Instant::now() < deadline {
        if check_internet_ok() {
            online = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(800));
    }

    // Close only the active portal tab when login succeeded and user enabled auto-close.
    if online && cfg.close_tab_after_login {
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
        return Ok(format!("Portal login succeeded in {} · portal tab closed.", browser.name));
    }
    if online {
        Ok(format!("Portal login succeeded in {}.", browser.name))
    } else {
        Ok(format!(
            "Submitted portal form in {}; internet verification timed out (check tab).",
            browser.name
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

/// Full startup sequence: detect Wi-Fi → connect preferred SSID → login captive portal → close tab.
pub fn run_auto_connect_and_portal() -> Result<String, String> {
    let st = check_status();
    if st.internet_ok {
        return Ok(st.message);
    }
    let cfg = load_config();
    if !st.connected && !cfg.preferred_ssids.is_empty() {
        for ssid in &cfg.preferred_ssids {
            if connect_ssid(ssid).is_ok() {
                std::thread::sleep(Duration::from_secs(3));
                let after = check_status();
                if after.internet_ok {
                    return Ok(format!("Connected to {ssid} · Internet OK"));
                }
                if after.connected {
                    break;
                }
            }
        }
    }
    let after = check_status();
    if after.internet_ok {
        return Ok(after.message);
    }
    if !cfg.portal_url.trim().is_empty() {
        return open_portal_and_autofill(&cfg);
    }
    Err("Wi-Fi has no internet and no captive portal URL is configured.".into())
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
    fn escapes_sendkeys_metacharacters() {
        assert_eq!(sendkeys_escape("p@ss+w(0)rd!"), "p@ss{+}w{(}0{)}rd!");
    }
}
