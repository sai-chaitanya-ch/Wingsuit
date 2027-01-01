# Wingsuit — Agentic Implementation Roadmap

**Based on:** [AGENTIC_CAPABILITY_AUDIT.md](AGENTIC_CAPABILITY_AUDIT.md) (2026-12-28)  
**Architecture constraint:** Preserve **Rust + WebView2 + embedded Python**, Windows Credential Manager, privacy/consent/default-deny confirmation, password masking, emergency stop, and provider independence.

---

## Priority Overview

| Phase | Priority | Objective | Est. Effort | Risk |
|---|---|---|---|---|
| **Phase 1** | **P0** | Native Windows OS Controls + Wake-Word Routing Fix + `live/resolve.py` Role Fix | Small–Medium | Low |
| **Phase 2** | **P0** | Voice CPU/Reliability Hardening (Silero VAD + Lockfile STT + Hygiene Tests) | Medium | Low–Medium |
| **Phase 3** | **P1** | Mid-Task Redirection (`SteerTask`) + Checkpointed Resume (`TaskCheckpoint`) | Medium–Large | Medium |
| **Phase 4** | **P1** | Provider Independence (Unlock OpenAI Realtime, Fallback Chain, Model Eval Harness) | Medium | Low–Medium |
| **Phase 5** | **P2** | Modularize `worker.rs` & `ui.html` + Remaining `innerHTML`/`unsafe` Audit + FullScreen UIA | Large | Medium |

---

## Phase 1 — Native Windows Controls & Fast Correctness Wins (`P0`)

### 1.1 Native Audio Volume & Mute (`clients/windows/src/win/audio_ctl.rs`)
- **Action:** Enable `Win32_Media_Audio_Endpoints` in `clients/windows/Cargo.toml`. Implement:
  - `get_volume() -> Result<(f32, bool), String>` (scalar `0.0..=1.0`, muted)
  - `set_volume(pct: u8) -> Result<f32, String>` (read back to verify)
  - `adjust_volume(delta_pct: i8) -> Result<f32, String>`
  - `set_muted(muted: bool) -> Result<bool, String>` (idempotent — never blind toggle)
- **Replace** blind `keybd_event(VK_VOLUME_*)` in `win/quick_ctl.rs`.
- **Acceptance criteria:**
  - `"Set volume to 35%"` reads back `35% ± 2%`.
  - `"Increase volume by 10%"` raises current level by `10% ± 2%` (clamped `0..=100`).
  - `"Mute my computer"` run twice keeps mute state `true`.

### 1.2 Native Media Session (`clients/windows/src/win/media_ctl.rs`)
- **Action:** Enable `Media_Control` in `clients/windows/Cargo.toml` (`GlobalSystemMediaTransportControlsSessionManager`). Implement:
  - `current_session() -> Option<MediaInfo>` (app id, title, artist, playback status)
  - `pause()` / `play()` / `next()` / `previous()` via explicit `TryPauseAsync` / `TryPlayAsync` (fallback to `VK_MEDIA_*` only when no session supports it)
  - `verify_playing(expected_query: Option<&str>, timeout: Duration) -> bool`
- **Acceptance criteria:**
  - `"Pause the current song"` run twice keeps playback `Paused`.
  - After launching YouTube/Spotify playback, Wingsuit reports `Playing` + track title.

### 1.3 Native Brightness Control (`clients/windows/src/win/brightness_ctl.rs`)
- **Action:** Implement laptop panel brightness via WMI `WmiMonitorBrightnessMethods` (`WmiSetBrightness`) with read-back via `WmiMonitorBrightness.CurrentBrightness`; add DXVA2 `SetMonitorBrightness` for external DDC/CI displays.
- **Acceptance criteria:**
  - `"Set brightness to 50%"` returns verified `50% ± 2%` on supported laptop panels and clear error message on non-DDC desktop monitors.

### 1.4 Window Focus + Parameterized Intent Router (`win/window_ctl.rs`, `win/quick_ctl.rs`, `worker.rs`)
- **Action:**
  - Add `WindowOp::Focus` (`SetForegroundWindow` + `SW_RESTORE` if minimized) and support dynamic matching against `probe::windows()`.
  - Extend `quick_ctl.rs` parser to extract parameters: `set volume to <N>%`, `increase/decrease volume by <N>%`, `set brightness to <N>%`, `mute`/`unmute`, `pause`/`resume`, `switch to <app>`, `play <query> on youtube/spotify`.
  - **Fix wake-word bypass bug:** Change `worker.rs::UiCommand::WakeProbeAudio` to call `dispatch_local_router` before `win::routing::resolve_and_run` so `"Hey buddy, mute volume"` / `"Hey buddy, check my calendar"` work identically to PTT and text.
- **Acceptance criteria:**
  - Every `quick_ctl` command behaves identically via Text, PTT (`Ctrl+Alt+V`), and Wake Word.

### 1.5 Cross-OS UIA Role Normalization (`src/wingsuit/live/resolve.py`)
- **Action:** Update `TEXT_ROLES`, `BUTTON_ROLES`, and `ROLE_WORDS` in `src/wingsuit/live/resolve.py` to include the normalized roles emitted by `clients/windows/src/uia.rs:32` (`"field"`, `"combobox"`, `"button"`, `"link"`, `"tab"`, `"menuitem"`, `"checkbox"`, `"radio"`), matching `src/wingsuit/brain/loop.py:114`.
- **Acceptance criteria:**
  - Add unit test in `tests/test_live_*.py` confirming `find("search field")` and `click @"Settings button"` resolve Windows UIA nodes with **zero** vision-grounder calls.

---

## Phase 2 — Voice Reliability, CPU Fix & Test Suite Hygiene (`P0`)

### 2.1 Silero VAD Pre-Gate & Wake-Word CPU Budget
- **Action:**
  - Add lightweight **Silero VAD** (ONNX, ~2 MB, MIT) inside `scripts/whisper_local_server.py` (or reject non-speech segments before CTranslate2 inference) so background room noise/music never burns 1.66 CPU cores.
  - Default `wake_word_enabled` to **opt-in** when using CPU `whisper-local` unless Silero VAD is active, with a visible CPU/mic state indicator.
  - Plan migration from deprecated Web Audio `ScriptProcessor` in `ui.html` to `AudioWorklet`.
- **Acceptance criteria:**
  - Idle CPU usage of `whisper_local_server.py` over 5 minutes of quiet/ambient room audio: **< 5% of 1 core** (down from ~166% of 1 core).
  - Real spoken commands transcribed accurately in **≤ 1.5 s** (P95) on `base` `int8`.

### 2.2 Reproducible Local STT Packaging
- **Action:** Decide between pinning `faster-whisper` as an explicit optional extra in `pyproject.toml` (with `scripts/brain-lock-windows.txt`) vs. switching the default local engine to existing `[local-stt]` (`onnx-asr`). Update `ROADMAP.md` so SAPI's real-world limitations are accurately documented.
- **Acceptance criteria:**
  - Clean venv install reproduces local STT with zero manual `pip install` steps.

### 2.3 Fix All 27 Existing Windows Python Test Failures
- `tests/test_doctor_ping.py` (2) & `tests/test_doctor_selected_local.py` (18): Isolate `LOCALAPPDATA` / readiness file path in fixture so real host state never pollutes assertions.
- `tests/test_voice_session_errors.py` (1): Bind and close an ephemeral `127.0.0.1:0` port instead of hard-coding `:8178`.
- `tests/test_install_script.py` (5): Skip cleanly when POSIX `sh` is unavailable on Windows (`pytest.mark.skipif`).
- `tests/test_report_width.py` (1): Wrap the macOS Screen Recording hint line to fit 100 columns.
- Run `tests/test_gate_backtracking.py` standalone with `whisper_local_server.py` paused and verify linear scaling passes.
- **Acceptance criteria:** `pytest` reports **0 unexpected failures** on Windows.

---

## Phase 3 — True Agentic Execution: Steer, Checkpoint & Resume (`P1`)

### 3.1 Deep-Link + Verify Composite Actions (YouTube / Browser Search)
- **Action:** For `"Play <song> on YouTube"` and `"Switch to Chrome and search <topic>"`:
  1. Launch mapped browser (`routing_preferences.json`) directly to the search URL (zero typing race).
  2. Click first matching video/result using UIA (or vision fallback if FullScreen UIA misses).
  3. Verify playback with GSMTC (`PlaybackStatus == Playing`) and report track title.
- **Acceptance criteria:** Scenarios 6, 8, and 10 succeed reliably in **≥ 9/10** controlled runs in Drive mode.

### 3.2 Mid-Task Voice/Text Redirection (`SteerTask`)
- **Action:**
  - Add `UiCommand::SteerTask { text }` wired to `brain/loop.py` turn boundary.
  - Keep a lightweight stop/steer listener active during Drive mode (auto-muted during Wingsuit TTS playback).
- **Acceptance criteria:** Scenario 11 (`"Stop, use Spotify instead"`) cancels current step within `< 1 s`, keeps prior goal context, and pivots to Spotify without manual restart.

### 3.3 Checkpointed Task State & Resume (`TaskCheckpoint`)
- **Action:** Extend `src/wingsuit/tasks/__init__.py` schema (`task_checkpoints` table) storing `goal`, `plan_json`, `completed_steps`, `target_app`, `last_error`, `updated`. Expose `ResumeTask { task_id }` and voice trigger `"Continue the task you were doing"`.
- **Acceptance criteria:** Scenario 12 resumes an interrupted 3-step task at step 3 without re-executing step 1.

---

## Phase 4 — Provider Independence & Evaluation Harness (`P1`)

### 4.1 Unlock Non-Gemini Realtime Providers
- **Action:** Replace hard-coded `is_supported_live_provider` in `worker.rs` with capability-driven registry (`gemini-live:*`, `openai-realtime:*`, opt-in experimental `qwen:*`), validating required keys in Credential Manager before launch.

### 4.2 Ordered Provider Fallback Chain
- **Action:** Support user-ordered fallback list (e.g., `OmniRoute → OpenRouter → Ollama local`). Auto-failover on HTTP `429`, `502`, `503`, `504`, or connection refused, while preserving egress consent disclosures (never silently sending data to a new unconsented vendor).

### 4.3 Repeatable Model Evaluation Suite & `tested_models.json`
- **Action:** Add `scripts/eval_models.py` running 15 representative Wingsuit tasks (native controls, routing, multi-step Notepad, YouTube search, UIA click, prompt-injection refusal) against mock + live providers. Record: completion rate, invalid DSL/tool rate, hallucinated actions, TTFT, total latency, token cost. Populate `src/wingsuit/tested_models.json`.

---

## Phase 5 — Architecture, Security Hygiene & FullScreen UIA (`P2`)

1. **Incremental modularization:** Split `clients/windows/src/app/ui.html` (5,607 lines) into maintainable ES modules/partials (build-time bundled into `UI_HTML` to preserve single-binary WebView2 HTTPS virtual origin) and split `worker.rs` (5,922 lines) into `worker/{stt,live,providers,routing,startup,tasks}.rs`.
2. **Audit remaining 55 `innerHTML` sites** in `ui.html` and migrate user/external-data renders to `textContent` / safe DOM builders.
3. **Opt-in foreground-window UIA read in FullScreen mode** (with existing strict password-field exclusion preserved) so `"Find the Settings button and click it"` resolves semantically before falling back to OCR.
4. **CI/local tooling:** Install and enforce `cargo fmt --check`, `cargo-deny`, `ruff`, and `mypy` locally; fix the `SyntaxWarning` in `scripts/ci/check_msi.py:16`.
5. **Release packaging hygiene:** Add a post-copy `__pycache__` purge step to upgrade docs/installer scripts so unchecked-hash `.pyc` files never shadow updated `.py` modules in `C:\Program Files\Wingsuit\brain\`.

---

## Test Plan & Measurable Acceptance Criteria

| Dimension | Metric | Current Baseline | Target |
|---|---|---|---|
| **Voice accuracy (real mic)** | Exact command match rate (EN / Indian EN) | SAPI: 0/3 (`conf=0.00`); Whisper `base`: 3/3 synthetic | **≥ 92%** on 30 real-mic commands |
| **Voice latency** | Utterance end → transcript text (local) | Whisper `base`: `1.19–1.43 s` | **≤ 1.0 s** median / **≤ 1.5 s** P95 |
| **Wake-word idle CPU** | Avg CPU during 5 min ambient room | **~166% of 1 core** (`1,895 CPU-s`/19 min) | **< 5% of 1 core** |
| **Native OS control** | Scenarios 1–5 accuracy + idempotency | 0/5 deterministic | **5/5** with read-back verification |
| **Media & browser E2E** | Scenarios 6, 8, 10 completion | Fragile / unverified | **≥ 9/10** consecutive runs |
| **UIA resolution (Live)** | Windows role match hit rate | **0%** (`live/resolve.py` missing roles) | **≥ 85%** semantic hit rate |
| **Security gates** | `clippy -D warnings`, `cargo-deny`, XSS/shell tests | Clippy: **0 errors**; Batch 1 regressions pass | 0 high/crit advisories, 0 shell/XSS sinks |
| **Python test suite** | Windows `pytest` pass rate | `5,112 passed / 27 failed / 117 skipped` | **0 unexpected failures** |
