//! Boot Automation & Priority Sequence Engine (`~/.wingsuit/startup_sequence.json`).
//!
//! Runs user-defined startup tasks in explicit priority order (`#1`, `#2`, `#3`…):
//! - Built-in tasks: Wi-Fi & Captive Portal (`wifi_portal`), Local Services (`omniroute`,
//!   `ollama`, `lmstudio`, `whisper-local`), custom background commands, SAPI warm-up,
//!   and Agenda sync.
//! - TCP port & HTTP health check BEFORE spawning (prevents duplicate instances).
//! - Silent background execution (`CREATE_NO_WINDOW`) with ring-buffered local logs.
//! - Optional Windows `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` auto-start.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_LOG_LINES: usize = 60;
const RUN_REG_KEY: &str = r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "Wingsuit";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartupTaskKind {
    WifiPortal,
    Service,
    Command,
    PrewarmVoice,
    SyncAgenda,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    Continue,
    Retry,
    NotifyAndPause,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartupTask {
    pub id: String,
    pub name: String,
    pub kind: StartupTaskKind,
    pub enabled: bool,
    pub priority: u32,
    #[serde(default)]
    pub depends_on: Option<String>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default)]
    pub health_host: String,
    #[serde(default)]
    pub health_port: u16,
    #[serde(default)]
    pub health_path: String,
    #[serde(default = "default_timeout")]
    pub timeout_sec: u32,
    #[serde(default)]
    pub restart_on_crash: bool,
    #[serde(default = "default_failure_policy")]
    pub on_failure: FailurePolicy,
}

fn default_timeout() -> u32 {
    25
}

fn default_failure_policy() -> FailurePolicy {
    FailurePolicy::Continue
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartupSequence {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub auto_run_on_launch: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default)]
    pub tasks: Vec<StartupTask>,
}

fn default_version() -> u32 {
    1
}

impl Default for StartupSequence {
    fn default() -> Self {
        StartupSequence {
            version: 1,
            auto_run_on_launch: false,
            start_with_windows: false,
            tasks: vec![
                StartupTask {
                    id: "wifi_portal".into(),
                    name: "Wi-Fi & Captive Portal Auto-Login".into(),
                    kind: StartupTaskKind::WifiPortal,
                    enabled: false,
                    priority: 1,
                    depends_on: None,
                    command: String::new(),
                    args: Vec::new(),
                    working_dir: String::new(),
                    health_host: String::new(),
                    health_port: 0,
                    health_path: String::new(),
                    timeout_sec: 30,
                    restart_on_crash: false,
                    on_failure: FailurePolicy::Continue,
                },
                StartupTask {
                    id: "omniroute".into(),
                    name: "OmniRoute Local Gateway (:20128)".into(),
                    kind: StartupTaskKind::Service,
                    enabled: false,
                    priority: 2,
                    depends_on: Some("wifi_portal".into()),
                    command: "omniroute".into(),
                    args: Vec::new(),
                    working_dir: String::new(),
                    health_host: "127.0.0.1".into(),
                    health_port: 20128,
                    health_path: "/v1/models".into(),
                    timeout_sec: 20,
                    restart_on_crash: true,
                    on_failure: FailurePolicy::Continue,
                },
                StartupTask {
                    id: "ollama".into(),
                    name: "Ollama Local Server (:11434)".into(),
                    kind: StartupTaskKind::Service,
                    enabled: false,
                    priority: 3,
                    depends_on: None,
                    command: "ollama".into(),
                    args: vec!["serve".into()],
                    working_dir: String::new(),
                    health_host: "127.0.0.1".into(),
                    health_port: 11434,
                    health_path: "/api/tags".into(),
                    timeout_sec: 20,
                    restart_on_crash: true,
                    on_failure: FailurePolicy::Continue,
                },
                StartupTask {
                    id: "prewarm_voice".into(),
                    name: "Pre-Warm Local Offline Voice STT".into(),
                    kind: StartupTaskKind::PrewarmVoice,
                    enabled: true,
                    priority: 4,
                    depends_on: None,
                    command: String::new(),
                    args: Vec::new(),
                    working_dir: String::new(),
                    health_host: String::new(),
                    health_port: 0,
                    health_path: String::new(),
                    timeout_sec: 10,
                    restart_on_crash: false,
                    on_failure: FailurePolicy::Continue,
                },
                StartupTask {
                    id: "sync_agenda".into(),
                    name: "Sync Calendar & Reminders Digest".into(),
                    kind: StartupTaskKind::SyncAgenda,
                    enabled: false,
                    priority: 5,
                    depends_on: Some("wifi_portal".into()),
                    command: String::new(),
                    args: Vec::new(),
                    working_dir: String::new(),
                    health_host: String::new(),
                    health_port: 0,
                    health_path: String::new(),
                    timeout_sec: 15,
                    restart_on_crash: false,
                    on_failure: FailurePolicy::Continue,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ServiceStatus {
    pub id: String,
    pub name: String,
    pub kind: StartupTaskKind,
    pub enabled: bool,
    pub priority: u32,
    pub status: String, // "running" | "healthy" | "stopped" | "starting" | "error"
    pub latency_ms: Option<u64>,
    pub pid: Option<u32>,
    pub port: u16,
    pub message: String,
    pub logs: Vec<String>,
}

struct ManagedProc {
    child: Child,
    logs: VecDeque<String>,
    last_msg: String,
}

static PROCS: OnceLock<Mutex<HashMap<String, ManagedProc>>> = OnceLock::new();

fn procs() -> &'static Mutex<HashMap<String, ManagedProc>> {
    PROCS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn sequence_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".wingsuit").join("startup_sequence.json"))
}

pub fn load_sequence() -> StartupSequence {
    let Some(p) = sequence_path() else {
        return StartupSequence::default();
    };
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return StartupSequence::default();
    };
    let mut seq: StartupSequence = serde_json::from_str(&raw).unwrap_or_default();
    sort_by_priority(&mut seq.tasks);
    seq
}

pub fn save_sequence(seq: &mut StartupSequence) -> Result<(), String> {
    sort_by_priority(&mut seq.tasks);
    let p = sequence_path().ok_or("Cannot determine user profile directory")?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    let data = serde_json::to_string_pretty(seq).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    let _ = set_windows_autostart(seq.start_with_windows);
    Ok(())
}

pub fn sort_by_priority(tasks: &mut [StartupTask]) {
    tasks.sort_by_key(|t| (t.priority, t.id.clone()));
    for (i, t) in tasks.iter_mut().enumerate() {
        t.priority = (i as u32) + 1;
    }
}

/// Toggle `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run\Wingsuit` (no admin required).
pub fn set_windows_autostart(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let val = format!("\"{}\"", exe.to_string_lossy());
        let status = Command::new("reg.exe")
            .args([
                "add",
                RUN_REG_KEY,
                "/v",
                RUN_VALUE_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &val,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("reg add failed: {e}"))?;
        if !status.success() {
            return Err("Failed to register Wingsuit auto-start in HKCU Run".into());
        }
    } else {
        let _ = Command::new("reg.exe")
            .args(["delete", RUN_REG_KEY, "/v", RUN_VALUE_NAME, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    Ok(())
}

/// Fast non-blocking TCP port probe with latency measurement.
pub fn probe_port(host: &str, port: u16, timeout_ms: u64) -> Option<u64> {
    if host.trim().is_empty() || port == 0 {
        return None;
    }
    let addr = (host.trim(), port).to_socket_addrs().ok()?.next()?;
    let t0 = Instant::now();
    TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)).ok()?;
    Some(t0.elapsed().as_millis() as u64)
}

/// Lightweight loopback HTTP GET health probe (returns latency in ms on HTTP 2xx/3xx/401).
pub fn probe_http(host: &str, port: u16, path: &str, timeout_ms: u64) -> Option<u64> {
    if host.trim().is_empty() || port == 0 {
        return None;
    }
    let addr = (host.trim(), port).to_socket_addrs().ok()?.next()?;
    let t0 = Instant::now();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(timeout_ms)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(timeout_ms)));
    let clean_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let req = format!("GET {clean_path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = [0u8; 64];
    let n = stream.read(&mut buf).ok()?;
    let head = std::str::from_utf8(&buf[..n]).unwrap_or("");
    if head.starts_with("HTTP/1.1 2")
        || head.starts_with("HTTP/1.0 2")
        || head.starts_with("HTTP/1.1 3")
        || head.starts_with("HTTP/1.1 401")
    {
        Some(t0.elapsed().as_millis() as u64)
    } else {
        None
    }
}

fn push_log(logs: &mut VecDeque<String>, line: String) {
    if logs.len() >= MAX_LOG_LINES {
        logs.pop_front();
    }
    logs.push_back(line);
}

pub fn statuses() -> Vec<ServiceStatus> {
    let seq = load_sequence();
    let mut map = procs().lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::with_capacity(seq.tasks.len());
    for t in seq.tasks {
        let mut pid = None;
        let mut proc_alive = false;
        let mut logs = Vec::new();
        let mut msg = String::new();
        if let Some(mp) = map.get_mut(&t.id) {
            match mp.child.try_wait() {
                Ok(None) => {
                    proc_alive = true;
                    pid = Some(mp.child.id());
                }
                Ok(Some(code)) => {
                    mp.last_msg = format!("Exited ({code})");
                }
                Err(e) => {
                    mp.last_msg = e.to_string();
                }
            }
            logs = mp.logs.iter().cloned().collect();
            msg = mp.last_msg.clone();
        }
        let latency_ms = if t.health_port > 0 {
            if !t.health_path.is_empty() {
                probe_http(&t.health_host, t.health_port, &t.health_path, 250)
                    .or_else(|| probe_port(&t.health_host, t.health_port, 180))
            } else {
                probe_port(&t.health_host, t.health_port, 180)
            }
        } else {
            None
        };
        let status = if latency_ms.is_some() {
            msg = format!("Healthy ({}ms)", latency_ms.unwrap_or(0));
            "healthy".to_string()
        } else if proc_alive {
            if msg.is_empty() {
                msg = "Running".to_string();
            }
            "running".to_string()
        } else {
            if msg.is_empty() {
                msg = "Stopped".to_string();
            }
            "stopped".to_string()
        };
        out.push(ServiceStatus {
            id: t.id,
            name: t.name,
            kind: t.kind,
            enabled: t.enabled,
            priority: t.priority,
            status,
            latency_ms,
            pid,
            port: t.health_port,
            message: msg,
            logs,
        });
    }
    out
}

/// Start one service or command silently if it isn't already healthy/running.
pub fn start_task(task: &StartupTask) -> Result<String, String> {
    if task.health_port > 0 {
        if let Some(ms) = probe_port(
            if task.health_host.is_empty() {
                "127.0.0.1"
            } else {
                &task.health_host
            },
            task.health_port,
            200,
        ) {
            return Ok(format!(
                "{} already running on :{} ({ms}ms)",
                task.name, task.health_port
            ));
        }
    }
    let cmd_str = task.command.trim();
    if cmd_str.is_empty() {
        return Err(format!("No command configured for '{}'", task.name));
    }

    // Use cmd.exe /C only for validated shell commands (handles npm .cmd shims like `omniroute`
    // cleanly) without flashing a console window (`CREATE_NO_WINDOW`).
    let mut cmd = if cmd_str.ends_with(".exe") && std::path::Path::new(cmd_str).exists() {
        let mut c = Command::new(cmd_str);
        c.args(&task.args);
        c
    } else {
        validate_shell_command_and_args(cmd_str, &task.args)?;
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(cmd_str).args(&task.args);
        c
    };
    if !task.working_dir.trim().is_empty() {
        cmd.current_dir(task.working_dir.trim());
    }
    let child = cmd
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start '{}': {e}", task.name))?;
    let pid = child.id();
    let mut logs = VecDeque::new();
    push_log(
        &mut logs,
        format!("Started PID {pid}: {cmd_str} {}", task.args.join(" ")),
    );
    let mut map = procs().lock().unwrap_or_else(|e| e.into_inner());
    map.insert(
        task.id.clone(),
        ManagedProc {
            child,
            logs,
            last_msg: format!("Started PID {pid}"),
        },
    );
    Ok(format!("Started {} (PID {pid})", task.name))
}

pub fn stop_task(id: &str) -> Result<String, String> {
    let mut map = procs().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut mp) = map.remove(id) {
        let pid = mp.child.id();
        // Kill process tree cleanly on Windows without flashing a window.
        let _ = Command::new("taskkill.exe")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = mp.child.kill();
        return Ok(format!("Stopped '{id}' (PID {pid})"));
    }
    Ok(format!("'{id}' is not managed/running"))
}

pub fn stop_all() -> usize {
    let ids: Vec<String> = procs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    let n = ids.len();
    for id in ids {
        let _ = stop_task(&id);
    }
    n
}

/// Run all enabled startup tasks sequentially in priority order on a background thread.
pub fn run_enabled_sequence<F>(wake_phrase: String, mut on_step: F)
where
    F: FnMut(String, bool, String) + Send + 'static,
{
    std::thread::spawn(move || {
        let mut seq = load_sequence();
        sort_by_priority(&mut seq.tasks);
        let mut ok_map: HashMap<String, bool> = HashMap::new();
        for task in seq.tasks.into_iter().filter(|t| t.enabled) {
            if let Some(dep) = &task.depends_on
                && !dep.is_empty()
                && ok_map.get(dep) == Some(&false)
            {
                let msg = format!("Skipped {} (dependency '{dep}' failed)", task.name);
                ok_map.insert(task.id.clone(), false);
                on_step(task.id, false, msg);
                continue;
            }
            let res = match task.kind {
                StartupTaskKind::WifiPortal => crate::win::wifi::run_auto_connect_and_portal(),
                StartupTaskKind::Service | StartupTaskKind::Command => start_task(&task),
                StartupTaskKind::PrewarmVoice => {
                    crate::win::sapi_stt::prewarm(wake_phrase.clone());
                    Ok("Local offline voice STT warming in background.".into())
                }
                StartupTaskKind::SyncAgenda => crate::win::agenda::refresh_cached_agenda()
                    .map(|a| format!("Synced {} upcoming event(s).", a.events.len())),
            };
            match res {
                Ok(msg) => {
                    ok_map.insert(task.id.clone(), true);
                    on_step(task.id, true, msg);
                }
                Err(err) => {
                    ok_map.insert(task.id.clone(), false);
                    let pause = task.on_failure == FailurePolicy::NotifyAndPause;
                    on_step(task.id, false, err);
                    if pause {
                        break;
                    }
                }
            }
        }
    });
}

/// Reject shell chaining metacharacters and control characters before invoking `cmd.exe /C`.
pub fn validate_shell_command_and_args(command: &str, args: &[String]) -> Result<(), String> {
    let is_unsafe = |s: &str| {
        s.chars()
            .any(|c| c.is_control() || matches!(c, '&' | '|' | ';' | '<' | '>' | '`' | '^' | '%' | '"'))
    };
    if is_unsafe(command) {
        return Err(format!(
            "Refusing to run startup command containing unsafe shell characters: '{command}'"
        ));
    }
    for a in args {
        if is_unsafe(a) {
            return Err(format!(
                "Refusing to run startup argument containing unsafe shell characters: '{a}'"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_shell_injection_in_startup_commands() {
        assert!(validate_shell_command_and_args("omniroute", &[]).is_ok());
        assert!(validate_shell_command_and_args("ollama", &["serve".into()]).is_ok());
        assert!(
            validate_shell_command_and_args(r"d:\Temp\Projects\Wingsuit\scripts\start-whisper-local.cmd", &[]).is_ok()
        );
        assert!(validate_shell_command_and_args("omniroute & calc.exe", &[]).is_err());
        assert!(validate_shell_command_and_args("omniroute", &["serve|whoami".into()]).is_err());
        assert!(validate_shell_command_and_args("omniroute%PATH%", &[]).is_err());
        assert!(validate_shell_command_and_args("omniroute\ncalc", &[]).is_err());
    }

    #[test]
    fn sorts_and_renumbers_startup_priority_deterministically() {
        let mut seq = StartupSequence::default();
        seq.tasks[0].priority = 99;
        seq.tasks[1].priority = 1;
        sort_by_priority(&mut seq.tasks);
        assert_eq!(seq.tasks[0].id, "omniroute");
        assert_eq!(seq.tasks[0].priority, 1);
        assert_eq!(seq.tasks.last().unwrap().priority, seq.tasks.len() as u32);
    }

    #[test]
    fn probe_port_reports_closed_port_none() {
        // Ephemeral closed loopback port check should return fast without panic.
        assert!(probe_port("127.0.0.1", 1, 80).is_none());
    }
}
