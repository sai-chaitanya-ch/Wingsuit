//! TTS self-echo protection and barge-in allowance guard for Windows voice capture.
//!
//! Prevents Wingsuit from interpreting its own WinRT TTS playback (or the brief
//! speaker/room decay right after playback stops or is cancelled) as a user
//! command, while **never** suppressing explicit stop/barge-in commands.

use std::time::{Duration, Instant};

/// Post-playback tail to ignore room reverberation / delayed mic buffers.
pub const PLAYBACK_TAIL: Duration = Duration::from_millis(350);
/// Shorter post-cancel tail after user barges in or presses stop.
pub const CANCEL_TAIL: Duration = Duration::from_millis(260);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EchoDecision {
    /// Deliver normally to voice intent routing.
    Accept,
    /// Suppress as likely self-echo of Wingsuit's own TTS audio.
    SuppressSelfEcho { reason: &'static str },
}

#[derive(Debug, Default)]
pub struct SpeechFeedbackGuard {
    speaking: bool,
    last_spoken_norm: String,
    tail_until: Option<Instant>,
    suppress_count: u64,
}

impl SpeechFeedbackGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that TTS playback started with `text`.
    pub fn mark_started(&mut self, text: &str) {
        self.speaking = true;
        self.last_spoken_norm = normalize_echo_text(text);
        self.tail_until = None;
    }

    /// Record that TTS playback finished naturally.
    pub fn mark_stopped(&mut self, now: Instant) {
        self.speaking = false;
        self.tail_until = Some(now + PLAYBACK_TAIL);
    }

    /// Record that TTS playback was cancelled / interrupted by the user.
    pub fn mark_cancelled(&mut self, now: Instant) {
        self.speaking = false;
        self.tail_until = Some(now + CANCEL_TAIL);
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    pub fn in_guard_window(&self, now: Instant) -> bool {
        self.speaking || self.tail_until.is_some_and(|t| now < t)
    }

    pub fn suppressed_count(&self) -> u64 {
        self.suppress_count
    }

    /// Decide whether a transcript captured at `now` is genuine user speech or
    /// likely self-echo from Wingsuit's own TTS playback.
    ///
    /// Explicit stop/cancel/barge-in phrases are **never** suppressed.
    pub fn evaluate(&mut self, transcript: &str, now: Instant) -> EchoDecision {
        let norm = normalize_echo_text(transcript);
        if norm.is_empty() {
            return EchoDecision::Accept;
        }
        // Stop / cancel / barge-in words ALWAYS break through playback & echo tails.
        if is_barge_in_stop_phrase(&norm) {
            return EchoDecision::Accept;
        }
        if !self.in_guard_window(now) {
            return EchoDecision::Accept;
        }
        if self.is_likely_self_echo(&norm) {
            self.suppress_count += 1;
            return EchoDecision::SuppressSelfEcho {
                reason: if self.speaking {
                    "matched_active_tts"
                } else {
                    "matched_tts_tail"
                },
            };
        }
        EchoDecision::Accept
    }

    fn is_likely_self_echo(&self, norm_heard: &str) -> bool {
        if self.last_spoken_norm.is_empty() {
            return false;
        }
        // Exact or direct substring match (e.g. mic caught the last clause of TTS).
        if norm_heard.len() >= 4 && self.last_spoken_norm.contains(norm_heard) {
            return true;
        }
        // Token overlap ratio: if >= 65% of heard words appear in the TTS text (min 2 words),
        // treat as echo rather than a distinct user instruction.
        let heard_tokens: Vec<&str> = norm_heard.split_whitespace().collect();
        if heard_tokens.len() < 2 {
            return false;
        }
        let spoken_tokens: Vec<&str> = self.last_spoken_norm.split_whitespace().collect();
        let matched = heard_tokens
            .iter()
            .filter(|t| t.len() >= 2 && spoken_tokens.contains(t))
            .count();
        (matched as f64 / heard_tokens.len() as f64) >= 0.65
    }
}

/// Normalize punctuation/case/whitespace for echo & stop matching.
pub fn normalize_echo_text(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// True for whole-utterance stop / interrupt / barge-in commands (English & Hinglish).
pub fn is_barge_in_stop_phrase(norm: &str) -> bool {
    let mut s = norm;
    for lead in [
        "hey wingsuit ",
        "ok wingsuit ",
        "okay wingsuit ",
        "wingsuit ",
        "please ",
    ] {
        if let Some(rest) = s.strip_prefix(lead) {
            s = rest.trim();
        }
    }
    matches!(
        s,
        "stop"
            | "stop it"
            | "stop now"
            | "stop talking"
            | "stop speaking"
            | "stop wingsuit"
            | "cancel"
            | "cancel that"
            | "pause"
            | "quiet"
            | "be quiet"
            | "hush"
            | "shush"
            | "shut up"
            | "never mind"
            | "nevermind"
            | "abort"
            | "ruko"
            | "ruk jao"
            | "band karo"
            | "chup"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_tts_self_echo_during_playback_and_tail_but_not_after() {
        let mut guard = SpeechFeedbackGuard::new();
        let t0 = Instant::now();
        guard.mark_started("Opening YouTube in your default browser right now");

        assert_eq!(
            guard.evaluate(
                "opening youtube in your default browser",
                t0 + Duration::from_millis(100)
            ),
            EchoDecision::SuppressSelfEcho {
                reason: "matched_active_tts"
            }
        );

        // Tail after normal completion (+350ms)
        let t_stop = t0 + Duration::from_millis(500);
        guard.mark_stopped(t_stop);
        assert_eq!(
            guard.evaluate("default browser right now", t_stop + Duration::from_millis(200)),
            EchoDecision::SuppressSelfEcho {
                reason: "matched_tts_tail"
            }
        );
        // After tail expires, identical words are accepted again
        assert_eq!(
            guard.evaluate("default browser right now", t_stop + Duration::from_millis(450)),
            EchoDecision::Accept
        );
        assert_eq!(guard.suppressed_count(), 2);
    }

    #[test]
    fn cancel_uses_shorter_tail_and_never_suppresses_stop_or_new_command() {
        let mut guard = SpeechFeedbackGuard::new();
        let t0 = Instant::now();
        guard.mark_started("I am checking your calendar and reminders for today");

        // Explicit stop/barge-in MUST pass through even while actively speaking
        assert_eq!(guard.evaluate("stop", t0), EchoDecision::Accept);
        assert_eq!(guard.evaluate("hey wingsuit stop", t0), EchoDecision::Accept);
        assert_eq!(guard.evaluate("ruko", t0), EchoDecision::Accept);
        assert_eq!(guard.evaluate("quiet", t0), EchoDecision::Accept);

        // Distinct user command during playback MUST pass through
        assert_eq!(guard.evaluate("open notepad instead", t0), EchoDecision::Accept);

        // Shorter cancel tail (+260ms)
        guard.mark_cancelled(t0);
        assert!(guard.in_guard_window(t0 + Duration::from_millis(200)));
        assert!(!guard.in_guard_window(t0 + Duration::from_millis(300)));
    }
}
