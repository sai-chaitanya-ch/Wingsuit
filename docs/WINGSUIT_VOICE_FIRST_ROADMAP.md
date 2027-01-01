# Wingsuit Voice-First & Computer-Use Improvement Roadmap

- **Date:** 2026-12-30
- **Architecture Preserved:** Rust (`wingsuit-app` / `wingsuit-windows`) + WebView2 + Python (`wingsuit` brain)
- **Non-Negotiables:** No rewrite; no migration away from WebView2; provider-agnostic (no mandatory Gemini/single vendor); preserve OS Credential Manager, `safety/gate.py`, `clients/brain/gate/`, `acting.lock`, `egress.py`, `Esc×2` killswitch, and Authenticode/Ed25519 signing.
- **Prerequisite Audit:** [BUADIVE_COMPARATIVE_AUDIT.md](BUADIVE_COMPARATIVE_AUDIT.md) · **Baseline:** [WINGSUIT_PERFORMANCE_BASELINE.md](WINGSUIT_PERFORMANCE_BASELINE.md)

---

## P0 — Reliable Voice Capture, Wake-Word, Intent Processing, Interruption & First-Action Latency

### P0.1 — Fix Windows Planner `open "App"` Omission (`prompt.py:293`)
- **Reuse:** Existing `OPEN_COMMAND_LINE` constant and Rust `win/launch.rs` / `win/routing.rs`.
- **Files:** `src/wingsuit/brain/prompt.py` (line 293), verify `src/wingsuit/server/dispatch.py` handles `open` on Windows cleanly.
- **New dependencies:** None.
- **Tests:** Prompt snapshot test verifying `open "Name"` is emitted on `platform="windows"`; end-to-end test routing `open "Blender"` through `WinOpener` (respecting `app_launch_enabled` and `launcher.rs` deny list).
- **Security implications:** None new — `open` remains constrained by `launcher.rs` deny list and `safety/gate.py`.
- **Acceptance criteria:** Multi-step prompt `"Open Blender and ..."` invokes `open "Blender"` on turn 1 instead of pressing `Win` and typing.
- **Expected improvement:** Saves **2–3 LLM turns (~3–10 s)** on Windows app-launch tasks.

### P0.2 — Migrate WebView2 Mic Capture from `ScriptProcessorNode` to `AudioWorklet`
- **Reuse:** Existing `ui.html` PTT/Wake/Live resampling and `win/sapi_stt.rs`.
- **Files:** `clients/windows/src/app/ui.html` (L4010, L4207, L5243), new small `clients/windows/src/app/ui/audio-worklet.js` (allowlisted in `clients/windows/src/app/webview.rs`).
- **New dependencies:** None.
- **Tests:** Unit test for asset allowlist in `webview.rs`; CDP verification that `createScriptProcessor` count is `0` and PCM16 chunks arrive cleanly with low variance.
- **Security implications:** Keep virtual asset allowlist strict (`https://wingsuit.local/ui/audio-worklet.js` exact match).
- **Acceptance criteria:** Zero deprecated `ScriptProcessorNode` usage; no audio dropouts while mascot animates at 60 FPS.
- **Expected improvement:** Eliminates main-thread UI audio glitches; lowers active JS CPU jitter during listening/wake.

### P0.3 — Lightweight Voice Steerer, `intent_generation` Fencing & Early Safe-Local Dispatch
- **Reuse:** `src/wingsuit/audio/voice.py`, `early.py`, `vad.py`, `utterance.py`, `clients/windows/src/win/quick_ctl.rs`, `routing.rs`.
- **Files:** New `src/wingsuit/audio/steerer.py` (modeled cleanly on revision/LCP semantics), `src/wingsuit/audio/voice.py`, `clients/windows/src/app/worker.rs`, `clients/windows/src/routing.rs` (side-talk/possessive/compound wake guards).
- **New dependencies:** None.
- **Tests:** Unit tests for LCP divergence (equal-length target swap), monotonic `revision`/`intent_generation`, stale-callback drop after `stop`/cancel, `may_become` prefix hold, and side-talk rejection (`"my friend's wingsuit..."` rejected; `"hey wingsuit open youtube"` accepted).
- **Security implications:** `DirectLocal` early launch strictly restricted to reversible, non-destructive allowlisted actions (`quick_ctl` non-close ops + explicit `app_mappings` / `website_mappings`). Never bypasses confirmation or `app_launch_enabled`.
- **Acceptance criteria:** Stale partial or post-stop STT results never execute; 2-word unambiguous safe commands can prepare/execute immediately.
- **Expected improvement:** Cuts perceived voice-to-first-action latency by **200–600 ms** on local/partial flows and eliminates false mid-sentence triggers.

### P0.4 — Windows TTS Echo Suppression & Continuous Barge-In Guard
- **Reuse:** `clients/windows/src/win/tts.rs` (already has real PCM16 RMS + instant cancel), `src/wingsuit/audio/utterance.py` (`is_stop()`), `worker.rs` (`UiEvent::SpeechAmplitude`).
- **Files:** `clients/windows/src/app/worker.rs`, `clients/windows/src/win/tts.rs`, `clients/windows/src/app/ui.html`.
- **New dependencies:** None.
- **Tests:** Unit tests verifying playback-window suppression (`+350 ms` after finish, `+260 ms` after cancel), substring self-echo filtering, and **non-suppression** of explicit stop words (`"stop"`, `"cancel"`, `"ruko"`, `"band karo"`).
- **Security implications:** `Stop`/`Cancel` always remain higher priority than echo suppression.
- **Acceptance criteria:** Speaking `"stop"` interrupts WinRT TTS cleanly and resets mascot immediately to `idle`; Wingsuit's own TTS audio never self-triggers wake-word commands.
- **Expected improvement:** Reliable hands-free interruption during spoken responses.

### P0.5 — Async Brain & SAPI Prewarm During Speech/Wake Onset
- **Reuse:** `clients/windows/src/brain.rs`, `clients/windows/src/win/sapi_stt.rs::prewarm()`, `worker.rs:1187`.
- **Files:** `clients/windows/src/app/worker.rs`, `clients/windows/src/brain.rs`.
- **New dependencies:** None.
- **Tests:** Measure cold-to-first-action latency with background prewarm vs. lazy spawn; verify no extra cloud calls or API key egress until user initiates a task.
- **Security implications:** Local-only prewarm; never contacts external providers during wake/prewarm.
- **Acceptance criteria:** SAPI warm latency (`~46 ms`) achieved on first user utterance; Python brain spawn overlaps speech/PTT instead of blocking after transcript finalize.
- **Expected improvement:** Eliminates **`~3.9 s`** first-utterance SAPI delay and hides **`~1.8 s`** embedded Python import behind speech capture.

---

## P1 — Reliable Multi-Step Computer-Use Execution, Observation, Verification & Recovery

### P1.1 — Client-Side Pixel-Diff Gate & `FrameMeta.changed_rect`
- **Reuse:** `clients/windows/src/frame.rs`, `src/wingsuit/capture/gate.py` (96×60 luma diff pattern), `clients/core/src/session.rs:587`.
- **Files:** `clients/windows/src/frame.rs` (add lightweight 96×54 luma + 8×6 dirty-tile mask returning `changed_rect`), `clients/windows/src/win/capture.rs`, `clients/windows/src/app/worker.rs:4306–4309`, `clients/core/src/session.rs:587`.
- **New dependencies:** None.
- **Tests:** Unit tests for identical frame drop, small-region `changed_rect` calculation, cursor/clock noise tolerance, heartbeat refresh (e.g., 2.0 s).
- **Security implications:** Compute diff **only after** existing password/sensitive-window blackouts in `win/capture.rs` so sensitive pixels never leak via dirty rects.
- **Acceptance criteria:** Static screen sends heartbeat frames only (not full 1920px JPEGs every 800 ms); `FrameMeta.changed_rect` is populated so `Brain._small_change()` and `_already_changing()` actually fire on Windows.
- **Expected improvement:** Cuts redundant D3D11/WIC JPEG encodes & WS traffic by **>70%** on static/slow screens; eliminates spurious `needs_replan` interrupts.

### P1.2 — Windows UIA Batching, Chromium Wake, GPU Short-Circuit & Composer Rescue
- **Reuse:** `clients/windows/src/win/ax.rs` (preserve existing TOCTOU PID + `start_time` + password guards!).
- **Files:** `clients/windows/src/win/ax.rs`, `clients/windows/src/ocr.rs`.
- **New dependencies:** None (existing `windows` crate UIA features).
- **Tests:** Unit/fixture tests verifying `IUIAutomationCacheRequest` matches uncached fields, `is_password` remains redacted, Chromium/Electron `WM_GETOBJECT` times out safely (`SMTO_ABORTIFHUNG`, 40 ms), zero-UIA GPU processes fast-skip to OCR, and heavy DOMs rescue `edit`/`combo` composers.
- **Security implications:** Retain `CurrentIsPassword()` and `CurrentProcessId()` + `start_time` live re-verification before every action.
- **Acceptance criteria:** Measurably faster UIA tree reads on Chrome/Edge/Brave/VS Code/Slack; Blender/games skip wasted UIA subtree walks immediately.
- **Expected improvement:** **~2–5× faster** UIA reads on heavy Electron/browser windows; near-instant skip (~2 ms) on GPU-canvas apps.

### P1.3 — Meaningful `settle`, Honest Completion Verification & `scene_generation` Fencing
- **Reuse:** `src/wingsuit/brain/loop.py` (`_settle`, `_verify_done`), `src/wingsuit/decide/local.py`, `clients/windows/src/win/ax.rs`.
- **Files:** `src/wingsuit/brain/loop.py:2218–2348`, `src/wingsuit/decide/local.py`, new `src/wingsuit/brain/verify.py`.
- **New dependencies:** None.
- **Tests:** Unit tests proving: (a) ticking clocks/media timestamps do NOT trigger `settled`, (b) `LocalDecider` NEVER returns `p = 1.0` solely because *some* pixel changed when no action expectation passed, (c) stale async verification from an old `(hwnd, scene_generation)` is discarded.
- **Security implications:** Fewer false `"done"` claims and fewer unintended repeated clicks on toggles/buttons.
- **Acceptance criteria:** Remove unconditional `p = 1.0` rubber-stamp at `loop.py:2337–2341`; support explicit evidence levels (`LocalState → SubtreeDiff → DirtyCrop → FullScene`).
- **Expected improvement:** Dramatically fewer premature `"done"` failures and duplicate toggle clicks.

### P1.4 — Wire `WorkflowRunner`, Checkpointing & Bounded Drive-Mode Recovery
- **Reuse:** Existing untracked `src/wingsuit/tasks/workflow.py` + `task_checkpoints` SQLite table in `src/wingsuit/tasks/__init__.py`; existing `RECOVERY_HINTS` in `src/wingsuit/server/dispatch.py:372–390`.
- **Files:** `src/wingsuit/server/session.py`, `src/wingsuit/server/dispatch.py:402–406`, `src/wingsuit/tasks/workflow.py`, `src/wingsuit/brain/loop.py`, `src/wingsuit/config.py:185` (adaptive turn budget for verified multi-step tasks, keeping hard ceiling).
- **New dependencies:** None.
- **Tests:** Unit/integration tests for Drive-mode transient-error recovery (max 2 retries, **never** bypassing safety denials or user confirmations!), pause/resume via `is_continue_intent()`, bounded paused-task stack (max 2), and `Esc×2` hard-stop override.
- **Security implications:** Safety refusals (`gate` deny / user decline) **always** halt immediately without retry. Only recoverable operational errors (`no_target_app`, `open_not_found`, transient focus drift, `element_disabled`) may replan within budget.
- **Acceptance criteria:** Complex tasks recover cleanly from minor focus/window glitches; user can pause and say `"continue"` to resume from checkpoint.
- **Expected improvement:** Substantially higher multi-step task completion rate while preserving Wingsuit's strict safety boundary.

### P1.5 — Unify Windows `field` Role with `safety/gate.py` & `win/window_ctl.rs` App List
- **Reuse:** `src/wingsuit/safety/gate.py`, `clients/windows/src/window_ctl.rs`, `src/wingsuit/instant.py`.
- **Files:** `src/wingsuit/safety/gate.py:1754` (audit before adding `"field"`), `clients/windows/src/window_ctl.rs` (single shared catalog including `blender`, `vscode`, etc.).
- **New dependencies:** None.
- **Tests:** Gate parity suite (`test_gate_parity_fixture.py`, `cargo test -p wingsuit-gate`), window command tests.
- **Security implications:** Ensure `"field"` never fast-paths password, payment, or sensitive fields.
- **Acceptance criteria:** Consistent voice window control across Rust & Python; faster safe text entry on Windows UIA fields.
- **Expected improvement:** Eliminates drift between Rust and Python app/role tables.

---

## P2 — Blender & Reusable Application-Specific Automation

### P2.1 — Reusable `AppAdapter` Interface
- **Reuse:** `src/wingsuit/server/session.py`, `src/wingsuit/safety/gate.py`, `src/wingsuit/tasks/workflow.py`.
- **Files:** New `src/wingsuit/adapters/__init__.py` (`AppAdapter` protocol: `detect`, `inspect_state`, `execute`, `verify`, `undo`), `src/wingsuit/adapters/registry.py`.
- **New dependencies:** None.
- **Tests:** Fake adapter lifecycle tests covering consent prompts, structured verification, undo on failed step, and fallback to UIA/vision when adapter is absent or declined.
- **Security implications:** Every adapter declares risk level per operation; mutating/scripted/filesystem operations **always** go through `safety/gate.py` and user consent.
- **Acceptance criteria:** Clean pluggable contract supporting GUI apps, browsers, creative tools, and IDEs with zero hard-coded prompt hacks.
- **Expected improvement:** Enables deterministic, verifiable automation across complex desktop software.

### P2.2 — Safe, Opt-In Blender Adapter (Reference Implementation)
- **Reuse:** `AppAdapter` protocol (P2.1), `win/routing.rs` (launch), `win/capture.rs` (render verification).
- **Files:** New `src/wingsuit/adapters/blender.py` + optional `scripts/blender_wingsuit_bridge.py` (user-installed addon, loopback `127.0.0.1` + ephemeral auth token, **never** `clipboard_write` + `Alt+P`!).
- **New dependencies:** None (Blender's bundled Python provides `bpy`).
- **Tests:** Headless test via `blender --background --python` (once Blender is installed) verifying: launch, scene inspect JSON, add cube + subdivide + material + render PNG, file-existence + geometry check, and undo rollback on error.
- **Security implications:** Strictly opt-in; loopback-only with constant-time Bearer token (never auto-executes arbitrary model Python without explicit confirmation preview). Blocks filesystem deletion/network/subprocess calls inside generated `bpy` ops.
- **Acceptance criteria:** End-to-end `"Open Blender, create a low-poly mug, apply ceramic material, and render to PNG"` succeeds with verified scene stats and rendered image — zero reliance on brittle absolute mouse clicks.
- **Expected improvement:** Shifts Blender tasks from **failing after launch** to **deterministic multi-step completion with exact scene/render verification**.

### P2.3 — Browser Tab UIA Enumeration & Switching Adapter
- **Reuse:** `clients/windows/src/win/ax.rs` + existing `routing.rs`.
- **Files:** `clients/windows/src/win/ax.rs`, `clients/windows/src/routing.rs`.
- **New dependencies:** None.
- **Tests:** Unit/fixture tests for Chrome/Edge/Brave tab discovery and duplicate-tab reuse without launching a new window.
- **Security implications:** Respects `excluded_apps` and private-window rules.
- **Acceptance criteria:** `"Switch to YouTube tab"` focuses the existing tab directly without LLM calls.
- **Expected improvement:** Sub-100 ms tab switching; avoids redundant browser windows/tabs.

---

## P3 — Provider Optimization, Resource Usage & Package Size

### P3.1 — Fix `openai_responses.py:55` Pooling & Pool Rust WinHTTP
- **Reuse:** `src/wingsuit/providers/_http.py`, `clients/windows/src/app/worker.rs:5020–5148`, `clients/windows/src/win/wifi.rs:774–885`.
- **Files:** `src/wingsuit/providers/openai_responses.py`, new `clients/windows/src/win/http.rs` (shared pooled WinHTTP session handle).
- **New dependencies:** None.
- **Tests:** Existing provider HTTP/loopback tests + mock server asserting TCP/TLS connection reuse across consecutive calls.
- **Security implications:** Preserve loopback-only `NO_PROXY`, CR/LF header injection checks, and key redaction.
- **Acceptance criteria:** Zero per-request `httpx.AsyncClient` or `WinHttpOpen` allocations.
- **Expected improvement:** Saves **~80–300 ms** TCP+TLS handshake per turn on cloud requests.

### P3.2 — Anthropic & Gemini Prompt Caching + Stream Deduplication
- **Reuse:** `src/wingsuit/providers/anthropic.py`, `gemini.py`, `src/wingsuit/brain/stream_guard.py`.
- **Files:** `src/wingsuit/providers/anthropic.py` (`cache_control: ephemeral` on static system prompt), `gemini.py` (optional context caching when prompt > threshold), `loop.py` (separate stable system prefix from dynamic frame/turn context).
- **New dependencies:** None.
- **Tests:** Provider payload unit tests asserting cache markers are present only when supported; regression tests for non-supporting OpenAI-compatible servers.
- **Security implications:** Never cache sensitive user secrets, transient screen content, or private-app text.
- **Acceptance criteria:** Multi-turn system prompt tokens hit provider cache cleanly; zero regressions on third-party providers.
- **Expected improvement:** **~40–70% lower input-token cost** and faster TTFT on multi-turn sessions.

### P3.3 — Safe Packaging Trim (`PyWin32.chm`, Unused Assets) & Optional Component Boundary
- **Reuse:** `clients/windows/packaging/build-msi.ps1`.
- **Files:** `clients/windows/packaging/build-msi.ps1` (add `PyWin32.chm` to prune list; audit `PIL\_avif.cp313-win_amd64.pyd` usage before touching).
- **New dependencies:** None.
- **Tests:** `build-msi.ps1` import checks (`wingsuit`, `pywin32`, `mcp.os.win32.utilities`, screenshot JPEG/PNG roundtrip).
- **Security implications:** Keep PSF/Microsoft Authenticode verification and `--require-hashes` intact.
- **Acceptance criteria:** Smaller unpacked brain (`-2.52 MB` immediately from `PyWin32.chm`; up to `-10.05 MB` if `_avif` is confirmed unused) with zero removed functionality.
- **Expected improvement:** Keeps MSI **≤ 30 MB** while preserving 100% of current features.

---

## P4 — Advanced Capabilities & Broader Coverage

- **P4.1 — Opt-in MCP Client (User-Approved Local Servers):** Let Wingsuit invoke external MCP servers (Blender MCP, VS Code MCP, GitHub MCP) through Wingsuit's `safety/gate.py` + `egress.py` + confirmation UI.
- **P4.2 — Optional Neural VAD / Wake-Word Pack (Separate Download):** Keep base MSI slim (`~30 MB`); offer SHA-256-pinned optional download for Silero VAD (~2 MB) and lightweight neural wake-word (e.g., openWakeWord) for noisy environments.
- **P4.3 — Additional App Adapters:** VS Code / Windows Terminal (explicitly gated), LibreOffice/Excel COM/API, Figma/Excalidraw canvas geometry verifier.
- **P4.4 — Cross-Host Redirect Key-Stripping Audit:** Add explicit redirect-header stripping test across all `providers/_http.py` paths (matching BUADive's `byok.rs:1025` test).

---

## Summary: Recommended Implementation Order

1. **Wave 1 (Quickest wins, lowest risk):** P0.1 (`prompt.py:293`), P3.1 (`openai_responses.py:55` + shared WinHTTP), P1.1 (`changed_rect` + pixel-diff gate), P3.3 (`PyWin32.chm` prune).
2. **Wave 2 (P0 Voice feel):** P0.2 (`AudioWorklet`), P0.4 (`SpeechFeedbackGuard` + barge-in), P0.5 (async SAPI/brain prewarm), P0.3 (steerer + `intent_generation` + side-talk wake guard).
3. **Wave 3 (P1 Execution reliability):** P1.2 (UIA cache + Chromium wake + GPU short-circuit), P1.3 (clock-tick `settle` + fix `LocalDecider` `p=1.0` + `scene_generation` fence), P1.4 (wire `WorkflowRunner` + bounded Drive recovery), P1.5 (`window_ctl` + role parity).
4. **Wave 4 (P2 Blender & adapters):** P2.1 (`AppAdapter` protocol), P2.2 (opt-in consent-gated Blender addon + tests), P2.3 (browser tab UIA).
5. **Wave 5 (P3/P4 Polish):** P3.2 (prompt caching), P4.1 (MCP client), P4.2 (optional neural VAD/wake pack), P4.4 (redirect key-strip test).
