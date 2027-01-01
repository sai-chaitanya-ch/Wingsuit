//! Shared process-wide WinHTTP session handles for safe TLS/keep-alive reuse.
//! Per Microsoft WinHTTP docs, session handles (`WinHttpOpen`) are thread-safe
//! and intended to be reused across requests; proxy mode is separated into two
//! handles so loopback and captive-portal calls stay strictly `NO_PROXY`, while
//! remote endpoints use `AUTOMATIC_PROXY`. Timeouts, headers, auth, and body
//! limits are applied per request.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WinHttpOpen,
};
use windows::core::{HSTRING, PCWSTR};

struct SessionPtr(*mut c_void);

// SAFETY: Microsoft documents WinHTTP session HINTERNET handles as thread-safe
// across concurrent WinHttpConnect / WinHttpOpenRequest calls for the lifetime
// of the process.
unsafe impl Send for SessionPtr {}
unsafe impl Sync for SessionPtr {}

fn open_session(no_proxy: bool, user_agent: &str) -> Result<*mut c_void, String> {
    let access_type = if no_proxy {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };
    let agent_w = HSTRING::from(user_agent);
    // SAFETY: valid null-terminated agent string; returned handle lives for process lifetime.
    let ptr = unsafe { WinHttpOpen(&agent_w, access_type, PCWSTR::null(), PCWSTR::null(), 0) };
    if ptr.is_null() {
        return Err(format!("WinHttpOpen failed: {}", std::io::Error::last_os_error()));
    }
    Ok(ptr)
}

/// Return a reused WinHTTP session handle (`NO_PROXY` for loopback/portal,
/// `AUTOMATIC_PROXY` for remote endpoints).
pub fn shared_session(no_proxy: bool) -> Result<*mut c_void, String> {
    static NO_PROXY: OnceLock<SessionPtr> = OnceLock::new();
    static AUTO_PROXY: OnceLock<SessionPtr> = OnceLock::new();
    let slot = if no_proxy { &NO_PROXY } else { &AUTO_PROXY };
    if let Some(s) = slot.get() {
        return Ok(s.0);
    }
    let ptr = open_session(no_proxy, "Wingsuit/0.3")?;
    if slot.set(SessionPtr(ptr)).is_err() {
        // Another thread initialized the slot first; close the duplicate handle cleanly.
        unsafe {
            let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(ptr);
        }
    }
    Ok(slot.get().map_or(ptr, |s| s.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_sessions_reuse_handle_per_proxy_mode_and_stay_distinct() {
        let np1 = shared_session(true).expect("no-proxy session");
        let np2 = shared_session(true).expect("reused no-proxy session");
        assert_eq!(np1, np2);

        let ap1 = shared_session(false).expect("auto-proxy session");
        let ap2 = shared_session(false).expect("reused auto-proxy session");
        assert_eq!(ap1, ap2);

        assert_ne!(np1, ap1);
    }
}
