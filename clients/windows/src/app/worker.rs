//! Background session worker managing the bundled brain, Windows backends,
//! disclosure/Drive consent, confirmations, live steps, and task history.

use std::collections::{BTreeSet, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
use super::hotkey::{self, HotkeysState};
use crate::{CLIENT_NAME, brain, win};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Verified 64x32 RGB PNG (left half #FF0000 red, right half #0000FF blue) for vision capability tests.
const VISION_TEST_PNG_DATA_URL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAAAgCAIAAAAt/+nTAAAAT0lEQVR4nNXOAQ0AIBCAQJ7+nTWE+zmuAMxh17BbkDiJkziJkziJkziJkziJkziJkziJkziJkziJkziJkziJkziJkziJkziJkziJ8/fAqwvi8QI/9d5r1gAAAABJRU5ErkJggg==";

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct ProviderCapabilities {
    pub planner: bool,
    pub decider: bool,
    pub stt: bool,
    pub local: bool,
    pub vision_probe_supported: bool,
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct SaveSettingsPayload {
    pub provider: String,
    pub decider: String,
    pub stt: String,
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
    #[serde(default)]
    pub hotkey: Option<String>,
    #[serde(default)]
    pub voice_hotkey: Option<String>,
    #[serde(default)]
    pub voice_auto_run: bool,
    #[serde(default)]
    pub speech_output: bool,
    #[serde(default)]
    pub stt_language: Option<String>,
    #[serde(default)]
    pub tts_voice: Option<String>,
    #[serde(default)]
    pub tts_rate_pct: Option<u32>,
    #[serde(default)]
    pub tts_volume: Option<u32>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub always_on_top: Option<bool>,
    #[serde(default)]
    pub remember_window_size: Option<bool>,
    #[serde(default)]
    pub window_width: Option<i32>,
    #[serde(default)]
    pub window_height: Option<i32>,
    #[serde(default)]
    pub app_launch_enabled: Option<bool>,
    #[serde(default)]
    pub confirm_app_launch: Option<bool>,
    #[serde(default)]
    pub overlay_enabled: Option<bool>,
    #[serde(default)]
    pub live_provider: Option<String>,
    #[serde(default)]
    pub live_speak: Option<bool>,
    #[serde(default)]
    pub wake_word_enabled: Option<bool>,
    #[serde(default)]
    pub wake_phrase: Option<String>,
    #[serde(default)]
    pub wake_stay_hidden: Option<bool>,
    #[serde(default)]
    pub companion_size: Option<i32>,
    #[serde(default)]
    pub companion_mascot: Option<String>,
    #[serde(default)]
    pub companion_edge_snap: Option<bool>,
}

/// Returns `true` only when backend/brain-relevant settings changed so pure UI/Companion
/// edits (`theme`, `always_on_top`, `companion_*`, `overlay_enabled`, `tts_*`) apply
/// instantaneously without restarting the bundled Python brain.
pub(crate) fn needs_brain_restart(prev: &AppConfig, next: &AppConfig) -> bool {
    prev.provider != next.provider
        || prev.decider != next.decider
        || prev.stt != next.stt
        || prev.stt_language != next.stt_language
        || prev.live_provider != next.live_provider
        || prev.openai_compatible_base_url != next.openai_compatible_base_url
        || prev.omniroute_base_url != next.omniroute_base_url
        || prev.ollama_base_url != next.ollama_base_url
        || prev.lmstudio_base_url != next.lmstudio_base_url
        || prev.whisper_local_base_url != next.whisper_local_base_url
        || prev.drive_allowed != next.drive_allowed
        || prev.app_launch_enabled != next.app_launch_enabled
        || prev.confirm_app_launch != next.confirm_app_launch
        || prev.app_notes != next.app_notes
}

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
    SteerTask {
        text: String,
        mode: String,
        target_app: Option<String>,
        drive_consented: bool,
    },
    TranscribeAudio {
        pcm_b64: String,
        is_final: bool,
        auto_run: bool,
        mode: String,
        target_app: Option<String>,
        drive_consented: bool,
        #[serde(default)]
        sample_rate: Option<u32>,
    },
    StopTask,
    RespondDisclosure {
        accepted: bool,
    },
    RespondConfirm {
        confirm_id: String,
        approved: bool,
    },
    SaveSettings(Box<SaveSettingsPayload>),
    SaveWindowSize {
        width: i32,
        height: i32,
    },
    TestAppLaunch {
        target: String,
    },
    SetHotkeys {
        hotkey: String,
        voice_hotkey: String,
    },
    FetchCompatModels {
        #[serde(default)]
        vendor: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
    },
    TestProvider {
        vendor: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        base_url: Option<String>,
        #[serde(default)]
        check_vision: bool,
    },
    SaveKey {
        account: String,
        value: String,
    },
    DeleteKey {
        account: String,
    },
    LoadNotesAndMemory,
    AddAppNote {
        app: String,
        text: String,
    },
    RemoveAppNoteLine {
        app: String,
        text: String,
    },
    RemoveAppNotes {
        app: String,
    },
    ClearAllAppNotes,
    SetAppNotesEnabled {
        enabled: bool,
    },
    SaveSessionMemory {
        text: String,
    },
    ResetSessionMemory,
    ClearHistory,
    ListVoices,
    StopSpeech,
    TestVoice {
        #[serde(default)]
        voice_id: String,
        #[serde(default)]
        rate_pct: Option<u32>,
        #[serde(default)]
        volume: Option<u32>,
        #[serde(default)]
        language: Option<String>,
    },
    ClearOverlay,
    SetOverlayEnabled {
        enabled: bool,
    },
    WhisperAction {
        action: String,
    },
    StartLive {
        #[serde(default)]
        provider: Option<String>,
        mode: String,
        target_app: Option<String>,
        drive_consented: bool,
        #[serde(default)]
        observe_screen: bool,
        #[serde(default = "default_live_speak_true")]
        speak: bool,
    },
    StopLive,
    LiveAudioChunk {
        pcm_b64: String,
    },
    LiveSendText {
        text: String,
    },
    LiveSetMuted {
        muted: bool,
    },
    LiveSetObserveScreen {
        enabled: bool,
    },
    LiveInterrupt,
    SaveScreenshot {
        #[serde(default)]
        target_app: Option<String>,
    },
    RunLocalOcr {
        #[serde(default)]
        target_app: Option<String>,
        #[serde(default)]
        query: String,
        #[serde(default)]
        language: String,
    },
    ListOcrLanguages,
    WindowAction {
        app: String,
        op: String,
        #[serde(default)]
        confirmed: bool,
    },
    LoadWorkflows,
    SaveWorkflow {
        workflow: crate::workflows::Workflow,
    },
    DeleteWorkflow {
        id: String,
    },
    RoutingGetPreferences {
        #[serde(default)]
        request_id: Option<String>,
    },
    RoutingGetDiscoveredApps {
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        force_rescan: bool,
    },
    RoutingUpsertWebsiteMapping {
        #[serde(default)]
        request_id: Option<String>,
        mapping: crate::routing::WebsiteMapping,
    },
    RoutingDeleteWebsiteMapping {
        #[serde(default)]
        request_id: Option<String>,
        id: String,
    },
    RoutingUpsertAppMapping {
        #[serde(default)]
        request_id: Option<String>,
        mapping: crate::routing::AppMapping,
    },
    RoutingDeleteAppMapping {
        #[serde(default)]
        request_id: Option<String>,
        id: String,
    },
    RoutingSetDefaultBrowser {
        #[serde(default)]
        request_id: Option<String>,
        #[serde(alias = "browserId")]
        browser_id: String,
        #[serde(default)]
        profile: Option<String>,
    },
    RoutingTestLaunch {
        #[serde(default)]
        request_id: Option<String>,
        #[serde(rename = "targetType", alias = "target_type")]
        target_type: String,
        id: String,
        #[serde(default, alias = "manualPath")]
        manual_path: Option<String>,
    },
    RoutingResolveAndRun {
        #[serde(default)]
        request_id: Option<String>,
        text: String,
        #[serde(default)]
        mode: String,
        #[serde(default, alias = "targetApp")]
        target_app: Option<String>,
        #[serde(default, alias = "driveConsented")]
        drive_consented: bool,
    },
    RoutingResetPreferences {
        #[serde(default)]
        request_id: Option<String>,
    },
    WakeProbeAudio {
        pcm_b64: String,
        #[serde(default)]
        wake_phrase: String,
        #[serde(default)]
        stay_hidden: bool,
        #[serde(default)]
        mode: String,
        #[serde(default)]
        target_app: Option<String>,
        #[serde(default)]
        drive_consented: bool,
        #[serde(default)]
        sample_rate: Option<u32>,
        #[serde(default)]
        after_barge_in: bool,
    },
    SetWakeMuted {
        muted: bool,
    },
    SetWakeSessionPaused {
        paused: bool,
    },
    LoadStartupDashboard,
    SaveStartupSequence {
        sequence: win::startup::StartupSequence,
    },
    RunStartupSequence,
    ServiceAction {
        id: String,
        action: String,
    },
    SaveWifiConfig {
        config: win::wifi::WifiPortalConfig,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        network_passwords: std::collections::HashMap<String, String>,
    },
    CheckWifiStatus,
    RunWifiLogin,
    RunWifiNetwork {
        id: String,
    },
    DeleteWifiSecret {
        id: String,
    },
    SaveAgendaConfig {
        config: win::agenda::AgendaConfig,
        #[serde(default)]
        ical_url: Option<String>,
        #[serde(default)]
        gmail_password: Option<String>,
    },
    RefreshAgenda,
}

fn default_live_speak_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEvent {
    Bootstrap {
        config: Box<AppConfig>,
        keys: Vec<KeyStatus>,
        apps: Vec<String>,
        history: Vec<TaskHistoryItem>,
        brain_status: String,
        brain_note: Option<String>,
        drive_warning: String,
        hotkeys: HotkeysState,
        native_wake_active: bool,
        wake_audio_state: String,
        wake_muted: bool,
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
    ApplyHotkeys {
        preferred_launch: String,
        preferred_voice: String,
    },
    HotkeysStatusUpdated {
        hotkeys: HotkeysState,
    },
    ApplyWindowPrefs {
        theme: String,
        always_on_top: bool,
    },
    CompanionPrefsUpdated {
        mascot: String,
        size: i32,
        edge_snap: bool,
        theme: String,
    },
    WhisperStatusUpdated {
        status: String,
        message: String,
    },
    AppLaunchTested {
        target: String,
        ok: bool,
        kind: String,
        resolved_to: String,
        message: String,
    },
    CompatModels {
        vendor: String,
        base_url: String,
        models: Vec<String>,
        error: Option<String>,
    },
    ProviderTested {
        vendor: String,
        model: String,
        base_url: String,
        ok: bool,
        auth_ok: Option<bool>,
        vision_ok: Option<bool>,
        models: Vec<String>,
        capabilities: ProviderCapabilities,
        message: String,
    },
    VoiceTranscript {
        text: String,
        is_final: bool,
        is_stop: bool,
        auto_run: bool,
        local: bool,
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interpreted: Option<serde_json::Value>,
        #[serde(default)]
        transliterated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    VoicesList {
        voices: Vec<crate::tts::VoiceInfo>,
        error: Option<String>,
    },
    SpeechStateChanged {
        state: String,
        voice: Option<String>,
        warning: Option<String>,
        error: Option<String>,
    },
    SpeechAmplitude {
        rms: f32,
    },
    VoiceOutAudio {
        pcm_b64: String,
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
        preview_data_url: Option<String>,
        settle_ms: u64,
    },
    NotesAndMemoryUpdated {
        app_notes_enabled: bool,
        apps: serde_json::Map<String, serde_json::Value>,
        memory: String,
        message: Option<String>,
        error: Option<String>,
    },
    TaskFinished {
        landed: bool,
        outcome: String,
        summary: String,
        history: Vec<TaskHistoryItem>,
    },
    LiveStatusChanged {
        phase: String,
        provider: String,
        active: bool,
        muted: bool,
        observing: bool,
        speak: bool,
        fps: Option<f64>,
        audio_rate: Option<u32>,
        reconnect_attempt: u32,
        error: Option<String>,
    },
    LiveTranscriptUpdated {
        role: String,
        text: String,
        is_final: bool,
    },
    LiveOcrUpdated {
        language: String,
        word_count: usize,
        text_preview: String,
        cached: bool,
        warning: Option<String>,
    },
    LiveAudioClear,
    ScreenshotSaved {
        ok: bool,
        path: Option<String>,
        message: String,
    },
    LocalOcrResult {
        ok: bool,
        language: String,
        warning: Option<String>,
        word_count: usize,
        text_preview: String,
        matches: Vec<crate::ocr::OcrMatch>,
        available_languages: Vec<crate::ocr::OcrLanguageInfo>,
        error: Option<String>,
    },
    OcrLanguagesList {
        languages: Vec<crate::ocr::OcrLanguageInfo>,
        error: Option<String>,
    },
    WindowActionResult {
        ok: bool,
        app: String,
        op: String,
        message: String,
    },
    WorkflowsUpdated {
        workflows: Vec<crate::workflows::Workflow>,
        message: Option<String>,
        error: Option<String>,
    },
    RoutingPreferences {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        preferences: crate::routing::RoutingPreferences,
        error: Option<String>,
    },
    RoutingDiscoveredApps {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        cache: crate::routing::AppDiscoveryCache,
        error: Option<String>,
    },
    RoutingTestLaunchResult {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        result: crate::routing::TestLaunchResult,
    },
    RoutingResolved {
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        result: crate::routing::RoutingResult,
    },
    WakeTriggered {
        #[serde(skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        stayed_hidden: bool,
        #[serde(default)]
        native_capture: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<crate::routing::RoutingResult>,
    },
    WakeAudioStateChanged {
        state: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        muted: bool,
        native_active: bool,
    },
    MicAmplitude {
        rms: f32,
    },
    StartupDashboard {
        sequence: win::startup::StartupSequence,
        services: Vec<win::startup::ServiceStatus>,
        wifi: win::wifi::WifiStatus,
        wifi_config: win::wifi::WifiPortalConfig,
        wifi_has_secret: bool,
        wifi_network_secrets: Vec<String>,
        wifi_profiles: Vec<String>,
        agenda: win::agenda::AgendaSnapshot,
        agenda_config: win::agenda::AgendaConfig,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    StartupStep {
        id: String,
        ok: bool,
        message: String,
    },
    WifiStatusUpdated {
        status: win::wifi::WifiStatus,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    AgendaUpdated {
        snapshot: win::agenda::AgendaSnapshot,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    QuickModeSwitched {
        mode: String,
        label: String,
    },
    ObservationState {
        observing: bool,
        reason: String,
    },
    ErrorToast {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSteer {
    pub text: String,
    pub mode: String,
    pub target_app: Option<String>,
    pub drive_consented: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerAction {
    Stop,
    Redirect(String),
}

/// Classify a mid-task steering instruction (voice or typed) into a pure stop
/// vs. a redirected command with leading stop/wait/no filler stripped.
pub fn parse_steer_command(raw: &str) -> Option<SteerAction> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed
        .to_ascii_lowercase()
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if matches!(
        norm.as_str(),
        "stop" | "cancel" | "abort" | "never mind" | "nevermind" | "ruko" | "band karo" | "bas" | "stop it"
    ) {
        return Some(SteerAction::Stop);
    }
    let mut rest = trimmed;
    let low = rest.to_ascii_lowercase();
    for prefix in [
        "stop, ",
        "stop ",
        "wait, ",
        "wait ",
        "no, ",
        "actually, ",
        "actually ",
        "instead, ",
        "instead ",
        "hold on, ",
        "ruko, ",
        "ruko ",
    ] {
        if low.starts_with(prefix) {
            let candidate = rest[prefix.len()..].trim();
            if !candidate.is_empty() {
                rest = candidate;
                break;
            }
        }
    }
    Some(SteerAction::Redirect(rest.to_string()))
}

pub struct SharedControls {
    pub stop_requested: AtomicBool,
    pub memory_clear_pending: AtomicBool,
    pending_disclosure: Mutex<Option<mpsc::Sender<bool>>>,
    pending_confirm: Mutex<Option<(String, mpsc::Sender<bool>)>>,
    pending_steer: Mutex<Option<PendingSteer>>,
    continuation_q: Mutex<super::intent::ContinuationQueue>,
    hotkeys: Mutex<HotkeysState>,
    tts: Mutex<Option<Arc<crate::tts::TtsController>>>,
    overlay: Mutex<Option<win::overlay::OverlayHandle>>,
    pub live_stop_requested: AtomicBool,
    pub live_mic_muted: AtomicBool,
    pub live_observe_screen: AtomicBool,
    pub live_interrupt_requested: AtomicBool,
    pub wake_probe_in_flight: AtomicBool,
    pub intent_fence: super::intent::IntentFence,
    pub speech_guard: Mutex<win::speech_guard::SpeechFeedbackGuard>,
    wake_ctl: Mutex<Option<win::mic_capture::WakeController>>,
    live_audio_q: Mutex<std::collections::VecDeque<Vec<u8>>>,
    live_text_q: Mutex<std::collections::VecDeque<String>>,
}

impl Default for SharedControls {
    fn default() -> Self {
        Self {
            stop_requested: AtomicBool::new(false),
            memory_clear_pending: AtomicBool::new(false),
            pending_disclosure: Mutex::new(None),
            pending_confirm: Mutex::new(None),
            pending_steer: Mutex::new(None),
            continuation_q: Mutex::new(super::intent::ContinuationQueue::new()),
            hotkeys: Mutex::new(HotkeysState::default()),
            tts: Mutex::new(None),
            overlay: Mutex::new(None),
            live_stop_requested: AtomicBool::new(false),
            live_mic_muted: AtomicBool::new(false),
            live_observe_screen: AtomicBool::new(false),
            live_interrupt_requested: AtomicBool::new(false),
            wake_probe_in_flight: AtomicBool::new(false),
            intent_fence: super::intent::IntentFence::new(),
            speech_guard: Mutex::new(win::speech_guard::SpeechFeedbackGuard::new()),
            wake_ctl: Mutex::new(None),
            live_audio_q: Mutex::new(std::collections::VecDeque::new()),
            live_text_q: Mutex::new(std::collections::VecDeque::new()),
        }
    }
}

impl SharedControls {
    pub fn set_pending_steer(&self, steer: PendingSteer) {
        *self.pending_steer.lock().unwrap_or_else(|e| e.into_inner()) = Some(steer);
    }

    pub fn take_pending_steer(&self) -> Option<PendingSteer> {
        self.pending_steer.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    pub fn clear_pending_steer(&self) {
        *self.pending_steer.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn push_continuation(
        &self,
        item: super::intent::QueuedContinuation,
        now: Instant,
    ) -> super::intent::PushContinuation {
        let active_gen = self.intent_fence.current();
        self.continuation_q
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(item, now, active_gen)
    }

    pub fn pop_continuation(&self, now: Instant) -> Option<super::intent::QueuedContinuation> {
        let active_gen = self.intent_fence.current();
        self.continuation_q
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_fresh(now, active_gen)
    }

    pub fn clear_continuations(&self) {
        self.continuation_q.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    pub fn push_live_audio(&self, pcm: Vec<u8>) {
        if self.live_mic_muted.load(Ordering::SeqCst) || pcm.is_empty() {
            return;
        }
        let mut q = self.live_audio_q.lock().unwrap_or_else(|e| e.into_inner());
        while q.len() >= 64 {
            q.pop_front();
        }
        q.push_back(pcm);
    }

    pub fn drain_live_audio(&self) -> Vec<Vec<u8>> {
        self.live_audio_q
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn push_live_text(&self, text: String) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let mut q = self.live_text_q.lock().unwrap_or_else(|e| e.into_inner());
        while q.len() >= 16 {
            q.pop_front();
        }
        q.push_back(trimmed);
    }

    pub fn drain_live_text(&self) -> Vec<String> {
        self.live_text_q
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn clear_live_queues(&self) {
        self.live_audio_q.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.live_text_q.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn set_overlay(&self, ov: win::overlay::OverlayHandle) {
        *self.overlay.lock().unwrap_or_else(|e| e.into_inner()) = Some(ov);
    }

    pub fn overlay(&self) -> Option<win::overlay::OverlayHandle> {
        self.overlay.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn clear_overlay(&self) {
        if let Some(ov) = self.overlay() {
            ov.clear_all();
        }
    }

    pub fn refresh_overlay_monitors(&self) {
        if let Some(ov) = self.overlay() {
            ov.refresh_monitors();
        }
    }

    pub fn shutdown_overlay(&self) {
        if let Some(ov) = self.overlay() {
            ov.shutdown();
        }
    }

    pub fn set_tts(&self, tts: Arc<crate::tts::TtsController>) {
        *self.tts.lock().unwrap_or_else(|e| e.into_inner()) = Some(tts);
    }

    pub fn stop_speech(&self) {
        self.speech_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_cancelled(std::time::Instant::now());
        if let Some(tts) = self.tts.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            tts.stop();
        }
    }

    pub fn speak_text(&self, text: &str, cfg: &AppConfig) {
        self.speech_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_started(text);
        if let Some(ctl) = self.wake_controller() {
            ctl.set_tts_speaking(true);
        }
        if let Some(tts) = self.tts.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            let rate = f64::from(config::clamp_tts_rate_pct(cfg.tts_rate_pct)) / 100.0;
            let vol = config::clamp_tts_volume(cfg.tts_volume);
            tts.speak(text, &cfg.tts_voice, &cfg.stt_language, rate, vol);
        }
    }

    pub fn set_wake_controller(&self, ctl: win::mic_capture::WakeController) {
        *self.wake_ctl.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctl);
    }

    pub fn wake_controller(&self) -> Option<win::mic_capture::WakeController> {
        self.wake_ctl.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_wake_muted(&self, muted: bool) {
        if let Some(ctl) = self.wake_controller() {
            ctl.set_muted(muted);
        }
    }

    pub fn is_wake_muted(&self) -> bool {
        self.wake_controller().is_some_and(|c| c.is_muted())
    }

    pub fn stop_wake_controller(&self) {
        if let Some(ctl) = self.wake_ctl.lock().unwrap_or_else(|e| e.into_inner()).take() {
            ctl.stop();
        }
    }

    pub fn set_hotkeys_state(&self, state: HotkeysState) {
        *self.hotkeys.lock().unwrap_or_else(|e| e.into_inner()) = state;
    }

    pub fn get_hotkeys_state(&self) -> HotkeysState {
        self.hotkeys.lock().unwrap_or_else(|e| e.into_inner()).clone()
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

enum WorkerMsg {
    Ui(UiCommand),
    WakeCommand {
        command: String,
        stay_hidden: bool,
        mode: String,
        target_app: Option<String>,
        drive_consented: bool,
    },
}

enum LocalRouteOutcome {
    Handled {
        result: crate::routing::RoutingResult,
        message: String,
    },
    NeedsDisambiguation {
        result: crate::routing::RoutingResult,
    },
    PassToAgent {
        result: crate::routing::RoutingResult,
        hint: Option<crate::routing::RoutingHint>,
    },
}

#[derive(Clone)]
pub struct WorkerHandle {
    cmd_tx: mpsc::Sender<WorkerMsg>,
    pub shared: Arc<SharedControls>,
    pub running: Arc<AtomicBool>,
}

impl WorkerHandle {
    /// Route stop and prompt responses out-of-band so they never block behind an active `run_task`.
    pub fn dispatch(&self, cmd: UiCommand) {
        match cmd {
            UiCommand::StopTask => {
                self.shared.intent_fence.bump();
                self.shared.clear_pending_steer();
                self.shared.clear_continuations();
                self.shared.stop_speech();
                self.shared.clear_overlay();
                self.shared.live_stop_requested.store(true, Ordering::SeqCst);
                self.shared.live_observe_screen.store(false, Ordering::SeqCst);
                self.shared.clear_live_queues();
                self.shared.stop_requested.store(true, Ordering::SeqCst);
                self.shared.cancel_prompts();
            }
            UiCommand::SteerTask {
                text,
                mode,
                target_app,
                drive_consented,
            } => {
                self.shared.intent_fence.bump();
                self.shared.clear_continuations();
                if self.running.load(Ordering::SeqCst) {
                    self.shared.stop_speech();
                    self.shared.clear_overlay();
                    self.shared.stop_requested.store(true, Ordering::SeqCst);
                    self.shared.cancel_prompts();
                    match parse_steer_command(&text) {
                        Some(SteerAction::Redirect(next_text)) => {
                            self.shared.set_pending_steer(PendingSteer {
                                text: next_text,
                                mode,
                                target_app,
                                drive_consented,
                            });
                        }
                        Some(SteerAction::Stop) | None => {
                            self.shared.clear_pending_steer();
                        }
                    }
                } else {
                    let _ = self.cmd_tx.send(WorkerMsg::Ui(UiCommand::StartTask {
                        text,
                        mode,
                        target_app,
                        drive_consented,
                    }));
                }
            }
            UiCommand::StopLive => {
                self.shared.intent_fence.bump();
                self.shared.clear_continuations();
                self.shared.stop_speech();
                self.shared.live_stop_requested.store(true, Ordering::SeqCst);
                self.shared.live_observe_screen.store(false, Ordering::SeqCst);
                self.shared.clear_live_queues();
                self.shared.cancel_prompts();
            }
            UiCommand::LiveAudioChunk { pcm_b64 } => {
                if let Ok(bytes) = b64_decode(&pcm_b64) {
                    self.shared.push_live_audio(bytes);
                }
            }
            UiCommand::LiveSendText { text } => {
                self.shared.push_live_text(text);
            }
            UiCommand::LiveSetMuted { muted } => {
                self.shared.live_mic_muted.store(muted, Ordering::SeqCst);
                if muted {
                    self.shared
                        .live_audio_q
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clear();
                }
            }
            UiCommand::LiveSetObserveScreen { enabled } => {
                self.shared.live_observe_screen.store(enabled, Ordering::SeqCst);
            }
            UiCommand::LiveInterrupt => {
                self.shared.intent_fence.bump();
                self.shared.stop_speech();
                self.shared.live_interrupt_requested.store(true, Ordering::SeqCst);
            }
            UiCommand::StopSpeech => {
                self.shared.intent_fence.bump();
                self.shared.stop_speech();
            }
            UiCommand::SetWakeMuted { muted } => {
                self.shared.set_wake_muted(muted);
            }
            UiCommand::SetWakeSessionPaused { paused } => {
                if let Some(ctl) = self.shared.wake_controller() {
                    ctl.set_paused_by_session(paused);
                }
            }
            UiCommand::ClearOverlay => {
                self.shared.clear_overlay();
            }
            UiCommand::SetOverlayEnabled { enabled } => {
                if let Some(ov) = self.shared.overlay() {
                    ov.set_enabled(enabled);
                }
            }
            UiCommand::TestVoice {
                voice_id,
                rate_pct,
                volume,
                language,
            } => {
                let mut cfg = load_app_config();
                if !voice_id.trim().is_empty() {
                    cfg.tts_voice = voice_id;
                }
                if let Some(r) = rate_pct {
                    cfg.tts_rate_pct = config::clamp_tts_rate_pct(r);
                }
                if let Some(v) = volume {
                    cfg.tts_volume = config::clamp_tts_volume(v);
                }
                if let Some(l) = language {
                    cfg.stt_language = config::normalize_stt_language(&l);
                }
                let sample = match cfg.stt_language.as_str() {
                    "hi" | "hi-Latn" => "Namaste! Wingsuit voice output ready hai.",
                    _ => "Wingsuit native Windows voice output is ready.",
                };
                self.shared.speak_text(sample, &cfg);
            }
            UiCommand::RespondDisclosure { accepted } => {
                self.shared.resolve_disclosure(accepted);
            }
            UiCommand::RespondConfirm { confirm_id, approved } => {
                self.shared.resolve_confirm(&confirm_id, approved);
            }
            UiCommand::ResetSessionMemory => {
                self.shared.memory_clear_pending.store(true, Ordering::SeqCst);
                let _ = self.cmd_tx.send(WorkerMsg::Ui(UiCommand::ResetSessionMemory));
            }
            other => {
                let _ = self.cmd_tx.send(WorkerMsg::Ui(other));
            }
        }
    }
}

/// Route background wake-word standby strictly to a local STT backend so
/// enabling wake word with a cloud STT NEVER silently burns cloud API quota.
pub(crate) fn resolve_standby_stt_spec(configured_stt: &str) -> (String, Option<String>) {
    let trimmed = configured_stt.trim();
    if trimmed == "off" || trimmed.is_empty() {
        return ("off".into(), None);
    }
    if trimmed.starts_with("windows-native") || trimmed.starts_with("whisper-local") {
        return (trimmed.to_string(), None);
    }
    (
        "windows-native:sapi".to_string(),
        Some(format!(
            "Cloud STT ({trimmed}) is not used for background wake standby to protect your quota; using local offline SAPI instead."
        )),
    )
}

fn ensure_wake_engine_ready<F>(cfg: &AppConfig, ctl: &win::mic_capture::WakeController, notify: &Arc<F>)
where
    F: Fn(UiEvent) + Send + Sync + 'static,
{
    let enabled = cfg.wake_word_enabled && cfg.stt != "off";
    if !enabled {
        ctl.set_engine_unavailable(None);
        ctl.set_enabled(false);
        return;
    }
    let (standby_stt, warning) = resolve_standby_stt_spec(&cfg.stt);
    if let Some(warn) = warning {
        eprintln!("[wake] {warn}");
        notify(UiEvent::LogLine {
            line: format!("[wake] {warn}"),
        });
        notify(UiEvent::ErrorToast { message: warn });
    }
    if standby_stt.starts_with("whisper-local") {
        let base_url = if cfg.whisper_local_base_url.trim().is_empty() {
            config::DEFAULT_WHISPER_LOCAL_BASE_URL.to_string()
        } else {
            cfg.whisper_local_base_url.clone()
        };
        let ctl_bg = ctl.clone();
        let notify_bg = Arc::clone(notify);
        ctl.set_enabled(false);
        notify(UiEvent::WakeAudioStateChanged {
            state: win::mic_capture::WakeAudioState::Starting.as_str().into(),
            message: Some("Starting local whisper-local engine...".into()),
            muted: ctl.is_muted(),
            native_active: true,
        });
        std::thread::Builder::new()
            .name("wingsuit-whisper-init".into())
            .spawn(
                move || match win::whisper_supervisor::ensure_ready(&base_url, Duration::from_secs(30)) {
                    Ok(()) => {
                        ctl_bg.set_engine_unavailable(None);
                        ctl_bg.set_enabled(true);
                    }
                    Err(err) => {
                        eprintln!("[wake] whisper-local unavailable: {err}");
                        ctl_bg.set_engine_unavailable(Some(err.clone()));
                        ctl_bg.set_enabled(true);
                        notify_bg(UiEvent::WakeAudioStateChanged {
                            state: win::mic_capture::WakeAudioState::EngineUnavailable.as_str().into(),
                            message: Some(err.clone()),
                            muted: ctl_bg.is_muted(),
                            native_active: true,
                        });
                        notify_bg(UiEvent::ErrorToast { message: err });
                    }
                },
            )
            .ok();
    } else {
        ctl.set_engine_unavailable(None);
        ctl.set_enabled(true);
    }
}

fn process_native_wake_utterance<F>(
    utt: win::mic_capture::CapturedUtterance,
    shared: &Arc<SharedControls>,
    running: &Arc<AtomicBool>,
    cmd_tx: &mpsc::Sender<WorkerMsg>,
    notify: &Arc<F>,
) where
    F: Fn(UiEvent) + Send + Sync + 'static,
{
    let cfg = load_app_config();
    if !cfg.wake_word_enabled || cfg.stt == "off" {
        return;
    }
    if shared
        .wake_probe_in_flight
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    if let Some(ctl) = shared.wake_controller() {
        ctl.set_processing(true);
    }
    let captured_gen = shared.intent_fence.current();
    let (standby_stt, _) = resolve_standby_stt_spec(&cfg.stt);
    let mut probe_cfg = cfg.clone();
    // Always keep idle standby local; post-bare-wake/barge-in honors configured local engine.
    probe_cfg.stt = if utt.after_wake_or_barge {
        if cfg.stt.starts_with("windows-native") || cfg.stt.starts_with("whisper-local") {
            cfg.stt.clone()
        } else {
            standby_stt
        }
    } else {
        standby_stt
    };
    let phrase_owned = cfg.wake_phrase.clone();
    let mode = if cfg.drive_allowed { "drive" } else { "dry-run" }.to_string();
    let stay_hidden = cfg.wake_stay_hidden;
    let shared_p = Arc::clone(shared);
    let running_p = Arc::clone(running);
    let cmd_tx_p = cmd_tx.clone();
    let notify_p = Arc::clone(notify);
    let pcm_b64 = b64_encode(&utt.pcm_bytes);

    std::thread::spawn(move || {
        let out = transcribe_audio_pcm_with(
            &pcm_b64,
            SttOptions {
                is_final: true,
                auto_run: false,
                sample_rate: utt.sample_rate,
                allow_dictation: utt.after_wake_or_barge,
                consent_path: consent::default_path().as_deref(),
            },
            &probe_cfg,
            &shared_p,
            &notify_p,
        );
        shared_p.wake_probe_in_flight.store(false, Ordering::SeqCst);
        if let Some(ctl) = shared_p.wake_controller() {
            ctl.set_processing(false);
        }
        if let Some(err) = out.error {
            eprintln!("[wake] native_probe_error backend={} err={err}", probe_cfg.stt);
            notify_p(UiEvent::LogLine {
                line: format!("[wake] STT error ({}): {err}", probe_cfg.stt),
            });
            notify_p(UiEvent::WakeAudioStateChanged {
                state: win::mic_capture::WakeAudioState::EngineUnavailable.as_str().into(),
                message: Some(err.clone()),
                muted: shared_p.is_wake_muted(),
                native_active: true,
            });
            return;
        }
        if !shared_p.intent_fence.is_fresh(captured_gen) {
            return;
        }
        if out.text.trim().is_empty() {
            return;
        }
        let echo = shared_p
            .speech_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evaluate(&out.text, Instant::now());
        if matches!(echo, win::speech_guard::EchoDecision::SuppressSelfEcho { .. }) {
            eprintln!("[wake] suppressed_self_echo");
            return;
        }
        let is_running = running_p.load(Ordering::SeqCst);
        let kind = super::intent::classify_voice_intent(&out.text, is_running);
        if kind == super::intent::VoiceIntentKind::Cancel {
            shared_p.intent_fence.bump();
            shared_p.clear_pending_steer();
            shared_p.clear_continuations();
            shared_p.stop_speech();
            shared_p.stop_requested.store(true, Ordering::SeqCst);
            shared_p.cancel_prompts();
            return;
        }
        if is_running {
            match kind {
                super::intent::VoiceIntentKind::Correction => {
                    shared_p.intent_fence.bump();
                    shared_p.clear_continuations();
                    shared_p.stop_speech();
                    shared_p.stop_requested.store(true, Ordering::SeqCst);
                    shared_p.cancel_prompts();
                    let redirect = match crate::routing::strip_wake_phrase(&out.text, &phrase_owned) {
                        crate::routing::WakeParse::Command(c) => c,
                        _ => out.text.clone(),
                    };
                    shared_p.set_pending_steer(PendingSteer {
                        text: redirect,
                        mode,
                        target_app: None,
                        drive_consented: false,
                    });
                }
                super::intent::VoiceIntentKind::Continuation => {
                    let followup = match crate::routing::strip_wake_phrase(&out.text, &phrase_owned) {
                        crate::routing::WakeParse::Command(c) => c,
                        _ => out.text.clone(),
                    };
                    let _ = shared_p.push_continuation(
                        super::intent::QueuedContinuation {
                            text: followup,
                            mode,
                            target_app: None,
                            drive_consented: false,
                            intent_gen: captured_gen,
                            enqueued_at: Instant::now(),
                        },
                        Instant::now(),
                    );
                }
                _ => {}
            }
            return;
        }
        if kind == super::intent::VoiceIntentKind::Correction {
            shared_p.intent_fence.bump();
            shared_p.clear_continuations();
            shared_p.stop_speech();
            shared_p.stop_requested.store(true, Ordering::SeqCst);
        }
        match crate::routing::strip_wake_phrase(&out.text, &phrase_owned) {
            crate::routing::WakeParse::NotWake => {
                if utt.after_wake_or_barge && super::intent::is_routable_post_barge_in_text(&out.text) {
                    shared_p.intent_fence.bump();
                    shared_p.stop_speech();
                    let _ = cmd_tx_p.send(WorkerMsg::WakeCommand {
                        command: out.text.trim().to_string(),
                        stay_hidden: true,
                        mode,
                        target_app: None,
                        drive_consented: false,
                    });
                }
            }
            crate::routing::WakeParse::WakeOnly => {
                shared_p.stop_speech();
                if let Some(ctl) = shared_p.wake_controller() {
                    ctl.enter_active_capture();
                }
                notify_p(UiEvent::WakeTriggered {
                    command: None,
                    stayed_hidden: true,
                    native_capture: true,
                    result: None,
                });
            }
            crate::routing::WakeParse::Command(cmd_text) => {
                shared_p.intent_fence.bump();
                shared_p.stop_speech();
                let _ = cmd_tx_p.send(WorkerMsg::WakeCommand {
                    command: cmd_text,
                    stay_hidden,
                    mode,
                    target_app: None,
                    drive_consented: false,
                });
            }
        }
    });
}

fn emit_bootstrap_snapshot<F>(
    cfg: &AppConfig,
    shared: &Arc<SharedControls>,
    brain_status: &str,
    brain_note: Option<String>,
    notify: &Arc<F>,
) where
    F: Fn(UiEvent) + Send + Sync + 'static,
{
    let native_wake_active = shared.wake_controller().is_some();
    let wake_audio_state = shared
        .wake_controller()
        .map(|c| c.state().as_str().to_string())
        .unwrap_or_else(|| "disabled".into());
    notify(UiEvent::Bootstrap {
        config: Box::new(cfg.clone()),
        keys: creds::statuses(),
        apps: shareable_apps(),
        history: load_history(),
        brain_status: brain_status.to_string(),
        brain_note,
        drive_warning: "Drive mode moves your mouse and types keys. Move pointer or press any key to pause, or Esc twice to stop immediately.".into(),
        hotkeys: shared.get_hotkeys_state(),
        native_wake_active,
        wake_audio_state,
        wake_muted: shared.is_wake_muted(),
    });
}

pub fn spawn(notify: impl Fn(UiEvent) + Send + Sync + 'static) -> WorkerHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerMsg>();
    let shared = Arc::new(SharedControls::default());
    let running = Arc::new(AtomicBool::new(false));
    let shared_w = Arc::clone(&shared);
    let running_w = Arc::clone(&running);
    let cmd_tx_wake = cmd_tx.clone();
    let cmd_tx_native = cmd_tx.clone();
    let notify = Arc::new(notify);
    let notify_tts = Arc::clone(&notify);
    let notify_tts_lvl = Arc::clone(&notify);
    let shared_tts = Arc::clone(&shared);
    let tts_ctrl = Arc::new(win::tts::start_controller_with_level(
        Arc::new(move |ev| {
            let st_str = ev.state.as_str();
            let is_speaking = st_str == "speaking";
            if let Some(ctl) = shared_tts.wake_controller() {
                ctl.set_tts_speaking(is_speaking);
            }
            if st_str == "stopped" || st_str == "idle" || st_str == "error" {
                shared_tts
                    .speech_guard
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .mark_stopped(std::time::Instant::now());
            }
            notify_tts(UiEvent::SpeechStateChanged {
                state: st_str.to_string(),
                voice: ev.voice,
                warning: ev.warning,
                error: ev.error,
            });
        }),
        Some(Arc::new(move |rms| {
            notify_tts_lvl(UiEvent::SpeechAmplitude { rms });
        })),
    ));
    shared.set_tts(tts_ctrl);
    let init_cfg = load_app_config();
    let overlay_handle = win::overlay::OverlayHandle::start(init_cfg.overlay_enabled);
    shared.set_overlay(overlay_handle);

    // Spawn the single authoritative native WASAPI capture controller (stays closed when disabled/muted).
    let notify_wake_st = Arc::clone(&notify);
    let shared_wake_st = Arc::clone(&shared);
    let notify_wake_rms = Arc::clone(&notify);
    let shared_wake_bi = Arc::clone(&shared);
    let shared_wake_utt = Arc::clone(&shared);
    let running_wake_utt = Arc::clone(&running);
    let notify_wake_utt = Arc::clone(&notify);
    let wake_ctl = win::mic_capture::spawn_wake_controller(
        false,
        || Box::new(win::mic_capture::wasapi::WasapiAudioInput::new()),
        win::mic_capture::WakeCallbacks {
            on_state: Arc::new(move |st, msg| {
                notify_wake_st(UiEvent::WakeAudioStateChanged {
                    state: st.as_str().to_string(),
                    message: msg,
                    muted: shared_wake_st.is_wake_muted(),
                    native_active: true,
                });
            }),
            on_rms: Arc::new(move |rms| {
                notify_wake_rms(UiEvent::MicAmplitude { rms });
            }),
            on_barge_in: Arc::new(move || {
                shared_wake_bi.intent_fence.bump();
                shared_wake_bi.stop_speech();
            }),
            on_utterance: Arc::new(move |utt| {
                process_native_wake_utterance(
                    utt,
                    &shared_wake_utt,
                    &running_wake_utt,
                    &cmd_tx_native,
                    &notify_wake_utt,
                );
            }),
        },
    );
    shared.set_wake_controller(wake_ctl.clone());

    std::thread::spawn(move || {
        // Dedicated MTA COM apartment for UIA and WGC capture.
        let win_ok = win::init();
        let uia_ready = win_ok.is_ok();
        let mut brain_hold: Option<brain::Ensured> = None;

        if let Err(e) = &win_ok {
            notify(UiEvent::ErrorToast {
                message: format!("Windows backend initialization warning: {e}"),
            });
        }

        // Idempotent backend self-bootstrap: runs immediately at launch without waiting
        // for the secondary Workspace WebView to load or post UiCommand::Init.
        let cfg_boot = load_app_config();
        if let Some(p) = config::config_path()
            && let Ok(raw) = std::fs::read_to_string(&p)
            && (raw.contains("stt = \"on\"")
                || raw.contains("stt=\"on\"")
                || raw.contains("gemini:gemini-2.5-flash-lite"))
        {
            let _ = config::save_config_to(&p, &cfg_boot);
        }
        let (cached_brain_status, cached_brain_note) = match ensure_brain(&mut brain_hold, &notify) {
            Ok(n) => ("connected".to_string(), n),
            Err(e) => ("unreachable".to_string(), Some(e)),
        };
        let mut brain_status = cached_brain_status;
        let brain_note = cached_brain_note;
        let hotkeys = shared_w.get_hotkeys_state();
        write_windows_readiness(&cfg_boot, uia_ready, &brain_status, &hotkeys);
        emit_bootstrap_snapshot(&cfg_boot, &shared_w, &brain_status, brain_note.clone(), &notify);
        maybe_discover_loopback_models(&cfg_boot, &notify);

        // Start native wake standby (or whisper-local supervision) independently of Workspace UI.
        ensure_wake_engine_ready(&cfg_boot, &wake_ctl, &notify);

        let cfg_init = cfg_boot.clone();
        let notify_init = Arc::clone(&notify);
        std::thread::spawn(move || {
            if let Some(p) = crate::routing::preferences_path() {
                let _ = crate::routing::load_or_init_preferences(&p);
            }
            let _ = win::routing::discover_and_cache();
            if cfg_init.stt.starts_with("windows-native") || cfg_init.wake_word_enabled {
                win::sapi_stt::prewarm(cfg_init.wake_phrase.clone());
            }
            let seq = win::startup::load_sequence();
            if seq.auto_run_on_launch {
                win::startup::run_enabled_sequence(cfg_init.wake_phrase.clone(), move |id, ok, message| {
                    notify_init(UiEvent::StartupStep { id, ok, message });
                });
            }
        });

        while let Ok(msg) = cmd_rx.recv() {
            let cmd = match msg {
                WorkerMsg::Ui(cmd) => cmd,
                WorkerMsg::WakeCommand {
                    command,
                    stay_hidden,
                    mode,
                    target_app,
                    drive_consented,
                } => {
                    if running_w.load(Ordering::SeqCst) {
                        continue;
                    }
                    let cfg = load_app_config();
                    let effective_mode = if mode.trim().is_empty() {
                        "dry-run".to_string()
                    } else {
                        mode
                    };
                    match dispatch_local_router_detailed(
                        None,
                        &command,
                        &effective_mode,
                        target_app.as_deref(),
                        &notify,
                    ) {
                        LocalRouteOutcome::Handled { result, message } => {
                            if cfg.speech_output {
                                shared_w.speak_text(&message, &cfg);
                            }
                            let stayed_hidden = stay_hidden && result.outcome == "executed";
                            notify(UiEvent::WakeTriggered {
                                command: Some(command),
                                stayed_hidden,
                                native_capture: true,
                                result: Some(result),
                            });
                        }
                        LocalRouteOutcome::NeedsDisambiguation { result } => {
                            notify(UiEvent::WakeTriggered {
                                command: Some(command),
                                stayed_hidden: false,
                                native_capture: true,
                                result: Some(result),
                            });
                        }
                        LocalRouteOutcome::PassToAgent { result, hint } => {
                            notify(UiEvent::WakeTriggered {
                                command: Some(command.clone()),
                                stayed_hidden: false,
                                native_capture: true,
                                result: Some(result),
                            });
                            run_task_loop(
                                &command,
                                &effective_mode,
                                target_app.as_deref(),
                                drive_consented,
                                hint,
                                &mut brain_hold,
                                &shared_w,
                                &running_w,
                                &notify,
                            );
                        }
                    }
                    continue;
                }
            };
            match cmd {
                UiCommand::Init => {
                    // Idempotent: worker already self-bootstrapped on spawn(). Return the latest
                    // cached snapshot without re-running startup sequences or restarting services.
                    let cfg = load_app_config();
                    if brain_hold.is_some() {
                        brain_status = "connected".to_string();
                    }
                    emit_bootstrap_snapshot(&cfg, &shared_w, &brain_status, brain_note.clone(), &notify);
                }
                UiCommand::RefreshApps => {
                    notify(UiEvent::AppsList { apps: shareable_apps() });
                }
                UiCommand::ListVoices => match win::tts::list_installed_voices() {
                    Ok(voices) => notify(UiEvent::VoicesList { voices, error: None }),
                    Err(e) => notify(UiEvent::VoicesList {
                        voices: Vec::new(),
                        error: Some(e),
                    }),
                },
                UiCommand::StopSpeech
                | UiCommand::TestVoice { .. }
                | UiCommand::ClearOverlay
                | UiCommand::SetOverlayEnabled { .. }
                | UiCommand::StopLive
                | UiCommand::LiveAudioChunk { .. }
                | UiCommand::LiveSendText { .. }
                | UiCommand::LiveSetMuted { .. }
                | UiCommand::LiveSetObserveScreen { .. }
                | UiCommand::SteerTask { .. }
                | UiCommand::SetWakeMuted { .. }
                | UiCommand::SetWakeSessionPaused { .. }
                | UiCommand::LiveInterrupt => {}
                UiCommand::StartLive {
                    provider,
                    mode,
                    target_app,
                    drive_consented,
                    observe_screen,
                    speak,
                } => {
                    if running_w.load(Ordering::SeqCst) {
                        notify(UiEvent::LiveStatusChanged {
                            phase: "error".into(),
                            provider: provider.unwrap_or_default(),
                            active: false,
                            muted: false,
                            observing: false,
                            speak,
                            fps: None,
                            audio_rate: None,
                            reconnect_attempt: 0,
                            error: Some("Stop the active task before starting Live mode.".into()),
                        });
                        continue;
                    }
                    shared_w.stop_requested.store(false, Ordering::SeqCst);
                    shared_w.live_stop_requested.store(false, Ordering::SeqCst);
                    shared_w.live_interrupt_requested.store(false, Ordering::SeqCst);
                    shared_w.live_mic_muted.store(false, Ordering::SeqCst);
                    shared_w.live_observe_screen.store(observe_screen, Ordering::SeqCst);
                    shared_w.clear_live_queues();
                    if let Some(ctl) = shared_w.wake_controller() {
                        ctl.set_paused_by_session(true);
                    }
                    running_w.store(true, Ordering::SeqCst);
                    let app_cfg = load_app_config();
                    let live_spec = provider
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| app_cfg.live_provider.clone());
                    let res = run_live_session(
                        &live_spec,
                        &mode,
                        target_app.as_deref(),
                        drive_consented,
                        speak,
                        &mut brain_hold,
                        &shared_w,
                        &notify,
                    );
                    running_w.store(false, Ordering::SeqCst);
                    if let Some(ctl) = shared_w.wake_controller() {
                        ctl.set_paused_by_session(false);
                    }
                    shared_w.live_observe_screen.store(false, Ordering::SeqCst);
                    shared_w.clear_live_queues();
                    shared_w.cancel_prompts();
                    if let Err(err) = res {
                        let phase = if shared_w.live_stop_requested.load(Ordering::SeqCst) {
                            "stopped"
                        } else {
                            "error"
                        };
                        notify(UiEvent::LiveAudioClear);
                        notify(UiEvent::LiveStatusChanged {
                            phase: phase.into(),
                            provider: live_spec,
                            active: false,
                            muted: false,
                            observing: false,
                            speak,
                            fps: None,
                            audio_rate: None,
                            reconnect_attempt: 0,
                            error: if phase == "stopped" { None } else { Some(err) },
                        });
                    }
                }
                UiCommand::WhisperAction { action } => {
                    let cfg = load_app_config();
                    let base_url = if cfg.whisper_local_base_url.trim().is_empty() {
                        config::DEFAULT_WHISPER_LOCAL_BASE_URL.to_string()
                    } else {
                        cfg.whisper_local_base_url.clone()
                    };
                    let notify_wh = Arc::clone(&notify);
                    let ctl_wh = wake_ctl.clone();
                    let act = action.trim().to_ascii_lowercase();
                    std::thread::spawn(move || match act.as_str() {
                        "stop" => {
                            win::whisper_supervisor::shutdown();
                            notify_wh(UiEvent::WhisperStatusUpdated {
                                status: "stopped".into(),
                                message: "Managed whisper-local stopped.".into(),
                            });
                        }
                        "restart" => {
                            win::whisper_supervisor::shutdown();
                            notify_wh(UiEvent::WhisperStatusUpdated {
                                status: "starting".into(),
                                message: "Restarting whisper-local...".into(),
                            });
                            match win::whisper_supervisor::ensure_ready(&base_url, Duration::from_secs(30)) {
                                Ok(()) => {
                                    ctl_wh.set_engine_unavailable(None);
                                    notify_wh(UiEvent::WhisperStatusUpdated {
                                        status: "ready".into(),
                                        message: format!("Ready on {base_url}"),
                                    });
                                }
                                Err(e) => {
                                    notify_wh(UiEvent::WhisperStatusUpdated {
                                        status: "error".into(),
                                        message: e,
                                    });
                                }
                            }
                        }
                        "start" => {
                            notify_wh(UiEvent::WhisperStatusUpdated {
                                status: "starting".into(),
                                message: "Starting whisper-local...".into(),
                            });
                            match win::whisper_supervisor::ensure_ready(&base_url, Duration::from_secs(30)) {
                                Ok(()) => {
                                    ctl_wh.set_engine_unavailable(None);
                                    notify_wh(UiEvent::WhisperStatusUpdated {
                                        status: "ready".into(),
                                        message: format!("Ready on {base_url}"),
                                    });
                                }
                                Err(e) => {
                                    notify_wh(UiEvent::WhisperStatusUpdated {
                                        status: "error".into(),
                                        message: e,
                                    });
                                }
                            }
                        }
                        _ => {
                            let (status, message) = match win::whisper_supervisor::check_health(&base_url) {
                                win::whisper_supervisor::HealthStatus::Ready => {
                                    ("ready".into(), format!("Ready on {base_url}"))
                                }
                                win::whisper_supervisor::HealthStatus::WarmingUp => {
                                    ("starting".into(), "Warming up model...".into())
                                }
                                win::whisper_supervisor::HealthStatus::Failed(e) => ("error".into(), e),
                                win::whisper_supervisor::HealthStatus::Offline => {
                                    ("stopped".into(), "Not running on port 8178.".into())
                                }
                            };
                            notify_wh(UiEvent::WhisperStatusUpdated { status, message });
                        }
                    });
                }
                UiCommand::SaveSettings(settings) => {
                    let SaveSettingsPayload {
                        provider,
                        decider,
                        stt,
                        drive_allowed,
                        openai_compatible_base_url,
                        omniroute_base_url,
                        ollama_base_url,
                        lmstudio_base_url,
                        whisper_local_base_url,
                        hotkey: requested_hotkey,
                        voice_hotkey: requested_voice_hotkey,
                        voice_auto_run,
                        speech_output,
                        stt_language: requested_stt_language,
                        tts_voice: requested_tts_voice,
                        tts_rate_pct: requested_tts_rate_pct,
                        tts_volume: requested_tts_volume,
                        theme: requested_theme,
                        always_on_top: requested_on_top,
                        remember_window_size: requested_remember_size,
                        window_width: requested_win_w,
                        window_height: requested_win_h,
                        app_launch_enabled: requested_app_launch,
                        confirm_app_launch: requested_confirm_launch,
                        overlay_enabled: requested_overlay_enabled,
                        live_provider: requested_live_provider,
                        live_speak: requested_live_speak,
                        wake_word_enabled: requested_wake_enabled,
                        wake_phrase: requested_wake_phrase,
                        wake_stay_hidden: requested_wake_hidden,
                        companion_size: requested_comp_size,
                        companion_mascot: requested_comp_mascot,
                        companion_edge_snap: requested_comp_snap,
                    } = *settings;
                    let prev_cfg = load_app_config();
                    let compat_url = match config::validate_base_url(&openai_compatible_base_url) {
                        Ok(u) => u,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let omniroute_url = match config::validate_base_url(&omniroute_base_url) {
                        Ok(u) => u,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let ollama_url = match config::validate_base_url(&ollama_base_url) {
                        Ok(u) => u,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let lmstudio_url = match config::validate_base_url(&lmstudio_base_url) {
                        Ok(u) => u,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let whisper_url = match config::validate_base_url(&whisper_local_base_url) {
                        Ok(u) => u,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let next_hotkey = match normalize_or_default(
                        requested_hotkey.as_deref(),
                        &prev_cfg.hotkey,
                        hotkey::DEFAULT_HOTKEY,
                    ) {
                        Ok(h) => h,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let next_voice_hotkey = match normalize_or_default(
                        requested_voice_hotkey.as_deref(),
                        &prev_cfg.voice_hotkey,
                        hotkey::DEFAULT_VOICE_HOTKEY,
                    ) {
                        Ok(h) => h,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let cur_hk = shared_w.get_hotkeys_state();
                    let hotkeys_changed = next_hotkey != prev_cfg.hotkey
                        || next_voice_hotkey != prev_cfg.voice_hotkey
                        || cur_hk.launcher.state != "registered"
                        || cur_hk.voice.state != "registered";
                    let next_theme = requested_theme
                        .as_deref()
                        .map(config::normalize_theme)
                        .unwrap_or_else(|| prev_cfg.theme.clone());
                    let next_on_top = requested_on_top.unwrap_or(prev_cfg.always_on_top);
                    let next_remember = requested_remember_size.unwrap_or(prev_cfg.remember_window_size);
                    let (next_w, next_h) = config::clamp_window_dims(
                        requested_win_w.unwrap_or(prev_cfg.window_width),
                        requested_win_h.unwrap_or(prev_cfg.window_height),
                    );
                    let next_app_launch = requested_app_launch.unwrap_or(prev_cfg.app_launch_enabled);
                    let next_confirm_launch = requested_confirm_launch.unwrap_or(prev_cfg.confirm_app_launch);
                    let next_overlay_enabled = requested_overlay_enabled.unwrap_or(prev_cfg.overlay_enabled);
                    let next_live_provider = requested_live_provider
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| prev_cfg.live_provider.clone());
                    if !is_supported_live_provider(&next_live_provider) {
                        notify(UiEvent::ErrorToast {
                            message: format!(
                                "Unsupported Live provider '{next_live_provider}'. Choose gemini-live:gemini-live-1, gemini-live:gemini-4-live, or openai-realtime:gpt-realtime-2.1."
                            ),
                        });
                        continue;
                    }
                    let next_live_speak = requested_live_speak.unwrap_or(prev_cfg.live_speak);
                    let next_wake_enabled = requested_wake_enabled.unwrap_or(prev_cfg.wake_word_enabled);
                    let next_wake_phrase = requested_wake_phrase
                        .as_deref()
                        .map(config::normalize_wake_phrase)
                        .unwrap_or_else(|| prev_cfg.wake_phrase.clone());
                    let next_wake_hidden = requested_wake_hidden.unwrap_or(prev_cfg.wake_stay_hidden);
                    if let Some(ov) = shared_w.overlay() {
                        ov.set_enabled(next_overlay_enabled);
                    }
                    let prefs_changed = next_theme != prev_cfg.theme || next_on_top != prev_cfg.always_on_top;
                    let next_stt_language = requested_stt_language
                        .as_deref()
                        .map(config::normalize_stt_language)
                        .unwrap_or_else(|| prev_cfg.stt_language.clone());
                    let next_tts_voice = requested_tts_voice
                        .map(|s| s.trim().to_string())
                        .unwrap_or_else(|| prev_cfg.tts_voice.clone());
                    let next_tts_rate_pct =
                        config::clamp_tts_rate_pct(requested_tts_rate_pct.unwrap_or(prev_cfg.tts_rate_pct));
                    let next_tts_volume = config::clamp_tts_volume(requested_tts_volume.unwrap_or(prev_cfg.tts_volume));
                    if !speech_output {
                        shared_w.stop_speech();
                    }
                    let norm_stt = config::normalize_stt_spec(&stt, &provider);
                    let cfg = AppConfig {
                        provider: provider.trim().to_string(),
                        decider: decider.trim().to_string(),
                        stt: norm_stt,
                        stt_language: next_stt_language,
                        drive_allowed,
                        openai_compatible_base_url: compat_url,
                        omniroute_base_url: omniroute_url,
                        ollama_base_url: ollama_url,
                        lmstudio_base_url: lmstudio_url,
                        whisper_local_base_url: whisper_url,
                        hotkey: next_hotkey.clone(),
                        voice_hotkey: next_voice_hotkey.clone(),
                        voice_auto_run,
                        speech_output,
                        tts_voice: next_tts_voice,
                        tts_rate_pct: next_tts_rate_pct,
                        tts_volume: next_tts_volume,
                        theme: next_theme.clone(),
                        always_on_top: next_on_top,
                        remember_window_size: next_remember,
                        window_width: next_w,
                        window_height: next_h,
                        app_launch_enabled: next_app_launch,
                        confirm_app_launch: next_confirm_launch,
                        app_notes: prev_cfg.app_notes,
                        overlay_enabled: next_overlay_enabled,
                        live_provider: next_live_provider,
                        live_speak: next_live_speak,
                        wake_word_enabled: next_wake_enabled,
                        wake_phrase: next_wake_phrase,
                        wake_stay_hidden: next_wake_hidden,
                        companion_x: prev_cfg.companion_x,
                        companion_y: prev_cfg.companion_y,
                        companion_size: config::clamp_companion_size(
                            requested_comp_size.unwrap_or(prev_cfg.companion_size),
                        ),
                        companion_mascot: requested_comp_mascot
                            .as_deref()
                            .map(config::normalize_companion_mascot)
                            .unwrap_or_else(|| prev_cfg.companion_mascot.clone()),
                        companion_edge_snap: requested_comp_snap.unwrap_or(prev_cfg.companion_edge_snap),
                    };
                    if let Some(p) = config::config_path() {
                        if let Err(e) = config::save_config_to(&p, &cfg) {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    }
                    if prefs_changed {
                        notify(UiEvent::ApplyWindowPrefs {
                            theme: next_theme.clone(),
                            always_on_top: next_on_top,
                        });
                    }
                    notify(UiEvent::CompanionPrefsUpdated {
                        mascot: cfg.companion_mascot.clone(),
                        size: cfg.companion_size,
                        edge_snap: cfg.companion_edge_snap,
                        theme: next_theme,
                    });
                    if cfg.wake_phrase != prev_cfg.wake_phrase && cfg.stt.starts_with("windows-native") {
                        win::sapi_stt::invalidate_grammar();
                        win::sapi_stt::prewarm(cfg.wake_phrase.clone());
                    }
                    if cfg.wake_word_enabled != prev_cfg.wake_word_enabled
                        || cfg.stt != prev_cfg.stt
                        || cfg.whisper_local_base_url != prev_cfg.whisper_local_base_url
                    {
                        ensure_wake_engine_ready(&cfg, &wake_ctl, &notify);
                    }
                    if hotkeys_changed {
                        notify(UiEvent::ApplyHotkeys {
                            preferred_launch: next_hotkey,
                            preferred_voice: next_voice_hotkey,
                        });
                    }
                    let restart_needed = needs_brain_restart(&prev_cfg, &cfg) || brain_hold.is_none();
                    let msg = if restart_needed {
                        brain_hold = None;
                        match ensure_brain(&mut brain_hold, &notify) {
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
                        }
                    } else {
                        "Settings saved.".into()
                    };
                    let hotkeys_now = shared_w.get_hotkeys_state();
                    let b_status = if brain_hold.is_some() {
                        "connected"
                    } else {
                        "unreachable"
                    };
                    write_windows_readiness(&cfg, uia_ready, b_status, &hotkeys_now);
                    notify(UiEvent::SettingsSaved {
                        config: cfg.clone(),
                        keys: creds::statuses(),
                        message: msg,
                    });
                    maybe_discover_loopback_models(&cfg, &notify);
                }
                UiCommand::SetHotkeys {
                    hotkey: req_launch,
                    voice_hotkey: req_voice,
                } => {
                    let mut cfg = load_app_config();
                    let next_launch = match normalize_or_default(Some(&req_launch), &cfg.hotkey, hotkey::DEFAULT_HOTKEY)
                    {
                        Ok(h) => h,
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                            continue;
                        }
                    };
                    let next_voice =
                        match normalize_or_default(Some(&req_voice), &cfg.voice_hotkey, hotkey::DEFAULT_VOICE_HOTKEY) {
                            Ok(h) => h,
                            Err(e) => {
                                notify(UiEvent::ErrorToast { message: e });
                                continue;
                            }
                        };
                    cfg.hotkey = next_launch.clone();
                    cfg.voice_hotkey = next_voice.clone();
                    if let Some(p) = config::config_path()
                        && let Err(e) = config::save_config_to(&p, &cfg)
                    {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    notify(UiEvent::ApplyHotkeys {
                        preferred_launch: next_launch,
                        preferred_voice: next_voice,
                    });
                    notify(UiEvent::SettingsSaved {
                        config: cfg,
                        keys: creds::statuses(),
                        message: "Global shortcuts updated.".into(),
                    });
                }
                UiCommand::FetchCompatModels { vendor, base_url } => {
                    let cfg = load_app_config();
                    let target_vendor = vendor
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("openai-compatible")
                        .to_ascii_lowercase();
                    let effective = base_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.trim_end_matches('/').to_string())
                        .or_else(|| resolve_local_vendor_base_url(&target_vendor, &cfg))
                        .unwrap_or_else(|| resolve_compat_base_url(None));
                    let key_val = if target_vendor == "omniroute" {
                        creds::value_for("OMNIROUTE_API_KEY").or_else(|| creds::value_for("OPENAI_COMPATIBLE_API_KEY"))
                    } else {
                        vendor_key_account(&target_vendor).and_then(creds::value_for)
                    };
                    match fetch_compat_models(&effective, key_val.as_deref()) {
                        Ok(models) => notify(UiEvent::CompatModels {
                            vendor: target_vendor,
                            base_url: effective,
                            models,
                            error: None,
                        }),
                        Err(err) => notify(UiEvent::CompatModels {
                            vendor: target_vendor,
                            base_url: effective,
                            models: Vec::new(),
                            error: Some(err),
                        }),
                    }
                }
                UiCommand::SaveWindowSize { width, height } => {
                    let mut cfg = load_app_config();
                    if cfg.remember_window_size {
                        let (w, h) = config::clamp_window_dims(width, height);
                        if cfg.window_width != w || cfg.window_height != h {
                            cfg.window_width = w;
                            cfg.window_height = h;
                            if let Some(p) = config::config_path() {
                                let _ = config::save_config_to(&p, &cfg);
                            }
                        }
                    }
                }
                UiCommand::TestAppLaunch { target } => {
                    let cfg = load_app_config();
                    let ev = if !cfg.app_launch_enabled {
                        UiEvent::AppLaunchTested {
                            target,
                            ok: false,
                            kind: "disabled".into(),
                            resolved_to: String::new(),
                            message: "App launching is disabled in Settings > Safety & Privacy.".into(),
                        }
                    } else {
                        match win::launch::resolve_on_windows(&target) {
                            Ok(res) => {
                                let kind = res.protocol_kind().to_string();
                                let resolved_to = match &res {
                                    crate::launcher::ResolvedOpen::Executable { path, .. }
                                    | crate::launcher::ResolvedOpen::Shortcut { path, .. }
                                    | crate::launcher::ResolvedOpen::Folder { path } => {
                                        path.to_string_lossy().into_owned()
                                    }
                                    crate::launcher::ResolvedOpen::Url { url, .. } => url.clone(),
                                };
                                let label = res.display_name().unwrap_or_else(|| resolved_to.clone());
                                UiEvent::AppLaunchTested {
                                    target,
                                    ok: true,
                                    kind,
                                    resolved_to: resolved_to.clone(),
                                    message: format!("Ready to launch {label} ({resolved_to})."),
                                }
                            }
                            Err(e) => UiEvent::AppLaunchTested {
                                target,
                                ok: false,
                                kind: "denied".into(),
                                resolved_to: String::new(),
                                message: e,
                            },
                        }
                    };
                    notify(ev);
                }
                UiCommand::TestProvider {
                    vendor,
                    model,
                    base_url,
                    check_vision,
                } => {
                    let res = test_provider_connection(&vendor, &model, base_url.as_deref(), check_vision);
                    notify(res);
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
                    let saved_cfg = load_app_config();
                    write_windows_readiness(
                        &saved_cfg,
                        uia_ready,
                        if brain_hold.is_some() {
                            "connected"
                        } else {
                            "unreachable"
                        },
                        &shared_w.get_hotkeys_state(),
                    );
                    notify(UiEvent::SettingsSaved {
                        config: saved_cfg.clone(),
                        keys: creds::statuses(),
                        message: note,
                    });
                    if matches!(account.as_str(), "OPENAI_COMPATIBLE_API_KEY" | "OLLAMA_API_KEY") {
                        maybe_discover_loopback_models(&saved_cfg, &notify);
                    }
                }
                UiCommand::DeleteKey { account } => {
                    if let Err(e) = creds::delete(&account) {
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
                            format!("{account} removed from Windows Credential Manager.")
                        }
                        Err(e) => {
                            notify(UiEvent::BrainState {
                                status: "unreachable".into(),
                                note: Some(e.clone()),
                            });
                            format!("{account} removed, brain restart failed: {e}")
                        }
                    };
                    let saved_cfg = load_app_config();
                    write_windows_readiness(
                        &saved_cfg,
                        uia_ready,
                        if brain_hold.is_some() {
                            "connected"
                        } else {
                            "unreachable"
                        },
                        &shared_w.get_hotkeys_state(),
                    );
                    notify(UiEvent::SettingsSaved {
                        config: saved_cfg.clone(),
                        keys: creds::statuses(),
                        message: note,
                    });
                    if matches!(account.as_str(), "OPENAI_COMPATIBLE_API_KEY" | "OLLAMA_API_KEY") {
                        maybe_discover_loopback_models(&saved_cfg, &notify);
                    }
                }
                UiCommand::LoadNotesAndMemory => {
                    notify(load_notes_and_memory_event(None));
                }
                UiCommand::AddAppNote { app, text } => {
                    let ev = run_notes_cli(&["add", "--", app.trim(), text.trim()], "Note saved locally.");
                    notify(ev);
                }
                UiCommand::RemoveAppNoteLine { app, text } => {
                    let ev = run_notes_cli(&["remove-line", "--", app.trim(), text.trim()], "Note removed.");
                    notify(ev);
                }
                UiCommand::RemoveAppNotes { app } => {
                    let ev = run_notes_cli(&["remove", "--", app.trim()], "App notes removed.");
                    notify(ev);
                }
                UiCommand::ClearAllAppNotes => {
                    let ev = run_notes_cli(&["clear"], "All per-app notes cleared.");
                    notify(ev);
                }
                UiCommand::SetAppNotesEnabled { enabled } => {
                    let mut cfg = load_app_config();
                    cfg.app_notes = enabled;
                    let err = config::config_path()
                        .ok_or_else(|| "Cannot determine config path.".to_string())
                        .and_then(|p| config::save_config_to(&p, &cfg))
                        .err();
                    write_windows_readiness(
                        &cfg,
                        uia_ready,
                        if brain_hold.is_some() {
                            "connected"
                        } else {
                            "unreachable"
                        },
                        &shared_w.get_hotkeys_state(),
                    );
                    notify(load_notes_and_memory_event(if err.is_some() {
                        None
                    } else {
                        Some(if enabled {
                            "Per-app notes enabled for future tasks."
                        } else {
                            "Per-app notes disabled; existing notes stay saved locally."
                        })
                    }));
                    if let Some(e) = err {
                        notify(UiEvent::ErrorToast { message: e });
                    }
                }
                UiCommand::SaveSessionMemory { text } => {
                    let res = config::session_memory_path()
                        .ok_or_else(|| "Cannot determine data folder.".to_string())
                        .and_then(|p| config::save_session_memory_to(&p, &text));
                    match res {
                        Ok(saved) => {
                            let cfg = load_app_config();
                            let apps = query_notes_apps().unwrap_or_default();
                            notify(UiEvent::NotesAndMemoryUpdated {
                                app_notes_enabled: cfg.app_notes,
                                apps,
                                memory: saved,
                                message: Some("Session memory saved locally (never logged).".into()),
                                error: None,
                            });
                        }
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                        }
                    }
                }
                UiCommand::ResetSessionMemory => {
                    let res = config::session_memory_path()
                        .ok_or_else(|| "Cannot determine data folder.".to_string())
                        .and_then(|p| config::save_session_memory_to(&p, ""));
                    let cfg = load_app_config();
                    let apps = query_notes_apps().unwrap_or_default();
                    match res {
                        Ok(_) => {
                            notify(UiEvent::NotesAndMemoryUpdated {
                                app_notes_enabled: cfg.app_notes,
                                apps,
                                memory: String::new(),
                                message: Some("Session memory reset (local file and active context cleared).".into()),
                                error: None,
                            });
                        }
                        Err(e) => {
                            notify(UiEvent::ErrorToast { message: e });
                        }
                    }
                }
                UiCommand::SaveScreenshot { target_app } => {
                    let res = win::screenshot::save_local_screenshot(target_app.as_deref());
                    match res {
                        Ok(path) => {
                            let s = path.to_string_lossy().to_string();
                            notify(UiEvent::ScreenshotSaved {
                                ok: true,
                                path: Some(s.clone()),
                                message: format!("Screenshot saved locally: {s}"),
                            });
                        }
                        Err(e) => {
                            notify(UiEvent::ScreenshotSaved {
                                ok: false,
                                path: None,
                                message: e,
                            });
                        }
                    }
                }
                UiCommand::ListOcrLanguages => match win::ocr::list_ocr_languages() {
                    Ok(languages) => notify(UiEvent::OcrLanguagesList { languages, error: None }),
                    Err(e) => notify(UiEvent::OcrLanguagesList {
                        languages: Vec::new(),
                        error: Some(e),
                    }),
                },
                UiCommand::RunLocalOcr {
                    target_app,
                    query,
                    language,
                } => {
                    let available_languages = win::ocr::list_ocr_languages().unwrap_or_default();
                    let cfg = load_app_config();
                    let lang_hint = if language.trim().is_empty() {
                        match cfg.stt_language.as_str() {
                            "en" => "en-US",
                            "hi" | "hi-Latn" => "hi-IN",
                            _ => "auto",
                        }
                    } else {
                        language.as_str()
                    };
                    let cancel_flag = &shared_w.stop_requested;
                    let is_cancelled = || cancel_flag.load(Ordering::SeqCst);
                    match win::ocr::ocr_current_frame(target_app.as_deref(), lang_hint, &is_cancelled) {
                        Ok(report) => {
                            let matches = crate::ocr::find_text_matches(&report.words, &query, 8);
                            let preview = crate::ocr::truncate_preview(&report.text, 280);
                            notify(UiEvent::LocalOcrResult {
                                ok: true,
                                language: report.language,
                                warning: report.warning,
                                word_count: report.words.len(),
                                text_preview: preview,
                                matches,
                                available_languages,
                                error: None,
                            });
                        }
                        Err(e) => {
                            notify(UiEvent::LocalOcrResult {
                                ok: false,
                                language: String::new(),
                                warning: None,
                                word_count: 0,
                                text_preview: String::new(),
                                matches: Vec::new(),
                                available_languages,
                                error: Some(e),
                            });
                        }
                    }
                }
                UiCommand::WindowAction { app, op, confirmed } => {
                    let Some(parsed_op) = crate::window_ctl::WindowOp::parse(&op) else {
                        notify(UiEvent::WindowActionResult {
                            ok: false,
                            app,
                            op,
                            message: "Unsupported window action.".into(),
                        });
                        continue;
                    };
                    if parsed_op.requires_confirm() && !confirmed {
                        notify(UiEvent::WindowActionResult {
                            ok: false,
                            app,
                            op: parsed_op.as_str().into(),
                            message: "Closing a window requires explicit user confirmation.".into(),
                        });
                        continue;
                    }
                    match win::window_ctl::execute(&app, parsed_op) {
                        Ok(msg) => notify(UiEvent::WindowActionResult {
                            ok: true,
                            app,
                            op: parsed_op.as_str().into(),
                            message: msg,
                        }),
                        Err(e) => notify(UiEvent::WindowActionResult {
                            ok: false,
                            app,
                            op: parsed_op.as_str().into(),
                            message: e,
                        }),
                    }
                }
                UiCommand::LoadWorkflows => {
                    let items = crate::workflows::workflows_path()
                        .map(|p| crate::workflows::load_from(&p))
                        .unwrap_or_default();
                    notify(UiEvent::WorkflowsUpdated {
                        workflows: items,
                        message: None,
                        error: None,
                    });
                }
                UiCommand::SaveWorkflow { workflow } => {
                    let Some(path) = crate::workflows::workflows_path() else {
                        notify(UiEvent::WorkflowsUpdated {
                            workflows: Vec::new(),
                            message: None,
                            error: Some("Home directory unavailable.".into()),
                        });
                        continue;
                    };
                    match crate::workflows::upsert_in(&path, workflow) {
                        Ok(items) => notify(UiEvent::WorkflowsUpdated {
                            workflows: items,
                            message: Some("Workflow saved locally to ~/.wingsuit/workflows.json.".into()),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::WorkflowsUpdated {
                            workflows: crate::workflows::load_from(&path),
                            message: None,
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::DeleteWorkflow { id } => {
                    let Some(path) = crate::workflows::workflows_path() else {
                        continue;
                    };
                    match crate::workflows::delete_from(&path, &id) {
                        Ok(items) => notify(UiEvent::WorkflowsUpdated {
                            workflows: items,
                            message: Some("Workflow deleted.".into()),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::WorkflowsUpdated {
                            workflows: crate::workflows::load_from(&path),
                            message: None,
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::LoadStartupDashboard => {
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        emit_startup_dashboard(&notify_s, None);
                    });
                }
                UiCommand::SaveStartupSequence { mut sequence } => {
                    let notify_s = notify.clone();
                    let msg = match win::startup::save_sequence(&mut sequence) {
                        Ok(()) => "Startup sequence saved.".into(),
                        Err(e) => format!("Failed to save startup sequence: {e}"),
                    };
                    std::thread::spawn(move || {
                        emit_startup_dashboard(&notify_s, Some(msg));
                    });
                }
                UiCommand::RunStartupSequence => {
                    let wake_p = load_app_config().wake_phrase;
                    let notify_s = notify.clone();
                    let notify_step = notify.clone();
                    win::startup::run_enabled_sequence(wake_p, move |id, ok, message| {
                        notify_step(UiEvent::StartupStep { id, ok, message });
                    });
                    notify_s(UiEvent::StartupStep {
                        id: "sequence".into(),
                        ok: true,
                        message: "Running enabled startup sequence in priority order…".into(),
                    });
                }
                UiCommand::ServiceAction { id, action } => {
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        let msg = match action.as_str() {
                            "stop_all" => format!("Stopped {} managed service(s).", win::startup::stop_all()),
                            "stop" => win::startup::stop_task(&id).unwrap_or_else(|e| e),
                            "restart" => {
                                let _ = win::startup::stop_task(&id);
                                std::thread::sleep(Duration::from_millis(300));
                                let seq = win::startup::load_sequence();
                                seq.tasks
                                    .iter()
                                    .find(|t| t.id == id)
                                    .map(|t| win::startup::start_task(t).unwrap_or_else(|e| e))
                                    .unwrap_or_else(|| format!("Unknown service '{id}'"))
                            }
                            _ => {
                                let seq = win::startup::load_sequence();
                                seq.tasks
                                    .iter()
                                    .find(|t| t.id == id)
                                    .map(|t| win::startup::start_task(t).unwrap_or_else(|e| e))
                                    .unwrap_or_else(|| format!("Unknown service '{id}'"))
                            }
                        };
                        emit_startup_dashboard(&notify_s, Some(msg));
                    });
                }
                UiCommand::SaveWifiConfig {
                    mut config,
                    password,
                    network_passwords,
                } => {
                    if let Some(pw) = password.filter(|s| !s.trim().is_empty())
                        && let Err(e) = win::wifi::save_portal_secret(&pw)
                    {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    let mut secret_err = None;
                    for (net_id, pw) in network_passwords {
                        if !pw.trim().is_empty()
                            && let Err(e) = creds::save_wifi_secret(&net_id, &pw)
                        {
                            secret_err = Some(e);
                            break;
                        }
                    }
                    if let Some(e) = secret_err {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    let msg = match win::wifi::save_config(&mut config) {
                        Ok(()) => "Wi-Fi & captive portal settings saved.".into(),
                        Err(e) => e,
                    };
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        emit_startup_dashboard(&notify_s, Some(msg));
                    });
                }
                UiCommand::CheckWifiStatus => {
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        let status = win::wifi::check_status();
                        let m = status.message.clone();
                        notify_s(UiEvent::WifiStatusUpdated {
                            status,
                            message: Some(m),
                        });
                    });
                }
                UiCommand::RunWifiLogin => {
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        let res = win::wifi::run_auto_connect_and_portal();
                        let status = win::wifi::check_status();
                        notify_s(UiEvent::WifiStatusUpdated {
                            status,
                            message: Some(res.unwrap_or_else(|e| e)),
                        });
                    });
                }
                UiCommand::RunWifiNetwork { id } => {
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        let res = win::wifi::run_network_by_id(&id);
                        let status = win::wifi::check_status();
                        notify_s(UiEvent::WifiStatusUpdated {
                            status,
                            message: Some(res.unwrap_or_else(|e| e)),
                        });
                    });
                }
                UiCommand::DeleteWifiSecret { id } => {
                    let _ = creds::delete_wifi_secret(&id);
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        emit_startup_dashboard(&notify_s, Some("Removed saved portal password.".into()));
                    });
                }
                UiCommand::SaveAgendaConfig {
                    config,
                    ical_url,
                    gmail_password,
                } => {
                    if let Some(u) = ical_url.filter(|s| !s.trim().is_empty())
                        && let Err(e) = creds::save_custom(win::agenda::ICAL_URL_ACCOUNT, &u)
                    {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    if let Some(pw) = gmail_password.filter(|s| !s.trim().is_empty())
                        && let Err(e) = creds::save_custom(win::agenda::GMAIL_APP_PASSWORD_ACCOUNT, &pw)
                    {
                        notify(UiEvent::ErrorToast { message: e });
                        continue;
                    }
                    let msg = match win::agenda::save_config(&config) {
                        Ok(()) => "Connected account preferences saved.".into(),
                        Err(e) => e,
                    };
                    let notify_s = notify.clone();
                    std::thread::spawn(move || {
                        emit_startup_dashboard(&notify_s, Some(msg));
                    });
                }
                UiCommand::RefreshAgenda => {
                    let notify_s = notify.clone();
                    std::thread::spawn(move || match win::agenda::refresh_cached_agenda() {
                        Ok(snapshot) => {
                            let m = snapshot.note.clone();
                            notify_s(UiEvent::AgendaUpdated {
                                snapshot,
                                message: Some(m),
                            });
                        }
                        Err(e) => notify_s(UiEvent::AgendaUpdated {
                            snapshot: win::agenda::load_cached(),
                            message: Some(e),
                        }),
                    });
                }
                UiCommand::RoutingGetPreferences { request_id } => {
                    let prefs = crate::routing::preferences_path()
                        .map(|p| crate::routing::load_or_init_preferences(&p))
                        .unwrap_or_default();
                    let cache = win::routing::load_cached_discovery();
                    notify(UiEvent::RoutingPreferences {
                        request_id,
                        preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                        error: None,
                    });
                }
                UiCommand::RoutingGetDiscoveredApps {
                    request_id,
                    force_rescan,
                } => {
                    let cached = if force_rescan {
                        None
                    } else {
                        let c = win::routing::load_cached_discovery();
                        (!c.browsers.is_empty() || !c.apps.is_empty()).then_some(c)
                    };
                    if let Some(cache) = cached {
                        notify(UiEvent::RoutingDiscoveredApps {
                            request_id,
                            cache,
                            error: None,
                        });
                    } else {
                        let notify_scan = Arc::clone(&notify);
                        std::thread::spawn(move || {
                            let cache = win::routing::discover_and_cache();
                            notify_scan(UiEvent::RoutingDiscoveredApps {
                                request_id,
                                cache,
                                error: None,
                            });
                        });
                    }
                }
                UiCommand::RoutingUpsertWebsiteMapping { request_id, mapping } => {
                    let Some(path) = crate::routing::preferences_path() else {
                        notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::default_preferences(),
                            error: Some("Home directory unavailable.".into()),
                        });
                        continue;
                    };
                    let cache = win::routing::load_cached_discovery();
                    match crate::routing::upsert_website_mapping_at(&path, mapping) {
                        Ok(prefs) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(
                                &crate::routing::load_or_init_preferences(&path),
                                &cache,
                            ),
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::RoutingDeleteWebsiteMapping { request_id, id } => {
                    let Some(path) = crate::routing::preferences_path() else {
                        continue;
                    };
                    let cache = win::routing::load_cached_discovery();
                    match crate::routing::delete_website_mapping_at(&path, &id) {
                        Ok(prefs) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(
                                &crate::routing::load_or_init_preferences(&path),
                                &cache,
                            ),
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::RoutingUpsertAppMapping { request_id, mapping } => {
                    let Some(path) = crate::routing::preferences_path() else {
                        notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::default_preferences(),
                            error: Some("Home directory unavailable.".into()),
                        });
                        continue;
                    };
                    let cache = win::routing::load_cached_discovery();
                    match crate::routing::upsert_app_mapping_at(&path, mapping) {
                        Ok(prefs) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(
                                &crate::routing::load_or_init_preferences(&path),
                                &cache,
                            ),
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::RoutingDeleteAppMapping { request_id, id } => {
                    let Some(path) = crate::routing::preferences_path() else {
                        continue;
                    };
                    let cache = win::routing::load_cached_discovery();
                    match crate::routing::delete_app_mapping_at(&path, &id) {
                        Ok(prefs) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(
                                &crate::routing::load_or_init_preferences(&path),
                                &cache,
                            ),
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::RoutingSetDefaultBrowser {
                    request_id,
                    browser_id,
                    profile,
                } => {
                    let Some(path) = crate::routing::preferences_path() else {
                        continue;
                    };
                    let cache = win::routing::load_cached_discovery();
                    match crate::routing::set_default_browser_at(&path, &browser_id, profile.as_deref()) {
                        Ok(prefs) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(
                                &crate::routing::load_or_init_preferences(&path),
                                &cache,
                            ),
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::RoutingTestLaunch {
                    request_id,
                    target_type,
                    id,
                    manual_path,
                } => {
                    let prefs = crate::routing::preferences_path()
                        .map(|p| crate::routing::load_or_init_preferences(&p))
                        .unwrap_or_default();
                    let cache = win::routing::get_discovered(false);
                    let result = win::routing::test_launch(&target_type, &id, manual_path.as_deref(), &prefs, &cache);
                    notify(UiEvent::RoutingTestLaunchResult { request_id, result });
                }
                UiCommand::RoutingResetPreferences { request_id } => {
                    let Some(path) = crate::routing::preferences_path() else {
                        continue;
                    };
                    let cache = win::routing::load_cached_discovery();
                    match crate::routing::reset_preferences_at(&path) {
                        Ok(prefs) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(&prefs, &cache),
                            error: None,
                        }),
                        Err(e) => notify(UiEvent::RoutingPreferences {
                            request_id,
                            preferences: crate::routing::merge_discovered_browsers(
                                &crate::routing::load_or_init_preferences(&path),
                                &cache,
                            ),
                            error: Some(e),
                        }),
                    }
                }
                UiCommand::RoutingResolveAndRun {
                    request_id,
                    text,
                    mode,
                    target_app,
                    drive_consented,
                } => {
                    let effective_mode = if mode.trim().is_empty() {
                        "dry-run".to_string()
                    } else {
                        mode
                    };
                    let routing_hint =
                        dispatch_local_router(request_id, &text, &effective_mode, target_app.as_deref(), &notify);
                    if let Some(hint) = routing_hint
                        && !running_w.load(Ordering::SeqCst)
                    {
                        run_task_loop(
                            &text,
                            &effective_mode,
                            target_app.as_deref(),
                            drive_consented,
                            hint,
                            &mut brain_hold,
                            &shared_w,
                            &running_w,
                            &notify,
                        );
                    }
                }
                UiCommand::ClearHistory => {
                    if let Some(p) = config::history_path() {
                        let _ = std::fs::write(&p, "[]");
                    }
                    emit_bootstrap_snapshot(
                        &load_app_config(),
                        &shared_w,
                        if brain_hold.is_some() { "connected" } else { "off" },
                        None,
                        &notify,
                    );
                }
                UiCommand::WakeProbeAudio {
                    pcm_b64,
                    wake_phrase,
                    stay_hidden,
                    mode,
                    target_app,
                    drive_consented,
                    sample_rate,
                    after_barge_in,
                } => {
                    let cfg = load_app_config();
                    if cfg.stt == "off" {
                        continue;
                    }
                    if running_w.load(Ordering::SeqCst) && !cfg.wake_word_enabled && !after_barge_in {
                        continue;
                    }
                    // Drop stale wake probes instead of queueing behind an active STT call.
                    if shared_w
                        .wake_probe_in_flight
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        continue;
                    }
                    let shared_probe = Arc::clone(&shared_w);
                    let notify_probe = Arc::clone(&notify);
                    let running_probe = Arc::clone(&running_w);
                    let cmd_tx_probe = cmd_tx_wake.clone();
                    let sr = sample_rate.unwrap_or(24_000).clamp(8_000, 48_000);
                    let phrase_owned = if wake_phrase.trim().is_empty() {
                        cfg.wake_phrase.clone()
                    } else {
                        wake_phrase
                    };
                    // Capture intent generation so stale async wake probes never execute
                    // after a newer command, correction, or cancellation.
                    let captured_gen = shared_w.intent_fence.current();
                    // Run STT off the main worker thread so wake probing never stalls UI/PTT/tasks.
                    // Dictation fallback is strictly scoped to genuine post-barge-in follow-ups;
                    // idle background wake probes remain on the fast offline grammar only.
                    std::thread::spawn(move || {
                        let out = transcribe_audio_pcm_with(
                            &pcm_b64,
                            SttOptions {
                                is_final: true,
                                auto_run: false,
                                sample_rate: sr,
                                allow_dictation: after_barge_in,
                                consent_path: consent::default_path().as_deref(),
                            },
                            &cfg,
                            &shared_probe,
                            &notify_probe,
                        );
                        shared_probe.wake_probe_in_flight.store(false, Ordering::SeqCst);
                        if !shared_probe.intent_fence.is_fresh(captured_gen) {
                            return;
                        }
                        if let Some(err) = out.error {
                            eprintln!("[wake] probe_error backend={} err={err}", cfg.stt);
                            notify_probe(UiEvent::LogLine {
                                line: format!("[wake] STT probe error ({}): {err}", cfg.stt),
                            });
                            notify_probe(UiEvent::WakeAudioStateChanged {
                                state: win::mic_capture::WakeAudioState::EngineUnavailable.as_str().into(),
                                message: Some(err),
                                muted: shared_probe.is_wake_muted(),
                                native_active: shared_probe.wake_controller().is_some(),
                            });
                            return;
                        }
                        if out.text.trim().is_empty() {
                            return;
                        }
                        // Suppress self-echo during active TTS or brief post-playback tail;
                        // explicit stop/barge-in phrases always pass through.
                        let echo = shared_probe
                            .speech_guard
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .evaluate(&out.text, std::time::Instant::now());
                        if matches!(echo, win::speech_guard::EchoDecision::SuppressSelfEcho { .. }) {
                            return;
                        }
                        let is_running = running_probe.load(Ordering::SeqCst);
                        let kind = super::intent::classify_voice_intent(&out.text, is_running);
                        if kind == super::intent::VoiceIntentKind::Cancel {
                            shared_probe.intent_fence.bump();
                            shared_probe.clear_pending_steer();
                            shared_probe.clear_continuations();
                            shared_probe.stop_speech();
                            shared_probe.stop_requested.store(true, Ordering::SeqCst);
                            shared_probe.cancel_prompts();
                            return;
                        }
                        if is_running {
                            match kind {
                                super::intent::VoiceIntentKind::Correction => {
                                    shared_probe.intent_fence.bump();
                                    shared_probe.clear_continuations();
                                    shared_probe.stop_speech();
                                    shared_probe.stop_requested.store(true, Ordering::SeqCst);
                                    shared_probe.cancel_prompts();
                                    let redirect = match crate::routing::strip_wake_phrase(&out.text, &phrase_owned) {
                                        crate::routing::WakeParse::Command(c) => c,
                                        _ => out.text.clone(),
                                    };
                                    // Never silently escalate Drive consent from voice steering.
                                    shared_probe.set_pending_steer(PendingSteer {
                                        text: redirect,
                                        mode,
                                        target_app,
                                        drive_consented: false,
                                    });
                                }
                                super::intent::VoiceIntentKind::Continuation => {
                                    let followup = match crate::routing::strip_wake_phrase(&out.text, &phrase_owned) {
                                        crate::routing::WakeParse::Command(c) => c,
                                        _ => out.text.clone(),
                                    };
                                    let status = shared_probe.push_continuation(
                                        super::intent::QueuedContinuation {
                                            text: followup.clone(),
                                            mode,
                                            target_app,
                                            drive_consented: false,
                                            intent_gen: captured_gen,
                                            enqueued_at: Instant::now(),
                                        },
                                        Instant::now(),
                                    );
                                    if status == super::intent::PushContinuation::Enqueued {
                                        notify_probe(UiEvent::LogLine {
                                            line: format!("[voice] queued continuation: {followup:?}"),
                                        });
                                    } else if status == super::intent::PushContinuation::QueueFull {
                                        notify_probe(UiEvent::LogLine {
                                            line: "[voice] continuation queue full; dropped excess follow-up".into(),
                                        });
                                    }
                                }
                                _ => {}
                            }
                            return;
                        }
                        if kind == super::intent::VoiceIntentKind::Correction {
                            shared_probe.intent_fence.bump();
                            shared_probe.clear_continuations();
                            shared_probe.stop_speech();
                            shared_probe.stop_requested.store(true, Ordering::SeqCst);
                        }
                        match crate::routing::strip_wake_phrase(&out.text, &phrase_owned) {
                            crate::routing::WakeParse::NotWake => {
                                if after_barge_in && super::intent::is_routable_post_barge_in_text(&out.text) {
                                    shared_probe.intent_fence.bump();
                                    shared_probe.stop_speech();
                                    // Un-waked post-barge-in dictation never escalates Drive consent
                                    // and always traverses the exact same router & consent gates.
                                    let _ = cmd_tx_probe.send(WorkerMsg::WakeCommand {
                                        command: out.text.trim().to_string(),
                                        stay_hidden: false,
                                        mode,
                                        target_app,
                                        drive_consented: false,
                                    });
                                }
                            }
                            crate::routing::WakeParse::WakeOnly => {
                                shared_probe.stop_speech();
                                notify_probe(UiEvent::WakeTriggered {
                                    command: None,
                                    stayed_hidden: false,
                                    native_capture: false,
                                    result: None,
                                });
                            }
                            crate::routing::WakeParse::Command(cmd_text) => {
                                shared_probe.intent_fence.bump();
                                shared_probe.stop_speech();
                                // Hand stripped command to the main worker thread so Wake Word uses
                                // the exact same unified router (`quick_ctl`, `app_launch_enabled`,
                                // media auto-pause, COM-MTA routing, single history write, and
                                // zero double-routing on `PassToAgent`).
                                let _ = cmd_tx_probe.send(WorkerMsg::WakeCommand {
                                    command: cmd_text,
                                    stay_hidden,
                                    mode,
                                    target_app,
                                    drive_consented,
                                });
                            }
                        }
                    });
                }
                UiCommand::TranscribeAudio {
                    pcm_b64,
                    is_final,
                    auto_run,
                    mode,
                    target_app,
                    drive_consented,
                    sample_rate,
                } => {
                    // Authoritative auto-run: honor config.voice_auto_run on any finalized
                    // recording (silence endpointing, mic click, or Ctrl+Alt+V) so stale UI
                    // checkbox state can never skip auto-submit.
                    let app_cfg = load_app_config();
                    let cfg_auto_run = app_cfg.voice_auto_run;
                    let effective_auto_run = is_final && (auto_run || cfg_auto_run);
                    let sr = sample_rate.unwrap_or(24_000).clamp(8_000, 48_000);
                    let out = transcribe_audio_pcm_with(
                        &pcm_b64,
                        SttOptions {
                            is_final,
                            auto_run: effective_auto_run,
                            sample_rate: sr,
                            allow_dictation: true,
                            consent_path: consent::default_path().as_deref(),
                        },
                        &app_cfg,
                        &shared_w,
                        &notify,
                    );
                    let is_guide_intent = out
                        .interpreted
                        .as_ref()
                        .and_then(|v| v.get("kind"))
                        .and_then(|v| v.as_str())
                        == Some("guide");
                    let run_text = if out.error.is_none()
                        && out.is_final
                        && out.auto_run
                        && !out.is_stop
                        && !out.text.trim().is_empty()
                    {
                        Some(out.text.clone())
                    } else {
                        None
                    };
                    let effective_mode = if is_guide_intent { "guide".to_string() } else { mode };
                    if out.is_stop {
                        shared_w.intent_fence.bump();
                        shared_w.clear_pending_steer();
                        shared_w.stop_speech();
                        shared_w.stop_requested.store(true, Ordering::SeqCst);
                        shared_w.cancel_prompts();
                    }
                    notify(UiEvent::VoiceTranscript {
                        text: out.text,
                        is_final: out.is_final,
                        is_stop: out.is_stop,
                        auto_run: out.auto_run,
                        local: out.local,
                        error: out.error,
                        interpreted: out.interpreted,
                        transliterated: out.transliterated,
                        note: out.note,
                    });
                    if let Some(text) = run_text
                        && !running_w.load(Ordering::SeqCst)
                    {
                        shared_w.intent_fence.bump();
                        if let Some(hint) =
                            dispatch_local_router(None, &text, &effective_mode, target_app.as_deref(), &notify)
                        {
                            run_task_loop(
                                &text,
                                &effective_mode,
                                target_app.as_deref(),
                                drive_consented,
                                hint,
                                &mut brain_hold,
                                &shared_w,
                                &running_w,
                                &notify,
                            );
                        }
                    }
                }
                UiCommand::StopTask => {
                    shared_w.intent_fence.bump();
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
                    shared_w.intent_fence.bump();
                    let Some(routing_hint) = dispatch_local_router(None, &text, &mode, target_app.as_deref(), &notify)
                    else {
                        continue;
                    };
                    run_task_loop(
                        &text,
                        &mode,
                        target_app.as_deref(),
                        drive_consented,
                        routing_hint,
                        &mut brain_hold,
                        &shared_w,
                        &running_w,
                        &notify,
                    );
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveProviderMeta {
    pub vendor: &'static str,
    pub key_account: &'static str,
    pub label: &'static str,
}

fn is_safe_live_model_slug(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 96
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Capability registry for real bidirectional realtime Live providers offered
/// in the Windows UI. Chat-only endpoints (Ollama, DeepSeek, Anthropic,
/// OpenAI-compatible) and experimental/untested Qwen Omni remain excluded.
pub fn live_provider_meta(spec: &str) -> Option<LiveProviderMeta> {
    let trimmed = spec.trim().to_ascii_lowercase();
    if trimmed == "gemini-live" {
        return Some(LiveProviderMeta {
            vendor: "gemini",
            key_account: "GEMINI_API_KEY",
            label: "Gemini Live",
        });
    }
    if trimmed == "openai-realtime" || trimmed == "realtime" {
        return Some(LiveProviderMeta {
            vendor: "openai",
            key_account: "OPENAI_API_KEY",
            label: "OpenAI Realtime",
        });
    }
    let (vendor, model) = trimmed.split_once(':')?;
    if !is_safe_live_model_slug(model) {
        return None;
    }
    match vendor {
        "gemini-live" => Some(LiveProviderMeta {
            vendor: "gemini",
            key_account: "GEMINI_API_KEY",
            label: "Gemini Live",
        }),
        "gemini" if model.starts_with("gemini-live") || model.starts_with("gemini-4-live") => Some(LiveProviderMeta {
            vendor: "gemini",
            key_account: "GEMINI_API_KEY",
            label: "Gemini Live",
        }),
        "openai-realtime" | "realtime" => Some(LiveProviderMeta {
            vendor: "openai",
            key_account: "OPENAI_API_KEY",
            label: "OpenAI Realtime",
        }),
        _ => None,
    }
}

/// Only real bidirectional audio+video Live providers are offered in the Windows UI picker.
/// OpenAI-compatible, Ollama, DeepSeek, Anthropic, and experimental Qwen remain excluded.
pub fn is_supported_live_provider(spec: &str) -> bool {
    live_provider_meta(spec).is_some()
}

/// Run a task and seamlessly follow up on any out-of-band mid-task steering redirect
/// (`SteerTask`) without dropping the user's new instruction.
#[allow(clippy::too_many_arguments)]
fn run_task_loop(
    initial_text: &str,
    initial_mode: &str,
    initial_target: Option<&str>,
    initial_drive_consented: bool,
    initial_hint: Option<crate::routing::RoutingHint>,
    brain_hold: &mut Option<brain::Ensured>,
    shared: &Arc<SharedControls>,
    running: &Arc<AtomicBool>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static>,
) {
    const MAX_CHAINED_STEERS: usize = 8;
    let mut text = initial_text.to_string();
    let mut mode = initial_mode.to_string();
    let mut target_app = initial_target.map(str::to_string);
    let mut drive_consented = initial_drive_consented;
    let mut hint = initial_hint;

    for _ in 0..=MAX_CHAINED_STEERS {
        shared.stop_requested.store(false, Ordering::SeqCst);
        running.store(true, Ordering::SeqCst);
        let result = run_task(
            &text,
            &mode,
            target_app.as_deref(),
            drive_consented,
            hint,
            brain_hold,
            shared,
            notify,
        );
        running.store(false, Ordering::SeqCst);
        shared.cancel_prompts();

        let pending = shared.take_pending_steer();
        if let Err(e) = result {
            let outcome = if shared.stop_requested.load(Ordering::SeqCst) {
                "stopped".to_string()
            } else {
                "failed".to_string()
            };
            notify(UiEvent::TaskFinished {
                landed: false,
                outcome,
                summary: if pending.is_some() {
                    "Redirected to your new instruction.".into()
                } else {
                    e
                },
                history: load_history(),
            });
        }

        let (steer, is_continuation) = if let Some(s) = pending {
            shared.clear_continuations();
            (s, false)
        } else if shared.stop_requested.load(Ordering::SeqCst) {
            shared.clear_continuations();
            break;
        } else if let Some(cont) = shared.pop_continuation(Instant::now()) {
            (
                PendingSteer {
                    text: cont.text,
                    mode: cont.mode,
                    target_app: cont.target_app,
                    // Continuations never escalate Drive consent on their own.
                    drive_consented: false,
                },
                true,
            )
        } else {
            break;
        };
        let next_mode = if steer.mode.trim().is_empty() {
            mode.clone()
        } else {
            steer.mode
        };
        let next_target = steer.target_app.or_else(|| target_app.clone());
        // Never silently escalate Drive consent on a redirect or continuation.
        let next_drive = steer.drive_consented;
        notify(UiEvent::Say {
            text: if is_continuation {
                format!("Continuing: {}", steer.text)
            } else {
                format!("Redirecting: {}", steer.text)
            },
        });
        match dispatch_local_router_detailed(None, &steer.text, &next_mode, next_target.as_deref(), notify) {
            LocalRouteOutcome::PassToAgent { hint: next_hint, .. } => {
                text = steer.text;
                mode = next_mode;
                target_app = next_target;
                drive_consented = next_drive;
                hint = next_hint;
            }
            LocalRouteOutcome::Handled { .. } | LocalRouteOutcome::NeedsDisambiguation { .. } => {
                break;
            }
        }
    }
}

/// True when the configured STT keeps voice strictly on this computer (Live must refuse then).
pub fn is_local_voice_stt(stt: &str) -> bool {
    let s = stt.trim().to_ascii_lowercase();
    s.starts_with("whisper-local")
        || s.starts_with("parakeet:")
        || s.starts_with("canary:")
        || s.starts_with("whisper:")
}

/// Only reconnect on transient transport drops — never on user stop, auth errors, or policy refusals.
pub fn should_reconnect_live(error: &str, user_stopped: bool, attempt: u32, max_attempts: u32) -> bool {
    if user_stopped || attempt >= max_attempts {
        return false;
    }
    let low = error.to_ascii_lowercase();
    let fatal = [
        "no gemini api key",
        "no openai api key",
        "invalid api key",
        "api key",
        "401",
        "403",
        "unauthorized",
        "forbidden",
        "permission",
        "consent",
        "declined",
        "voice stays on",
        "refused",
        "unknown live provider",
        "drive mode requires",
    ];
    !fatal.iter().any(|k| low.contains(k))
}

fn ocr_scope_key(scope_label: &str, target_opt: Option<wingsuit_client_core::privacy::TargetBinding>) -> String {
    match target_opt {
        Some(target) => format!("{scope_label}:{}:{}", target.pid, target.start_time),
        None => format!("{scope_label}:screen"),
    }
}

fn make_ocr_fallback_handler(
    shared: Arc<SharedControls>,
    cache: Arc<Mutex<crate::ocr::OcrCache>>,
    scope_label: String,
    lang_hint: String,
    is_live: bool,
) -> wingsuit_client_core::session::OcrFallbackHandler {
    Box::new(move |target_opt, jpeg, frame_size, tree, masked_rects| {
        if let Some(target) = target_opt
            && !crate::ocr::should_run_ocr_fallback(tree, target)
        {
            return Vec::new();
        }
        let is_cancelled = || {
            shared.stop_requested.load(Ordering::SeqCst)
                || (is_live && shared.live_stop_requested.load(Ordering::SeqCst))
        };
        if is_cancelled() {
            return Vec::new();
        }
        let scope_key = ocr_scope_key(&scope_label, target_opt);
        let hash = crate::ocr::frame_fingerprint(jpeg);
        let now = now_ms();
        let cached_words = {
            let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get_if_fresh(&scope_key, hash, now, crate::ocr::DEFAULT_OCR_CACHE_TTL_MS)
                .map(|r| r.words.clone())
        };
        let words = match cached_words {
            Some(w) => w,
            None => match win::ocr::recognize_jpeg(jpeg, &lang_hint, &is_cancelled) {
                Ok(report) => {
                    let w = report.words.clone();
                    cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .put(scope_key, hash, now, report);
                    w
                }
                Err(_) => return Vec::new(),
            },
        };
        let existing_rects = match target_opt {
            Some(target) => crate::ocr::collect_target_ax_info(tree, target).2,
            None => Vec::new(),
        };
        crate::ocr::ocr_words_to_elements(&words, frame_size, &existing_rects, masked_rects)
    })
}

fn ocr_lang_hint_from_cfg(cfg: &AppConfig) -> String {
    match cfg.stt_language.as_str() {
        "en" => "en-US".to_string(),
        "hi" | "hi-Latn" => "hi-IN".to_string(),
        _ => "auto".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_live_session(
    live_spec: &str,
    mode_str: &str,
    target_app: Option<&str>,
    drive_consented: bool,
    speak: bool,
    brain_hold: &mut Option<brain::Ensured>,
    shared: &Arc<SharedControls>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static>,
) -> Result<(), String> {
    let Some(meta) = live_provider_meta(live_spec) else {
        return Err(format!(
            "Provider '{live_spec}' does not support real-time Live audio+video. Choose Gemini Live (gemini-live:gemini-live-1) or OpenAI Realtime (openai-realtime:gpt-realtime-2.1)."
        ));
    };
    let has_env_key = std::env::var(meta.key_account)
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    if !has_env_key && creds::value_for(meta.key_account).is_none() {
        return Err(format!(
            "No {} saved for {}. Save it in Settings > AI Providers.",
            meta.key_account, meta.label
        ));
    }
    let app_cfg = load_app_config();
    if is_local_voice_stt(&app_cfg.stt) {
        return Err(format!(
            "Voice stays on this computer ({}) — Live mode would stream audio to the cloud provider and is disabled.",
            app_cfg.stt
        ));
    }
    let mode = Mode::parse(mode_str).ok_or_else(|| format!("Unsupported mode: {mode_str}"))?;
    if mode == Mode::Drive && !drive_consented {
        return Err("Drive mode requires explicit confirmation before starting Live.".into());
    }
    if mode == Mode::Background && target_app.is_none_or(|a| a.trim().is_empty()) {
        return Err("Background mode needs a target app selected.".into());
    }

    let emit_status =
        |phase: &str, active: bool, fps: Option<f64>, rate: Option<u32>, attempt: u32, err: Option<String>| {
            notify(UiEvent::LiveStatusChanged {
                phase: phase.into(),
                provider: live_spec.into(),
                active,
                muted: shared.live_mic_muted.load(Ordering::SeqCst),
                observing: shared.live_observe_screen.load(Ordering::SeqCst),
                speak,
                fps,
                audio_rate: rate,
                reconnect_attempt: attempt,
                error: err,
            });
        };

    emit_status("connecting", false, None, None, 0, None);
    ensure_brain(brain_hold, notify)?;
    let brain_url = brain_hold
        .as_ref()
        .map(|b| b.url.clone())
        .unwrap_or_else(|| DEFAULT_BRAIN_URL.to_string());
    let owner_token = brain_hold.as_ref().and_then(|b| b.owner_token.clone());

    // Explicit disclosure before opening mic or screen stream to the Live provider.
    let lookup_base = |vendor: &str| lookup_configured_base_url(vendor, &app_cfg);
    let mut recipients = Vec::new();
    if let Some(r) = disclosure::recipient(live_spec, &lookup_base) {
        recipients.push(r);
    }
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
                if shared_d.live_stop_requested.load(Ordering::SeqCst) || shared_d.stop_requested.load(Ordering::SeqCst)
                {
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

    const MAX_LIVE_RECONNECTS: u32 = 3;
    let mut attempt: u32 = 0;

    'reconnect: loop {
        if shared.live_stop_requested.load(Ordering::SeqCst) || shared.stop_requested.load(Ordering::SeqCst) {
            emit_status("stopped", false, None, None, attempt, None);
            return Ok(());
        }
        let target_name = target_app.map(str::trim).filter(|s| !s.is_empty());
        let target = target_name.map(win::find_target).transpose()?;
        let is_private_scope = target.is_some();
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
        let overlay_opt = shared.overlay();
        let overlay_active = app_cfg.overlay_enabled && overlay_opt.as_ref().is_some_and(|o| o.is_available());
        let backends = win::backends_with_opener(target, mode == Mode::Background, app_cfg.app_launch_enabled)?;
        let monitor = win::monitor::Monitor::start()?;
        let transport = match WsTransport::connect(&brain_url, Duration::from_secs(10)) {
            Ok(t) => t,
            Err(e) => {
                if should_reconnect_live(
                    &e,
                    shared.live_stop_requested.load(Ordering::SeqCst),
                    attempt,
                    MAX_LIVE_RECONNECTS,
                ) {
                    attempt += 1;
                    emit_status("reconnecting", false, None, None, attempt, Some(e));
                    std::thread::sleep(Duration::from_secs(1u64 << (attempt - 1)));
                    continue 'reconnect;
                }
                return Err(e);
            }
        };

        let mut cfg = ClientConfig::new(CLIENT_NAME);
        cfg.mode = mode;
        cfg.scope = scope;
        cfg.drive_consent = mode == Mode::Drive && drive_consented;
        cfg.confirm_open = app_cfg.confirm_app_launch;
        cfg.owner_token = owner_token.clone();
        cfg.draw = overlay_active;
        cfg.live = true;

        let mut client = Client::new(cfg, transport, backends);
        let live_ocr_lang = ocr_lang_hint_from_cfg(&app_cfg);
        let live_ocr_scope = target_name.unwrap_or("screen").to_string();
        let live_ocr_label = format!("live:{live_ocr_scope}");
        let live_ocr_cache = Arc::new(Mutex::new(crate::ocr::OcrCache::default()));
        client.set_ocr_fallback_handler(make_ocr_fallback_handler(
            Arc::clone(shared),
            Arc::clone(&live_ocr_cache),
            live_ocr_label.clone(),
            live_ocr_lang.clone(),
            true,
        ));
        if let Some(ov_draw) = overlay_opt.clone() {
            client.set_overlay_handler(Box::new(move |dispatch| {
                let clip_rect = if dispatch.is_private {
                    dispatch.mapping.map(|m| crate::overlay::OverlayRect {
                        x: m.region[0],
                        y: m.region[1],
                        w: m.region[2],
                        h: m.region[3],
                    })
                } else {
                    None
                };
                ov_draw.apply_draw_line(
                    &dispatch.cmd_id,
                    &dispatch.raw,
                    dispatch.mapping.as_ref(),
                    dispatch.element_rect,
                    clip_rect,
                )?;
                Ok(serde_json::json!({ "via": "overlay" }))
            }));
        }
        let mon = Arc::new(Mutex::new(monitor));
        let mon_poll = Arc::clone(&mon);
        client.set_user_monitor(Box::new(move || {
            mon_poll.lock().unwrap_or_else(|e| e.into_inner()).drain()
        }));
        let shared_c = Arc::clone(shared);
        let notify_c = Arc::clone(notify);
        let mon_confirm = Arc::clone(&mon);
        if let Some(ov_anchor) = overlay_opt.clone() {
            client.set_confirm_anchor_handler(Box::new(move |info| match info {
                Some((req, Some((gx, gy, region)))) => {
                    let clip_rect = if is_private_scope {
                        Some(crate::overlay::OverlayRect {
                            x: region[0],
                            y: region[1],
                            w: region[2],
                            h: region[3],
                        })
                    } else {
                        None
                    };
                    ov_anchor.set_confirm_anchor(Some(crate::overlay::ConfirmAnchor {
                        confirm_id: req.confirm_id.clone(),
                        x: gx,
                        y: gy,
                        summary: req.summary.clone(),
                        clip_rect,
                    }));
                }
                Some(_) | None => ov_anchor.set_confirm_anchor(None),
            }));
        }
        client.set_confirm_preview_handler(Box::new(move |req, preview| {
            if shared_c.live_stop_requested.load(Ordering::SeqCst) || shared_c.stop_requested.load(Ordering::SeqCst) {
                return false;
            }
            let preview_data_url =
                preview.and_then(|(jpeg_bytes, tx, ty)| build_confirm_preview_data_url(jpeg_bytes, *tx, *ty));
            let (tx, rx) = mpsc::channel::<bool>();
            *shared_c.pending_confirm.lock().unwrap_or_else(|e| e.into_inner()) = Some((req.confirm_id.clone(), tx));
            notify_c(UiEvent::ConfirmNeeded {
                confirm_id: req.confirm_id.clone(),
                summary: req.summary.clone(),
                countdown_s: req.countdown_s,
                preview_data_url,
                settle_ms: 400,
            });
            let deadline = Instant::now() + Duration::from_secs_f64(req.countdown_s.max(30.0));
            let mut kill = wingsuit_client_core::safety::KillSwitch::new();
            loop {
                if shared_c.live_stop_requested.load(Ordering::SeqCst)
                    || shared_c.stop_requested.load(Ordering::SeqCst)
                    || Instant::now() >= deadline
                {
                    return false;
                }
                for ev in mon_confirm.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                    if matches!(
                        ev.kind,
                        wingsuit_client_core::safety::UserEventKind::KeyDown { escape: true }
                    ) && kill.on_escape(ev.t)
                    {
                        shared_c.live_stop_requested.store(true, Ordering::SeqCst);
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

        client.start(Duration::from_secs(10))?;
        client.live_start(Some(live_spec), speak)?;

        let mut live_on = false;
        let mut live_fps: f64 = 1.0;
        let mut live_audio_rate: Option<u32> = None;
        let mut last_frame = Instant::now() - Duration::from_secs(5);
        let mut last_observing = shared.live_observe_screen.load(Ordering::SeqCst);
        let mut current_phase = "connecting".to_string();
        let mut last_ocr_seq: Option<u32> = None;
        let mut last_ocr_at = Instant::now() - Duration::from_secs(10);

        let drop_reason: Option<String> = loop {
            if shared.live_stop_requested.load(Ordering::SeqCst) || shared.stop_requested.load(Ordering::SeqCst) {
                let _ = client.live_stop();
                break None;
            }
            if shared.live_interrupt_requested.swap(false, Ordering::SeqCst) {
                notify(UiEvent::LiveAudioClear);
                let _ = client.send_text("Wait.");
                current_phase = "interrupted".into();
                emit_status(&current_phase, live_on, Some(live_fps), live_audio_rate, attempt, None);
            }
            if matches!(client.poll_user()?, Decision::KillAll) {
                let _ = client.send_escape_nack();
                let _ = client.live_stop();
                if let Some(ov) = overlay_opt.as_ref() {
                    ov.clear_all();
                }
                break None;
            }
            // Stream mic audio chunks immediately when unmuted.
            let mut audio_err: Option<String> = None;
            for chunk in shared.drain_live_audio() {
                if let Err(e) = client.send_audio_in(&chunk) {
                    audio_err = Some(e);
                    break;
                }
            }
            if let Some(e) = audio_err {
                break Some(e);
            }
            // Route typed steering messages directly into the active Live session.
            for msg in shared.drain_live_text() {
                let _ = client.send_text(&msg);
                current_phase = "thinking".into();
                emit_status(&current_phase, live_on, Some(live_fps), live_audio_rate, attempt, None);
            }
            // Respect explicit screen observation toggle and adaptive FPS pacing.
            let observing_now = shared.live_observe_screen.load(Ordering::SeqCst);
            if observing_now != last_observing {
                last_observing = observing_now;
                if !observing_now {
                    live_ocr_cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    last_ocr_seq = None;
                    notify(UiEvent::LiveOcrUpdated {
                        language: String::new(),
                        word_count: 0,
                        text_preview: String::new(),
                        cached: false,
                        warning: None,
                    });
                }
                if live_on {
                    current_phase = if observing_now { "observing" } else { "listening" }.into();
                    emit_status(&current_phase, true, Some(live_fps), live_audio_rate, attempt, None);
                }
            }
            if live_on && observing_now {
                let min_gap = Duration::from_secs_f64((1.0 / live_fps.max(0.2)).max(0.4));
                if last_frame.elapsed() >= min_gap {
                    let _ = client.capture_once();
                    last_frame = Instant::now();
                }
                if last_ocr_at.elapsed() >= Duration::from_millis(crate::ocr::LIVE_OCR_MIN_INTERVAL_MS)
                    && let Some((seq, jpeg, masks)) = client.latest_preview_frame()
                    && last_ocr_seq != Some(seq)
                {
                    let hash = crate::ocr::frame_fingerprint(jpeg);
                    let now = now_ms();
                    let scope_key = ocr_scope_key(&live_ocr_label, target);
                    let is_cancelled = || {
                        shared.live_stop_requested.load(Ordering::SeqCst)
                            || shared.stop_requested.load(Ordering::SeqCst)
                            || !shared.live_observe_screen.load(Ordering::SeqCst)
                    };
                    let cached_opt = live_ocr_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_if_fresh(&scope_key, hash, now, crate::ocr::DEFAULT_OCR_CACHE_TTL_MS)
                        .cloned();
                    if let Some(cached_report) = cached_opt {
                        last_ocr_seq = Some(seq);
                        last_ocr_at = Instant::now();
                        if let Some(preview) = crate::ocr::format_ocr_live_context_safe(
                            &cached_report,
                            masks,
                            crate::ocr::MAX_OCR_CONTEXT_CHARS,
                        ) {
                            notify(UiEvent::LiveOcrUpdated {
                                language: cached_report.language.clone(),
                                word_count: cached_report.words.len(),
                                text_preview: preview,
                                cached: true,
                                warning: cached_report.warning.clone(),
                            });
                        }
                    } else if let Ok(report) = win::ocr::recognize_jpeg(jpeg, &live_ocr_lang, &is_cancelled) {
                        last_ocr_seq = Some(seq);
                        last_ocr_at = Instant::now();
                        if let Some(preview) =
                            crate::ocr::format_ocr_live_context_safe(&report, masks, crate::ocr::MAX_OCR_CONTEXT_CHARS)
                        {
                            notify(UiEvent::LiveOcrUpdated {
                                language: report.language.clone(),
                                word_count: report.words.len(),
                                text_preview: preview,
                                cached: false,
                                warning: report.warning.clone(),
                            });
                        }
                        live_ocr_cache
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .put(scope_key, hash, now, report);
                    } else {
                        last_ocr_seq = Some(seq);
                        last_ocr_at = Instant::now();
                    }
                }
            }

            let ev = match client.pump(Duration::from_millis(30)) {
                Ok(e) => e,
                Err(e) => break Some(e),
            };
            // Provider-native 24 kHz audio out (suppresses local WinRT TTS to avoid double-speaking).
            if speak {
                let chunks = client.take_voice_out();
                if !chunks.is_empty() {
                    if current_phase != "speaking" {
                        current_phase = "speaking".into();
                        emit_status(&current_phase, live_on, Some(live_fps), live_audio_rate, attempt, None);
                    }
                    for chunk in chunks {
                        notify(UiEvent::VoiceOutAudio {
                            pcm_b64: b64_encode(&chunk),
                        });
                    }
                }
            } else {
                let _ = client.take_voice_out();
            }

            if let Some(event) = ev {
                match event {
                    BrainEvent::LiveState(st) => {
                        if st.on {
                            live_on = true;
                            attempt = 0;
                            live_fps = st.fps.unwrap_or(1.0);
                            live_audio_rate = st.audio_rate;
                            current_phase = if shared.live_observe_screen.load(Ordering::SeqCst) {
                                "observing"
                            } else {
                                "listening"
                            }
                            .into();
                            emit_status(&current_phase, true, Some(live_fps), live_audio_rate, 0, None);
                        } else if let Some(err) = st.error {
                            break Some(err);
                        } else {
                            break None;
                        }
                    }
                    BrainEvent::LiveTranscript(tx) => {
                        notify(UiEvent::LiveTranscriptUpdated {
                            role: tx.role,
                            text: tx.text,
                            is_final: tx.r#final.unwrap_or(false),
                        });
                    }
                    BrainEvent::LiveActivity(act) => {
                        if act.interrupted == Some(true) {
                            notify(UiEvent::LiveAudioClear);
                            current_phase = "interrupted".into();
                            emit_status(&current_phase, live_on, Some(live_fps), live_audio_rate, attempt, None);
                        } else if act.who == "user" && act.active {
                            notify(UiEvent::LiveAudioClear);
                            current_phase = "listening".into();
                            emit_status(&current_phase, live_on, Some(live_fps), live_audio_rate, attempt, None);
                        } else if act.who == "user" && !act.active {
                            current_phase = "thinking".into();
                            emit_status(&current_phase, live_on, Some(live_fps), live_audio_rate, attempt, None);
                        }
                    }
                    BrainEvent::SafetyStarted(s) => {
                        if let Some(ov) = overlay_opt.as_ref()
                            && let Some((gx, gy, region)) = client.pending_target_global(Some(&s.cmd_id))
                        {
                            let clip = if is_private_scope {
                                region.map(|r| crate::overlay::OverlayRect {
                                    x: r[0],
                                    y: r[1],
                                    w: r[2],
                                    h: r[3],
                                })
                            } else {
                                None
                            };
                            ov.set_cursor(Some(crate::overlay::CursorCompanion {
                                x: gx,
                                y: gy,
                                label: None,
                                color: crate::overlay::COLOR_CANOPY,
                                clip_rect: clip,
                            }));
                        }
                    }
                    BrainEvent::SafetyFinished(s) => {
                        if (s.withdrawn == Some(true) || s.outcome.as_deref() == Some("block"))
                            && let Some(ov) = overlay_opt.as_ref()
                        {
                            ov.set_cursor(None);
                        }
                    }
                    BrainEvent::Error(e) => {
                        notify(UiEvent::LogLine {
                            line: format!("live error {}: {}", e.code, e.message),
                        });
                    }
                    _ => {}
                }
            }
        };

        notify(UiEvent::LiveAudioClear);
        if let Some(ov) = overlay_opt.as_ref() {
            ov.clear_all();
        }
        let Some(err) = drop_reason else {
            emit_status("stopped", false, None, None, 0, None);
            return Ok(());
        };
        if should_reconnect_live(
            &err,
            shared.live_stop_requested.load(Ordering::SeqCst),
            attempt,
            MAX_LIVE_RECONNECTS,
        ) {
            attempt += 1;
            emit_status("reconnecting", false, None, None, attempt, Some(err));
            std::thread::sleep(Duration::from_secs(1u64 << (attempt - 1)));
            continue 'reconnect;
        }
        return Err(err);
    }
}

fn emit_startup_dashboard(notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static>, message: Option<String>) {
    let sequence = win::startup::load_sequence();
    let services = win::startup::statuses();
    let wifi = win::wifi::check_status();
    let wifi_config = win::wifi::load_config();
    let wifi_has_secret = win::wifi::has_portal_secret();
    let wifi_network_secrets = win::wifi::network_ids_with_secrets(&wifi_config);
    let wifi_profiles = win::wifi::list_saved_profiles();
    let agenda = win::agenda::load_cached();
    let agenda_config = win::agenda::load_config();
    notify(UiEvent::StartupDashboard {
        sequence,
        services,
        wifi,
        wifi_config,
        wifi_has_secret,
        wifi_network_secrets,
        wifi_profiles,
        agenda,
        agenda_config,
        message,
    });
}

/// Fast Zero-LLM local router hook executed before starting the brain.
/// Returns `Some(hint_opt)` if the command should pass through to the existing
/// AI agent planner, or `None` if already handled locally (launched, blocked,
/// disambiguation needed, or error reported).
fn dispatch_local_router(
    request_id: Option<String>,
    text: &str,
    mode: &str,
    target_app: Option<&str>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static>,
) -> Option<Option<crate::routing::RoutingHint>> {
    match dispatch_local_router_detailed(request_id, text, mode, target_app, notify) {
        LocalRouteOutcome::PassToAgent { hint, .. } => Some(hint),
        LocalRouteOutcome::Handled { .. } | LocalRouteOutcome::NeedsDisambiguation { .. } => None,
    }
}

fn dispatch_local_router_detailed(
    request_id: Option<String>,
    text: &str,
    mode: &str,
    target_app: Option<&str>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static>,
) -> LocalRouteOutcome {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return LocalRouteOutcome::PassToAgent {
            result: crate::routing::RoutingResult {
                outcome: "pass_to_agent".into(),
                target_name: None,
                browser_name: None,
                url: None,
                reused_window: None,
                latency_ms: 0,
                suggested_alias: None,
                candidates: Vec::new(),
                routing_hints: None,
                message: None,
            },
            hint: None,
        };
    }

    // 0. Instant zero-LLM voice mode switching, PC quick controls, and agenda queries.
    if let Some(qi) = win::quick_ctl::parse_quick_intent(trimmed) {
        let (msg, ok) = match qi {
            win::quick_ctl::QuickIntent::SetMode { mode: new_mode, label } => {
                notify(UiEvent::QuickModeSwitched {
                    mode: new_mode.to_string(),
                    label: label.to_string(),
                });
                (label.to_string(), true)
            }
            win::quick_ctl::QuickIntent::SetObserving { observing, reason } => {
                notify(UiEvent::ObservationState {
                    observing,
                    reason: reason.to_string(),
                });
                (reason.to_string(), true)
            }
            win::quick_ctl::QuickIntent::PcControl { action } => match win::quick_ctl::execute_pc_control(action) {
                Ok(status) => (status, true),
                Err(e) => (e, false),
            },
            win::quick_ctl::QuickIntent::WindowControl { op, app } => {
                match win::quick_ctl::execute_window_control(op, &app) {
                    Ok(status) => (status, true),
                    Err(e) => (e, false),
                }
            }
            win::quick_ctl::QuickIntent::AgendaQuery => {
                let snap = win::agenda::load_cached();
                let spoken = win::agenda::spoken_summary(&snap);
                notify(UiEvent::AgendaUpdated {
                    snapshot: snap,
                    message: Some(spoken.clone()),
                });
                (spoken, true)
            }
        };
        let res = crate::routing::RoutingResult {
            outcome: if ok { "executed" } else { "error" }.into(),
            target_name: Some("Quick Control".into()),
            browser_name: None,
            url: None,
            reused_window: None,
            latency_ms: 1,
            suggested_alias: None,
            candidates: Vec::new(),
            routing_hints: None,
            message: Some(msg.clone()),
        };
        notify(UiEvent::RoutingResolved {
            request_id,
            result: res.clone(),
        });
        notify(UiEvent::Say { text: msg.clone() });
        return LocalRouteOutcome::Handled {
            result: res,
            message: msg,
        };
    }

    // Automatically pause screen observation when the user asks to watch YouTube/video media.
    if win::quick_ctl::should_pause_observation_for_media(trimmed) {
        notify(UiEvent::ObservationState {
            observing: false,
            reason: "Paused observing while playing media — call Wingsuit to resume".into(),
        });
    }
    let app_cfg = load_app_config();
    let session = crate::routing::SessionContext {
        mode: mode.to_string(),
        target_app: target_app.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
    };

    // Respect app_launch_enabled setting for direct open commands cleanly.
    if !app_cfg.app_launch_enabled {
        let prefs = crate::routing::preferences_path()
            .map(|p| crate::routing::load_or_init_preferences(&p))
            .unwrap_or_default();
        let cache = win::routing::load_cached_discovery();
        if matches!(
            crate::routing::route_command(trimmed, &prefs, &cache, &session),
            crate::routing::RouteDecision::Launch(_)
        ) {
            let msg = "App and website launching is disabled in Settings > Safety & Privacy.".to_string();
            let res = crate::routing::RoutingResult {
                outcome: "error".into(),
                target_name: None,
                browser_name: None,
                url: None,
                reused_window: None,
                latency_ms: 0,
                suggested_alias: None,
                candidates: Vec::new(),
                routing_hints: None,
                message: Some(msg.clone()),
            };
            notify(UiEvent::RoutingResolved {
                request_id,
                result: res.clone(),
            });
            notify(UiEvent::TaskStarted {
                id: format!("route-{}", now_ms()),
                title: trimmed.to_string(),
                mode: "local".into(),
                target_app: session.target_app.clone(),
            });
            notify(UiEvent::Say { text: msg.clone() });
            notify(UiEvent::TaskFinished {
                landed: false,
                outcome: "failed".into(),
                summary: msg.clone(),
                history: load_history(),
            });
            return LocalRouteOutcome::Handled {
                result: res,
                message: msg,
            };
        }
    }

    let result = win::routing::resolve_and_run(trimmed, &session);
    if result.outcome == "pass_to_agent" {
        let hint = result.routing_hints.clone();
        notify(UiEvent::RoutingResolved {
            request_id,
            result: result.clone(),
        });
        return LocalRouteOutcome::PassToAgent { result, hint };
    }

    let task_id = format!("route-{}", now_ms());
    let started_ms = now_ms();
    let msg = result
        .message
        .clone()
        .unwrap_or_else(|| "Routing action finished.".to_string());
    let target_label = result
        .target_name
        .clone()
        .or_else(|| result.browser_name.clone())
        .or_else(|| session.target_app.clone());

    notify(UiEvent::RoutingResolved {
        request_id,
        result: result.clone(),
    });
    notify(UiEvent::TaskStarted {
        id: task_id.clone(),
        title: trimmed.to_string(),
        mode: "local".into(),
        target_app: target_label.clone(),
    });
    notify(UiEvent::Say { text: msg.clone() });

    match result.outcome.as_str() {
        "executed" => {
            let step = StepRecord {
                cmd_id: "route-1".into(),
                line: format!("open \"{}\"", result.target_name.as_deref().unwrap_or(trimmed)),
                status: "done".into(),
                detail: format!("{} ms", result.latency_ms),
            };
            let steps = vec![step];
            notify(UiEvent::StepsUpdated { steps: steps.clone() });
            notify(UiEvent::LogLine {
                line: format!(
                    "[timing] route_launch_ms={} reused={} target={}",
                    result.latency_ms,
                    result.reused_window.unwrap_or(false),
                    result.target_name.as_deref().unwrap_or(trimmed)
                ),
            });
            // Persist History asynchronously so disk flush never delays instant UI feedback.
            let hist_item = TaskHistoryItem {
                id: task_id,
                title: trimmed.to_string(),
                mode: "local".into(),
                target_app: target_label,
                started_ms,
                duration_ms: result.latency_ms,
                landed: true,
                outcome: "done".into(),
                summary: msg.clone(),
                steps,
            };
            let notify_hist = Arc::clone(notify);
            let msg_clone = msg.clone();
            std::thread::spawn(move || {
                let history = match config::history_path() {
                    Some(p) => config::append_history_to(&p, hist_item).unwrap_or_else(|_| load_history()),
                    None => load_history(),
                };
                notify_hist(UiEvent::TaskFinished {
                    landed: true,
                    outcome: "done".into(),
                    summary: msg_clone,
                    history,
                });
            });
            LocalRouteOutcome::Handled { result, message: msg }
        }
        "blocked_by_scope" => {
            let hist_item = TaskHistoryItem {
                id: task_id,
                title: trimmed.to_string(),
                mode: "local".into(),
                target_app: session.target_app,
                started_ms,
                duration_ms: result.latency_ms,
                landed: false,
                outcome: "failed".into(),
                summary: msg.clone(),
                steps: Vec::new(),
            };
            let history = match config::history_path() {
                Some(p) => config::append_history_to(&p, hist_item).unwrap_or_else(|_| load_history()),
                None => load_history(),
            };
            notify(UiEvent::TaskFinished {
                landed: false,
                outcome: "failed".into(),
                summary: msg.clone(),
                history,
            });
            LocalRouteOutcome::Handled { result, message: msg }
        }
        "needs_disambiguation" => {
            notify(UiEvent::TaskFinished {
                landed: false,
                outcome: "stopped".into(),
                summary: msg,
                history: load_history(),
            });
            LocalRouteOutcome::NeedsDisambiguation { result }
        }
        _ => {
            let hist_item = TaskHistoryItem {
                id: task_id,
                title: trimmed.to_string(),
                mode: "local".into(),
                target_app: target_label,
                started_ms,
                duration_ms: result.latency_ms,
                landed: false,
                outcome: "failed".into(),
                summary: msg.clone(),
                steps: Vec::new(),
            };
            let history = match config::history_path() {
                Some(p) => config::append_history_to(&p, hist_item).unwrap_or_else(|_| load_history()),
                None => load_history(),
            };
            notify(UiEvent::TaskFinished {
                landed: false,
                outcome: "failed".into(),
                summary: msg.clone(),
                history,
            });
            LocalRouteOutcome::Handled { result, message: msg }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_task(
    text: &str,
    mode_str: &str,
    target_app: Option<&str>,
    drive_consented: bool,
    routing_hint: Option<crate::routing::RoutingHint>,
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

    let app_cfg = load_app_config();
    let overlay_opt = shared.overlay();
    let overlay_active = app_cfg.overlay_enabled && overlay_opt.as_ref().is_some_and(|o| o.is_available());
    if let Some(ov) = overlay_opt.as_ref() {
        ov.set_enabled(app_cfg.overlay_enabled);
        ov.clear_all();
    }
    let backends = win::backends_with_opener(target, mode == Mode::Background, app_cfg.app_launch_enabled)?;
    let monitor = win::monitor::Monitor::start()?;
    let transport = WsTransport::connect(&brain_url, Duration::from_secs(10))?;

    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = mode;
    cfg.scope = scope;
    cfg.drive_consent = mode == Mode::Drive && drive_consented;
    cfg.confirm_open = app_cfg.confirm_app_launch;
    cfg.owner_token = owner_token;
    cfg.draw = overlay_active;

    let mut client = Client::new(cfg, transport, backends);
    let task_ocr_lang = ocr_lang_hint_from_cfg(&app_cfg);
    let task_ocr_scope = target_name.unwrap_or("screen").to_string();
    let task_ocr_cache = Arc::new(Mutex::new(crate::ocr::OcrCache::default()));
    client.set_ocr_fallback_handler(make_ocr_fallback_handler(
        Arc::clone(shared),
        task_ocr_cache,
        format!("task:{task_ocr_scope}"),
        task_ocr_lang,
        false,
    ));
    if let Some(ov_draw) = overlay_opt.clone() {
        client.set_overlay_handler(Box::new(move |dispatch| {
            let clip_rect = if dispatch.is_private {
                dispatch.mapping.map(|m| crate::overlay::OverlayRect {
                    x: m.region[0],
                    y: m.region[1],
                    w: m.region[2],
                    h: m.region[3],
                })
            } else {
                None
            };
            ov_draw.apply_draw_line(
                &dispatch.cmd_id,
                &dispatch.raw,
                dispatch.mapping.as_ref(),
                dispatch.element_rect,
                clip_rect,
            )?;
            Ok(serde_json::json!({ "via": "overlay" }))
        }));
    }
    let monitor = Arc::new(Mutex::new(monitor));
    let mon_poll = Arc::clone(&monitor);
    client.set_user_monitor(Box::new(move || {
        mon_poll.lock().unwrap_or_else(|e| e.into_inner()).drain()
    }));

    // Interactive confirmation dialog handler with 240x108 target crop preview and 400ms settle guard.
    let shared_c = Arc::clone(shared);
    let notify_c = Arc::clone(notify);
    let mon_confirm = Arc::clone(&monitor);
    let is_private_scope = target.is_some();
    if let Some(ov_anchor) = overlay_opt.clone() {
        client.set_confirm_anchor_handler(Box::new(move |info| match info {
            Some((req, Some((gx, gy, region)))) => {
                let clip_rect = if is_private_scope {
                    Some(crate::overlay::OverlayRect {
                        x: region[0],
                        y: region[1],
                        w: region[2],
                        h: region[3],
                    })
                } else {
                    None
                };
                ov_anchor.set_confirm_anchor(Some(crate::overlay::ConfirmAnchor {
                    confirm_id: req.confirm_id.clone(),
                    x: gx,
                    y: gy,
                    summary: req.summary.clone(),
                    clip_rect,
                }));
            }
            Some(_) | None => ov_anchor.set_confirm_anchor(None),
        }));
    }
    client.set_confirm_preview_handler(Box::new(move |req, preview| {
        if shared_c.stop_requested.load(Ordering::SeqCst) {
            return false;
        }
        let preview_data_url =
            preview.and_then(|(jpeg_bytes, tx, ty)| build_confirm_preview_data_url(jpeg_bytes, *tx, *ty));
        let (tx, rx) = mpsc::channel::<bool>();
        *shared_c.pending_confirm.lock().unwrap_or_else(|e| e.into_inner()) = Some((req.confirm_id.clone(), tx));
        notify_c(UiEvent::ConfirmNeeded {
            confirm_id: req.confirm_id.clone(),
            summary: req.summary.clone(),
            countdown_s: req.countdown_s,
            preview_data_url,
            settle_ms: 400,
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

    // Send user-configured local session memory (never logged) as untrusted planner context,
    // plus any privacy-safe routing hint (no executable paths or discovered apps).
    let mut mem_parts: Vec<String> = Vec::new();
    if let Some(mem_path) = config::session_memory_path() {
        let mem_text = config::load_session_memory_from(&mem_path);
        if !mem_text.is_empty() {
            mem_parts.push(mem_text);
        }
    }
    if let Some(hint) = routing_hint {
        let mut details: Vec<String> = Vec::new();
        if let Some(app) = hint.display_name.or(hint.app) {
            details.push(format!("app={app}"));
        }
        if let Some(url) = hint.url {
            details.push(format!("url={url}"));
        }
        if let Some(browser) = hint.browser {
            details.push(format!("preferred_browser={browser}"));
        }
        if !details.is_empty() {
            mem_parts.push(format!("Routing hint: {}", details.join(", ")));
        }
    }
    if !mem_parts.is_empty() {
        let _ = client.set_memory(&mem_parts.join("\n"));
    }

    // Enforce ~/.wingsuit/client-consent.json disclosure prompt before sending the first frame.
    let speech_out_enabled = app_cfg.speech_output;
    let lookup_base = |vendor: &str| lookup_configured_base_url(vendor, &app_cfg);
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
    let outcome: String;
    let mut summary = String::new();
    let mut last_error: Option<String> = None;
    let mut saw_say = false;

    client.capture_once()?;
    client.send_text(trimmed)?;

    let budget = Duration::from_secs(180);
    let mut last_frame = Instant::now();
    loop {
        if shared.stop_requested.load(Ordering::SeqCst) {
            let _ = client.stop_by_user();
            outcome = "stopped".into();
            summary = "Stopped by user".into();
            break;
        }
        if shared.memory_clear_pending.swap(false, Ordering::SeqCst) {
            let _ = client.set_memory("");
        }
        if started.elapsed() >= budget {
            let _ = client.stop_by_user();
            outcome = "stopped".into();
            summary = "Task timed out".into();
            break;
        }
        if matches!(client.poll_user()?, Decision::KillAll) {
            outcome = "stopped".into();
            summary = "Stopped (Esc pressed twice)".into();
            break;
        }
        let event = client.pump(Duration::from_millis(60))?;
        if speech_out_enabled {
            for chunk in client.take_voice_out() {
                notify(UiEvent::VoiceOutAudio {
                    pcm_b64: b64_encode(&chunk),
                });
            }
        } else {
            let _ = client.take_voice_out();
        }
        // Sync new command results into step timeline.
        if client.results.len() > seen_results {
            for r in &client.results[seen_results..] {
                let (status, detail) = if r.ok {
                    let obs = r.observed.as_ref();
                    let via = obs.and_then(|v| v.get("via")).and_then(|v| v.as_str()).unwrap_or("ok");
                    let detail = if let Some(opened) = obs.and_then(|v| v.get("opened_app")).and_then(|v| v.as_str()) {
                        format!("{via} ({opened})")
                    } else if let Some(kind) = obs.and_then(|v| v.get("open")).and_then(|v| v.as_str()) {
                        format!("{via} ({kind})")
                    } else {
                        via.to_string()
                    };
                    ("done".to_string(), detail)
                } else {
                    ("failed".to_string(), r.error.clone().unwrap_or_default())
                };
                // Only emit a click ripple when execution actually verified real input delivery.
                if r.ok
                    && let Some(ov) = overlay_opt.as_ref()
                    && let Some(via) = r.observed.as_ref().and_then(|v| v.get("via")).and_then(|v| v.as_str())
                    && via != "dry-run"
                    && via != "noop"
                    && via != "overlay"
                    && let Some(step) = steps.iter().find(|s| s.cmd_id == r.cmd_id)
                    && let Ok(parsed) = wingsuit_client_core::lines::parse(&step.line)
                    && let Some((px, py)) = parsed.point()
                    && let Some(m) = client.mapping_for(None)
                    && let Some((gx, gy)) = crate::overlay::frame_to_screen(px as f64, py as f64, &m)
                {
                    let clip = if is_private_scope {
                        Some(crate::overlay::OverlayRect {
                            x: m.region[0],
                            y: m.region[1],
                            w: m.region[2],
                            h: m.region[3],
                        })
                    } else {
                        None
                    };
                    ov.trigger_ripple(gx, gy, clip);
                }
                if let Some(step) = steps.iter_mut().find(|s| s.cmd_id == r.cmd_id) {
                    step.status = status;
                    step.detail = detail;
                }
            }
            seen_results = client.results.len();
            notify(UiEvent::StepsUpdated { steps: steps.clone() });
        }
        if client.stopped() {
            outcome = "stopped".into();
            summary = "Stopped (Esc pressed twice)".into();
            break;
        }
        if let Some(ev) = event {
            match ev {
                BrainEvent::SafetyStarted(s) => {
                    if let Some(ov) = overlay_opt.as_ref()
                        && let Some((gx, gy, region)) = client.pending_target_global(Some(&s.cmd_id))
                    {
                        let clip = if is_private_scope {
                            region.map(|r| crate::overlay::OverlayRect {
                                x: r[0],
                                y: r[1],
                                w: r[2],
                                h: r[3],
                            })
                        } else {
                            None
                        };
                        ov.set_cursor(Some(crate::overlay::CursorCompanion {
                            x: gx,
                            y: gy,
                            label: None,
                            color: crate::overlay::COLOR_CANOPY,
                            clip_rect: clip,
                        }));
                    }
                }
                BrainEvent::SafetyFinished(s) => {
                    if (s.withdrawn == Some(true) || s.outcome.as_deref() == Some("block"))
                        && let Some(ov) = overlay_opt.as_ref()
                    {
                        ov.set_cursor(None);
                    }
                }
                BrainEvent::InkDraw(ink) => {
                    if let Some(ov) = overlay_opt.as_ref() {
                        let m = client.mapping_for(None);
                        let clip = if is_private_scope {
                            m.map(|mm| crate::overlay::OverlayRect {
                                x: mm.region[0],
                                y: mm.region[1],
                                w: mm.region[2],
                                h: mm.region[3],
                            })
                        } else {
                            None
                        };
                        let raw_opt = match ink.shape.as_str() {
                            "clear" => Some("clear".to_string()),
                            "circle" => Some(format!(
                                "circle {} {} {}",
                                ink.params.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                ink.params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                ink.params.get("r").and_then(|v| v.as_f64()).unwrap_or(20.0),
                            )),
                            "rect" => Some(format!(
                                "highlight {} {} {} {}",
                                ink.params.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                ink.params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                ink.params.get("w").and_then(|v| v.as_f64()).unwrap_or(40.0),
                                ink.params.get("h").and_then(|v| v.as_f64()).unwrap_or(30.0),
                            )),
                            "arrow" | "line" => Some(format!(
                                "{} {} {} {} {}",
                                ink.shape,
                                ink.params.get("x1").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                ink.params.get("y1").and_then(|v| v.as_f64()).unwrap_or(0.0),
                                ink.params.get("x2").and_then(|v| v.as_f64()).unwrap_or(80.0),
                                ink.params.get("y2").and_then(|v| v.as_f64()).unwrap_or(80.0),
                            )),
                            "text" => ink.params.get("text").and_then(|v| v.as_str()).map(|t| {
                                format!(
                                    "label {} {} \"{}\"",
                                    ink.params.get("x").and_then(|v| v.as_f64()).unwrap_or(40.0),
                                    ink.params.get("y").and_then(|v| v.as_f64()).unwrap_or(40.0),
                                    t.replace('"', "'")
                                )
                            }),
                            _ => None,
                        };
                        if let Some(raw_line) = raw_opt {
                            let _ = ov.apply_draw_line("ink", &raw_line, m.as_ref(), None, clip);
                        }
                    }
                }
                BrainEvent::Label(l) => {
                    notify(UiEvent::StatusLabel { label: l.label });
                }
                BrainEvent::Say(s) => {
                    saw_say = true;
                    summary = s.text.clone();
                    if speech_out_enabled {
                        shared.speak_text(&s.text, &app_cfg);
                    }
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
                    "done" | "stopped" => {
                        let (ok, msg) = classify_task_outcome(
                            mode,
                            t.state.as_str(),
                            &t.title,
                            &steps,
                            last_error.as_deref(),
                            saw_say,
                            &summary,
                        );
                        landed = ok;
                        outcome = determine_outcome_kind(ok, t.state.as_str(), &steps, last_error.as_deref()).into();
                        summary = msg;
                        break;
                    }
                    _ => {}
                },
                BrainEvent::Error(e) => {
                    notify(UiEvent::LogLine {
                        line: format!("{}: {}", e.code, e.message),
                    });
                    last_error = Some(e.message.clone());
                    if matches!(e.code.as_str(), "missing_key" | "dry_run_only") {
                        outcome = "failed".into();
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
        outcome: outcome.clone(),
        summary: summary.clone(),
        steps,
    };
    let history = match config::history_path() {
        Some(p) => config::append_history_to(&p, hist_item).unwrap_or_else(|_| load_history()),
        None => load_history(),
    };
    notify(UiEvent::TaskFinished {
        landed,
        outcome,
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

fn is_done_step(line: &str) -> bool {
    let verb = line.split_whitespace().next().unwrap_or("");
    verb.eq_ignore_ascii_case("done") || verb.eq_ignore_ascii_case("finish")
}

fn is_non_action_step(line: &str) -> bool {
    let verb = line.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    matches!(
        verb.as_str(),
        "done" | "finish" | "say" | "note" | "task" | "wait" | "inspect"
    )
}

pub(crate) fn determine_outcome_kind(
    ok: bool,
    task_state: &str,
    steps: &[StepRecord],
    last_error: Option<&str>,
) -> &'static str {
    if ok {
        return "done";
    }
    let has_failed_step = steps.iter().any(|s| s.status == "failed");
    let has_err = last_error.is_some_and(|e| !e.trim().is_empty());
    if task_state == "stopped" && !has_failed_step && !has_err {
        "stopped"
    } else {
        "failed"
    }
}

pub(crate) fn classify_task_outcome(
    mode: Mode,
    task_state: &str,
    task_title: &str,
    steps: &[StepRecord],
    last_error: Option<&str>,
    saw_say: bool,
    current_summary: &str,
) -> (bool, String) {
    let failed_detail = steps.iter().rfind(|s| s.status == "failed").map(|s| {
        if s.detail.trim().is_empty() {
            format!("Step failed: {}", s.line)
        } else {
            s.detail.clone()
        }
    });
    let clean_err = last_error.map(str::trim).filter(|s| !s.is_empty());

    if task_state == "stopped" {
        let msg = clean_err
            .map(str::to_string)
            .or(failed_detail)
            .or_else(|| (!current_summary.trim().is_empty()).then(|| current_summary.to_string()))
            .unwrap_or_else(|| "Stopped".into());
        return (false, msg);
    }

    if task_state == "done" {
        if let Some(err) = clean_err {
            return (false, err.to_string());
        }
        if let Some(last_fail_idx) = steps.iter().rposition(|s| s.status == "failed") {
            let recovered = steps[last_fail_idx + 1..]
                .iter()
                .any(|s| s.status == "done" && !is_non_action_step(&s.line));
            if !recovered {
                return (
                    false,
                    failed_detail.unwrap_or_else(|| "Task failed to execute step cleanly.".into()),
                );
            }
        }
        let has_done = steps.iter().any(|s| is_done_step(&s.line));
        let has_action_done = steps.iter().any(|s| s.status == "done" && !is_non_action_step(&s.line));
        if mode != Mode::Guide && saw_say && !has_done && !has_action_done {
            let q = if current_summary.trim().is_empty() {
                "Waiting for your answer.".to_string()
            } else {
                format!("Needs your input: {}", current_summary.trim())
            };
            return (false, q);
        }
        let msg = if current_summary.trim().is_empty() {
            format!("Finished: {task_title}")
        } else {
            current_summary.to_string()
        };
        return (true, msg);
    }

    (false, current_summary.to_string())
}

fn normalize_or_default(req: Option<&str>, current: &str, default_val: &str) -> Result<String, String> {
    match req.map(str::trim) {
        Some(raw) if !raw.is_empty() => hotkey::normalize_hotkey(raw),
        Some(_) => Ok(default_val.to_string()),
        None => {
            if current.trim().is_empty() {
                Ok(default_val.to_string())
            } else {
                Ok(current.to_string())
            }
        }
    }
}

pub(crate) fn lookup_configured_base_url(vendor: &str, cfg: &AppConfig) -> Option<String> {
    disclosure::env_base_url(vendor).or_else(|| {
        let raw = match vendor {
            "openai-compatible" => cfg.openai_compatible_base_url.as_str(),
            "ollama" => cfg.ollama_base_url.as_str(),
            "lmstudio" => cfg.lmstudio_base_url.as_str(),
            "whisper-local" => cfg.whisper_local_base_url.as_str(),
            _ => "",
        };
        (!raw.trim().is_empty()).then(|| raw.trim().to_string())
    })
}

fn resolve_python_for_stt() -> Option<(PathBuf, bool)> {
    if let Ok(p) = std::env::var("WINGSUIT_PYTHON")
        && !p.trim().is_empty()
    {
        let pb = PathBuf::from(p.trim());
        if pb.is_file() {
            return Some((pb, false));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(py) = brain::bundled_python(&exe)
    {
        return Some((py, true));
    }
    if let Ok(cwd) = std::env::current_dir() {
        for dir in cwd.ancestors().take(3) {
            let cand = dir.join(".venv").join("Scripts").join("python.exe");
            if cand.is_file() {
                return Some((cand, false));
            }
        }
    }
    None
}

struct TranscriptOutcome {
    text: String,
    is_final: bool,
    is_stop: bool,
    auto_run: bool,
    local: bool,
    error: Option<String>,
    interpreted: Option<serde_json::Value>,
    transliterated: bool,
    note: Option<String>,
}

struct SttDaemon {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

fn stt_daemon_slot() -> &'static Mutex<Option<SttDaemon>> {
    static SLOT: std::sync::OnceLock<Mutex<Option<SttDaemon>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn try_transcribe_via_daemon(
    pcm_b64: &str,
    sample_rate: u32,
    stt_spec: &str,
    stt_lang: &str,
) -> Option<serde_json::Value> {
    use std::io::BufRead;

    let mut guard = stt_daemon_slot().lock().unwrap_or_else(|e| e.into_inner());
    let needs_spawn = match guard.as_mut() {
        Some(d) => d.child.try_wait().ok().flatten().is_some(),
        None => true,
    };
    if needs_spawn {
        let (python, isolated) = resolve_python_for_stt()?;
        let mut cmd = Command::new(&python);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if isolated {
            cmd.arg("-I");
        }
        cmd.args(["-B", "-m", "wingsuit.audio", "--rate", "24000", "--daemon"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in creds::brain_env() {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().ok()?;
        let stdin = child.stdin.take()?;
        let stdout = std::io::BufReader::new(child.stdout.take()?);
        *guard = Some(SttDaemon { child, stdin, stdout });
    }
    let daemon = guard.as_mut()?;
    let req = serde_json::json!({
        "pcm_b64": pcm_b64,
        "rate": sample_rate,
        "stt": stt_spec,
        "stt_language": stt_lang,
    });
    let mut line = serde_json::to_string(&req).ok()?;
    line.push('\n');
    if daemon.stdin.write_all(line.as_bytes()).is_err() || daemon.stdin.flush().is_err() {
        let _ = daemon.child.kill();
        *guard = None;
        return None;
    }
    let mut resp = String::new();
    match daemon.stdout.read_line(&mut resp) {
        Ok(n) if n > 0 => serde_json::from_str::<serde_json::Value>(resp.trim()).ok(),
        _ => {
            let _ = daemon.child.kill();
            *guard = None;
            None
        }
    }
}

struct SttOptions<'a> {
    is_final: bool,
    auto_run: bool,
    sample_rate: u32,
    allow_dictation: bool,
    consent_path: Option<&'a std::path::Path>,
}

fn transcribe_audio_pcm_with(
    pcm_b64: &str,
    opts: SttOptions<'_>,
    app_cfg: &AppConfig,
    shared: &Arc<SharedControls>,
    notify: &Arc<impl Fn(UiEvent) + Send + Sync + 'static + ?Sized>,
) -> TranscriptOutcome {
    let SttOptions {
        is_final,
        auto_run,
        sample_rate,
        allow_dictation,
        consent_path,
    } = opts;
    let make_err = |msg: String| TranscriptOutcome {
        text: String::new(),
        is_final,
        is_stop: false,
        auto_run: false,
        local: true,
        error: Some(msg),
        interpreted: None,
        transliterated: false,
        note: None,
    };

    let pcm = match b64_decode(pcm_b64) {
        Ok(bytes) => bytes,
        Err(e) => return make_err(format!("Invalid audio buffer: {e}")),
    };
    if pcm.is_empty() {
        return TranscriptOutcome {
            text: String::new(),
            is_final,
            is_stop: false,
            auto_run: false,
            local: true,
            error: None,
            interpreted: None,
            transliterated: false,
            note: None,
        };
    }

    // 100% local offline fast path: Windows native `System.Speech.Recognition` (SAPI).
    // Zero cloud API calls, zero API key, zero HTTP 429 quota limits, ~20-100ms steady-state.
    if app_cfg.stt.starts_with("windows-native") {
        return match win::sapi_stt::transcribe_pcm_offline(&pcm, sample_rate, &app_cfg.wake_phrase, allow_dictation) {
            Ok(res) => {
                notify(UiEvent::LogLine {
                    line: format!(
                        "[timing] stt_total_ms={} stt_api_ms=0.0 backend=windows-native:sapi peak={} dur_ms={} gram={} conf={:.2} text={:?}",
                        res.stt_ms, res.peak, res.dur_ms, res.grammar, res.confidence, res.text
                    ),
                });
                TranscriptOutcome {
                    text: res.text,
                    is_final,
                    is_stop: res.is_stop,
                    auto_run,
                    local: true,
                    error: None,
                    interpreted: None,
                    transliterated: false,
                    note: None,
                }
            }
            Err(e) => make_err(format!("Local offline STT error: {e}")),
        };
    }

    let lookup = |v: &str| lookup_configured_base_url(v, app_cfg);
    if let Some(recipient) = disclosure::recipient(&app_cfg.stt, &lookup) {
        let recipients = vec![recipient];
        let shared_d = Arc::clone(shared);
        let notify_d = Arc::clone(notify);
        let mut gate = consent::Gate::new(
            consent_path.map(|p| p.to_path_buf()),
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
        if let Err(e) = gate.check(&recipients, &mut |_| {}) {
            return make_err(e);
        }
    }

    let t_stt_start = Instant::now();
    // Fast path: reuse warm persistent Python STT daemon (0ms cold start + TLS keep-alive).
    // Only bypass daemon in unit tests using explicit fake consent_path isolation or if daemon unavailable.
    let val = if consent_path.is_none() || consent_path == consent::default_path().as_deref() {
        try_transcribe_via_daemon(pcm_b64, sample_rate, &app_cfg.stt, app_cfg.stt_language.trim())
    } else {
        None
    };
    let val = match val {
        Some(v) => v,
        None => {
            let Some((python, isolated)) = resolve_python_for_stt() else {
                return make_err("Speech-to-text requires the bundled Python brain or WINGSUIT_PYTHON.".into());
            };
            let mut cmd = Command::new(&python);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            if isolated {
                cmd.arg("-I");
            }
            let sr_str = sample_rate.to_string();
            cmd.args(["-B", "-m", "wingsuit.audio", "--rate", &sr_str, "--stt"])
                .arg(&app_cfg.stt);
            if !app_cfg.stt_language.trim().is_empty() {
                cmd.args(["--stt-language", app_cfg.stt_language.trim()]);
            }
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            for (k, v) in creds::brain_env() {
                cmd.env(k, v);
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => return make_err(format!("Cannot run speech transcriber: {e}")),
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&pcm);
            }
            let output = match child.wait_with_output() {
                Ok(o) => o,
                Err(e) => return make_err(format!("Speech transcriber failed: {e}")),
            };
            if !output.status.success() {
                let err_s = String::from_utf8_lossy(&output.stderr);
                let short: String = err_s.trim().chars().take(180).collect();
                return make_err(if short.is_empty() {
                    "Speech transcription failed.".into()
                } else {
                    short
                });
            }
            let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
                return make_err("Invalid response from speech transcriber.".into());
            };
            parsed
        }
    };
    let total_stt_ms = t_stt_start.elapsed().as_millis();
    let api_stt_ms = val.get("stt_ms").and_then(|v| v.as_f64()).unwrap_or(0.0);
    notify(UiEvent::LogLine {
        line: format!(
            "[timing] stt_total_ms={total_stt_ms} stt_api_ms={api_stt_ms:.1} backend={}",
            app_cfg.stt
        ),
    });
    let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if !ok {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Speech transcription failed.")
            .to_string();
        return make_err(msg);
    }
    TranscriptOutcome {
        text: val.get("text").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        is_final,
        is_stop: val.get("stop").and_then(|v| v.as_bool()).unwrap_or(false),
        auto_run,
        local: val.get("local").and_then(|v| v.as_bool()).unwrap_or(false),
        error: None,
        interpreted: val.get("interpreted").cloned(),
        transliterated: val.get("transliterated").and_then(|v| v.as_bool()).unwrap_or(false),
        note: val.get("note").and_then(|v| v.as_str()).map(str::to_string),
    }
}

pub(crate) fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 63] as char);
        out.push(TABLE[(n >> 12) & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 { TABLE[n & 63] as char } else { '=' });
    }
    out
}

pub(crate) fn b64_decode(raw: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = raw.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err("Invalid base64 length".into());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("Invalid base64 character".into()),
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 || chunk[0] == b'=' || chunk[1] == b'=' || (pad == 2 && chunk[2] != b'=') {
            return Err("Invalid base64 padding".into());
        }
        let c0 = val(chunk[0])? as u32;
        let c1 = val(chunk[1])? as u32;
        let c2 = if chunk[2] == b'=' { 0 } else { val(chunk[2])? as u32 };
        let c3 = if chunk[3] == b'=' { 0 } else { val(chunk[3])? as u32 };
        let n = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

pub(crate) fn capabilities_for_vendor(vendor: &str) -> ProviderCapabilities {
    match vendor {
        "openrouter" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: false,
            local: false,
            vision_probe_supported: true,
            note: "Supports cloud vision planners & structured safety checks; pair with OpenAI/Gemini/local Whisper for STT.".into(),
        },
        "openai" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: true,
            local: false,
            vision_probe_supported: true,
            note: "Full planner, Decisions API (gpt-6-luna), and Whisper/Transcribe STT support.".into(),
        },
        "anthropic" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: false,
            local: false,
            vision_probe_supported: true,
            note: "Supports vision planner & structured safety checks; no native audio STT.".into(),
        },
        "gemini" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: true,
            local: false,
            vision_probe_supported: true,
            note: "Supports Gemini vision planner, Decisions API, and inline WAV transcription.".into(),
        },
        "deepseek" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: true,
            local: false,
            vision_probe_supported: false,
            note: "Supports planner, structured checks, and DeepSeek ASR (<=120s). Vision depends on model.".into(),
        },
        "ollama" | "lmstudio" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: false,
            local: true,
            vision_probe_supported: true,
            note: "Local loopback inference; requires a vision-capable local model and local STT for private voice.".into(),
        },
        "openai-compatible" | "omniroute" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: true,
            local: false,
            vision_probe_supported: true,
            note: "OpenAI-compatible router/endpoint; /models discovery & vision check verify actual model support.".into(),
        },
        "fake" => ProviderCapabilities {
            planner: true,
            decider: true,
            stt: true,
            local: true,
            vision_probe_supported: false,
            note: "Dry-run scripted demo provider only (offline, never clicks or sends data).".into(),
        },
        _ => ProviderCapabilities {
            planner: true,
            decider: false,
            stt: false,
            local: false,
            vision_probe_supported: false,
            note: "Custom vendor.".into(),
        },
    }
}

pub(crate) fn parse_vision_reply(body: &[u8]) -> Result<bool, String> {
    let val: serde_json::Value = serde_json::from_slice(body).map_err(|e| format!("Invalid vision JSON: {e}"))?;
    let mut text = String::new();
    if let Some(s) = val
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|m| m.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
    {
        text = s.to_string();
    } else if let Some(s) = val
        .get("content")
        .and_then(|c| c.get(0))
        .and_then(|p| p.get("text"))
        .and_then(|t| t.as_str())
    {
        text = s.to_string();
    } else if let Some(s) = val
        .get("candidates")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.get(0))
        .and_then(|p| p.get("text"))
        .and_then(|t| t.as_str())
    {
        text = s.to_string();
    } else if let Some(s) = val
        .get("output")
        .and_then(|o| o.get(0))
        .and_then(|o| o.get("content"))
        .and_then(|c| c.get(0))
        .and_then(|p| p.get("text"))
        .and_then(|t| t.as_str())
    {
        text = s.to_string();
    }
    let lower = text.to_ascii_lowercase();
    Ok(lower.contains("red") && lower.contains("blue"))
}

fn scrub_secret(text: &str, secret: Option<&str>) -> String {
    match secret.filter(|s| !s.is_empty()) {
        Some(s) => text.replace(s, "[REDACTED]"),
        None => text.to_string(),
    }
}

/// Build individual `"Name: Value"` header lines for `WinHttpAddRequestHeaders`.
/// WinHTTP returns `ERROR_INVALID_PARAMETER` (`0x80070057`) when multiple headers
/// are combined in one call with `WINHTTP_ADDREQ_FLAG_REPLACE`, so callers must
/// add each returned line separately. Rejects CR/LF/NUL injection characters.
pub(crate) fn build_winhttp_header_lines(
    has_body: bool,
    extra_headers: &[(&str, String)],
) -> Result<Vec<String>, String> {
    let mut lines = vec!["Accept: application/json".to_string()];
    if has_body {
        lines.push("Content-Type: application/json".to_string());
    }
    for (k, v) in extra_headers {
        let name = k.trim();
        let val = v.trim();
        if name.is_empty() || name.chars().any(|c| c == '\r' || c == '\n' || c == '\0' || c == ':') {
            return Err("Invalid HTTP header name.".into());
        }
        if val.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
            return Err(format!("Invalid control character in HTTP header '{name}'."));
        }
        lines.push(format!("{name}: {val}"));
    }
    Ok(lines)
}

#[cfg(windows)]
fn http_json(
    method: &str,
    url: &str,
    extra_headers: &[(&str, String)],
    body: Option<&[u8]>,
    secret_to_scrub: Option<&str>,
) -> Result<(u32, Vec<u8>), String> {
    use std::ffi::c_void;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpenRequest,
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

    let parsed = config::parse_http_url(url)?;
    let is_loopback = parsed.host.eq_ignore_ascii_case("localhost")
        || parsed
            .host
            .trim_matches(|c| c == '[' || c == ']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    let session_ptr = crate::win::http::shared_session(is_loopback)?;
    let host_w = HSTRING::from(parsed.host.trim_matches(|c| c == '[' || c == ']'));
    let verb_w = HSTRING::from(method);
    let path_str = if parsed.base_path.is_empty() {
        "/".to_string()
    } else {
        parsed.base_path.clone()
    };
    let path_w = HSTRING::from(path_str);

    // SAFETY: shared WinHTTP session handle stays alive for process lifetime; connect/request
    // handles are managed via HandleGuard and pointers remain valid during synchronous calls.
    unsafe {
        let connect = HandleGuard(WinHttpConnect(session_ptr, &host_w, parsed.port, 0));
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
        let _ = WinHttpSetTimeouts(request.0, 5000, 5000, 8000, 20000);

        let header_lines = build_winhttp_header_lines(body.is_some(), extra_headers)?;
        for line in &header_lines {
            let line_utf16: Vec<u16> = line.encode_utf16().collect();
            WinHttpAddRequestHeaders(
                request.0,
                &line_utf16,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
            .map_err(|e| scrub_secret(&format!("WinHttpAddRequestHeaders failed: {e}"), secret_to_scrub))?;
        }

        let (opt_ptr, opt_len) = match body {
            Some(b) if !b.is_empty() => (Some(b.as_ptr() as *const c_void), b.len() as u32),
            _ => (None, 0),
        };
        WinHttpSendRequest(request.0, None, opt_ptr, opt_len, opt_len, 0)
            .map_err(|e| scrub_secret(&format!("Request failed: {e}"), secret_to_scrub))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| scrub_secret(&format!("Response failed: {e}"), secret_to_scrub))?;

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
        let mut resp_body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut read: u32 = 0;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read)
                .map_err(|e| format!("HTTP body read failed: {e}"))?;
            if read == 0 {
                break;
            }
            let take = (read as usize).min(MAX_BODY.saturating_sub(resp_body.len()));
            resp_body.extend_from_slice(&chunk[..take]);
            if resp_body.len() >= MAX_BODY {
                break;
            }
        }
        Ok((status, resp_body))
    }
}

fn vendor_key_account(vendor: &str) -> Option<&'static str> {
    match vendor {
        "openai" => Some("OPENAI_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "gemini" => Some("GEMINI_API_KEY"),
        "openrouter" => Some("OPENROUTER_API_KEY"),
        "deepseek" => Some("DEEPSEEK_API_KEY"),
        "ollama" => Some("OLLAMA_API_KEY"),
        "omniroute" => Some("OMNIROUTE_API_KEY"),
        "openai-compatible" | "lmstudio" => Some("OPENAI_COMPATIBLE_API_KEY"),
        _ => None,
    }
}

fn resolve_local_vendor_base_url(vendor: &str, cfg: &AppConfig) -> Option<String> {
    let url = match vendor {
        "ollama" => {
            let v = cfg.ollama_base_url.trim();
            if v.is_empty() {
                config::DEFAULT_OLLAMA_BASE_URL.to_string()
            } else {
                v.trim_end_matches('/').to_string()
            }
        }
        "lmstudio" => {
            let v = cfg.lmstudio_base_url.trim();
            if v.is_empty() {
                config::DEFAULT_LMSTUDIO_BASE_URL.to_string()
            } else {
                v.trim_end_matches('/').to_string()
            }
        }
        "omniroute" => {
            if let Ok(env_u) = std::env::var("WINGSUIT_OMNIROUTE_BASE_URL")
                && !env_u.trim().is_empty()
            {
                env_u.trim().trim_end_matches('/').to_string()
            } else if !cfg.omniroute_base_url.trim().is_empty() {
                cfg.omniroute_base_url.trim().trim_end_matches('/').to_string()
            } else {
                config::DEFAULT_OMNIROUTE_BASE_URL.to_string()
            }
        }
        "openai-compatible" => {
            if let Ok(env_u) = std::env::var("WINGSUIT_OPENAI_COMPATIBLE_BASE_URL")
                && !env_u.trim().is_empty()
            {
                env_u.trim().trim_end_matches('/').to_string()
            } else if !cfg.openai_compatible_base_url.trim().is_empty() {
                cfg.openai_compatible_base_url.trim().trim_end_matches('/').to_string()
            } else {
                config::DEFAULT_OPENAI_COMPATIBLE_BASE_URL.to_string()
            }
        }
        _ => return None,
    };
    Some(url)
}

pub(crate) fn loopback_discovery_target(cfg: &AppConfig) -> Option<(String, String, Option<&'static str>)> {
    let raw_vendor = cfg.provider.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    let vendor = if matches!(
        raw_vendor.as_str(),
        "openai-compatible" | "omniroute" | "ollama" | "lmstudio"
    ) {
        raw_vendor
    } else if !cfg.openai_compatible_base_url.trim().is_empty()
        && config::is_loopback_url(&cfg.openai_compatible_base_url)
    {
        "openai-compatible".to_string()
    } else {
        return None;
    };
    let base_url = resolve_local_vendor_base_url(&vendor, cfg)?;
    if !config::is_loopback_url(&base_url) {
        return None;
    }
    Some((vendor.clone(), base_url, vendor_key_account(&vendor)))
}

#[cfg(windows)]
fn maybe_discover_loopback_models<F: Fn(UiEvent) + Send + Sync + 'static>(cfg: &AppConfig, notify: &Arc<F>) {
    let Some((vendor, base_url, key_account)) = loopback_discovery_target(cfg) else {
        return;
    };
    let notify_t = Arc::clone(notify);
    std::thread::spawn(move || {
        let secret = key_account.and_then(creds::value_for);
        match fetch_compat_models(&base_url, secret.as_deref()) {
            Ok(models) => notify_t(UiEvent::CompatModels {
                vendor,
                base_url,
                models,
                error: None,
            }),
            Err(err) => notify_t(UiEvent::CompatModels {
                vendor,
                base_url,
                models: Vec::new(),
                error: Some(err),
            }),
        }
    });
}

#[cfg(not(windows))]
fn maybe_discover_loopback_models<F: Fn(UiEvent) + Send + Sync + 'static>(_cfg: &AppConfig, _notify: &Arc<F>) {}

#[cfg(windows)]
pub(crate) fn fetch_compat_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<String>, String> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let mut headers = Vec::new();
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        headers.push(("Authorization", format!("Bearer {key}")));
    }
    let (status, body) = http_json("GET", &url, &headers, None, api_key)?;
    if status >= 400 {
        let preview = scrub_secret(&String::from_utf8_lossy(&body), api_key);
        let short: String = preview.chars().take(180).collect();
        return Err(format!("HTTP {status} from /models: {short}"));
    }
    parse_models_response(&body)
}

#[cfg(not(windows))]
pub(crate) fn fetch_compat_models(_base_url: &str, _api_key: Option<&str>) -> Result<Vec<String>, String> {
    Err("Model fetch is only implemented on Windows".into())
}

fn test_provider_connection(vendor_raw: &str, model: &str, override_base: Option<&str>, check_vision: bool) -> UiEvent {
    let vendor = vendor_raw.trim().to_ascii_lowercase();
    let mut caps = capabilities_for_vendor(&vendor);
    let cfg = load_app_config();

    if vendor == "fake" {
        return UiEvent::ProviderTested {
            vendor,
            model: model.to_string(),
            base_url: String::new(),
            ok: true,
            auth_ok: Some(true),
            vision_ok: None,
            models: vec!["demo".into()],
            capabilities: caps,
            message: "Demo provider ready (dry-run only).".into(),
        };
    }

    let effective_base = match override_base.map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => u.trim_end_matches('/').to_string(),
        None => match vendor.as_str() {
            "openai" => "https://api.openai.com/v1".into(),
            "anthropic" => "https://api.anthropic.com/v1".into(),
            "gemini" => "https://generativelanguage.googleapis.com/v1beta".into(),
            "openrouter" => "https://openrouter.ai/api/v1".into(),
            "deepseek" => "https://api.deepseek.com".into(),
            "omniroute" => {
                if !cfg.omniroute_base_url.trim().is_empty() {
                    cfg.omniroute_base_url.clone()
                } else {
                    config::DEFAULT_OMNIROUTE_BASE_URL.into()
                }
            }
            "ollama" => {
                if !cfg.ollama_base_url.trim().is_empty() {
                    cfg.ollama_base_url.clone()
                } else {
                    config::DEFAULT_OLLAMA_BASE_URL.into()
                }
            }
            "lmstudio" => {
                if !cfg.lmstudio_base_url.trim().is_empty() {
                    cfg.lmstudio_base_url.clone()
                } else {
                    config::DEFAULT_LMSTUDIO_BASE_URL.into()
                }
            }
            _ => resolve_compat_base_url(None),
        },
    };
    caps.local = config::is_loopback_url(&effective_base);

    let key_account = vendor_key_account(&vendor);
    let secret = if vendor == "omniroute" {
        creds::value_for("OMNIROUTE_API_KEY").or_else(|| creds::value_for("OPENAI_COMPATIBLE_API_KEY"))
    } else {
        key_account.and_then(creds::value_for)
    };

    #[cfg(not(windows))]
    {
        return UiEvent::ProviderTested {
            vendor,
            model: model.to_string(),
            base_url: effective_base,
            ok: false,
            auth_ok: None,
            vision_ok: None,
            models: Vec::new(),
            capabilities: caps,
            message: "Provider test is only implemented on Windows.".into(),
        };
    }

    #[cfg(windows)]
    {
        let mut headers: Vec<(&str, String)> = Vec::new();
        if let Some(k) = secret.as_deref() {
            match vendor.as_str() {
                "anthropic" => {
                    headers.push(("x-api-key", k.to_string()));
                    headers.push(("anthropic-version", "2023-06-01".to_string()));
                }
                "gemini" => headers.push(("x-goog-api-key", k.to_string())),
                _ => headers.push(("Authorization", format!("Bearer {k}"))),
            }
        } else if vendor == "anthropic" {
            headers.push(("anthropic-version", "2023-06-01".to_string()));
        }

        let models_url = format!("{effective_base}/models");
        let (status, body) = match http_json("GET", &models_url, &headers, None, secret.as_deref()) {
            Ok(res) => res,
            Err(e) => {
                return UiEvent::ProviderTested {
                    vendor,
                    model: model.to_string(),
                    base_url: effective_base,
                    ok: false,
                    auth_ok: Some(false),
                    vision_ok: None,
                    models: Vec::new(),
                    capabilities: caps,
                    message: format!("Connection failed: {e}"),
                };
            }
        };

        if status == 401 || status == 403 {
            return UiEvent::ProviderTested {
                vendor,
                model: model.to_string(),
                base_url: effective_base,
                ok: false,
                auth_ok: Some(false),
                vision_ok: None,
                models: Vec::new(),
                capabilities: caps,
                message: format!(
                    "Authentication rejected (HTTP {status}). Check API key in Windows Credential Manager."
                ),
            };
        }
        if status >= 400 {
            let preview = scrub_secret(&String::from_utf8_lossy(&body), secret.as_deref());
            let short: String = preview.chars().take(160).collect();
            return UiEvent::ProviderTested {
                vendor,
                model: model.to_string(),
                base_url: effective_base,
                ok: false,
                auth_ok: Some(false),
                vision_ok: None,
                models: Vec::new(),
                capabilities: caps,
                message: format!("Endpoint returned HTTP {status}: {short}"),
            };
        }

        let models = if vendor == "gemini" {
            serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("models").and_then(|m| m.as_array()).cloned())
                .map(|arr| {
                    arr.into_iter()
                        .filter_map(|e| {
                            e.get("name")
                                .and_then(|n| n.as_str())
                                .map(|s| s.trim_start_matches("models/").to_string())
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            parse_models_response(&body).unwrap_or_default()
        };

        let mut vision_ok = None;
        let mut msg = format!("Connected ({} models available).", models.len());
        if check_vision && !model.trim().is_empty() && caps.vision_probe_supported {
            let (vis_url, payload) = if vendor == "anthropic" {
                let b64 = VISION_TEST_PNG_DATA_URL.trim_start_matches("data:image/png;base64,");
                (
                    format!("{effective_base}/messages"),
                    serde_json::json!({
                        "model": model.trim(),
                        "max_tokens": 32,
                        "messages": [{
                            "role": "user",
                            "content": [
                                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": b64 } },
                                { "type": "text", "text": "Name the left color then right color in two words." }
                            ]
                        }]
                    }),
                )
            } else if vendor == "gemini" {
                let b64 = VISION_TEST_PNG_DATA_URL.trim_start_matches("data:image/png;base64,");
                (
                    format!("{effective_base}/models/{}:generateContent", model.trim()),
                    serde_json::json!({
                        "contents": [{
                            "role": "user",
                            "parts": [
                                { "inline_data": { "mime_type": "image/png", "data": b64 } },
                                { "text": "Name the left color then right color in two words." }
                            ]
                        }],
                        "generationConfig": { "maxOutputTokens": 32 }
                    }),
                )
            } else {
                (
                    format!("{effective_base}/chat/completions"),
                    serde_json::json!({
                        "model": model.trim(),
                        "max_tokens": 32,
                        "messages": [{
                            "role": "user",
                            "content": [
                                { "type": "text", "text": "This image has two colors side by side. Name the left color then the right color in two words." },
                                { "type": "image_url", "image_url": { "url": VISION_TEST_PNG_DATA_URL } }
                            ]
                        }]
                    }),
                )
            };
            let body_bytes = serde_json::to_vec(&payload).unwrap_or_default();
            match http_json("POST", &vis_url, &headers, Some(&body_bytes), secret.as_deref()) {
                Ok((vs, vbody)) if vs < 400 => match parse_vision_reply(&vbody) {
                    Ok(true) => {
                        vision_ok = Some(true);
                        msg = format!(
                            "Connected ({} models). Vision verified on {}.",
                            models.len(),
                            model.trim()
                        );
                    }
                    Ok(false) => {
                        vision_ok = Some(false);
                        msg = format!("Connected, but {} failed the red/blue vision test.", model.trim());
                    }
                    Err(e) => {
                        vision_ok = Some(false);
                        msg = format!("Connected; vision check parse error: {e}");
                    }
                },
                Ok((vs, vbody)) => {
                    vision_ok = Some(false);
                    let short: String = scrub_secret(&String::from_utf8_lossy(&vbody), secret.as_deref())
                        .chars()
                        .take(140)
                        .collect();
                    if (vs == 401 || vs == 403) && matches!(vendor.as_str(), "omniroute" | "openai-compatible") {
                        msg = format!(
                            "Gateway accepted your key ({} models), but the upstream provider for '{}' returned HTTP {vs}. Check that provider's key inside {vendor} or choose another model. ({short})",
                            models.len(),
                            model.trim()
                        );
                    } else {
                        msg = format!("Connected, but vision probe returned HTTP {vs}: {short}");
                    }
                }
                Err(e) => {
                    vision_ok = Some(false);
                    msg = format!("Connected, but vision probe failed: {e}");
                }
            }
        }

        UiEvent::ProviderTested {
            vendor,
            model: model.to_string(),
            base_url: effective_base,
            ok: true,
            auth_ok: Some(true),
            vision_ok,
            models,
            capabilities: caps,
            message: msg,
        }
    }
}

fn build_confirm_preview_data_url(jpeg_bytes: &[u8], target_x: f64, target_y: f64) -> Option<String> {
    let codec = win::jpeg::Jpeg::new().ok()?;
    let decoded = codec.decode(jpeg_bytes).ok()?;
    let cropped = crate::frame::crop_preview(
        &decoded,
        target_x,
        target_y,
        crate::frame::CONFIRM_PREVIEW_W,
        crate::frame::CONFIRM_PREVIEW_H,
    );
    let out_jpeg = codec.encode(&cropped).ok()?;
    Some(format!("data:image/jpeg;base64,{}", b64_encode(&out_jpeg)))
}

fn rfc3339_utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Howard Hinnant civil_from_days algorithm (zero dependencies).
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn write_windows_readiness(cfg: &AppConfig, uia_ready: bool, brain_status: &str, hotkeys: &HotkeysState) {
    let Some(path) = config::readiness_path() else {
        return;
    };
    let app_path = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "wingsuit-app.exe".into());
    let vendor = cfg.provider.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    let model_key = if let Some(acc) = vendor_key_account(&vendor) {
        let present = creds::statuses()
            .into_iter()
            .any(|k| k.account == acc && (k.in_credential_manager || k.in_env));
        if present { "saved" } else { "missing" }
    } else {
        "not-needed"
    };
    let talk_shortcut_problem = if hotkeys.launcher.state == "unavailable" {
        Some(hotkeys.launcher.message.clone())
    } else if hotkeys.voice.state == "unavailable" {
        Some(hotkeys.voice.message.clone())
    } else {
        None
    };
    let capture_ready = win::capture::WinCapture::new(None).is_ok();
    let mut problems = Vec::new();
    if !capture_ready {
        problems.push("Windows.Graphics.Capture unavailable in this session.".into());
    }
    if !uia_ready {
        problems.push("UI Automation initialization failed.".into());
    }
    if model_key == "missing" {
        problems.push("Active cloud provider API key is missing.".into());
    }
    if let Some(ref p) = talk_shortcut_problem {
        problems.push(p.clone());
    }
    let report = config::ReadinessReport {
        version: 1,
        platform: "windows".into(),
        checked_at: rfc3339_utc_now(),
        app_path,
        capture_ready,
        uia_ready,
        microphone: "not-asked".into(),
        brain_status: brain_status.to_string(),
        provider: cfg.provider.clone(),
        model_key: model_key.into(),
        app_notes_enabled: cfg.app_notes,
        talk_shortcut_problem,
        problems,
    };
    let _ = config::write_readiness_to(&path, &report);
}

fn query_notes_apps() -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let Some((python, isolated)) = resolve_python_for_stt() else {
        return Err("Per-app notes require the bundled Python brain or WINGSUIT_PYTHON.".into());
    };
    let mut cmd = Command::new(&python);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if isolated {
        cmd.arg("-I");
    }
    cmd.args(["-B", "-m", "wingsuit.cli", "notes", "--json", "list"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = cmd.output().map_err(|e| format!("Cannot read app notes: {e}"))?;
    let val: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|_| "Invalid JSON from app notes store.".to_string())?;
    let apps = val.get("apps").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    if val.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Could not read app notes.");
        return Err(msg.to_string());
    }
    Ok(apps)
}

fn run_notes_cli(sub_args: &[&str], ok_msg: &str) -> UiEvent {
    let cfg = load_app_config();
    let memory = config::session_memory_path()
        .map(|p| config::load_session_memory_from(&p))
        .unwrap_or_default();
    let Some((python, isolated)) = resolve_python_for_stt() else {
        return UiEvent::NotesAndMemoryUpdated {
            app_notes_enabled: cfg.app_notes,
            apps: serde_json::Map::new(),
            memory,
            message: None,
            error: Some("Per-app notes require the bundled Python brain or WINGSUIT_PYTHON.".into()),
        };
    };
    let mut cmd = Command::new(&python);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if isolated {
        cmd.arg("-I");
    }
    cmd.args(["-B", "-m", "wingsuit.cli", "notes", "--json"]);
    cmd.args(sub_args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            return UiEvent::NotesAndMemoryUpdated {
                app_notes_enabled: cfg.app_notes,
                apps: serde_json::Map::new(),
                memory,
                message: None,
                error: Some(format!("Cannot update app notes: {e}")),
            };
        }
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return UiEvent::NotesAndMemoryUpdated {
            app_notes_enabled: cfg.app_notes,
            apps: serde_json::Map::new(),
            memory,
            message: None,
            error: Some("Invalid response from app notes store.".into()),
        };
    };
    let apps = val.get("apps").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if ok {
        UiEvent::NotesAndMemoryUpdated {
            app_notes_enabled: cfg.app_notes,
            apps,
            memory,
            message: Some(ok_msg.to_string()),
            error: None,
        }
    } else {
        let err = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Could not update app notes.")
            .to_string();
        UiEvent::NotesAndMemoryUpdated {
            app_notes_enabled: cfg.app_notes,
            apps,
            memory,
            message: None,
            error: Some(err),
        }
    }
}

fn load_notes_and_memory_event(message: Option<&str>) -> UiEvent {
    let cfg = load_app_config();
    let memory = config::session_memory_path()
        .map(|p| config::load_session_memory_from(&p))
        .unwrap_or_default();
    match query_notes_apps() {
        Ok(apps) => UiEvent::NotesAndMemoryUpdated {
            app_notes_enabled: cfg.app_notes,
            apps,
            memory,
            message: message.map(str::to_string),
            error: None,
        },
        Err(e) => UiEvent::NotesAndMemoryUpdated {
            app_notes_enabled: cfg.app_notes,
            apps: serde_json::Map::new(),
            memory,
            message: None,
            error: Some(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_local_router_handles_quick_controls_and_passes_complex_tasks() {
        let events = Arc::new(Mutex::new(Vec::<UiEvent>::new()));
        let sink = Arc::clone(&events);
        let notify = Arc::new(move |ev: UiEvent| {
            sink.lock().unwrap().push(ev);
        });

        let mode_res = dispatch_local_router_detailed(None, "switch to drive mode", "dry-run", None, &notify);
        match mode_res {
            LocalRouteOutcome::Handled { result, message } => {
                assert_eq!(result.outcome, "executed");
                assert_eq!(result.target_name.as_deref(), Some("Quick Control"));
                assert_eq!(message, "Switched to Drive mode");
            }
            _ => panic!("expected quick control to be handled locally"),
        }

        let obs_res = dispatch_local_router_detailed(None, "pause observing", "drive", None, &notify);
        assert!(matches!(obs_res, LocalRouteOutcome::Handled { .. }));

        let empty_res = dispatch_local_router_detailed(None, "   ", "drive", None, &notify);
        assert!(matches!(empty_res, LocalRouteOutcome::PassToAgent { hint: None, .. }));

        let complex_res =
            dispatch_local_router_detailed(None, "summarize the last three unread emails", "drive", None, &notify);
        assert!(matches!(complex_res, LocalRouteOutcome::PassToAgent { .. }));

        let seen = events.lock().unwrap();
        assert!(
            seen.iter()
                .any(|e| matches!(e, UiEvent::QuickModeSwitched { mode, .. } if mode == "drive"))
        );
        assert!(
            seen.iter()
                .any(|e| matches!(e, UiEvent::ObservationState { observing: false, .. }))
        );
    }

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

    #[test]
    fn outcome_rejects_failed_actions_stopped_errors_and_unanswered_questions() {
        let failed = vec![StepRecord {
            cmd_id: "c1".into(),
            line: "type \"hello\"".into(),
            status: "failed".into(),
            detail: "background_no_focus: target window is unfocused".into(),
        }];
        let (ok, msg) = classify_task_outcome(Mode::Background, "done", "Type hello", &failed, None, false, "");
        assert!(!ok);
        assert!(msg.contains("background_no_focus"));

        let (ok, msg) = classify_task_outcome(
            Mode::Background,
            "stopped",
            "Type hello",
            &[],
            Some("Task ended without verification: no change"),
            false,
            "",
        );
        assert!(!ok);
        assert_eq!(msg, "Task ended without verification: no change");

        let asked_only = vec![StepRecord {
            cmd_id: "c1".into(),
            line: "say \"Which file?\"".into(),
            status: "done".into(),
            detail: "ok".into(),
        }];
        let (ok, msg) = classify_task_outcome(
            Mode::Background,
            "done",
            "Open file",
            &asked_only,
            None,
            true,
            "Which file?",
        );
        assert!(!ok);
        assert!(msg.contains("Needs your input"));

        let succeeded = vec![
            StepRecord {
                cmd_id: "c1".into(),
                line: "type #1 \"hello\"".into(),
                status: "done".into(),
                detail: "uia-value".into(),
            },
            StepRecord {
                cmd_id: "c2".into(),
                line: "done \"typed\"".into(),
                status: "done".into(),
                detail: "ok".into(),
            },
        ];
        let (ok, msg) = classify_task_outcome(Mode::Background, "done", "Type hello", &succeeded, None, false, "");
        assert!(ok);
        assert_eq!(msg, "Finished: Type hello");
    }

    #[test]
    fn base64_and_capability_and_vision_helpers_work() {
        let sample = b"Wingsuit PCM16 test!";
        let enc = b64_encode(sample);
        assert_eq!(b64_decode(&enc).unwrap(), sample);
        assert!(b64_decode("bad!").is_err());

        let ollama = capabilities_for_vendor("ollama");
        assert!(ollama.local && ollama.planner && !ollama.stt);
        let openai = capabilities_for_vendor("openai");
        assert!(!openai.local && openai.planner && openai.decider && openai.stt);

        let reply_ok = br#"{"choices":[{"message":{"content":"red and blue"}}]}"#;
        assert!(parse_vision_reply(reply_ok).unwrap());
        let reply_no = br#"{"choices":[{"message":{"content":"cannot view images"}}]}"#;
        assert!(!parse_vision_reply(reply_no).unwrap());
    }

    #[test]
    fn voice_transcription_handles_off_missing_key_disclosure_stop_and_partial() {
        let shared = Arc::new(SharedControls::default());
        let events: Arc<Mutex<Vec<UiEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events_w = Arc::clone(&events);
        let notify: Arc<dyn Fn(UiEvent) + Send + Sync> = Arc::new(move |ev| {
            events_w.lock().unwrap().push(ev);
        });
        let tmp_consent = std::env::temp_dir().join(format!("wingsuit-voice-test-consent-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp_consent);
        let pcm = b64_encode(&vec![0u8; 9600]);

        // 1. Empty audio returns empty without error.
        let empty = transcribe_audio_pcm_with(
            "",
            SttOptions {
                is_final: true,
                auto_run: false,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &AppConfig::default(),
            &shared,
            &notify,
        );
        assert!(empty.error.is_none() && empty.text.is_empty());

        // 2. stt = "off" fails cleanly.
        let off_cfg = AppConfig {
            stt: "off".into(),
            ..Default::default()
        };
        let off = transcribe_audio_pcm_with(
            &pcm,
            SttOptions {
                is_final: true,
                auto_run: false,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &off_cfg,
            &shared,
            &notify,
        );
        assert!(off.error.is_some(), "expected SpeechOff error, got {:?}", off.error);

        // 3. Partial & final transcription work via wingsuit.audio without forcing auto-run.
        let fake_cfg = AppConfig {
            stt: "fake:open".into(),
            ..Default::default()
        };
        let partial = transcribe_audio_pcm_with(
            &pcm,
            SttOptions {
                is_final: false,
                auto_run: false,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &fake_cfg,
            &shared,
            &notify,
        );
        assert!(partial.error.is_none(), "unexpected error: {:?}", partial.error);
        assert_eq!(partial.text, "open");
        assert!(!partial.is_final && !partial.is_stop);
        let final_out = transcribe_audio_pcm_with(
            &pcm,
            SttOptions {
                is_final: true,
                auto_run: false,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &fake_cfg,
            &shared,
            &notify,
        );
        assert!(final_out.error.is_none());
        assert_eq!(final_out.text, "open");
        assert!(final_out.is_final && !final_out.auto_run);

        // 4. Stop-word detection returns is_stop = true.
        let stop_cfg = AppConfig {
            stt: "fake:stop".into(),
            ..Default::default()
        };
        let stop_out = transcribe_audio_pcm_with(
            &pcm,
            SttOptions {
                is_final: true,
                auto_run: true,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &stop_cfg,
            &shared,
            &notify,
        );
        assert!(stop_out.error.is_none(), "unexpected error: {:?}", stop_out.error);
        assert!(stop_out.is_stop);

        // 4b. Hinglish Roman stop word and Devanagari transliteration + interpretation flow through worker.
        let hinglish_stop_cfg = AppConfig {
            stt: "fake:ruko".into(),
            stt_language: "hi-Latn".into(),
            ..Default::default()
        };
        let h_stop = transcribe_audio_pcm_with(
            &pcm,
            SttOptions {
                is_final: true,
                auto_run: true,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &hinglish_stop_cfg,
            &shared,
            &notify,
        );
        assert!(h_stop.error.is_none(), "unexpected error: {:?}", h_stop.error);
        assert!(h_stop.is_stop);

        let hinglish_open_cfg = AppConfig {
            stt: "fake:notepad kholo".into(),
            stt_language: "hi-Latn".into(),
            ..Default::default()
        };
        let long_pcm = b64_encode(&vec![1u8; 48000]);
        let h_open = transcribe_audio_pcm_with(
            &long_pcm,
            SttOptions {
                is_final: true,
                auto_run: false,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &hinglish_open_cfg,
            &shared,
            &notify,
        );
        assert!(h_open.error.is_none(), "unexpected error: {:?}", h_open.error);
        assert_eq!(
            h_open
                .interpreted
                .as_ref()
                .and_then(|v| v.get("english"))
                .and_then(|v| v.as_str()),
            Some("open notepad")
        );

        // 5. Cloud STT prompts DisclosureNeeded and aborts if declined.
        let cloud_cfg = AppConfig {
            stt: "openai:gpt-4o-mini-transcribe".into(),
            ..Default::default()
        };
        let shared_decl = Arc::new(SharedControls::default());
        let shared_decl_t = Arc::clone(&shared_decl);
        let events_decl: Arc<Mutex<Vec<UiEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events_decl_w = Arc::clone(&events_decl);
        let notify_decl: Arc<dyn Fn(UiEvent) + Send + Sync> = Arc::new(move |ev| {
            let is_disc = matches!(ev, UiEvent::DisclosureNeeded { .. });
            events_decl_w.lock().unwrap().push(ev);
            if is_disc {
                shared_decl_t.resolve_disclosure(false);
            }
        });
        let declined = transcribe_audio_pcm_with(
            &pcm,
            SttOptions {
                is_final: true,
                auto_run: false,
                sample_rate: 24_000,
                allow_dictation: true,
                consent_path: Some(tmp_consent.as_path()),
            },
            &cloud_cfg,
            &shared_decl,
            &notify_decl,
        );
        assert!(declined.error.is_some());
        assert!(
            events_decl
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, UiEvent::DisclosureNeeded { .. }))
        );

        let _ = std::fs::remove_file(&tmp_consent);
    }

    #[test]
    fn loopback_discovery_only_targets_configured_loopback_providers() {
        let mut cfg = AppConfig {
            provider: "openai-compatible:antigravity/gemini-3.1-flash-lite".into(),
            openai_compatible_base_url: "http://localhost:20128/v1".into(),
            ..Default::default()
        };
        let target = loopback_discovery_target(&cfg).expect("localhost omniroute must auto-discover");
        assert_eq!(target.0, "openai-compatible");
        assert_eq!(target.1, "http://localhost:20128/v1");
        assert_eq!(target.2, Some("OPENAI_COMPATIBLE_API_KEY"));

        // Non-loopback compat URL must NOT auto-discover unprompted on startup.
        cfg.openai_compatible_base_url = "https://api.example.com/v1".into();
        assert!(loopback_discovery_target(&cfg).is_none());

        // Cloud provider with no compat loopback falls back to None.
        cfg.provider = "openrouter:anthropic/claude-opus-4".into();
        cfg.openai_compatible_base_url.clear();
        assert!(loopback_discovery_target(&cfg).is_none());

        // Cloud active provider but local OmniRoute URL saved triggers loopback discovery cleanly.
        cfg.openai_compatible_base_url = "http://127.0.0.1:20128/v1".into();
        let compat_bg = loopback_discovery_target(&cfg).expect("saved loopback compat URL discovered");
        assert_eq!(compat_bg.1, "http://127.0.0.1:20128/v1");
    }

    #[test]
    fn classify_task_outcome_distinguishes_done_stopped_and_failed() {
        let ok_step = StepRecord {
            cmd_id: "1".into(),
            line: r#"open "https://www.youtube.com""#.into(),
            status: "done".into(),
            detail: "ok (url)".into(),
        };
        let done = classify_task_outcome(
            Mode::Drive,
            "done",
            "open youtube",
            std::slice::from_ref(&ok_step),
            None,
            false,
            "",
        );
        assert!(done.0);

        let stopped = classify_task_outcome(
            Mode::Drive,
            "stopped",
            "open youtube",
            std::slice::from_ref(&ok_step),
            None,
            false,
            "",
        );
        assert!(!stopped.0);
        assert_eq!(stopped.1, "Stopped");
        assert_eq!(
            determine_outcome_kind(stopped.0, "stopped", std::slice::from_ref(&ok_step), None),
            "stopped"
        );

        let fail_step = StepRecord {
            cmd_id: "1".into(),
            line: r#"open "youtube""#.into(),
            status: "failed".into(),
            detail: "off_target_app: \"open youtube\" did not run: this session only acts in its target app".into(),
        };
        let failed = classify_task_outcome(
            Mode::Background,
            "stopped",
            "open youtube",
            std::slice::from_ref(&fail_step),
            None,
            false,
            "",
        );
        assert!(!failed.0);
        assert!(failed.1.contains("off_target_app"));
        assert_eq!(
            determine_outcome_kind(failed.0, "stopped", std::slice::from_ref(&fail_step), None),
            "failed"
        );
    }

    #[test]
    fn live_provider_capability_local_guard_and_reconnect_rules() {
        assert!(is_supported_live_provider("gemini-live:gemini-live-1"));
        assert!(is_supported_live_provider("gemini-live:gemini-4-live"));
        assert!(is_supported_live_provider("openai-realtime:gpt-realtime-2.1"));
        assert!(is_supported_live_provider("openai-realtime"));
        assert_eq!(
            live_provider_meta("openai-realtime:gpt-realtime-2.1").map(|m| (m.vendor, m.key_account)),
            Some(("openai", "OPENAI_API_KEY"))
        );
        assert_eq!(
            live_provider_meta("gemini-live:gemini-4-live").map(|m| (m.vendor, m.key_account)),
            Some(("gemini", "GEMINI_API_KEY"))
        );
        assert!(!is_supported_live_provider("openai-compatible:gpt-4o"));
        assert!(!is_supported_live_provider("ollama:llama3"));
        assert!(!is_supported_live_provider("deepseek:deepseek-chat"));
        assert!(!is_supported_live_provider("anthropic:claude-sonnet-4-5"));
        assert!(!is_supported_live_provider("qwen:qwen3.8-omni-flash-realtime"));
        assert!(!is_supported_live_provider("gemini-live:bad;slug"));
        assert!(!is_supported_live_provider("fake:fixture"));

        assert_eq!(parse_steer_command("stop"), Some(SteerAction::Stop));
        assert_eq!(parse_steer_command("Ruko!"), Some(SteerAction::Stop));
        assert_eq!(
            parse_steer_command("Stop, use Spotify instead."),
            Some(SteerAction::Redirect("use Spotify instead.".into()))
        );
        assert_eq!(
            parse_steer_command("wait, mute volume"),
            Some(SteerAction::Redirect("mute volume".into()))
        );
        assert_eq!(
            parse_steer_command("switch to Chrome"),
            Some(SteerAction::Redirect("switch to Chrome".into()))
        );
        assert_eq!(parse_steer_command("   "), None);

        // Out-of-band SteerTask while running sets stop_requested + pending_steer without blocking.
        let (tx, _rx) = mpsc::channel();
        let handle = WorkerHandle {
            cmd_tx: tx,
            shared: Arc::new(SharedControls::default()),
            running: Arc::new(AtomicBool::new(true)),
        };
        handle.dispatch(UiCommand::SteerTask {
            text: "Stop, use Spotify instead".into(),
            mode: "drive".into(),
            target_app: Some("Spotify".into()),
            drive_consented: false,
        });
        assert!(handle.shared.stop_requested.load(Ordering::SeqCst));
        let steer = handle.shared.take_pending_steer().expect("expected pending steer");
        assert_eq!(steer.text, "use Spotify instead");
        assert_eq!(steer.target_app.as_deref(), Some("Spotify"));
        assert!(!steer.drive_consented);

        assert!(is_local_voice_stt("whisper-local:whisper-1"));
        assert!(is_local_voice_stt("parakeet:v3"));
        assert!(is_local_voice_stt("canary:180m-flash"));
        assert!(is_local_voice_stt("whisper:small"));
        assert!(!is_local_voice_stt("openai:gpt-4o-mini-transcribe"));

        assert!(should_reconnect_live("WebSocket closed unexpectedly", false, 0, 3));
        assert!(!should_reconnect_live("WebSocket closed unexpectedly", true, 0, 3));
        assert!(!should_reconnect_live("WebSocket closed unexpectedly", false, 3, 3));
        assert!(!should_reconnect_live("no Gemini API key", false, 0, 3));
        assert!(!should_reconnect_live("HTTP 401 unauthorized", false, 0, 3));
        assert!(!should_reconnect_live("Voice stays on this computer", false, 0, 3));

        // Bounded audio queue + mute suppression + steering queue.
        let shared = SharedControls::default();
        for i in 0..80 {
            shared.push_live_audio(vec![i as u8; 16]);
        }
        assert_eq!(shared.drain_live_audio().len(), 64);
        shared.live_mic_muted.store(true, Ordering::SeqCst);
        shared.push_live_audio(vec![1; 16]);
        assert!(shared.drain_live_audio().is_empty());
        shared.push_live_text("  Wait.  ".into());
        assert_eq!(shared.drain_live_text(), vec!["Wait."]);
        shared.push_live_text("Go back.".into());
        shared.clear_live_queues();
        assert!(shared.drain_live_text().is_empty());
    }

    #[test]
    fn winhttp_header_lines_avoid_multi_header_replace_and_reject_crlf() {
        let lines = build_winhttp_header_lines(
            true,
            &[
                ("x-goog-api-key", "test-placeholder-key".into()),
                ("anthropic-version", "2023-06-01".into()),
            ],
        )
        .unwrap();
        assert_eq!(
            lines,
            vec![
                "Accept: application/json",
                "Content-Type: application/json",
                "x-goog-api-key: test-placeholder-key",
                "anthropic-version: 2023-06-01",
            ]
        );
        assert!(lines.iter().all(|l| !l.contains('\r') && !l.contains('\n')));
        assert!(build_winhttp_header_lines(false, &[("x-goog-api-key", "abc\r\nEvil: 1".into())]).is_err());
        assert!(build_winhttp_header_lines(false, &[("Bad:Name", "val".into())]).is_err());
        assert_eq!(vendor_key_account("gemini"), Some("GEMINI_API_KEY"));
        assert_eq!(
            vendor_key_account("openai-compatible"),
            Some("OPENAI_COMPATIBLE_API_KEY")
        );
    }

    #[cfg(windows)]
    #[test]
    fn winhttp_accepts_multiple_headers_added_one_per_call() {
        use windows::Win32::Networking::WinHttp::{
            WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
            WINHTTP_OPEN_REQUEST_FLAGS, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
            WinHttpOpenRequest,
        };
        use windows::core::{PCWSTR, w};

        unsafe {
            let session = WinHttpOpen(
                w!("WingsuitTest/1.0"),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            assert!(!session.is_null());
            let conn = WinHttpConnect(session, w!("127.0.0.1"), 80, 0);
            assert!(!conn.is_null());
            let req = WinHttpOpenRequest(
                conn,
                w!("GET"),
                w!("/v1beta/models"),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_OPEN_REQUEST_FLAGS(0),
            );
            assert!(!req.is_null());

            let lines = build_winhttp_header_lines(true, &[("x-goog-api-key", "offline-test-value".into())]).unwrap();
            for line in &lines {
                let u16s: Vec<u16> = line.encode_utf16().collect();
                WinHttpAddRequestHeaders(req, &u16s, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE)
                    .unwrap_or_else(|e| panic!("header '{line}' rejected: {e}"));
            }
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
        }
    }

    #[test]
    fn voice_fence_echo_guard_and_steering_safety_matrix() {
        let shared = SharedControls::default();
        let cfg = AppConfig::default();

        // 1. TTS starts -> self-echo suppressed during active speech
        shared.speak_text("Opening Brave browser and checking your calendar today", &cfg);
        let gen_before_echo = shared.intent_fence.current();
        {
            let mut guard = shared.speech_guard.lock().unwrap();
            assert!(matches!(
                guard.evaluate("opening brave browser and checking", std::time::Instant::now()),
                win::speech_guard::EchoDecision::SuppressSelfEcho { .. }
            ));
            // Stop / barge-in always passes through even while TTS is active
            assert_eq!(
                guard.evaluate("stop talking", std::time::Instant::now()),
                win::speech_guard::EchoDecision::Accept
            );
        }

        // 2. Stopping speech cancels guard window cleanly with short tail and invalidates stale async probes
        shared.stop_speech();
        let gen_after_stop = shared.intent_fence.bump();
        assert!(!shared.intent_fence.is_fresh(gen_before_echo));
        assert!(shared.intent_fence.is_fresh(gen_after_stop));

        // 3. Follow-up continues context when task active; correction supersedes; cancel aborts
        assert_eq!(
            super::super::intent::classify_voice_intent("continue", true),
            super::super::intent::VoiceIntentKind::Continuation
        );
        assert_eq!(
            super::super::intent::classify_voice_intent("no, open Firefox instead", true),
            super::super::intent::VoiceIntentKind::Correction
        );
        assert_eq!(
            super::super::intent::classify_voice_intent("cancel that", true),
            super::super::intent::VoiceIntentKind::Cancel
        );

        // 4. Mid-task correction steer must never silently escalate Drive consent
        shared.set_pending_steer(PendingSteer {
            text: "open Firefox".into(),
            mode: "drive".into(),
            target_app: None,
            drive_consented: false,
        });
        let taken = shared.take_pending_steer().expect("steer queued");
        assert!(!taken.drive_consented);
        assert_eq!(taken.text, "open Firefox");

        // 5. Continuation queue: FIFO preserved during active task, cleared by Cancel / Correction / StopTask
        let g = shared.intent_fence.current();
        let now = std::time::Instant::now();
        assert_eq!(
            shared.push_continuation(
                super::super::intent::QueuedContinuation {
                    text: "and then scroll down".into(),
                    mode: "drive".into(),
                    target_app: Some("brave".into()),
                    drive_consented: true,
                    intent_gen: g,
                    enqueued_at: now,
                },
                now,
            ),
            super::super::intent::PushContinuation::Enqueued
        );
        let popped = shared.pop_continuation(now).expect("fresh continuation popped");
        assert_eq!(popped.text, "and then scroll down");
        assert!(
            !popped.drive_consented,
            "queued voice continuation must not escalate Drive consent"
        );

        // Stale continuation dropped immediately when intent_fence bumps (StopTask / Cancel / Correction)
        assert_eq!(
            shared.push_continuation(
                super::super::intent::QueuedContinuation {
                    text: "then open gmail".into(),
                    mode: "guide".into(),
                    target_app: None,
                    drive_consented: false,
                    intent_gen: g,
                    enqueued_at: now,
                },
                now,
            ),
            super::super::intent::PushContinuation::Enqueued
        );
        shared.intent_fence.bump();
        shared.clear_continuations();
        assert!(
            shared.pop_continuation(now).is_none(),
            "stale continuation must not execute after stop/correction"
        );
    }

    #[test]
    fn save_settings_skips_brain_restart_on_ui_only_changes() {
        let base = AppConfig::default();
        let mut ui_only = base.clone();
        ui_only.theme = "oled".into();
        ui_only.always_on_top = false;
        ui_only.companion_size = 176;
        ui_only.companion_mascot = "aurora-prism".into();
        ui_only.companion_edge_snap = false;
        ui_only.overlay_enabled = false;
        ui_only.speech_output = true;
        ui_only.tts_rate_pct = 120;
        assert!(!needs_brain_restart(&base, &ui_only));

        let mut backend_changed = base.clone();
        backend_changed.provider = "ollama:llama3.2".into();
        assert!(needs_brain_restart(&base, &backend_changed));

        let mut drive_changed = base.clone();
        drive_changed.drive_allowed = true;
        assert!(needs_brain_restart(&base, &drive_changed));
    }

    #[test]
    fn wake_standby_never_silently_uses_cloud_stt() {
        let (sapi, warn) = resolve_standby_stt_spec("windows-native:sapi");
        assert_eq!(sapi, "windows-native:sapi");
        assert!(warn.is_none());

        let (wh, warn2) = resolve_standby_stt_spec("whisper-local:whisper-1");
        assert_eq!(wh, "whisper-local:whisper-1");
        assert!(warn2.is_none());

        let (fallback, warn3) = resolve_standby_stt_spec("openai:gpt-4o-mini-transcribe");
        assert_eq!(fallback, "windows-native:sapi");
        assert!(warn3.is_some());

        let (off, warn4) = resolve_standby_stt_spec("off");
        assert_eq!(off, "off");
        assert!(warn4.is_none());
    }

    #[test]
    fn wake_probe_audio_defaults_after_barge_in_false_and_parses_true() {
        let legacy: UiCommand =
            serde_json::from_str(r#"{"type":"wake_probe_audio","pcm_b64":"AA==","wake_phrase":"hey wingsuit"}"#)
                .expect("legacy payload parses");
        match legacy {
            UiCommand::WakeProbeAudio { after_barge_in, .. } => assert!(!after_barge_in),
            _ => panic!("expected WakeProbeAudio"),
        }

        let barge: UiCommand = serde_json::from_str(
            r#"{"type":"wake_probe_audio","pcm_b64":"AA==","wake_phrase":"hey wingsuit","after_barge_in":true}"#,
        )
        .expect("barge-in payload parses");
        match barge {
            UiCommand::WakeProbeAudio { after_barge_in, .. } => assert!(after_barge_in),
            _ => panic!("expected WakeProbeAudio"),
        }
    }
}
