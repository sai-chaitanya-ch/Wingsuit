//! OS-neutral native text-to-speech types, voice resolution, clamping, and
//! non-overlapping cancellation state machine.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use serde::{Deserialize, Serialize};

pub const DEFAULT_TTS_RATE: f64 = 1.0;
pub const MIN_TTS_RATE: f64 = 0.5;
pub const MAX_TTS_RATE: f64 = 2.0;

pub const DEFAULT_TTS_VOLUME: u32 = 100;
pub const MAX_TTS_VOLUME: u32 = 100;

/// Metadata for an installed OS speech voice.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceInfo {
    pub id: String,
    pub name: String,
    pub language: String,
    pub gender: String,
    pub is_default: bool,
}

/// Lifecycle state reported to the UI.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TtsState {
    Idle,
    Speaking,
    Stopped,
    Error,
}

impl TtsState {
    pub fn as_str(self) -> &'static str {
        match self {
            TtsState::Idle => "idle",
            TtsState::Speaking => "speaking",
            TtsState::Stopped => "stopped",
            TtsState::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TtsEvent {
    pub state: TtsState,
    pub voice: Option<String>,
    pub warning: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeakRequest {
    pub utterance_id: u64,
    pub text: String,
    pub voice_id: String,
    pub language_hint: String,
    pub rate: f64,
    pub volume: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedVoice {
    pub voice: VoiceInfo,
    pub warning: Option<String>,
}

/// Clamp speaking rate to WinRT `SpeechSynthesizerOptions::SpeakingRate` range (0.5x..=2.0x).
pub fn clamp_rate(raw: f64) -> f64 {
    if !raw.is_finite() {
        return DEFAULT_TTS_RATE;
    }
    raw.clamp(MIN_TTS_RATE, MAX_TTS_RATE)
}

/// Clamp speaking volume percentage to 0..=100.
pub fn clamp_volume(raw: u32) -> u32 {
    raw.min(MAX_TTS_VOLUME)
}

/// Normalize a BCP-47 / Wingsuit language setting to its base lowercase subtag for voice matching.
pub fn base_lang(code: &str) -> String {
    let trimmed = code.trim().to_ascii_lowercase().replace('_', "-");
    match trimmed.as_str() {
        "" | "auto" | "detect" => String::new(),
        "hinglish" | "hi-latn" => "hi".to_string(),
        other => other.split('-').next().unwrap_or("").to_string(),
    }
}

/// Choose the best installed voice without silently hiding a missing voice or unsupported language.
pub fn resolve_voice(voices: &[VoiceInfo], preferred_id: &str, language_hint: &str) -> Result<ResolvedVoice, String> {
    if voices.is_empty() {
        return Err("No Windows speech voices are installed on this PC.".into());
    }

    let pref = preferred_id.trim();
    if !pref.is_empty() {
        if let Some(v) = voices
            .iter()
            .find(|v| v.id.eq_ignore_ascii_case(pref) || v.name.eq_ignore_ascii_case(pref))
        {
            return Ok(ResolvedVoice {
                voice: v.clone(),
                warning: None,
            });
        }
    }

    let lang = base_lang(language_hint);
    let fallback = voices
        .iter()
        .find(|v| v.is_default)
        .or_else(|| voices.first())
        .cloned()
        .expect("non-empty voices");

    if !lang.is_empty() {
        if let Some(v) = voices.iter().find(|v| base_lang(&v.language) == lang) {
            let warning = if !pref.is_empty() {
                Some(format!(
                    "Saved voice was unavailable; using {} ({}).",
                    v.name, v.language
                ))
            } else {
                None
            };
            return Ok(ResolvedVoice {
                voice: v.clone(),
                warning,
            });
        }
        let label = match lang.as_str() {
            "hi" => "Hindi (hi)",
            "en" => "English (en)",
            other => other,
        };
        let extra = if !pref.is_empty() {
            " Saved voice was also unavailable."
        } else {
            ""
        };
        return Ok(ResolvedVoice {
            voice: fallback.clone(),
            warning: Some(format!(
                "No {label} speech voice is installed on this PC.{extra} Using {} ({}). Install a language speech pack in Windows Settings > Time & language > Speech.",
                fallback.name, fallback.language
            )),
        });
    }

    let warning = if !pref.is_empty() {
        Some(format!(
            "Saved voice was unavailable; using {} ({}).",
            fallback.name, fallback.language
        ))
    } else {
        None
    };
    Ok(ResolvedVoice {
        voice: fallback,
        warning,
    })
}

/// Normalize text sent to TTS so empty or symbol-only strings do not trigger useless audio.
pub fn normalize_speech_text(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if !collapsed.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    collapsed.chars().take(1200).collect()
}

/// Injectable platform synthesizer/player backend so TTS lifecycle & overlap rules are unit-tested anywhere.
pub trait TtsBackend: Send + 'static {
    fn list_voices(&mut self) -> Result<Vec<VoiceInfo>, String>;
    /// Synthesize and play `req`, polling `is_cancelled` frequently and returning:
    /// - `Ok(true)` if playback finished naturally
    /// - `Ok(false)` if cancelled early
    /// - `Err(msg)` on error
    fn speak(
        &mut self,
        req: &SpeakRequest,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Option<String>, Option<String>, bool), String>;
    /// Immediately abort any active playback (safe to call from any thread).
    fn purge(&self);
}

enum WorkerCmd {
    Speak(SpeakRequest),
}

/// Thread-safe handle driving non-overlapping native speech output with instant cancellation.
pub struct TtsController {
    generation: Arc<AtomicU64>,
    state: Arc<Mutex<TtsState>>,
    tx: Mutex<Option<mpsc::Sender<WorkerCmd>>>,
    purger: Arc<dyn Fn() + Send + Sync>,
    on_event: Arc<dyn Fn(TtsEvent) + Send + Sync>,
}

impl TtsController {
    pub fn start(
        mut backend: Box<dyn TtsBackend>,
        purger: Arc<dyn Fn() + Send + Sync>,
        on_event: Arc<dyn Fn(TtsEvent) + Send + Sync>,
    ) -> Self {
        let generation = Arc::new(AtomicU64::new(0));
        let state = Arc::new(Mutex::new(TtsState::Idle));
        let (tx, rx) = mpsc::channel::<WorkerCmd>();

        let gen_w = Arc::clone(&generation);
        let state_w = Arc::clone(&state);
        let ev_w = Arc::clone(&on_event);
        std::thread::Builder::new()
            .name("wingsuit-tts".into())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    let WorkerCmd::Speak(mut req) = cmd;
                    // Drain stale queued utterances so rapid responses never pile up or overlap.
                    while let Ok(WorkerCmd::Speak(newer)) = rx.try_recv() {
                        req = newer;
                    }
                    if req.utterance_id != gen_w.load(Ordering::SeqCst) {
                        continue;
                    }
                    *state_w.lock().unwrap_or_else(|e| e.into_inner()) = TtsState::Speaking;
                    ev_w(TtsEvent {
                        state: TtsState::Speaking,
                        voice: None,
                        warning: None,
                        error: None,
                    });
                    let current_gen = req.utterance_id;
                    let is_cancelled = || gen_w.load(Ordering::SeqCst) != current_gen;
                    let res = backend.speak(&req, &is_cancelled);
                    // Only report completion/error if this utterance was not superseded or stopped.
                    if gen_w.load(Ordering::SeqCst) != current_gen {
                        continue;
                    }
                    match res {
                        Ok((voice, warning, completed)) => {
                            let next = if completed { TtsState::Idle } else { TtsState::Stopped };
                            *state_w.lock().unwrap_or_else(|e| e.into_inner()) = next;
                            ev_w(TtsEvent {
                                state: next,
                                voice,
                                warning,
                                error: None,
                            });
                        }
                        Err(err) => {
                            *state_w.lock().unwrap_or_else(|e| e.into_inner()) = TtsState::Error;
                            ev_w(TtsEvent {
                                state: TtsState::Error,
                                voice: None,
                                warning: None,
                                error: Some(err),
                            });
                        }
                    }
                }
            })
            .expect("spawn wingsuit-tts thread");

        Self {
            generation,
            state,
            tx: Mutex::new(Some(tx)),
            purger,
            on_event,
        }
    }

    pub fn current_state(&self) -> TtsState {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue speech, immediately purging any currently playing utterance so speech never overlaps.
    pub fn speak(&self, text: &str, voice_id: &str, language_hint: &str, rate: f64, volume: u32) {
        let cleaned = normalize_speech_text(text);
        if cleaned.is_empty() {
            return;
        }
        let utterance_id = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        (self.purger)();
        let req = SpeakRequest {
            utterance_id,
            text: cleaned,
            voice_id: voice_id.trim().to_string(),
            language_hint: language_hint.trim().to_string(),
            rate: clamp_rate(rate),
            volume: clamp_volume(volume),
        };
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(WorkerCmd::Speak(req));
        }
    }

    /// Immediately cancel active speech and report `Stopped` if speech was active.
    pub fn stop(&self) {
        let was_speaking = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let active = *st == TtsState::Speaking;
            if active {
                *st = TtsState::Stopped;
            }
            active
        };
        self.generation.fetch_add(1, Ordering::SeqCst);
        (self.purger)();
        if was_speaking {
            (self.on_event)(TtsEvent {
                state: TtsState::Stopped,
                voice: None,
                warning: None,
                error: None,
            });
        }
    }
}

impl Drop for TtsController {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        (self.purger)();
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn sample_voices() -> Vec<VoiceInfo> {
        vec![
            VoiceInfo {
                id: "id-david".into(),
                name: "Microsoft David".into(),
                language: "en-US".into(),
                gender: "Male".into(),
                is_default: true,
            },
            VoiceInfo {
                id: "id-heera".into(),
                name: "Microsoft Heera".into(),
                language: "en-IN".into(),
                gender: "Female".into(),
                is_default: false,
            },
        ]
    }

    struct FakeTtsBackend {
        started: Arc<AtomicUsize>,
        concurrent: Arc<AtomicUsize>,
        max_concurrent: Arc<AtomicUsize>,
        purges: Arc<AtomicUsize>,
        fail_msg: Option<String>,
        hold_ms: u64,
    }

    impl TtsBackend for FakeTtsBackend {
        fn list_voices(&mut self) -> Result<Vec<VoiceInfo>, String> {
            Ok(sample_voices())
        }

        fn speak(
            &mut self,
            req: &SpeakRequest,
            is_cancelled: &dyn Fn() -> bool,
        ) -> Result<(Option<String>, Option<String>, bool), String> {
            if let Some(err) = &self.fail_msg {
                return Err(err.clone());
            }
            let now = self.concurrent.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_concurrent.fetch_max(now, Ordering::SeqCst);
            self.started.fetch_add(1, Ordering::SeqCst);
            let mut waited = 0u64;
            let mut completed = true;
            while waited < self.hold_ms {
                if is_cancelled() {
                    completed = false;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                waited += 10;
            }
            self.concurrent.fetch_sub(1, Ordering::SeqCst);
            let rv = resolve_voice(&sample_voices(), &req.voice_id, &req.language_hint)?;
            Ok((Some(rv.voice.name), rv.warning, completed))
        }

        fn purge(&self) {
            self.purges.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn clamp_helpers_enforce_bounds() {
        assert_eq!(clamp_rate(0.1), MIN_TTS_RATE);
        assert_eq!(clamp_rate(5.0), MAX_TTS_RATE);
        assert_eq!(clamp_rate(f64::NAN), DEFAULT_TTS_RATE);
        assert_eq!(clamp_rate(1.25), 1.25);
        assert_eq!(clamp_volume(0), 0);
        assert_eq!(clamp_volume(150), MAX_TTS_VOLUME);
    }

    #[test]
    fn resolve_voice_warns_honestly_when_hindi_or_saved_voice_missing() {
        let voices = sample_voices();
        // Exact ID match
        let r = resolve_voice(&voices, "id-heera", "en").unwrap();
        assert_eq!(r.voice.name, "Microsoft Heera");
        assert!(r.warning.is_none());

        // Missing Hindi voice falls back cleanly with honest warning
        let r = resolve_voice(&voices, "", "hi-Latn").unwrap();
        assert_eq!(r.voice.name, "Microsoft David");
        let w = r.warning.unwrap();
        assert!(w.contains("Hindi (hi)"), "{w}");
        assert!(w.contains("Windows Settings"), "{w}");

        // Missing saved voice falls back cleanly with warning
        let r = resolve_voice(&voices, "nonexistent-voice", "en").unwrap();
        assert_eq!(r.voice.name, "Microsoft David");
        assert!(r.warning.unwrap().contains("unavailable"));

        // Empty voice catalog returns explicit error
        assert!(resolve_voice(&[], "", "en").is_err());
    }

    #[test]
    fn stop_cancels_speaking_immediately_and_reports_stopped() {
        let events = Arc::new(Mutex::new(Vec::<TtsEvent>::new()));
        let purges = Arc::new(AtomicUsize::new(0));
        let ev_c = Arc::clone(&events);
        let purges_c = Arc::clone(&purges);
        let ctrl = TtsController::start(
            Box::new(FakeTtsBackend {
                started: Arc::new(AtomicUsize::new(0)),
                concurrent: Arc::new(AtomicUsize::new(0)),
                max_concurrent: Arc::new(AtomicUsize::new(0)),
                purges: Arc::clone(&purges),
                fail_msg: None,
                hold_ms: 600,
            }),
            Arc::new(move || {
                purges_c.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(move |e| ev_c.lock().unwrap().push(e)),
        );

        ctrl.speak("Hello world", "id-david", "en", 1.0, 90);
        for _ in 0..30 {
            if ctrl.current_state() == TtsState::Speaking {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ctrl.current_state(), TtsState::Speaking);
        ctrl.stop();
        assert_eq!(ctrl.current_state(), TtsState::Stopped);
        assert!(purges.load(Ordering::SeqCst) >= 2);
        std::thread::sleep(Duration::from_millis(40));
        let evs = events.lock().unwrap().clone();
        assert!(evs.iter().any(|e| e.state == TtsState::Speaking));
        assert_eq!(evs.last().unwrap().state, TtsState::Stopped);
    }

    #[test]
    fn overlapping_speaks_never_run_concurrently_and_finish_idle() {
        let concurrent = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(Mutex::new(Vec::<TtsEvent>::new()));
        let ev_c = Arc::clone(&events);
        let ctrl = TtsController::start(
            Box::new(FakeTtsBackend {
                started: Arc::new(AtomicUsize::new(0)),
                concurrent: Arc::clone(&concurrent),
                max_concurrent: Arc::clone(&max_concurrent),
                purges: Arc::new(AtomicUsize::new(0)),
                fail_msg: None,
                hold_ms: 80,
            }),
            Arc::new(|| {}),
            Arc::new(move |e| ev_c.lock().unwrap().push(e)),
        );

        ctrl.speak("First message", "id-david", "en", 1.0, 100);
        std::thread::sleep(Duration::from_millis(15));
        ctrl.speak("Second message", "id-heera", "en", 1.1, 80);
        for _ in 0..40 {
            if ctrl.current_state() == TtsState::Idle
                && events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| e.voice.as_deref() == Some("Microsoft Heera"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
        assert_eq!(ctrl.current_state(), TtsState::Idle);
    }

    #[test]
    fn missing_voice_error_transitions_to_error_state() {
        let events = Arc::new(Mutex::new(Vec::<TtsEvent>::new()));
        let ev_c = Arc::clone(&events);
        let ctrl = TtsController::start(
            Box::new(FakeTtsBackend {
                started: Arc::new(AtomicUsize::new(0)),
                concurrent: Arc::new(AtomicUsize::new(0)),
                max_concurrent: Arc::new(AtomicUsize::new(0)),
                purges: Arc::new(AtomicUsize::new(0)),
                fail_msg: Some("No Windows speech voices are installed.".into()),
                hold_ms: 10,
            }),
            Arc::new(|| {}),
            Arc::new(move |e| ev_c.lock().unwrap().push(e)),
        );
        ctrl.speak("Test error", "", "en", 1.0, 100);
        for _ in 0..30 {
            if ctrl.current_state() == TtsState::Error {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ctrl.current_state(), TtsState::Error);
        let evs = events.lock().unwrap();
        assert_eq!(
            evs.last().unwrap().error.as_deref(),
            Some("No Windows speech voices are installed.")
        );
    }
}
