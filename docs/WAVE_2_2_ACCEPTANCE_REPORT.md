# Wingsuit — Wave 2.2 Voice Reliability Patch Acceptance Report

- **Date:** 2026-12-30
- **Branch / HEAD:** `feat/gui-redesign` (`38ac5da9526aeee0e760e2156587b503c498efb2`)
- **Scope:** Wave 2.2 fixes strictly for the two Wave 2.1 bugs plus AudioWorklet chunk-size evaluation and safety regression tests. Wave 3 was **not** started.
- **Production & User Config Status:**
  - Installed production app (`C:\Program Files\Wingsuit\bin\wingsuit-app.exe`): **Untouched** (no stop, no rebuild, no overwrite).
  - Personal `config.toml` and OS credentials: **Untouched**.
  - MSI / installer: **Not built / not installed**.
  - Git: No push, merge, commit, or reset; all pre-existing uncommitted work preserved.

---

## 1. Root Causes & Exact Fixes

### Bug 1 — Post-Barge-In Natural Follow-Ups / Corrections Dropped (`allow_dictation: false`)
- **Root cause:** `clients/windows/src/app/ui.html` emitted `wake_probe_audio` with no barge-in context, and `clients/windows/src/app/worker.rs` hardcoded `allow_dictation: false` and dropped any transcript where `strip_wake_phrase()` returned `NotWake`. After a user barged in during TTS, natural speech like *"no, open Calculator instead"* or *"check my reminders"* neither repeated `"Hey Wingsuit"` nor matched SAPI's rigid command grammar, so it was silently discarded.
- **Fix (strictly scoped — idle background wake probes stay restricted):**
  - Added `#[serde(default)] after_barge_in: bool` to `UiCommand::WakeProbeAudio` (`worker.rs`). Legacy payloads default to `false`.
  - In `ui.html`:
    - Set `state.wakeAfterBargeIn = true` **only** when barge-in actually interrupts `state.ttsState === "speaking"`.
    - Cleared stale pre-TTS audio from `state.wakeChunks` and assigned `state.wakeSampleRate = bargeRate` immediately on barge-in (fixes a secondary subtle race where `wakeSampleRate` could be stale/undefined on the first barge-in frame).
    - Sent `after_barge_in` on that single `wake_probe_audio` message and immediately reset `state.wakeAfterBargeIn = false` (also reset in `stopWakeListener()`, `startWakeListener()`, and pause/cooldown branches so no normal idle probe can inherit it).
  - In `worker.rs`:
    - Passed `allow_dictation: after_barge_in` to `transcribe_audio_pcm_with()` so normal background wake probes remain strictly on the fast `~65 ms` offline grammar (`allow_dictation: false`).
    - When `strip_wake_phrase()` returns `NotWake`, un-waked routing is permitted **only** if `after_barge_in == true` AND `is_routable_post_barge_in_text(&out.text)` passes (`stop` phrase or ≥2 words) AND `speech_guard.evaluate()` passes — always traversing the exact same `dispatch_local_router_detailed()` router, consent gates, and `default-deny` checks with **`drive_consented: false`**.

### Bug 2 — `VoiceIntentKind::Continuation` Silently Dropped While Task Running
- **Root cause:** In `worker.rs::WakeProbeAudio`, when `running_probe.load(Ordering::SeqCst)` was `true`, only `Cancel` and `Correction` were handled; `Continuation` fell straight through to `return;`.
- **Fix (bounded, FIFO, deduplicating, TTL-expiring, generation-fenced queue):**
  - Added `ContinuationQueue`, `QueuedContinuation`, `PushContinuation`, `MAX_CONTINUATIONS = 4`, and `CONTINUATION_TTL = Duration::from_secs(30)` in `clients/windows/src/app/intent.rs`.
  - Enforces:
    - **FIFO ordering** and **max capacity of 4** (returns `PushContinuation::QueueFull` and logs a warning on overflow instead of unbounded growth).
    - **Duplicate suppression** using normalized text comparison (`PushContinuation::Duplicate`).
    - **30-second TTL expiry** via `prune(now, active_gen)`.
    - **Generation fencing** (`item.intent_gen == active_gen`) so stale queued utterances can never run after a fence bump.
    - **Consent safety:** `drive_consented` is unconditionally forced to `false` on enqueue and dispatch.
  - Wired `continuation_q` into `SharedControls` (`push_continuation`, `pop_continuation`, `clear_continuations`).
  - **Strict priority enforced:** `StopTask` / `Cancel` / `StopLive` > `Correction` (`PendingSteer`) > `Continuation` queue. All stop, cancel, steer, and correction paths call `intent_fence.bump()` **and** `clear_continuations()`.
  - `run_task_loop()` checks `pending_steer` first (clearing any queued continuations), stops on `stop_requested` (clearing any queued continuations), and only on clean task completion pops the next fresh, non-expired `QueuedContinuation` and runs it through `dispatch_local_router_detailed()` preserving `mode` / `target_app` with `drive_consented: false`.

---

## 2. Files Changed in Wave 2.2
- [intent.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/intent.rs) — Added `ContinuationQueue`, `QueuedContinuation`, `PushContinuation`, `MAX_CONTINUATIONS`, `CONTINUATION_TTL`, `is_routable_post_barge_in_text()`, and 2 unit tests.
- [worker.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/worker.rs) — Added `after_barge_in` IPC field, `continuation_q` on `SharedControls`, queue clearing on `StopTask`/`SteerTask`/`StopLive`/`Cancel`/`Correction`, continuation enqueueing during active tasks, post-barge-in routing, continuation draining in `run_task_loop()`, and 2 regression tests (`wake_probe_audio_defaults_after_barge_in_false_and_parses_true`, extended `voice_fence_echo_guard_and_steering_safety_matrix`).
- [ui.html](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/ui.html) — Scoped `state.wakeAfterBargeIn`, reset on send/stop/pause, cleared pre-TTS `wakeChunks` and set `wakeSampleRate` on barge-in.
- [WAVE_2_2_ACCEPTANCE_REPORT.md](file:///d:/Temp/Projects/Wingsuit/docs/WAVE_2_2_ACCEPTANCE_REPORT.md) — This report.

---

## 3. AudioWorklet Chunk-Size Decision (Task 3 — Evidence-Based)

Measured across **PTT, Wake, and Live** independently in headless Edge (`48 kHz`, 2.5 s per case) with the **actual** Float32→Int16 resampling workload (plus base64 encoding for Live) using [wave22_chunk_eval.py](file:///C:/Users/chsai_020/.gemini/antigravity/brain/3a7a06ec-f16c-40bc-8ba9-42725eae24fa/scratch/wave22_chunk_eval.py):

| Mode | Chunk Size | Expected (ms) | Msgs / sec | Mean Interval (ms) | Max Interval (ms) | Dropouts (`>1.8×`) | Mean CB (ms) | CPU % (2.5 s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| PTT | `2048` *(current)* | 42.67 | 19.2 | 42.51 | 50.6 | **0** | 0.135 | 305.6% *(cold startup warmup)* |
| PTT | `1024` | 21.33 | 43.2 | 21.40 | 31.0 | **0** | 0.103 | 65.6% |
| **Wake** | **`2048` *(current)*** | **42.67** | **21.2** | **42.51** | **50.6** | **0** | **0.153** | **1.25%** |
| Wake | `1024` | 21.33 | 44.4 | 21.33 | 32.6 | **0** | 0.111 | 16.88% |
| **Live** | **`4096` *(current)*** | **85.33** | **10.8** | **85.38** | **91.5** | **0** | **0.456** | **12.50%** |
| Live | `2048` | 42.67 | 21.2 | 42.50 | 50.6 | **0** | 0.262 | 79.38% |

**Decision: KEEP `2048` for PTT/Wake and `4096` for Live.**
- Switching Wake `2048 → 1024` doubles message frequency (`21.2 → 44.4 msgs/s`) and raised measured continuous-listening CPU (`1.25% → 16.88%`), while shaving only `~21 ms` off a `65 ms–1.18 s` STT pipeline.
- Switching Live `4096 → 2048` doubles base64/JSON WebView2 IPC traffic (`10.8 → 21.2 msgs/s`) and raised measured CPU (`12.50% → 79.38%`).
- `512` was already rejected in Wave 2.1 (`11` dropouts in 2 s).
- Zero chunk sizes were changed blindly.

---

## 4. Automated Test & Verification Results

| Suite / Check | Result | Notes |
| --- | --- | --- |
| `cargo test --manifest-path clients/Cargo.toml -p wingsuit-windows --lib` | **`201 passed; 0 failed`** | Up from `195` (Wave 2.0): added continuation queue FIFO/bounds/dedup/TTL/fence/consent, post-barge-in text gate, legacy/true `after_barge_in` serde, and worker stop/steer/continuation matrix tests |
| `pytest tests/test_openai_adapters.py tests/test_background_recovery.py tests/test_voice_session_errors.py tests/test_live.py -q` | **`119 passed; 0 failed`** | Voice, live, provider, and recovery regressions clean |
| Headless Edge CDP ([wave22_bargein_dictation_cdp.py](file:///C:/Users/chsai_020/.gemini/antigravity/brain/3a7a06ec-f16c-40bc-8ba9-42725eae24fa/scratch/wave22_bargein_dictation_cdp.py)) | **Passed** | `normalAfterBargeIn: false`, `bargeStopSpeechCount: 1`, `bargeAfterBargeIn: true`, `subsequentAfterBargeIn: false` |
| Dev binary rebuild (`wingsuit-app`) | **Clean** (`0` errors, `0` crate warnings; `46.42s`) | Only pre-existing workspace `wingsuit-gate` warning |

---

## 5. Remaining Limitations & Manual Physical Tests Required
- **Physical hardware tests NOT performed in automation:** Human microphone capture on `Microphone Array (Intel® Smart Sound Technology for Digital Microphones)`, speaker echo cancellation with `Speakers (Realtek(R) Audio)`, real double-talk barge-in accuracy, pause cadence, and acoustic false-wake rate still require running the 10-scenario manual checklist from Wave 2.1 on the rebuilt dev binary (`D:\Temp\Projects\Wingsuit\clients\target\debug\wingsuit-app.exe`).
- **Offline SAPI Hinglish limitation:** `sapi_stt.rs` uses `en-US`; only hardcoded stop phrases (`ruko`, `ruk jao`, `band karo`, `chup`) match offline. Natural Hinglish dictation requires a multilingual STT provider.
- **Synchronous PTT STT on worker thread:** `TranscribeAudio` runs `transcribe_audio_pcm_with()` on the worker thread (Pass 2 dictation misses take `696–1,182 ms` on SAPI); out-of-band `StopTask` / `SteerTask` / `StopSpeech` still preempt immediately.
- **Pre-existing unrelated warning:** Unused workspace dependency `wingsuit-gate` in `clients/Cargo.toml:21`.
