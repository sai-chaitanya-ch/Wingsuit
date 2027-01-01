//! Optional loopback-only supervisor for `scripts/whisper_local_server.py`.
//!
//! NEVER bundles `faster-whisper`/`onnxruntime` into the base MSI and NEVER
//! falls back silently to cloud STT. Only spawns a local hidden server bound
//! strictly to `127.0.0.1` when the user configures `whisper-local:*` and a
//! compatible local Python runtime + script exist on disk.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Networking::WinHttp::{
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
    WinHttpConnect,
    WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct SupervisorSlot {
    child: Option<Child>,
    managed_url: Option<String>,
}

fn slot() -> &'static Mutex<SupervisorSlot> {
    static SLOT: OnceLock<Mutex<SupervisorSlot>> = OnceLock::new();
    SLOT.get_or_init(|| {
        Mutex::new(SupervisorSlot {
            child: None,
            managed_url: None,
        })
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthStatus {
    Ready,
    WarmingUp,
    Failed(String),
    Offline,
}

/// Parse strictly loopback `http://127.0.0.1:<port>[/v1]` or `http://localhost:<port>[/v1]`.
pub fn parse_loopback_host_port(base_url: &str) -> Option<(String, u16)> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let rest = trimmed.strip_prefix("http://")?;
    let host_port = rest.split('/').next()?;
    let (host, port_s) = host_port.rsplit_once(':')?;
    let host_l = host.to_ascii_lowercase();
    if host_l != "127.0.0.1" && host_l != "localhost" {
        return None;
    }
    let port: u16 = port_s.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some(("127.0.0.1".to_string(), port))
}

/// Parse JSON body from `GET /health` into a typed `HealthStatus`.
pub fn parse_health_json(status_code: u32, body: &str) -> HealthStatus {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {
        return if status_code >= 400 {
            HealthStatus::Failed(format!("HTTP {status_code} from whisper-local /health"))
        } else {
            HealthStatus::Offline
        };
    };
    if let Some(err) = val.get("error").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        return HealthStatus::Failed(err.to_string());
    }
    if val.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return HealthStatus::Failed("whisper-local reported ok=false during warmup".into());
    }
    if val.get("ready").and_then(|v| v.as_bool()) == Some(true) {
        return HealthStatus::Ready;
    }
    if status_code == 200 {
        return HealthStatus::WarmingUp;
    }
    HealthStatus::Failed(format!("HTTP {status_code} from whisper-local /health"))
}

pub fn check_health(base_url: &str) -> HealthStatus {
    let Some((host, port)) = parse_loopback_host_port(base_url) else {
        return HealthStatus::Failed("Refusing non-loopback whisper-local URL.".into());
    };
    let Ok(session) = crate::win::http::shared_session(true) else {
        return HealthStatus::Offline;
    };
    unsafe {
        let _ = WinHttpSetTimeouts(session, 800, 800, 1000, 1200);
        let host_w = HSTRING::from(&host);
        let conn = WinHttpConnect(session, &host_w, port, 0);
        if conn.is_null() {
            return HealthStatus::Offline;
        }
        let path_w = HSTRING::from("/health");
        let req = WinHttpOpenRequest(
            conn,
            &HSTRING::from("GET"),
            &path_w,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_OPEN_REQUEST_FLAGS(0),
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            return HealthStatus::Offline;
        }
        let ok_send = WinHttpSendRequest(req, None, None, 0, 0, 0);
        let ok_recv = ok_send.is_ok() && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        if !ok_recv {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            return HealthStatus::Offline;
        }
        let mut status: u32 = 0;
        let mut sz = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut sz,
            std::ptr::null_mut(),
        );
        let mut body = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            let mut read: u32 = 0;
            if WinHttpReadData(req, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read).is_err()
                || read == 0
            {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
            if body.len() > 16_384 {
                break;
            }
        }
        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        parse_health_json(status, &String::from_utf8_lossy(&body))
    }
}

fn find_whisper_script() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WINGSUIT_WHISPER_SCRIPT") {
        let pb = PathBuf::from(p.trim());
        if pb.is_file() {
            return Some(pb);
        }
    }
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.to_path_buf());
    }
    for root in roots {
        for anc in root.ancestors().take(6) {
            let cand = anc.join("scripts").join("whisper_local_server.py");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn python_has_faster_whisper(py: &Path) -> bool {
    Command::new(py)
        .args(["-c", "import faster_whisper, uvicorn, starlette"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn find_whisper_python(script_path: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(p) = std::env::var("WINGSUIT_WHISPER_PYTHON")
        && !p.trim().is_empty()
    {
        candidates.push(PathBuf::from(p.trim()));
    }
    if let Some(scripts_dir) = script_path.parent()
        && let Some(repo_root) = scripts_dir.parent()
    {
        candidates.push(repo_root.join(".venv").join("Scripts").join("python.exe"));
    }
    if let Ok(p) = std::env::var("WINGSUIT_PYTHON")
        && !p.trim().is_empty()
    {
        candidates.push(PathBuf::from(p.trim()));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file() && python_has_faster_whisper(p))
}

/// Ensure a local loopback `whisper-local` server is ready. If offline, attempts
/// to auto-spawn `scripts/whisper_local_server.py` from a compatible local Python
/// runtime, polls `/health` with bounded backoff, and returns actionable errors.
pub fn ensure_ready(base_url: &str, timeout: Duration) -> Result<(), String> {
    let Some((host, port)) = parse_loopback_host_port(base_url) else {
        return Err("whisper-local requires a loopback URL (http://127.0.0.1:8178/v1).".into());
    };
    match check_health(base_url) {
        HealthStatus::Ready => return Ok(()),
        HealthStatus::Failed(err) => return Err(format!("whisper-local failed: {err}")),
        HealthStatus::WarmingUp => {
            return poll_until_ready(base_url, timeout);
        }
        HealthStatus::Offline => {}
    }

    let script = find_whisper_script().ok_or_else(|| {
        "whisper-local is offline and scripts/whisper_local_server.py was not found. Switch STT to windows-native:sapi or install whisper-local.".to_string()
    })?;
    let py = find_whisper_python(&script).ok_or_else(|| {
        "whisper-local runtime (faster-whisper + uvicorn) is not installed locally. Switch STT to windows-native:sapi or install it in .venv.".to_string()
    })?;

    {
        let mut g = slot().lock().unwrap_or_else(|e| e.into_inner());
        let need_spawn = match g.child.as_mut() {
            Some(c) => c.try_wait().ok().flatten().is_some(),
            None => true,
        };
        if need_spawn {
            eprintln!(
                "[whisper-supervisor] starting {} {} on {}:{}",
                py.display(),
                script.display(),
                host,
                port
            );
            let child = Command::new(&py)
                .args(["-B"])
                .arg(&script)
                .env("WHISPER_HOST", &host)
                .env("WHISPER_PORT", port.to_string())
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Failed to spawn whisper-local server: {e}"))?;
            g.child = Some(child);
            g.managed_url = Some(base_url.to_string());
        }
    }

    poll_until_ready(base_url, timeout)
}

fn poll_until_ready(base_url: &str, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut backoff_ms = 250u64;
    while Instant::now() < deadline {
        match check_health(base_url) {
            HealthStatus::Ready => {
                eprintln!("[whisper-supervisor] ready on {base_url}");
                return Ok(());
            }
            HealthStatus::Failed(err) => {
                return Err(format!("whisper-local warmup failed: {err}"));
            }
            HealthStatus::WarmingUp | HealthStatus::Offline => {
                std::thread::sleep(Duration::from_millis(backoff_ms));
                backoff_ms = (backoff_ms + 200).min(1200);
            }
        }
    }
    Err(format!(
        "whisper-local on {base_url} did not become ready within {}s. Switch STT to windows-native:sapi or check faster-whisper setup.",
        timeout.as_secs()
    ))
}

/// Cleanly terminate any supervised `whisper-local` process on Quit Wingsuit.
pub fn shutdown() {
    let child = {
        let mut g = slot().lock().unwrap_or_else(|e| e.into_inner());
        g.managed_url = None;
        g.child.take()
    };
    if let Some(mut c) = child {
        let pid = c.id();
        eprintln!("[whisper-supervisor] shutting down managed whisper-local pid={pid}");
        // On Windows, venv `Scripts\python.exe` is a launcher stub that spawns a child `python.exe`.
        // Terminate the full process tree so no orphaned whisper-local server survives Quit.
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = c.kill();
        let _ = c.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_loopback_only_and_rejects_remote_hosts() {
        assert_eq!(
            parse_loopback_host_port("http://127.0.0.1:8178/v1"),
            Some(("127.0.0.1".into(), 8178))
        );
        assert_eq!(
            parse_loopback_host_port("http://localhost:8178"),
            Some(("127.0.0.1".into(), 8178))
        );
        assert_eq!(parse_loopback_host_port("https://api.openai.com/v1"), None);
        assert_eq!(parse_loopback_host_port("http://192.168.1.5:8178/v1"), None);
    }

    #[test]
    fn parses_health_payload_ready_warming_and_error() {
        assert_eq!(
            parse_health_json(200, r#"{"ok":true,"ready":true}"#),
            HealthStatus::Ready
        );
        assert_eq!(
            parse_health_json(200, r#"{"ok":true,"ready":false}"#),
            HealthStatus::WarmingUp
        );
        assert_eq!(
            parse_health_json(503, r#"{"ok":false,"ready":false,"error":"model missing"}"#),
            HealthStatus::Failed("model missing".into())
        );
    }
}
