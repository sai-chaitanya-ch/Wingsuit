//! Background session worker managing the bundled brain, Windows backends,
//! disclosure/Drive consent, confirmations, live steps, and task history.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use wingsuit_client_core::consent;
use wingsuit_client_core::disclosure;
use wingsuit_client_core::privacy::CaptureScope;
use wingsuit_client_core::protocol::{BrainEvent, DEFAULT_BRAIN_URL, Mode};
use wingsuit_client_core::safety::Decision;
use wingsuit_client_core::session::{Client, ClientConfig};
use wingsuit_client_core::transport::WsTransport;

use super::config::{self, AppConfig, StepRecord, TaskHistoryItem};
use super::creds::{self, KeyStatus};
use super::hotkey::{self, HotkeyStatus};
use crate::{CLIENT_NAME, brain, win};

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiCommand {
    Init,
    RefreshApps,
    StartTask {
        text: String,
        mode: String,
        target_app: Option<String>,
        drive_consented: bool,
    },
    StopTask,
    RespondDisclosure {
        accepted: bool,
    },
    RespondConfirm {
        confirm_id: String,
        approved: bool,
    },
    SaveSettings {
        provider: String,
        decider: String,
        stt: String,
        drive_allowed: bool,
        #[serde(default)]
        openai_compatible_base_url: String,
        #[serde(default)]
        hotkey: Option<String>,
    },
    SetHotkey {
        hotkey: String,
    },
    FetchCompatModels {
        #[serde(default)]
        base_url: Option<String>,
    },
    SaveKey {
        account: String,
        value: String,
    },
    DeleteKey {
        account: String,
    },
    ClearHistory,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEvent {
    Bootstrap {
        config: AppConfig,
        keys: Vec<KeyStatus>,
        apps: Vec<String>,
        history: Vec<TaskHistoryItem>,
        brain_status: String,
        brain_note: Option<String>,
        drive_warning: String,
        hotkey_status: HotkeyStatus,
    },
    AppsList {
        apps: Vec<String>,
    },
    BrainState {
        status: String,
        note: Option<String>,
    },
    SettingsSaved {
        config: AppConfig,
        keys: Vec<KeyStatus>,
        message: String,
    },
    ApplyHotkey {
        preferred: String,
    },
    HotkeyStatusUpdated {
        status: HotkeyStatus,
    },
    CompatModels {
        base_url: String,
        models: Vec<String>,
        error: Option<String>,
    },
    TaskStarted {
        id: String,
        title: String,
        mode: String,
        target_app: Option<String>,
    },
    StatusLabel {
        label: String,
    },
    Say {
        text: String,
    },
    StepsUpdated {
        steps: Vec<StepRecord>,
    },
    LogLine {
        line: String,
    },
    DisclosureNeeded {
        prompt: String,
    },
    ConfirmNeeded {
        confirm_id: String,
        summary: String,
        countdown_s: f64,
    },
    TaskFinished {
        landed: bool,
        summary: String,
        history: Vec<TaskHistoryItem>,
    },
    ErrorToast {
        message: String,
    },
}

pub struct SharedControls {
    pub stop_requested: AtomicBool,
    pending_disclosure: Mutex<Option<mpsc::Sender<bool>>>,
    pending_confirm: Mutex<Option<(String, mpsc::Sender<bool>)>>,
    hotkey_status: Mutex<HotkeyStatus>,
}

impl Default for SharedControls {
    fn default() -> Self {
        Self {
            stop_requested: AtomicBool::new(false),
            pending_disclosure: Mutex::new(None),
            pending_confirm: Mutex::new(None),
            hotkey_status: Mutex::new(HotkeyStatus::default()),
        }
    }
}

impl SharedControls {
    pub fn set_hotkey_status(&self, status: HotkeyStatus) {
        *self.hotkey_status.lock().unwrap_or_else(|e| e.into_inner()) = status;
    }

    pub fn get_hotkey_status(&self) -> HotkeyStatus {
        self.hotkey_status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn resolve_disclosure(&self, accepted: bool) {
        if let Some(tx) = self.pending_disclosure.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(accepted);
        }
    }

    pub fn resolve_confirm(&self, confirm_id: &str, approved: bool) {
        let mut guard = self.pending_confirm.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((expected_id, _)) = guard.as_ref()
            && expected_id == confirm_id
            && let Some((_, tx)) = guard.take()
        {
            let _ = tx.send(approved);
        }
    }

    pub fn cancel_prompts(&self) {
        self.resolve_disclosure(false);
        if let Some((_, tx)) = self.pending_confirm.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(false);
        }
    }
}

#[derive(Clone)]
pub struct WorkerHandle {
    pub cmd_tx: mpsc::Sender<UiCommand>,
    pub shared: Arc<SharedControls>,
    pub running: Arc<AtomicBool>,
}

impl WorkerHandle {
    /// Route stop and prompt responses out-of-band so they never block behind an active `run_task`.
    pub fn dispatch(&self, cmd: UiCommand) {
        match cmd {
            UiCommand::StopTask => {
                self.shared.stop_requested.store(true, Ordering::SeqCst);
                self.shared.cancel_prompts();
            }
            UiCommand::RespondDisclosure { accepted } => {
                self.shared.resolve_disclosure(accepted);
            }
            UiCommand::RespondConfirm { confirm_id, approved } => {
                self.shared.resolve_confirm(&confirm_id, approved);
            }
            other => {
                let _ = self.cmd_tx.send(other);
            }
        }
    }
}

pub fn spawn(notify: impl Fn(UiEvent) + Send + Sync + 'static) -> WorkerHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCommand>();
    let shared = Arc::new(SharedControls::default());
    let running = Arc::new(AtomicBool::new(false));
    let shared_w = Arc::clone(&shared);
    let running_w = Arc::clone(&running);
    let notify = Arc::new(notify);

    std::thread::spawn(move || {
        // Dedicated MTA COM apartment for UIA and WGC capture.
        let win_ok = win::init();
        let mut brain_hold: Option<brain::Ensured> = None;

        if let Err(e) = &win_ok {
            notify(UiEvent::ErrorToast {
                message: format!("Windows backend initialization warning: {e}"),
            });
        }

        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                UiCommand::Init => {
                    let cfg = load_app_config();
                    let note = ensure_brain(&mut brain_hold, &notify);
                    let (status, bnote) = match note {
                        Ok(n) => ("connected".to_string(), n),
                        Err(e) => ("unreachable".to_string(), Some(e)),
                    };
                    notify(UiEvent::Bootstrap {
                        config: cfg,
                        keys: creds::statuses(),
                        apps: shareable_apps(),
                        history: load_history(),
                        brain_status: status,
                        brain_note: bnote,
                        drive_warning: "Drive mode moves your mouse and types keys. Move pointer or press any key to pause, or Esc twice to stop immediately.".into(),
                        hotkey_status: shared_w.get_hotkey_status(),
                    });
                }
                UiCommand::RefreshApps => {
                    notify(UiEvent::AppsList { apps: shareable_apps() });
                }
                UiCommand::SaveSettings {
                    provider,
                    decider,
                    stt,
                    drive_allowed,
                    openai_compatible_base_url,
                    hotkey: requested_hotkey,
                } => {
                    let prev_cfg = load_app_config();
                    let compat_url = match config::validate_base_url(&openai_compatible_base_url) {
                        Ok(u) => u,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let next_hotkey = match requested_hotkey.as_deref().map(str::trim) {
                        Some(raw) if !raw.is_empty() => match hotkey::normalize_hotkey(raw) {
                            Ok(norm) => norm,
                            Err(e) => {
                                notify(UiEvent::ErrorToast { message: e });
                                continue;
                            }
                        },
                        Some(_) => hotkey::DEFAULT_HOTKEY.to_string(),
                        None => prev_cfg.hotkey.clone(),
                    };
                    let hotkey_changed =
                        next_hotkey != prev_cfg.hotkey || shared_w.get_hotkey_status().state != "registered";
                    let cfg = AppConfig {
                        provider: provider.trim().to_string(),
                        decider: decider.trim().to_string(),
                        stt: stt.trim().to_string(),
                        drive_allowed,
                        openai_compatible_base_url: compat_url,
                        hotkey: next_hotkey.clone(),
                    };
                    if let Some(p) = config::config_path() {
                        if let Err(e) = config::save_config_to(&p, &cfg) {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    }
                    if hotkey_changed {
                        notify(UiEvent::ApplyHotkey { preferred: next_hotkey });
                    }
                    brain_hold = None;
                    let msg = match ensure_brain(&mut brain_hold, &notify) {
                        Ok(note) => {
                            notify(UiEvent::BrainState {
                                status: "connected".into(),
                                note,
                            });
                            "Settings saved and brain restarted.".into()
                        }
                        Err(e) => {
                            notify(UiEvent::BrainState {
                                status: "unreachable".into(),
                                note: Some(e.clone()),
                            });
                            format!("Settings saved, but brain restart failed: {e}")
                        }
                    };
                    notify(UiEvent::SettingsSaved {
                        config: cfg,
                        keys: creds::statuses(),
                        message: msg,
                    });
                }
                UiCommand::SetHotkey { hotkey: requested } => {
                    let next_hotkey = if requested.trim().is_empty() {
                        hotkey::DEFAULT_HOTKEY.to_string()
                    } else {
                        match hotkey::normalize_hotkey(&requested) {
                            Ok(norm) => norm,
                            Err(e) => {
                                notify(UiEvent::ErrorToast { message: e });
                                continue;
                            }
                        }
                    };
                    let mut cfg = load_app_config();
                    cfg.hotkey = next_hotkey.clone();
                    if let Some(p) = config::config_path()
                        && let Err(e) = config::save_config_to(&p, &cfg)
                    {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    notify(UiEvent::ApplyHotkey { preferred: next_hotkey });
                    notify(UiEvent::SettingsSaved {
                        config: cfg,
                        keys: creds::statuses(),
                        message: "Global shortcut updated.".into(),
                    });
                }
                UiCommand::FetchCompatModels { base_url } => {
                    let effective = resolve_compat_base_url(base_url.as_deref());
                    match fetch_compat_models(&effective, creds::value_for("OPENAI_COMPATIBLE_API_KEY").as_deref()) {
                        Ok(models) => notify(UiEvent::CompatModels {
                            base_url: effective,
                            models,
                            error: None,
                        }),
                        Err(err) => notify(UiEvent::CompatModels {
                            base_url: effective,
                            models: Vec::new(),
                            error: Some(err),
                        }),
                    }
                }
                UiCommand::SaveKey { account, value } => {
                    if let Err(e) = creds::save(&account, &value) {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    brain_hold = None;
                    let note = match ensure_brain(&mut brain_hold, &notify) {
                        Ok(n) => {
                            notify(UiEvent::BrainState {
                                status: "connected".into(),
                                note: n,
                            });
                            format!("{account} saved in Windows Credential Manager.")
                        }
                        Err(e) => {
                            notify(UiEvent::BrainState {
                                status: "unreachable".into(),
                                note: Some(e.clone()),
                            });
                            format!("{account} saved, brain restart failed: {e}")
                        }
                    };
                    notify(UiEvent::SettingsSaved {
                        config: load_app_config(),
                        keys: creds::statuses(),
                        message: note,
                    });
                }
                UiCommand::DeleteKey { account } => {
                    if let Err(e) = creds::delete(&account) {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    brain_hold = None;
                    let _ = ensure_brain(&mut brain_hold, &notify);
                    notify(UiEvent::SettingsSaved {
                        config: load_app_config(),
                        keys: creds::statuses(),
                        message: format!("{account} removed from Windows Credential Manager."),
                    });
                }
                UiCommand::ClearHistory => {
                    if let Some(p) = config::history_path() {
                        let _ = std::fs::write(&p, "[]");
                    }
                    notify(UiEvent::Bootstrap {
                        config: load_app_config(),
                        keys: creds::statuses(),
                        apps: shareable_apps(),
                        history: Vec::new(),
                        brain_status: if brain_hold.is_some() {
                            "connected".into()
                        } else {
                            "off".into()
                        },
                        brain_note: None,
                        drive_warning: String::new(),
                        hotkey_status: shared_w.get_hotkey_status(),
                    });
                }
                UiCommand::StopTask => {
                    shared_w.stop_requested.store(true, Ordering::SeqCst);
                    shared_w.cancel_prompts();
                }
                UiCommand::RespondDisclosure { accepted } => {
                    shared_w.resolve_disclosure(accepted);
                }
                UiCommand::RespondConfirm { confirm_id, approved } => {
                    shared_w.resolve_confirm(&confirm_id, approved);
                }
                UiCommand::StartTask {
                    text,
                    mode,
                    target_app,
                    drive_consented,
                } => {
                    if running_w.load(Ordering::SeqCst) {
                        continue;
                    }
                    shared_w.stop_requested.store(false, Ordering::SeqCst);
                    running_w.store(true, Ordering::SeqCst);
                    let result = run_task(
                        &text,
                        &mode,
                        target_app.as_deref(),
                        drive_consented,
                        &mut brain_hold,
                        &shared_w,
                        &notify,
                    );
                    running_w.store(false, Ordering::SeqCst);
                    shared_w.cancel_prompts();
                    if let Err(e) = result {
                        notify(UiEvent::TaskFinished {
                            landed: false,
                            summary: e,
                            history: load_history(),
                        });
                    }
                }
            }
        }
    });

    WorkerHandle {
        cmd_tx,
        shared,
        running,
    }
}

fn load_app_config() -> AppConfig {
    config::config_path()
        .map(|p| config::load_config_from(&p))
        .unwrap_or_default()
}

fn load_history() -> Vec<TaskHistoryItem> {
    config::history_path()
        .map(|p| config::load_history_from(&p))
        .unwrap_or_default()
}

fn shareable_apps() -> Vec<String> {
    let mut seen = BTreeSet::new();
    for (_, w) in win::probe::windows() {
        let Some(path) = win::probe::image_path(w.owner.pid) else {
            continue;
        };
        let Some(stem) = Path::new(&path).file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let name = stem.trim();
        if !name.is_empty()
            && !name.eq_ignore_ascii_case("wingsuit-app")
            && !name.eq_ignore_ascii_case("ApplicationFrameHost")
        {
            seen.insert(name.to_string());
        }
    }
    seen.into_iter().collect()
}

fn ensure_brain(
    hold: &mut Option<brain::Ensured>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync>,
) -> Result<Option<String>, String> {
    if let Some(existing) = hold.as_mut() {
        if let Some(started) = existing.started.as_mut()
            && let Some(err) = started.exited()
        {
            *hold = None;
            notify(UiEvent::BrainState {
                status: "unreachable".into(),
                note: Some(err),
            });
        } else {
            return Ok(existing.started.as_ref().and_then(|s| s.notes().into_iter().next()));
        }
    }
    notify(UiEvent::BrainState {
        status: "connecting".into(),
        note: None,
    });
    let exe = std::env::current_exe().unwrap_or_default();
    let env_vars = creds::brain_env();
    let ensured = brain::ensure_with_env(DEFAULT_BRAIN_URL, &exe, brain::START_WAIT, None, &env_vars)?;
    let note = ensured.started.as_ref().and_then(|s| s.notes().into_iter().next());
    *hold = Some(ensured);
    Ok(note)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn run_task(
    text: &str,
    mode_str: &str,
    target_app: Option<&str>,
    drive_consented: bool,
    brain_hold: &mut Option<brain::Ensured>,
    shared: &Arc<SharedControls>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static>,
) -> Result<(), String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Enter a task first.".into());
    }
    let mode = Mode::parse(mode_str).ok_or_else(|| format!("Unsupported mode: {mode_str}"))?;
    if mode == Mode::Drive && !drive_consented {
        return Err("Drive mode requires explicit confirmation before starting.".into());
    }
    if mode == Mode::Background && target_app.is_none_or(|a| a.trim().is_empty()) {
        return Err("Background mode needs a target app selected.".into());
    }

    let task_id = format!("win-{}", now_ms());
    let started_ms = now_ms();
    let started = Instant::now();
    notify(UiEvent::TaskStarted {
        id: task_id.clone(),
        title: trimmed.to_string(),
        mode: mode.as_str().into(),
        target_app: target_app.map(str::to_string),
    });

    if let Err(e) = ensure_brain(brain_hold, notify) {
        notify(UiEvent::BrainState {
            status: "unreachable".into(),
            note: Some(e.clone()),
        });
        return Err(e);
    }
    let brain_url = brain_hold
        .as_ref()
        .map(|b| b.url.clone())
        .unwrap_or_else(|| DEFAULT_BRAIN_URL.to_string());
    let owner_token = brain_hold.as_ref().and_then(|b| b.owner_token.clone());

    let target_name = target_app.map(str::trim).filter(|s| !s.is_empty());
    let target = target_name.map(win::find_target).transpose()?;
    let scope = match (target_name, target) {
        (Some(name), Some(binding)) => {
            let backends_tmp = win::backends(Some(binding), mode == Mode::Background)?;
            let display = wingsuit_client_core::privacy::private_display(
                binding,
                &backends_tmp.capture.displays(),
                &backends_tmp.capture.windows(),
            )
            .unwrap_or(1);
            CaptureScope::Private {
                display,
                binding,
                name: name.to_string(),
            }
        }
        _ => CaptureScope::FullScreen { display: 1 },
    };

    let backends = win::backends(target, mode == Mode::Background)?;
    let monitor = win::monitor::Monitor::start()?;
    let transport = WsTransport::connect(&brain_url, Duration::from_secs(10))?;

    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = mode;
    cfg.scope = scope;
    cfg.drive_consent = mode == Mode::Drive && drive_consented;
    cfg.owner_token = owner_token;

    let mut client = Client::new(cfg, transport, backends);
    let monitor = Arc::new(Mutex::new(monitor));
    let mon_poll = Arc::clone(&monitor);
    client.set_user_monitor(Box::new(move || {
        mon_poll.lock().unwrap_or_else(|e| e.into_inner()).drain()
    }));

    // Interactive confirmation dialog handler.
    let shared_c = Arc::clone(shared);
    let notify_c = Arc::clone(notify);
    let mon_confirm = Arc::clone(&monitor);
    client.set_confirm_handler(Box::new(move |req| {
        if shared_c.stop_requested.load(Ordering::SeqCst) {
            return false;
        }
        let (tx, rx) = mpsc::channel::<bool>();
        *shared_c.pending_confirm.lock().unwrap_or_else(|e| e.into_inner()) = Some((req.confirm_id.clone(), tx));
        notify_c(UiEvent::ConfirmNeeded {
            confirm_id: req.confirm_id.clone(),
            summary: req.summary.clone(),
            countdown_s: req.countdown_s,
        });
        let deadline = Instant::now() + Duration::from_secs_f64(req.countdown_s.max(30.0));
        let mut kill = wingsuit_client_core::safety::KillSwitch::new();
        loop {
            if shared_c.stop_requested.load(Ordering::SeqCst) || Instant::now() >= deadline {
                return false;
            }
            for ev in mon_confirm.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                if matches!(
                    ev.kind,
                    wingsuit_client_core::safety::UserEventKind::KeyDown { escape: true }
                ) && kill.on_escape(ev.t)
                {
                    shared_c.stop_requested.store(true, Ordering::SeqCst);
                    return false;
                }
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(ans) => return ans,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
    }));

    let created = client.start(Duration::from_secs(10))?;
    notify(UiEvent::BrainState {
        status: "connected".into(),
        note: Some(created.brain.clone()),
    });

    // Enforce ~/.wingsuit/client-consent.json disclosure prompt before sending the first frame.
    let compat_cfg_url = load_app_config().openai_compatible_base_url;
    let lookup_base = |vendor: &str| {
        disclosure::env_base_url(vendor).or_else(|| {
            (vendor == "openai-compatible" && !compat_cfg_url.trim().is_empty()).then(|| compat_cfg_url.clone())
        })
    };
    let mut recipients = disclosure::recipients(&created, &lookup_base);
    recipients.extend(disclosure::brain_recipient(&brain_url));
    let shared_d = Arc::clone(shared);
    let notify_d = Arc::clone(notify);
    let mut gate = consent::Gate::new(
        consent::default_path(),
        false,
        Box::new(move |prompt| {
            let (tx, rx) = mpsc::channel::<bool>();
            *shared_d.pending_disclosure.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
            notify_d(UiEvent::DisclosureNeeded {
                prompt: prompt.to_string(),
            });
            loop {
                if shared_d.stop_requested.load(Ordering::SeqCst) {
                    return None;
                }
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(true) => return Some("y".to_string()),
                    Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                }
            }
        }),
    );
    gate.check(&recipients, &mut |line| {
        notify(UiEvent::LogLine { line });
    })?;

    let mut steps: Vec<StepRecord> = Vec::new();
    let mut seen_results = 0usize;
    let mut landed = false;
    let mut summary = String::new();

    client.capture_once()?;
    client.send_text(trimmed)?;

    let budget = Duration::from_secs(180);
    let mut last_frame = Instant::now();
    loop {
        if shared.stop_requested.load(Ordering::SeqCst) {
            let _ = client.stop_by_user();
            summary = "Stopped by user".into();
            break;
        }
        if started.elapsed() >= budget {
            let _ = client.stop_by_user();
            summary = "Task timed out".into();
            break;
        }
        if matches!(client.poll_user()?, Decision::KillAll) {
            summary = "Stopped (Esc pressed twice)".into();
            break;
        }
        let event = client.pump(Duration::from_millis(60))?;
        // Sync new command results into step timeline.
        if client.results.len() > seen_results {
            for r in &client.results[seen_results..] {
                let (status, detail) = if r.ok {
                    let via = r
                        .observed
                        .as_ref()
                        .and_then(|v| v.get("via"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("ok")
                        .to_string();
                    ("done".to_string(), via)
                } else {
                    ("failed".to_string(), r.error.clone().unwrap_or_default())
                };
                if let Some(step) = steps.iter_mut().find(|s| s.cmd_id == r.cmd_id) {
                    step.status = status;
                    step.detail = detail;
                }
            }
            seen_results = client.results.len();
            notify(UiEvent::StepsUpdated { steps: steps.clone() });
        }
        if client.stopped() {
            summary = "Stopped (Esc pressed twice)".into();
            break;
        }
        if let Some(ev) = event {
            match ev {
                BrainEvent::Label(l) => {
                    notify(UiEvent::StatusLabel { label: l.label });
                }
                BrainEvent::Say(s) => {
                    summary = s.text.clone();
                    notify(UiEvent::Say { text: s.text });
                }
                BrainEvent::Commands(batch) => {
                    for c in batch.cmds {
                        steps.push(StepRecord {
                            cmd_id: c.cmd_id,
                            line: c.line,
                            status: "running".into(),
                            detail: String::new(),
                        });
                    }
                    notify(UiEvent::StepsUpdated { steps: steps.clone() });
                }
                BrainEvent::TaskUpdated(t) => match t.state.as_str() {
                    "done" => {
                        landed = true;
                        if summary.is_empty() {
                            summary = format!("Finished: {}", t.title);
                        }
                        break;
                    }
                    "stopped" => {
                        summary = "Stopped".into();
                        break;
                    }
                    _ => {}
                },
                BrainEvent::Error(e) => {
                    notify(UiEvent::LogLine {
                        line: format!("{}: {}", e.code, e.message),
                    });
                    if matches!(e.code.as_str(), "missing_key" | "dry_run_only") {
                        summary = e.message;
                        break;
                    }
                }
                _ => {}
            }
        }
        if last_frame.elapsed() >= Duration::from_millis(800) {
            let _ = client.capture_once();
            last_frame = Instant::now();
        }
    }

    let _ = client.release_input();
    let hist_item = TaskHistoryItem {
        id: task_id,
        title: trimmed.to_string(),
        mode: mode.as_str().into(),
        target_app: target_name.map(str::to_string),
        started_ms,
        duration_ms: started.elapsed().as_millis() as u64,
        landed,
        summary: summary.clone(),
        steps,
    };
    let history = match config::history_path() {
        Some(p) => config::append_history_to(&p, hist_item).unwrap_or_else(|_| load_history()),
        None => load_history(),
    };
    notify(UiEvent::TaskFinished {
        landed,
        summary,
        history,
    });
    Ok(())
}

fn resolve_compat_base_url(override_url: Option<&str>) -> String {
    if let Some(u) = override_url.map(str::trim).filter(|s| !s.is_empty()) {
        return u.trim_end_matches('/').to_string();
    }
    if let Ok(env_u) = std::env::var("WINGSUIT_OPENAI_COMPATIBLE_BASE_URL")
        && !env_u.trim().is_empty()
    {
        return env_u.trim().trim_end_matches('/').to_string();
    }
    let cfg_u = load_app_config().openai_compatible_base_url;
    if !cfg_u.trim().is_empty() {
        return cfg_u.trim().trim_end_matches('/').to_string();
    }
    config::DEFAULT_OPENAI_COMPATIBLE_BASE_URL.to_string()
}

pub(crate) fn parse_models_response(body: &[u8]) -> Result<Vec<String>, String> {
    let val: serde_json::Value = serde_json::from_slice(body).map_err(|e| format!("Invalid /models JSON: {e}"))?;
    let Some(arr) = val.get("data").and_then(|v| v.as_array()) else {
        return Err("Endpoint /models response is missing a 'data' array.".into());
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in arr {
        if let Some(id) = entry.get("id").and_then(|v| v.as_str()).map(str::trim)
            && !id.is_empty()
            && seen.insert(id.to_string())
        {
            out.push(id.to_string());
        }
    }
    Ok(out)
}

fn scrub_secret(text: &str, secret: Option<&str>) -> String {
    match secret.filter(|s| !s.is_empty()) {
        Some(s) => text.replace(s, "[REDACTED]"),
        None => text.to_string(),
    }
}

#[cfg(windows)]
pub(crate) fn fetch_compat_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<String>, String> {
    use std::ffi::c_void;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
        WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    };
    use windows::core::{HSTRING, PCWSTR};

    struct HandleGuard(*mut c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: handle acquired from WinHttp* and closed once on drop.
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    let parsed = config::parse_http_url(base_url)?;
    let is_loopback = parsed.host.eq_ignore_ascii_case("localhost")
        || parsed
            .host
            .trim_matches(|c| c == '[' || c == ']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    let access_type = if is_loopback {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };

    let agent_w = HSTRING::from("Wingsuit/0.3");
    let host_w = HSTRING::from(parsed.host.trim_matches(|c| c == '[' || c == ']'));
    let verb_w = HSTRING::from("GET");
    let models_path = if parsed.base_path.is_empty() {
        "/models".to_string()
    } else {
        format!("{}/models", parsed.base_path)
    };
    let path_w = HSTRING::from(models_path);

    // SAFETY: WinHTTP handles are managed via HandleGuard and pointers stay valid during calls.
    unsafe {
        let session = HandleGuard(WinHttpOpen(&agent_w, access_type, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(format!("WinHttpOpen failed: {}", std::io::Error::last_os_error()));
        }
        let _ = WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 12000);

        let connect = HandleGuard(WinHttpConnect(session.0, &host_w, parsed.port, 0));
        if connect.0.is_null() {
            return Err(format!("WinHttpConnect failed: {}", std::io::Error::last_os_error()));
        }

        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let request = HandleGuard(WinHttpOpenRequest(
            connect.0,
            &verb_w,
            &path_w,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ));
        if request.0.is_null() {
            return Err(format!(
                "WinHttpOpenRequest failed: {}",
                std::io::Error::last_os_error()
            ));
        }

        let mut req_headers = String::from("Accept: application/json\r\n");
        if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
            req_headers.push_str(&format!("Authorization: Bearer {key}\r\n"));
        }
        let headers_utf16: Vec<u16> = req_headers.encode_utf16().collect();
        WinHttpAddRequestHeaders(
            request.0,
            &headers_utf16,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        )
        .map_err(|e| scrub_secret(&format!("WinHttpAddRequestHeaders failed: {e}"), api_key))?;

        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
            .map_err(|e| scrub_secret(&format!("Request to {base_url}/models failed: {e}"), api_key))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| scrub_secret(&format!("Response from {base_url}/models failed: {e}"), api_key))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("HTTP status read failed: {e}"))?;

        const MAX_BODY: usize = 8 * 1024 * 1024;
        let mut body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read: u32 = 0;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read)
                .map_err(|e| format!("HTTP body read failed: {e}"))?;
            if read == 0 {
                break;
            }
            let take = (read as usize).min(MAX_BODY.saturating_sub(body.len()));
            body.extend_from_slice(&chunk[..take]);
            if body.len() >= MAX_BODY {
                break;
            }
        }

        if status >= 400 {
            let preview = scrub_secret(&String::from_utf8_lossy(&body), api_key);
            let short: String = preview.chars().take(180).collect();
            return Err(format!("HTTP {status} from /models: {short}"));
        }
        parse_models_response(&body)
    }
}

#[cfg(not(windows))]
pub(crate) fn fetch_compat_models(_base_url: &str, _api_key: Option<&str>) -> Result<Vec<String>, String> {
    Err("Model fetch is only implemented on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_resolves_prompts_and_stop_without_draining_cmd_rx() {
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let handle = WorkerHandle {
            cmd_tx,
            shared: Arc::new(SharedControls::default()),
            running: Arc::new(AtomicBool::new(true)),
        };

        let (d_tx, d_rx) = mpsc::channel();
        *handle.shared.pending_disclosure.lock().unwrap() = Some(d_tx);
        handle.dispatch(UiCommand::RespondDisclosure { accepted: false });
        assert!(!d_rx.recv_timeout(Duration::from_millis(50)).unwrap());

        let (c_tx, c_rx) = mpsc::channel();
        *handle.shared.pending_confirm.lock().unwrap() = Some(("c-1".into(), c_tx));
        handle.dispatch(UiCommand::RespondConfirm {
            confirm_id: "c-1".into(),
            approved: true,
        });
        assert!(c_rx.recv_timeout(Duration::from_millis(50)).unwrap());

        let (s_tx, s_rx) = mpsc::channel();
        *handle.shared.pending_disclosure.lock().unwrap() = Some(s_tx);
        handle.dispatch(UiCommand::StopTask);
        assert!(handle.shared.stop_requested.load(Ordering::SeqCst));
        assert!(!s_rx.recv_timeout(Duration::from_millis(50)).unwrap());
    }

    #[test]
    fn parses_openai_models_list_and_scrubs_secrets() {
        let raw = br#"{"object":"list","data":[{"id":"claude-opus"},{"id":"antigravity/gemini-3.1-flash-lite"},{"id":"claude-opus"},{"id":""}]}"#;
        let models = parse_models_response(raw).unwrap();
        assert_eq!(models, vec!["claude-opus", "antigravity/gemini-3.1-flash-lite"]);
        assert_eq!(
            scrub_secret("bad token sk-abc123 here", Some("sk-abc123")),
            "bad token [REDACTED] here"
        );
    }
}
