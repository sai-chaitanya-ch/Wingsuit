//! Native Windows WASAPI microphone capture + adaptive energy VAD + wake state machine.
//!
//! Uses only existing `windows = "=0.62.2"` features (`Win32_Media_Audio`,
//! `Win32_Media_Audio_Endpoints`, `Win32_System_Com`, `Win32_System_Threading`).
//! Raw audio lives strictly in bounded in-memory buffers — never written to disk
//! and never logged. When disabled or muted, the WASAPI `IAudioClient` is closed
//! cleanly so the Windows mic-in-use privacy indicator turns OFF.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
const RING_CAP_SAMPLES: usize = TARGET_SAMPLE_RATE as usize * 12; // 12s max in-memory buffer
const RMS_EMIT_INTERVAL: Duration = Duration::from_millis(36); // ~27.7 Hz
const RECONNECT_BACKOFF: Duration = Duration::from_millis(1200);
const ACTIVE_CAPTURE_TIMEOUT: Duration = Duration::from_secs(7);
const MIN_UTTERANCE_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize * 220) / 1000; // 220 ms
const MAX_UTTERANCE_SAMPLES: usize = TARGET_SAMPLE_RATE as usize * 8; // 8 s
const PREROLL_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize * 320) / 1000; // 320 ms
const BARGE_IN_MS: f32 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeAudioState {
    Disabled,
    Starting,
    StandbyListening,
    ActiveCapture,
    Processing,
    Muted,
    PermissionDenied,
    NoDevice,
    DeviceDisconnected,
    AudioInitError,
    EngineUnavailable,
}

impl WakeAudioState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Starting => "starting",
            Self::StandbyListening => "standby_listening",
            Self::ActiveCapture => "active_capture",
            Self::Processing => "processing",
            Self::Muted => "muted",
            Self::PermissionDenied => "permission_denied",
            Self::NoDevice => "no_device",
            Self::DeviceDisconnected => "device_disconnected",
            Self::AudioInitError => "audio_init_error",
            Self::EngineUnavailable => "engine_unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioOpenError {
    PermissionDenied,
    NoDevice,
    DeviceDisconnected,
    InitError(String),
}

impl AudioOpenError {
    pub fn to_wake_state(&self) -> WakeAudioState {
        match self {
            Self::PermissionDenied => WakeAudioState::PermissionDenied,
            Self::NoDevice => WakeAudioState::NoDevice,
            Self::DeviceDisconnected => WakeAudioState::DeviceDisconnected,
            Self::InitError(_) => WakeAudioState::AudioInitError,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::PermissionDenied => {
                "Microphone permission denied in Windows Privacy settings.".into()
            }
            Self::NoDevice => "No microphone input device found.".into(),
            Self::DeviceDisconnected => "Microphone disconnected. Waiting to reconnect...".into(),
            Self::InitError(e) => format!("Audio capture initialization failed: {e}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioReadError {
    Disconnected,
    Fatal(String),
}

/// Trait abstracting mono 16 kHz `i16` PCM capture so unit tests can inject
/// synthetic audio streams and simulated errors without hardware.
pub trait AudioInput {
    fn open(&mut self) -> Result<u32, AudioOpenError>;
    fn read_chunk(&mut self, out: &mut Vec<i16>) -> Result<bool, AudioReadError>;
    fn close(&mut self);
    fn device_rate(&self) -> u32;
}

/// Emitted utterance ready for STT + wake/intent evaluation.
#[derive(Debug, Clone)]
pub struct CapturedUtterance {
    /// Raw mono 16-bit LE PCM bytes at `TARGET_SAMPLE_RATE` (16 kHz).
    pub pcm_bytes: Vec<u8>,
    pub sample_rate: u32,
    /// `true` when captured during active post-bare-wake listening or barge-in.
    pub after_wake_or_barge: bool,
    /// `true` when triggered by sustained speech during active TTS playback.
    pub is_barge_in: bool,
}

#[derive(Debug, Clone)]
pub enum VadEvent {
    SpeechStarted { is_barge_in: bool },
    UtteranceReady(CapturedUtterance),
    ActiveTimedOut,
}

/// Lightweight adaptive energy + hangover VAD operating on 16 kHz mono `i16` PCM.
pub struct AdaptiveEnergyVad {
    noise_floor: f32,
    cal_samples: Vec<f32>,
    calibrated: bool,
    speaking: bool,
    voiced_ms: f32,
    silence_ms: f32,
    barge_ms: f32,
    active_mode: bool,
    barge_in_utterance: bool,
    active_started_at: Option<Instant>,
    preroll: VecDeque<i16>,
    utterance: Vec<i16>,
}

impl Default for AdaptiveEnergyVad {
    fn default() -> Self {
        Self::new()
    }
}

impl AdaptiveEnergyVad {
    pub fn new() -> Self {
        Self {
            noise_floor: 0.005,
            cal_samples: Vec::with_capacity(24),
            calibrated: false,
            speaking: false,
            voiced_ms: 0.0,
            silence_ms: 0.0,
            barge_ms: 0.0,
            active_mode: false,
            barge_in_utterance: false,
            active_started_at: None,
            preroll: VecDeque::with_capacity(PREROLL_SAMPLES + 512),
            utterance: Vec::new(),
        }
    }

    pub fn enter_active_capture(&mut self, now: Instant) {
        self.active_mode = true;
        self.active_started_at = Some(now);
        self.speaking = false;
        self.barge_in_utterance = false;
        self.voiced_ms = 0.0;
        self.silence_ms = 0.0;
        self.barge_ms = 0.0;
        self.utterance.clear();
    }

    pub fn exit_active_capture(&mut self) {
        self.active_mode = false;
        self.active_started_at = None;
        self.barge_in_utterance = false;
        self.speaking = false;
        self.voiced_ms = 0.0;
        self.silence_ms = 0.0;
        self.utterance.clear();
    }

    pub fn is_active_mode(&self) -> bool {
        self.active_mode
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    pub fn noise_floor(&self) -> f32 {
        self.noise_floor
    }

    pub fn reset_stream_state(&mut self) {
        self.cal_samples.clear();
        self.calibrated = false;
        self.speaking = false;
        self.voiced_ms = 0.0;
        self.silence_ms = 0.0;
        self.barge_ms = 0.0;
        self.preroll.clear();
        self.utterance.clear();
    }

    pub fn compute_rms(samples: &[i16]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f64 = samples
            .iter()
            .map(|&s| {
                let v = f64::from(s) / 32768.0;
                v * v
            })
            .sum();
        ((sum_sq / samples.len() as f64).sqrt() as f32).clamp(0.0, 1.0)
    }

    /// Feed a 16 kHz mono PCM chunk. Returns normalized RMS plus any VAD event.
    pub fn feed(
        &mut self,
        samples: &[i16],
        tts_speaking: bool,
        now: Instant,
    ) -> (f32, Option<VadEvent>) {
        let rms = Self::compute_rms(samples);
        if samples.is_empty() {
            return (rms, None);
        }
        let frame_ms = (samples.len() as f32 / TARGET_SAMPLE_RATE as f32) * 1000.0;

        // Check active post-wake timeout if user never speaks.
        if self.active_mode
            && !self.speaking
            && let Some(t0) = self.active_started_at
            && now.saturating_duration_since(t0) >= ACTIVE_CAPTURE_TIMEOUT
        {
            self.exit_active_capture();
            return (rms, Some(VadEvent::ActiveTimedOut));
        }

        // True barge-in detection while Wingsuit TTS is speaking.
        if tts_speaking && !self.speaking {
            let barge_thresh = (self.noise_floor * 3.8).clamp(0.022, 0.095);
            if rms >= barge_thresh {
                self.barge_ms += frame_ms;
                if self.barge_ms >= BARGE_IN_MS {
                    self.barge_ms = 0.0;
                    self.speaking = true;
                    self.barge_in_utterance = true;
                    self.voiced_ms = BARGE_IN_MS;
                    self.silence_ms = 0.0;
                    self.utterance.clear();
                    self.utterance.extend(self.preroll.iter().copied());
                    self.utterance.extend_from_slice(samples);
                    return (rms, Some(VadEvent::SpeechStarted { is_barge_in: true }));
                }
            } else {
                self.barge_ms = 0.0;
                self.push_preroll(samples);
            }
            return (rms, None);
        }
        self.barge_ms = 0.0;

        // Initial adaptive calibration (~250ms) so fan/AC hum doesn't spam probes.
        if !self.calibrated {
            self.cal_samples.push(rms);
            self.push_preroll(samples);
            if self.cal_samples.len() >= 12 {
                let mut sorted = self.cal_samples.clone();
                sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let p40 = sorted[(sorted.len() * 2) / 5];
                self.noise_floor = p40.clamp(0.0025, 0.032);
                self.calibrated = true;
            }
            return (rms, None);
        }

        let speech_thresh = (self.noise_floor * 2.4).clamp(0.008, 0.055);
        let silence_thresh = (self.noise_floor * 1.45).clamp(0.005, 0.036);
        let end_silence_ms = if self.active_mode { 920.0 } else { 580.0 };

        if !self.speaking {
            // Slow noise-floor drift tracking while idle.
            if rms < speech_thresh {
                self.noise_floor = (self.noise_floor * 0.985 + rms * 0.015).clamp(0.0025, 0.032);
                self.voiced_ms = 0.0;
                self.push_preroll(samples);
                return (rms, None);
            }
            self.voiced_ms += frame_ms;
            self.push_preroll(samples);
            // Require >= 80 ms above speech threshold to ignore short keyboard/desk clicks.
            if self.voiced_ms >= 80.0 {
                self.speaking = true;
                self.silence_ms = 0.0;
                self.barge_in_utterance = false;
                self.utterance.clear();
                self.utterance.extend(self.preroll.iter().copied());
                return (rms, Some(VadEvent::SpeechStarted { is_barge_in: false }));
            }
            return (rms, None);
        }

        self.utterance.extend_from_slice(samples);
        if rms < silence_thresh {
            self.silence_ms += frame_ms;
        } else {
            self.silence_ms = 0.0;
        }

        let hit_end = self.silence_ms >= end_silence_ms || self.utterance.len() >= MAX_UTTERANCE_SAMPLES;
        if hit_end {
            let after_wake = self.active_mode || self.barge_in_utterance;
            let is_barge = self.barge_in_utterance;
            let samples_out = std::mem::take(&mut self.utterance);
            self.speaking = false;
            self.voiced_ms = 0.0;
            self.silence_ms = 0.0;
            self.barge_in_utterance = false;
            if self.active_mode {
                self.active_mode = false;
                self.active_started_at = None;
            }
            if samples_out.len() < MIN_UTTERANCE_SAMPLES {
                return (rms, None);
            }
            let mut pcm_bytes = Vec::with_capacity(samples_out.len() * 2);
            for s in samples_out {
                pcm_bytes.extend_from_slice(&s.to_le_bytes());
            }
            return (
                rms,
                Some(VadEvent::UtteranceReady(CapturedUtterance {
                    pcm_bytes,
                    sample_rate: TARGET_SAMPLE_RATE,
                    after_wake_or_barge: after_wake,
                    is_barge_in: is_barge,
                })),
            );
        }

        (rms, None)
    }

    fn push_preroll(&mut self, samples: &[i16]) {
        for &s in samples {
            if self.preroll.len() >= PREROLL_SAMPLES {
                self.preroll.pop_front();
            }
            self.preroll.push_back(s);
        }
    }
}

/// Shared control state between worker, UI, Companion menu, and capture thread.
pub struct WakeRuntimeControl {
    pub enabled: AtomicBool,
    pub muted: AtomicBool,
    pub paused_by_session: AtomicBool,
    pub stop: AtomicBool,
    pub request_active_capture: AtomicBool,
    pub processing: AtomicBool,
    pub tts_speaking: AtomicBool,
    pub engine_unavailable: Mutex<Option<String>>,
    last_state: Mutex<WakeAudioState>,
}

impl Default for WakeRuntimeControl {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            paused_by_session: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            request_active_capture: AtomicBool::new(false),
            processing: AtomicBool::new(false),
            tts_speaking: AtomicBool::new(false),
            engine_unavailable: Mutex::new(None),
            last_state: Mutex::new(WakeAudioState::Disabled),
        }
    }
}

impl WakeRuntimeControl {
    pub fn current_state(&self) -> WakeAudioState {
        *self.last_state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_engine_unavailable(&self, reason: Option<String>) {
        *self.engine_unavailable.lock().unwrap_or_else(|e| e.into_inner()) = reason;
    }

    pub fn take_engine_unavailable_msg(&self) -> Option<String> {
        self.engine_unavailable
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

pub struct WakeCallbacks {
    pub on_state: Arc<dyn Fn(WakeAudioState, Option<String>) + Send + Sync>,
    pub on_rms: Arc<dyn Fn(f32) + Send + Sync>,
    pub on_barge_in: Arc<dyn Fn() + Send + Sync>,
    pub on_utterance: Arc<dyn Fn(CapturedUtterance) + Send + Sync>,
}

#[derive(Clone)]
pub struct WakeController {
    pub ctrl: Arc<WakeRuntimeControl>,
}

impl WakeController {
    pub fn set_enabled(&self, enabled: bool) {
        self.ctrl.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn set_muted(&self, muted: bool) {
        self.ctrl.muted.store(muted, Ordering::SeqCst);
    }

    pub fn is_muted(&self) -> bool {
        self.ctrl.muted.load(Ordering::SeqCst)
    }

    pub fn set_paused_by_session(&self, paused: bool) {
        self.ctrl.paused_by_session.store(paused, Ordering::SeqCst);
    }

    pub fn set_tts_speaking(&self, speaking: bool) {
        self.ctrl.tts_speaking.store(speaking, Ordering::SeqCst);
    }

    pub fn set_processing(&self, processing: bool) {
        self.ctrl.processing.store(processing, Ordering::SeqCst);
    }

    pub fn enter_active_capture(&self) {
        self.ctrl.request_active_capture.store(true, Ordering::SeqCst);
    }

    pub fn set_engine_unavailable(&self, reason: Option<String>) {
        self.ctrl.set_engine_unavailable(reason);
    }

    pub fn state(&self) -> WakeAudioState {
        self.ctrl.current_state()
    }

    pub fn stop(&self) {
        self.ctrl.stop.store(true, Ordering::SeqCst);
    }
}

fn emit_state(ctrl: &WakeRuntimeControl, cb: &WakeCallbacks, next: WakeAudioState, msg: Option<String>) {
    let mut prev = ctrl.last_state.lock().unwrap_or_else(|e| e.into_inner());
    if *prev != next || msg.is_some() {
        *prev = next;
        drop(prev);
        eprintln!("[wake-audio] state={} msg={}", next.as_str(), msg.as_deref().unwrap_or(""));
        (cb.on_state)(next, msg);
    }
}

/// Spawn the single authoritative native capture thread with an injectable `AudioInput` factory.
pub fn spawn_wake_controller<F>(
    initial_enabled: bool,
    factory: F,
    callbacks: WakeCallbacks,
) -> WakeController
where
    F: Fn() -> Box<dyn AudioInput> + Send + 'static,
{
    let ctrl = Arc::new(WakeRuntimeControl::default());
    ctrl.enabled.store(initial_enabled, Ordering::SeqCst);
    let ctrl_bg = Arc::clone(&ctrl);

    std::thread::Builder::new()
        .name("wingsuit-wasapi-wake".into())
        .spawn(move || {
            run_wake_loop(ctrl_bg, factory, callbacks);
        })
        .expect("spawn wake audio thread");

    WakeController { ctrl }
}

fn run_wake_loop<F>(ctrl: Arc<WakeRuntimeControl>, factory: F, cb: WakeCallbacks)
where
    F: Fn() -> Box<dyn AudioInput> + Send + 'static,
{
    #[cfg(windows)]
    unsafe {
        // Dedicated MTA COM apartment for WASAPI on this capture thread.
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }

    let mut input: Option<Box<dyn AudioInput>> = None;
    let mut vad = AdaptiveEnergyVad::new();
    let mut ring: VecDeque<i16> = VecDeque::with_capacity(RING_CAP_SAMPLES);
    let mut chunk = Vec::with_capacity(2048);
    let mut last_rms_emit = Instant::now() - RMS_EMIT_INTERVAL;
    let mut next_reconnect = Instant::now();
    let mut last_unavail_msg: Option<String> = None;

    while !ctrl.stop.load(Ordering::SeqCst) {
        let enabled = ctrl.enabled.load(Ordering::SeqCst);
        let muted = ctrl.muted.load(Ordering::SeqCst);
        let paused = ctrl.paused_by_session.load(Ordering::SeqCst);
        let unavail = ctrl.take_engine_unavailable_msg();

        if !enabled {
            if let Some(mut dev) = input.take() {
                dev.close();
            }
            ring.clear();
            vad.reset_stream_state();
            last_unavail_msg = None;
            emit_state(&ctrl, &cb, WakeAudioState::Disabled, None);
            std::thread::sleep(Duration::from_millis(120));
            continue;
        }
        if muted {
            if let Some(mut dev) = input.take() {
                dev.close();
            }
            ring.clear();
            vad.reset_stream_state();
            emit_state(&ctrl, &cb, WakeAudioState::Muted, None);
            std::thread::sleep(Duration::from_millis(120));
            continue;
        }
        if paused {
            if let Some(mut dev) = input.take() {
                dev.close();
            }
            ring.clear();
            vad.reset_stream_state();
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        if let Some(err_msg) = unavail {
            if let Some(mut dev) = input.take() {
                dev.close();
            }
            ring.clear();
            vad.reset_stream_state();
            let changed = last_unavail_msg.as_deref() != Some(err_msg.as_str());
            if changed {
                last_unavail_msg = Some(err_msg.clone());
                emit_state(&ctrl, &cb, WakeAudioState::EngineUnavailable, Some(err_msg));
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        last_unavail_msg = None;

        // Open device if not currently active (with bounded reconnect backoff).
        if input.is_none() {
            let now = Instant::now();
            if now < next_reconnect {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            emit_state(&ctrl, &cb, WakeAudioState::Starting, None);
            let mut candidate = factory();
            match candidate.open() {
                Ok(_rate) => {
                    vad.reset_stream_state();
                    input = Some(candidate);
                    emit_state(&ctrl, &cb, WakeAudioState::StandbyListening, None);
                }
                Err(err) => {
                    let st = err.to_wake_state();
                    let msg = err.message();
                    candidate.close();
                    emit_state(&ctrl, &cb, st, Some(msg));
                    next_reconnect = Instant::now() + RECONNECT_BACKOFF;
                    std::thread::sleep(Duration::from_millis(120));
                    continue;
                }
            }
        }

        if ctrl.request_active_capture.swap(false, Ordering::SeqCst) {
            vad.enter_active_capture(Instant::now());
            emit_state(&ctrl, &cb, WakeAudioState::ActiveCapture, None);
        }

        let dev = input.as_mut().unwrap();
        chunk.clear();
        match dev.read_chunk(&mut chunk) {
            Ok(true) => {
                // Keep bounded in-memory rolling ring buffer (never written to disk).
                for &s in &chunk {
                    if ring.len() >= RING_CAP_SAMPLES {
                        ring.pop_front();
                    }
                    ring.push_back(s);
                }
                let now = Instant::now();
                let tts_on = ctrl.tts_speaking.load(Ordering::SeqCst);
                let (rms, ev) = vad.feed(&chunk, tts_on, now);

                // Emit throttled (~28 Hz) RMS while actively capturing or during speech/TTS.
                if (vad.is_active_mode() || vad.is_speaking() || tts_on)
                    && now.saturating_duration_since(last_rms_emit) >= RMS_EMIT_INTERVAL
                {
                    last_rms_emit = now;
                    (cb.on_rms)(rms);
                }

                match ev {
                    Some(VadEvent::SpeechStarted { is_barge_in }) => {
                        if is_barge_in {
                            (cb.on_barge_in)();
                        }
                        if is_barge_in || vad.is_active_mode() {
                            emit_state(&ctrl, &cb, WakeAudioState::ActiveCapture, None);
                        }
                    }
                    Some(VadEvent::UtteranceReady(utt)) => {
                        emit_state(&ctrl, &cb, WakeAudioState::Processing, None);
                        (cb.on_utterance)(utt);
                    }
                    Some(VadEvent::ActiveTimedOut) => {
                        emit_state(&ctrl, &cb, WakeAudioState::StandbyListening, None);
                    }
                    None => {
                        if ctrl.processing.load(Ordering::SeqCst) {
                            emit_state(&ctrl, &cb, WakeAudioState::Processing, None);
                        } else if vad.is_active_mode() {
                            emit_state(&ctrl, &cb, WakeAudioState::ActiveCapture, None);
                        } else if ctrl.current_state() != WakeAudioState::StandbyListening {
                            emit_state(&ctrl, &cb, WakeAudioState::StandbyListening, None);
                        }
                    }
                }
            }
            Ok(false) => {
                // Idle timeout: reflect post-processing return to Standby/Active cleanly.
                if !ctrl.processing.load(Ordering::SeqCst) {
                    if vad.is_active_mode() {
                        emit_state(&ctrl, &cb, WakeAudioState::ActiveCapture, None);
                    } else if matches!(
                        ctrl.current_state(),
                        WakeAudioState::Processing | WakeAudioState::Starting
                    ) {
                        emit_state(&ctrl, &cb, WakeAudioState::StandbyListening, None);
                    }
                }
            }
            Err(AudioReadError::Disconnected) => {
                if let Some(mut old) = input.take() {
                    old.close();
                }
                ring.clear();
                vad.reset_stream_state();
                emit_state(
                    &ctrl,
                    &cb,
                    WakeAudioState::DeviceDisconnected,
                    Some("Microphone disconnected. Waiting to reconnect...".into()),
                );
                next_reconnect = Instant::now() + RECONNECT_BACKOFF;
            }
            Err(AudioReadError::Fatal(msg)) => {
                if let Some(mut old) = input.take() {
                    old.close();
                }
                ring.clear();
                vad.reset_stream_state();
                emit_state(
                    &ctrl,
                    &cb,
                    WakeAudioState::AudioInitError,
                    Some(format!("Microphone read error: {msg}")),
                );
                next_reconnect = Instant::now() + RECONNECT_BACKOFF;
            }
        }
    }

    if let Some(mut dev) = input.take() {
        dev.close();
    }
    emit_state(&ctrl, &cb, WakeAudioState::Disabled, None);
}

/// Linear downmix + resample from arbitrary device format into mono 16 kHz `i16`.
pub fn convert_to_mono_16k_i16(
    bytes: &[u8],
    channels: usize,
    bits_per_sample: u16,
    is_float: bool,
    src_rate: u32,
) -> Vec<i16> {
    if bytes.is_empty() || channels == 0 || src_rate == 0 {
        return Vec::new();
    }
    let mono: Vec<f32> = if is_float && bits_per_sample == 32 {
        let frame_bytes = channels * 4;
        let frames = bytes.len() / frame_bytes;
        let mut out = Vec::with_capacity(frames);
        for f in 0..frames {
            let mut sum = 0.0f32;
            for ch in 0..channels {
                let off = f * frame_bytes + ch * 4;
                let s = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
                sum += if s.is_finite() { s } else { 0.0 };
            }
            out.push((sum / channels as f32).clamp(-1.0, 1.0));
        }
        out
    } else if !is_float && bits_per_sample == 16 {
        let frame_bytes = channels * 2;
        let frames = bytes.len() / frame_bytes;
        let mut out = Vec::with_capacity(frames);
        for f in 0..frames {
            let mut sum = 0.0f32;
            for ch in 0..channels {
                let off = f * frame_bytes + ch * 2;
                let s = i16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32 / 32768.0;
                sum += s;
            }
            out.push((sum / channels as f32).clamp(-1.0, 1.0));
        }
        out
    } else {
        return Vec::new();
    };

    if src_rate == TARGET_SAMPLE_RATE {
        return mono
            .into_iter()
            .map(|v| (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16)
            .collect();
    }

    let out_len = ((mono.len() as u64 * TARGET_SAMPLE_RATE as u64) / src_rate as u64).max(1) as usize;
    let mut resampled = Vec::with_capacity(out_len);
    let max_idx = (mono.len() - 1) as f64;
    for i in 0..out_len {
        let pos = (i as f64 * src_rate as f64) / TARGET_SAMPLE_RATE as f64;
        let idx = pos.floor().min(max_idx) as usize;
        let next = (idx + 1).min(mono.len() - 1);
        let frac = (pos - idx as f64) as f32;
        let v = mono[idx] + (mono[next] - mono[idx]) * frac;
        resampled.push((v * 32767.0).round().clamp(-32768.0, 32767.0) as i16);
    }
    resampled
}

// ============================================================================
// Native Win32 WASAPI shared-mode capture backend
// ============================================================================

#[cfg(windows)]
pub mod wasapi {
    use super::*;
    use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_ENDPOINT_CREATE_FAILED,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::{GUID, PCWSTR};

    const E_NOTFOUND_HR: i32 = 0x8007_0490_u32 as i32; // HRESULT_FROM_WIN32(ERROR_NOT_FOUND)
    const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_GUID: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    pub struct WasapiAudioInput {
        client: Option<IAudioClient>,
        capture: Option<IAudioCaptureClient>,
        event: Option<HANDLE>,
        sample_rate: u32,
        channels: usize,
        bits_per_sample: u16,
        is_float: bool,
    }

    impl Default for WasapiAudioInput {
        fn default() -> Self {
            Self::new()
        }
    }

    impl WasapiAudioInput {
        pub fn new() -> Self {
            Self {
                client: None,
                capture: None,
                event: None,
                sample_rate: TARGET_SAMPLE_RATE,
                channels: 1,
                bits_per_sample: 16,
                is_float: false,
            }
        }
    }

    impl Drop for WasapiAudioInput {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn map_open_hr(hr_code: i32, msg: String) -> AudioOpenError {
        if hr_code == E_ACCESSDENIED.0 {
            AudioOpenError::PermissionDenied
        } else if hr_code == E_NOTFOUND_HR {
            AudioOpenError::NoDevice
        } else if hr_code == AUDCLNT_E_DEVICE_INVALIDATED.0 || hr_code == AUDCLNT_E_ENDPOINT_CREATE_FAILED.0 {
            AudioOpenError::DeviceDisconnected
        } else {
            AudioOpenError::InitError(msg)
        }
    }

    unsafe fn parse_mix_format(pwfx: *const WAVEFORMATEX) -> (u32, usize, u16, bool) {
        let wfx = unsafe { *pwfx };
        let sr = wfx.nSamplesPerSec.max(8_000);
        let ch = (wfx.nChannels as usize).max(1);
        let bits = wfx.wBitsPerSample;
        let mut is_float = wfx.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG;
        if wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG && wfx.cbSize >= 22 {
            // SubFormat GUID sits at offset 24 inside WAVEFORMATEXTENSIBLE (after 18-byte WAVEFORMATEX + 6 bytes).
            let raw = unsafe { std::slice::from_raw_parts(pwfx as *const u8, 40) };
            let sub = GUID {
                data1: u32::from_le_bytes([raw[24], raw[25], raw[26], raw[27]]),
                data2: u16::from_le_bytes([raw[28], raw[29]]),
                data3: u16::from_le_bytes([raw[30], raw[31]]),
                data4: [
                    raw[32], raw[33], raw[34], raw[35], raw[36], raw[37], raw[38], raw[39],
                ],
            };
            is_float = sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_GUID;
        }
        (sr, ch, bits, is_float)
    }

    impl AudioInput for WasapiAudioInput {
        fn open(&mut self) -> Result<u32, AudioOpenError> {
            self.close();
            unsafe {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| map_open_hr(e.code().0, format!("MMDeviceEnumerator: {e}")))?;
                let device = enumerator
                    .GetDefaultAudioEndpoint(eCapture, eConsole)
                    .map_err(|e| map_open_hr(e.code().0, format!("GetDefaultAudioEndpoint: {e}")))?;
                let client: IAudioClient = device
                    .Activate(CLSCTX_INPROC_SERVER, None)
                    .map_err(|e| map_open_hr(e.code().0, format!("IAudioClient Activate: {e}")))?;

                let target_fmt = WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_PCM as u16,
                    nChannels: 1,
                    nSamplesPerSec: TARGET_SAMPLE_RATE,
                    nAvgBytesPerSec: TARGET_SAMPLE_RATE * 2,
                    nBlockAlign: 2,
                    wBitsPerSample: 16,
                    cbSize: 0,
                };
                // 100ms buffer in 100-ns reference time units.
                let buffer_duration_hns: i64 = 1_000_000;
                let auto_flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

                let init_ok = client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    auto_flags,
                    buffer_duration_hns,
                    0,
                    &target_fmt,
                    None,
                );
                if init_ok.is_ok() {
                    self.sample_rate = TARGET_SAMPLE_RATE;
                    self.channels = 1;
                    self.bits_per_sample = 16;
                    self.is_float = false;
                } else {
                    // Driver rejected AUTOCONVERTPCM: fall back to device mix format + software resampler.
                    let mix_ptr = client
                        .GetMixFormat()
                        .map_err(|e| map_open_hr(e.code().0, format!("GetMixFormat: {e}")))?;
                    let (sr, ch, bits, is_float) = parse_mix_format(mix_ptr);
                    let res = client.Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                        buffer_duration_hns,
                        0,
                        mix_ptr,
                        None,
                    );
                    CoTaskMemFree(Some(mix_ptr as *const _));
                    res.map_err(|e| map_open_hr(e.code().0, format!("IAudioClient Initialize(mix): {e}")))?;
                    self.sample_rate = sr;
                    self.channels = ch;
                    self.bits_per_sample = bits;
                    self.is_float = is_float;
                }

                let ev = CreateEventW(None, false, false, PCWSTR::null())
                    .map_err(|e| AudioOpenError::InitError(format!("CreateEventW: {e}")))?;
                if let Err(e) = client.SetEventHandle(ev) {
                    let _ = CloseHandle(ev);
                    return Err(map_open_hr(e.code().0, format!("SetEventHandle: {e}")));
                }
                let capture: IAudioCaptureClient = match client.GetService() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = CloseHandle(ev);
                        return Err(map_open_hr(e.code().0, format!("GetService(Capture): {e}")));
                    }
                };
                if let Err(e) = client.Start() {
                    let _ = CloseHandle(ev);
                    return Err(map_open_hr(e.code().0, format!("IAudioClient Start: {e}")));
                }
                self.client = Some(client);
                self.capture = Some(capture);
                self.event = Some(ev);
                Ok(self.sample_rate)
            }
        }

        fn read_chunk(&mut self, out: &mut Vec<i16>) -> Result<bool, AudioReadError> {
            let (Some(ev), Some(capture)) = (self.event, self.capture.as_ref()) else {
                return Err(AudioReadError::Disconnected);
            };
            let wait = unsafe { WaitForSingleObject(ev, 80) };
            if wait != WAIT_OBJECT_0 {
                return Ok(false);
            }
            let mut got_any = false;
            let frame_bytes = self.channels * ((self.bits_per_sample as usize) / 8).max(1);
            loop {
                let pkt = unsafe { capture.GetNextPacketSize() };
                let frames_avail = match pkt {
                    Ok(n) => n,
                    Err(e) => {
                        if e.code().0 == AUDCLNT_E_DEVICE_INVALIDATED.0 {
                            return Err(AudioReadError::Disconnected);
                        }
                        return Err(AudioReadError::Fatal(format!("GetNextPacketSize: {e}")));
                    }
                };
                if frames_avail == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames: u32 = 0;
                let mut flags: u32 = 0;
                let res = unsafe { capture.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None) };
                if let Err(e) = res {
                    if e.code().0 == AUDCLNT_E_DEVICE_INVALIDATED.0 {
                        return Err(AudioReadError::Disconnected);
                    }
                    return Err(AudioReadError::Fatal(format!("GetBuffer: {e}")));
                }
                if num_frames > 0 {
                    got_any = true;
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null() {
                        let out_len = ((num_frames as u64 * TARGET_SAMPLE_RATE as u64) / self.sample_rate as u64)
                            .max(1) as usize;
                        out.extend(std::iter::repeat_n(0i16, out_len));
                    } else {
                        let total_bytes = num_frames as usize * frame_bytes;
                        let slice = unsafe { std::slice::from_raw_parts(data_ptr, total_bytes) };
                        let converted = convert_to_mono_16k_i16(
                            slice,
                            self.channels,
                            self.bits_per_sample,
                            self.is_float,
                            self.sample_rate,
                        );
                        out.extend(converted);
                    }
                }
                let rel = unsafe { capture.ReleaseBuffer(num_frames) };
                if let Err(e) = rel
                    && e.code().0 == AUDCLNT_E_DEVICE_INVALIDATED.0
                {
                    return Err(AudioReadError::Disconnected);
                }
            }
            Ok(got_any)
        }

        fn close(&mut self) {
            if let Some(client) = self.client.take() {
                unsafe {
                    let _ = client.Stop();
                }
            }
            self.capture = None;
            if let Some(ev) = self.event.take() {
                unsafe {
                    let _ = CloseHandle(ev);
                }
            }
        }

        fn device_rate(&self) -> u32 {
            self.sample_rate
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct FakeAudioInput {
        script: Arc<Mutex<VecDeque<Result<Vec<i16>, AudioReadError>>>>,
        open_plan: Arc<Mutex<VecDeque<Result<u32, AudioOpenError>>>>,
        opened: Arc<AtomicUsize>,
        closed: Arc<AtomicUsize>,
    }

    impl AudioInput for FakeAudioInput {
        fn open(&mut self) -> Result<u32, AudioOpenError> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            self.open_plan
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(TARGET_SAMPLE_RATE))
        }

        fn read_chunk(&mut self, out: &mut Vec<i16>) -> Result<bool, AudioReadError> {
            match self.script.lock().unwrap().pop_front() {
                Some(Ok(v)) => {
                    out.extend(v);
                    Ok(true)
                }
                Some(Err(e)) => Err(e),
                None => {
                    std::thread::sleep(Duration::from_millis(15));
                    Ok(false)
                }
            }
        }

        fn close(&mut self) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }

        fn device_rate(&self) -> u32 {
            TARGET_SAMPLE_RATE
        }
    }

    fn tone(len: usize, amp: i16) -> Vec<i16> {
        (0..len)
            .map(|i| if (i / 16) % 2 == 0 { amp } else { -amp })
            .collect()
    }

    #[test]
    fn adaptive_vad_ignores_quiet_noise_and_emits_speech_utterance() {
        let mut vad = AdaptiveEnergyVad::new();
        let t0 = Instant::now();
        // Calibrate with low hum (~0.004)
        for i in 0..14 {
            let (_, ev) = vad.feed(&tone(320, 120), false, t0 + Duration::from_millis(i * 20));
            assert!(ev.is_none());
        }
        // Sustained fan hum slightly above noise floor must not trigger utterance
        for i in 14..30 {
            let (_, ev) = vad.feed(&tone(320, 180), false, t0 + Duration::from_millis(i * 20));
            assert!(ev.is_none());
        }
        // Clear speech burst (~400ms) followed by silence (~700ms)
        let mut started = false;
        let mut ready = None;
        for i in 30..50 {
            let (_, ev) = vad.feed(&tone(320, 9000), false, t0 + Duration::from_millis(i * 20));
            if matches!(ev, Some(VadEvent::SpeechStarted { is_barge_in: false })) {
                started = true;
            }
        }
        for i in 50..90 {
            let (_, ev) = vad.feed(&tone(320, 80), false, t0 + Duration::from_millis(i * 20));
            if let Some(VadEvent::UtteranceReady(u)) = ev {
                ready = Some(u);
                break;
            }
        }
        assert!(started, "expected speech start");
        let utt = ready.expect("expected utterance ready");
        assert!(!utt.after_wake_or_barge);
        assert!(utt.pcm_bytes.len() >= MIN_UTTERANCE_SAMPLES * 2);
    }

    #[test]
    fn fake_stream_recovers_from_device_disconnect_and_reports_permission_denied() {
        let states = Arc::new(Mutex::new(Vec::<WakeAudioState>::new()));
        let states_cb = Arc::clone(&states);
        let script = Arc::new(Mutex::new(VecDeque::new()));
        let open_plan = Arc::new(Mutex::new(VecDeque::new()));
        let opened = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));

        open_plan.lock().unwrap().push_back(Err(AudioOpenError::PermissionDenied));
        open_plan.lock().unwrap().push_back(Ok(TARGET_SAMPLE_RATE));
        open_plan.lock().unwrap().push_back(Ok(TARGET_SAMPLE_RATE));
        script.lock().unwrap().push_back(Err(AudioReadError::Disconnected));

        let s2 = Arc::clone(&script);
        let op2 = Arc::clone(&open_plan);
        let o2 = Arc::clone(&opened);
        let c2 = Arc::clone(&closed);

        let ctl = spawn_wake_controller(
            true,
            move || {
                Box::new(FakeAudioInput {
                    script: Arc::clone(&s2),
                    open_plan: Arc::clone(&op2),
                    opened: Arc::clone(&o2),
                    closed: Arc::clone(&c2),
                })
            },
            WakeCallbacks {
                on_state: Arc::new(move |st, _| states_cb.lock().unwrap().push(st)),
                on_rms: Arc::new(|_| {}),
                on_barge_in: Arc::new(|| {}),
                on_utterance: Arc::new(|_| {}),
            },
        );

        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            let list = states.lock().unwrap();
            if list.contains(&WakeAudioState::PermissionDenied)
                && list.contains(&WakeAudioState::DeviceDisconnected)
                && list.iter().filter(|s| **s == WakeAudioState::StandbyListening).count() >= 2
            {
                break;
            }
            drop(list);
            std::thread::sleep(Duration::from_millis(40));
        }

        ctl.set_enabled(false);
        std::thread::sleep(Duration::from_millis(180));
        ctl.stop();
        std::thread::sleep(Duration::from_millis(80));

        let seen = states.lock().unwrap().clone();
        assert!(seen.contains(&WakeAudioState::PermissionDenied), "seen={seen:?}");
        assert!(seen.contains(&WakeAudioState::DeviceDisconnected), "seen={seen:?}");
        assert!(seen.contains(&WakeAudioState::Disabled), "seen={seen:?}");
        assert!(opened.load(Ordering::SeqCst) >= 3);
        assert!(closed.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn resampler_converts_stereo_48k_float_to_mono_16k_i16() {
        let mut bytes = Vec::new();
        for _ in 0..480 {
            bytes.extend_from_slice(&0.5f32.to_le_bytes());
            bytes.extend_from_slice(&0.5f32.to_le_bytes());
        }
        let out = convert_to_mono_16k_i16(&bytes, 2, 32, true, 48_000);
        assert_eq!(out.len(), 160);
        assert!((out[10] - 16384).abs() < 10, "got {}", out[10]);
    }
}
