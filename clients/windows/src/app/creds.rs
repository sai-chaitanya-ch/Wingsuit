//! Windows Credential Manager storage for provider API keys.
//!
//! Keys are stored under generic credential targets `Wingsuit:<ENV_VAR>` and are
//! never written to `config.toml` or exposed back to WebView UI code.

use serde::Serialize;

/// Supported API key environment variables, ordered for the Settings picker.
pub const KEY_ACCOUNTS: &[&str] = &[
    "OPENROUTER_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "DEEPSEEK_API_KEY",
    "AI_GATEWAY_API_KEY",
    "OPENAI_COMPATIBLE_API_KEY",
    "OMNIROUTE_API_KEY",
    "OLLAMA_API_KEY",
    "DEEPGRAM_API_KEY",
    "TYPESAFE_API_KEY",
    "DASHSCOPE_API_KEY",
];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct KeyStatus {
    pub account: String,
    pub in_credential_manager: bool,
    pub in_env: bool,
}

#[cfg(windows)]
fn target_name(prefix: &str, account: &str) -> String {
    format!("{prefix}{account}")
}

fn default_prefix() -> String {
    std::env::var("WINGSUIT_CRED_PREFIX").unwrap_or_else(|_| "Wingsuit:".to_string())
}

pub fn statuses() -> Vec<KeyStatus> {
    let prefix = default_prefix();
    KEY_ACCOUNTS
        .iter()
        .map(|&account| KeyStatus {
            account: account.to_string(),
            in_credential_manager: has_with_prefix(&prefix, account),
            in_env: std::env::var_os(account).is_some_and(|v| !v.is_empty()),
        })
        .collect()
}

/// Collect saved credentials as `(ENV_VAR, value)` pairs for injecting strictly
/// into the child brain environment.
pub fn brain_env() -> Vec<(String, String)> {
    let prefix = default_prefix();
    let mut out = Vec::new();
    for &account in KEY_ACCOUNTS {
        if let Some(val) = read_with_prefix(&prefix, account)
            && !val.is_empty()
        {
            out.push((account.to_string(), val));
        }
    }
    out
}

/// Read one saved secret strictly for in-process Rust use (Credential Manager first,
/// then environment). Never send the returned value to the UI or log output.
pub fn value_for(account: &str) -> Option<String> {
    if !KEY_ACCOUNTS.contains(&account) {
        return None;
    }
    read_with_prefix(&default_prefix(), account)
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var(account).ok().filter(|v| !v.is_empty()))
}

pub fn save(account: &str, value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("API key cannot be empty".into());
    }
    if !KEY_ACCOUNTS.contains(&account) {
        return Err(format!("Unsupported API key name: {account}"));
    }
    save_with_prefix(&default_prefix(), account, trimmed)
}

/// Allowlisted non-LLM local integration secrets stored in Windows Credential Manager.
pub const CUSTOM_ACCOUNTS: &[&str] = &[
    "WIFI_PORTAL_PASSWORD",
    "GOOGLE_CALENDAR_ICAL_URL",
    "GMAIL_APP_PASSWORD",
];

pub fn save_custom(account: &str, value: &str) -> Result<(), String> {
    if !CUSTOM_ACCOUNTS.contains(&account) {
        return Err(format!("Unsupported custom credential slot: {account}"));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("Value cannot be empty".into());
    }
    save_with_prefix(&default_prefix(), account, trimmed)
}

pub fn read_custom(account: &str) -> Option<String> {
    if !CUSTOM_ACCOUNTS.contains(&account) {
        return None;
    }
    read_with_prefix(&default_prefix(), account).filter(|v| !v.is_empty())
}

pub fn has_custom(account: &str) -> bool {
    if !CUSTOM_ACCOUNTS.contains(&account) {
        return false;
    }
    has_with_prefix(&default_prefix(), account)
}

/// Sanitize a Wi-Fi network ID into a strictly bounded Windows Credential Manager slot name.
/// Returns `None` if empty or invalid.
pub fn wifi_secret_account(network_id: &str) -> Option<String> {
    let mut clean = String::new();
    for ch in network_id.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            clean.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() && !clean.ends_with('-') && !clean.is_empty() {
            clean.push('-');
        }
    }
    let clean = clean.trim_matches('-');
    if clean.is_empty() {
        return None;
    }
    let capped: String = clean.chars().take(48).collect();
    Some(format!("WIFI_PORTAL_PW_{capped}"))
}

pub fn save_wifi_secret(network_id: &str, value: &str) -> Result<(), String> {
    let slot = wifi_secret_account(network_id).ok_or("Invalid Wi-Fi network ID.")?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("Portal password cannot be empty".into());
    }
    save_with_prefix(&default_prefix(), &slot, trimmed)
}

pub fn read_wifi_secret(network_id: &str) -> Option<String> {
    let slot = wifi_secret_account(network_id)?;
    read_with_prefix(&default_prefix(), &slot).filter(|v| !v.is_empty())
}

pub fn has_wifi_secret(network_id: &str) -> bool {
    wifi_secret_account(network_id).is_some_and(|slot| has_with_prefix(&default_prefix(), &slot))
}

pub fn delete_wifi_secret(network_id: &str) -> Result<(), String> {
    let slot = wifi_secret_account(network_id).ok_or("Invalid Wi-Fi network ID.")?;
    delete_with_prefix(&default_prefix(), &slot)
}

pub fn delete(account: &str) -> Result<(), String> {
    if !KEY_ACCOUNTS.contains(&account) {
        return Err(format!("Unsupported API key name: {account}"));
    }
    delete_with_prefix(&default_prefix(), account)
}

#[cfg(windows)]
fn save_with_prefix(prefix: &str, account: &str, value: &str) -> Result<(), String> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Security::Credentials::{
        CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    let target = HSTRING::from(target_name(prefix, account));
    let user = HSTRING::from(account);
    let mut bytes = value.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_ptr() as *mut u16),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: u32::try_from(bytes.len()).map_err(|_| "API key is too large".to_string())?,
        CredentialBlob: bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user.as_ptr() as *mut u16),
    };
    // SAFETY: `target`, `user`, and `bytes` outlive the CredWriteW call.
    unsafe { CredWriteW(&cred, 0) }.map_err(|e| format!("Windows Credential Manager save failed: {e}"))
}

#[cfg(windows)]
fn read_with_prefix(prefix: &str, account: &str) -> Option<String> {
    use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW};
    use windows::core::HSTRING;

    let target = HSTRING::from(target_name(prefix, account));
    let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: CredReadW allocates into `ptr`, freed unconditionally by CredFree.
    unsafe {
        if CredReadW(&target, CRED_TYPE_GENERIC, Some(0), &mut ptr).is_err() || ptr.is_null() {
            return None;
        }
        let cred = &*ptr;
        let out = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
            None
        } else {
            let slice = std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
            String::from_utf8(slice.to_vec()).ok()
        };
        CredFree(ptr as *const _);
        out
    }
}

#[cfg(windows)]
fn has_with_prefix(prefix: &str, account: &str) -> bool {
    read_with_prefix(prefix, account).is_some()
}

#[cfg(windows)]
fn delete_with_prefix(prefix: &str, account: &str) -> Result<(), String> {
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    use windows::core::HSTRING;

    let target = HSTRING::from(target_name(prefix, account));
    // SAFETY: valid null-terminated target string.
    match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, Some(0)) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(format!("Windows Credential Manager delete failed: {e}")),
    }
}

#[cfg(not(windows))]
fn save_with_prefix(_prefix: &str, _account: &str, _value: &str) -> Result<(), String> {
    Err("Windows Credential Manager is Windows-only".into())
}

#[cfg(not(windows))]
fn read_with_prefix(_prefix: &str, _account: &str) -> Option<String> {
    None
}

#[cfg(not(windows))]
fn has_with_prefix(_prefix: &str, _account: &str) -> bool {
    false
}

#[cfg(not(windows))]
fn delete_with_prefix(_prefix: &str, _account: &str) -> Result<(), String> {
    Err("Windows Credential Manager is Windows-only".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_secret_validation_rejects_unknown_or_empty() {
        assert!(save("UNKNOWN_KEY", "abc").is_err());
        assert!(save("OPENAI_API_KEY", "   ").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn credential_manager_round_trip_with_isolated_prefix() {
        let prefix = format!("WingsuitTest:{}:", std::process::id());
        let account = "OPENAI_API_KEY";
        let _ = delete_with_prefix(&prefix, account);
        assert!(!has_with_prefix(&prefix, account));
        save_with_prefix(&prefix, account, "sk-test-12345").unwrap();
        assert!(has_with_prefix(&prefix, account));
        assert_eq!(read_with_prefix(&prefix, account).as_deref(), Some("sk-test-12345"));
        delete_with_prefix(&prefix, account).unwrap();
        assert!(!has_with_prefix(&prefix, account));
    }
}
