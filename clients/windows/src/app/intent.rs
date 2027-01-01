//! Monotonic `intent_generation` fencing and voice steering classification.
//!
//! Ensures stale asynchronous STT wake probes, late responses, or superseded
//! TTS utterances cannot execute actions after a newer instruction, correction,
//! or cancellation arrives — while preserving active task context for explicit
//! follow-ups / continuations.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::win::speech_guard::{is_barge_in_stop_phrase, normalize_echo_text};

/// Hard bound on queued voice follow-ups waiting behind an active task.
pub const MAX_CONTINUATIONS: usize = 4;
/// Stale voice follow-ups expire after 30s so delayed commands never surprise the user.
pub const CONTINUATION_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedContinuation {
    pub text: String,
    pub mode: String,
    pub target_app: Option<String>,
    /// Voice continuations never escalate Drive consent on their own.
    pub drive_consented: bool,
    pub intent_gen: u64,
    pub enqueued_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushContinuation {
    Enqueued,
    Duplicate,
    QueueFull,
    Stale,
    Empty,
}

/// Bounded, FIFO, deduplicating, TTL-expiring, generation-fenced queue for
/// voice `Continuation` follow-ups arriving while another task is executing.
#[derive(Debug, Default)]
pub struct ContinuationQueue {
    items: VecDeque<QueuedContinuation>,
}

impl ContinuationQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Purge expired and generation-mismatched entries.
    pub fn prune(&mut self, now: Instant, active_gen: u64) {
        self.items.retain(|it| {
            it.intent_gen == active_gen && now.saturating_duration_since(it.enqueued_at) < CONTINUATION_TTL
        });
    }

    /// Enqueue a voice continuation if fresh, non-duplicate, and under `MAX_CONTINUATIONS`.
    /// Always enforces `drive_consented = false` so queued voice speech never escalates consent.
    pub fn push(&mut self, mut item: QueuedContinuation, now: Instant, active_gen: u64) -> PushContinuation {
        self.prune(now, active_gen);
        if item.intent_gen != active_gen {
            return PushContinuation::Stale;
        }
        let norm = normalize_echo_text(&item.text);
        if norm.is_empty() {
            return PushContinuation::Empty;
        }
        if self.items.iter().any(|it| normalize_echo_text(&it.text) == norm) {
            return PushContinuation::Duplicate;
        }
        if self.items.len() >= MAX_CONTINUATIONS {
            return PushContinuation::QueueFull;
        }
        item.drive_consented = false;
        item.enqueued_at = now;
        self.items.push_back(item);
        PushContinuation::Enqueued
    }

    /// Pop the oldest valid continuation matching `active_gen` and within `CONTINUATION_TTL`.
    pub fn pop_fresh(&mut self, now: Instant, active_gen: u64) -> Option<QueuedContinuation> {
        self.prune(now, active_gen);
        self.items.pop_front()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// True when a post-barge-in utterance (without wake phrase) carries enough
/// explicit user content to route safely through the standard router & consent gates.
pub fn is_routable_post_barge_in_text(raw: &str) -> bool {
    let norm = normalize_echo_text(raw);
    if norm.is_empty() {
        return false;
    }
    if is_barge_in_stop_phrase(&norm) {
        return true;
    }
    norm.split_whitespace().count() >= 2
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceIntentKind {
    /// Explicit cancellation ("stop", "cancel", "ruko", "band karo").
    Cancel,
    /// User corrects the previous instruction ("no, I said ...", "actually ...").
    Correction,
    /// Follow-up continuing the current task context ("continue", "resume", "next").
    Continuation,
    /// Fresh standalone command or new task.
    NewTask,
}

#[derive(Debug, Default)]
pub struct IntentFence {
    generation: AtomicU64,
}

impl IntentFence {
    pub const fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
        }
    }

    /// Snapshot the active generation for an async STT/LLM/probe operation.
    pub fn current(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Advance the generation when the user cancels, corrects, or issues a new intent.
    pub fn bump(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// True only when an async result still belongs to the latest user intent.
    pub fn is_fresh(&self, captured: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == captured
    }
}

/// Classify a finalized user utterance into cancellation, correction,
/// continuation, or a fresh task without bypassing any safety confirmation.
pub fn classify_voice_intent(raw: &str, has_active_task: bool) -> VoiceIntentKind {
    let norm = normalize_echo_text(raw);
    if norm.is_empty() {
        return VoiceIntentKind::NewTask;
    }
    if is_barge_in_stop_phrase(&norm) {
        return VoiceIntentKind::Cancel;
    }
    for prefix in [
        "no i said ",
        "no i meant ",
        "no open ",
        "no do ",
        "no use ",
        "not that ",
        "actually ",
        "instead ",
        "wait no ",
        "sorry i meant ",
        "scratch that ",
        "change that to ",
    ] {
        if norm.starts_with(prefix) || norm.ends_with(" instead") {
            return VoiceIntentKind::Correction;
        }
    }
    if has_active_task
        && (matches!(
            norm.as_str(),
            "continue"
                | "keep going"
                | "go on"
                | "resume"
                | "proceed"
                | "next"
                | "next step"
                | "carry on"
                | "aage badho"
        ) || norm.starts_with("and then ")
            || norm.starts_with("now ")
            || norm.starts_with("also ")
            || norm.starts_with("then "))
    {
        return VoiceIntentKind::Continuation;
    }
    VoiceIntentKind::NewTask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_drops_stale_async_intent_after_new_intent_or_cancel() {
        let fence = IntentFence::new();
        let g1 = fence.current();
        assert!(fence.is_fresh(g1));

        let g2 = fence.bump();
        assert_ne!(g1, g2);
        assert!(!fence.is_fresh(g1), "old async intent must be dropped");
        assert!(fence.is_fresh(g2));

        let g3 = fence.bump();
        assert!(!fence.is_fresh(g2));
        assert!(fence.is_fresh(g3));
    }

    #[test]
    fn classifies_cancel_correction_continuation_and_new_task() {
        assert_eq!(classify_voice_intent("Stop!", true), VoiceIntentKind::Cancel);
        assert_eq!(classify_voice_intent("ruko", false), VoiceIntentKind::Cancel);
        assert_eq!(
            classify_voice_intent("no, I said open Chrome", true),
            VoiceIntentKind::Correction
        );
        assert_eq!(
            classify_voice_intent("actually use Brave", true),
            VoiceIntentKind::Correction
        );
        assert_eq!(
            classify_voice_intent("open Notepad instead", false),
            VoiceIntentKind::Correction
        );
        assert_eq!(classify_voice_intent("continue", true), VoiceIntentKind::Continuation);
        assert_eq!(
            classify_voice_intent("and then scroll down", true),
            VoiceIntentKind::Continuation
        );
        assert_eq!(classify_voice_intent("continue", false), VoiceIntentKind::NewTask);
        assert_eq!(classify_voice_intent("open YouTube", true), VoiceIntentKind::NewTask);
    }

    #[test]
    fn continuation_queue_enforces_fifo_bounds_dedup_ttl_fence_and_consent() {
        let mut q = ContinuationQueue::new();
        let t0 = Instant::now();
        let mk = |text: &str, intent_gen: u64, drive: bool| QueuedContinuation {
            text: text.into(),
            mode: "guide".into(),
            target_app: Some("brave".into()),
            drive_consented: drive,
            intent_gen,
            enqueued_at: t0,
        };

        // Stale gen rejected
        assert_eq!(
            q.push(mk("and then scroll down", 1, true), t0, 2),
            PushContinuation::Stale
        );
        assert!(q.is_empty());

        // FIFO + duplicate rejection + forced drive_consented = false
        assert_eq!(
            q.push(mk("and then open youtube", 2, true), t0, 2),
            PushContinuation::Enqueued
        );
        assert_eq!(
            q.push(mk("  AND THEN open YouTube! ", 2, false), t0, 2),
            PushContinuation::Duplicate
        );
        assert_eq!(
            q.push(mk("then scroll down", 2, false), t0, 2),
            PushContinuation::Enqueued
        );
        assert_eq!(
            q.push(mk("also open gmail", 2, false), t0, 2),
            PushContinuation::Enqueued
        );
        assert_eq!(
            q.push(mk("now check calendar", 2, false), t0, 2),
            PushContinuation::Enqueued
        );
        assert_eq!(q.len(), MAX_CONTINUATIONS);
        assert_eq!(
            q.push(mk("and then lock pc", 2, false), t0, 2),
            PushContinuation::QueueFull
        );

        let first = q.pop_fresh(t0 + Duration::from_secs(1), 2).expect("first FIFO item");
        assert_eq!(first.text, "and then open youtube");
        assert!(!first.drive_consented, "continuation must never escalate Drive consent");

        // Fence bump invalidates all remaining entries from old generation
        assert_eq!(q.pop_fresh(t0 + Duration::from_secs(2), 3), None);
        assert!(q.is_empty());

        // TTL expiry drops stale queued entries
        assert_eq!(q.push(mk("continue", 5, false), t0, 5), PushContinuation::Enqueued);
        assert_eq!(q.pop_fresh(t0 + CONTINUATION_TTL, 5), None);
    }

    #[test]
    fn post_barge_in_routing_requires_substantive_speech_or_stop_phrase() {
        assert!(!is_routable_post_barge_in_text(""));
        assert!(!is_routable_post_barge_in_text("uh"));
        assert!(!is_routable_post_barge_in_text("hello"));
        assert!(is_routable_post_barge_in_text("stop"));
        assert!(is_routable_post_barge_in_text("ruko"));
        assert!(is_routable_post_barge_in_text("open calculator instead"));
        assert!(is_routable_post_barge_in_text("check my reminders"));
    }
}
