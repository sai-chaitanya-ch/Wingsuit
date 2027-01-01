# BUADive vs. Wingsuit — Comparative Technical Audit (Read-Only)

- **Date:** 2026-12-30
- **Wingsuit Repo:** `D:\Temp\Projects\Wingsuit` (branch `feat/gui-redesign`, HEAD `38ac5da9526aeee0e760e2156587b503c498efb2`, dirty working tree: 25 modified, 11 untracked — preserved untouched)
- **BUADive Reference:** `https://github.com/AliSharjeell/BUADive` (shallow clone audited at HEAD `ab3cfb13c1d7047aae45dfdf93927556253fbe54`, workspace `5.0.0`, Rust edition `2024`)
- **Mode:** Strictly read-only. Zero source, config, dependency, installer, or production changes made.
- **Methodology:** Every claim is verified against actual implementation and tests. BUADive README/comment claims are treated as hypotheses and flagged where unwired, scaffolded, or weaker in security than Wingsuit.

---

## 1. Executive Summary

Wingsuit **already leads BUADive** on security engineering, credential storage, cross-provider independence, deterministic safety parity, and lightweight base packaging:
- **Credential storage:** Wingsuit uses OS Credential Manager (`clients/windows/src/app/creds.rs`); BUADive writes BYOK API keys in plaintext JSON on Windows (`crates/buadive-core/src/config.rs:1043–1064`).
- **Fail-closed safety & confirmations:** Wingsuit's 4-layer safety gate (`src/wingsuit/safety/gate.py`, 2,414 L) plus parity-tested Rust port (`clients/brain/gate/src/*`) fails closed on errors and always confirms close/send/system combos. BUADive's `harness.rs:4606–4609` authorizes consequential actions when no draft exists and fails open when `confirm_handler` is `None` (`harness.rs:5075–5110`).
- **Signed runtime & updates:** Wingsuit enforces PSF/Microsoft Authenticode verification for embedded Python and Ed25519 update manifests (`src/wingsuit/update.py`); BUADive ships unsigned binaries and sets `PINNED_RELEASE_PUBKEY_HEX = ""` (`crates/buadive-app/src/updates.rs:36`).
- **Zero-dependency footprint:** Installed Wingsuit MSI is **30.71 MB** (**84.95 MB** unpacked) with **0 bundled ML models**; BUADive ships optional multi-hundred-MB downloads (`Dive-Reflex-0.6B` 378 MiB, `Dive-Vision-0.8B` 620 MiB, `OneJev-0.8B` 751 MiB).

Where **BUADive genuinely pulls ahead** — and where Wingsuit can adopt clean architectural patterns **inside** its existing Rust + WebView2 + Python stack — is:
1. **Unified streaming voice steering & interruption** (`IncrementalWordSteerer` + `SteeringHub`) vs. Wingsuit's split JS/PowerShell-SAPI/Python voice pipeline.
2. **Real-time visual diff & UIA observation efficiency** (`cv_watch.rs` 96×54 dirty mask + `FrameMeta.changed_rect`, Chromium `WM_GETOBJECT` wake, `IUIAutomationCacheRequest` batching, zero-UIA GPU short-circuit, clock-tick filtering in `settle.rs`).
3. **Structured post-action verification & Drive-mode recovery** (`EvidenceLevel` ladder, `VerificationTracker` fenced by `(hwnd, scene_generation)`, `plan_guard.rs` step expectations, bounded paused-task stack in `agenda.rs`).
4. **Provider prompt caching & persistent session reuse** (Anthropic `cache_control`, pooled HTTP/2 SSE vs. Wingsuit's unpooled `openai_responses.py:55` and unpooled synchronous WinHTTP in `worker.rs`/`wifi.rs`).
5. **App-specific guidance & automation** (explicit workspace hints, though BUADive's Blender `clipboard_write` + `Alt+P` prompt bypasses shell consent — **Wingsuit must do this safely via an explicit consent-gated bridge**).

---

## 2. BUADive Verification: Implemented vs. Stubbed / Unwired / Weaker

| BUADive Component | Actual Status | Evidence |
|---|---|---|
| `IncrementalWordSteerer` + `SteeringHub` | **Implemented & unit-tested** | `buadive-core/src/steer.rs` (787 L, 7 tests); `buadive-voice/src/steerer.rs` (1,228 L) |
| Local command routers (`app_command.rs`, `local.rs`) | **Implemented & unit-tested** | Multi-language rules; `voice_route.rs` is **Linux-only** (`main.rs:16–17`) |
| `settle::has_meaningful_ui_change` | **Implemented & wired** | Wired in `executor.rs:2920–2922`; ignores ticking clocks |
| `cv_watch.rs` & `som.rs` | **Implemented & unit-tested** | 96×54 luma/Sobel dirty mask + up to 48 Set-of-Marks badges |
| `draft_stream::GuardedDraftStreamer` | **Unwired (tests only)** | Only in `draft_stream.rs`, `dive4_tests.rs`, `config.rs:653` (default `false`) |
| `uia::SupervisedUiaHelper` (Job Object) | **Unwired on parent side** | Subcommand exists (`main.rs:352`), never spawned in runtime; `UIA_HELPER_TIMEOUT` unused (`helper.rs:22`); swallows `assign_child` error (`helper.rs:229`) |
| `sandbox/windows.rs` | **UI test fixture, NOT a sandbox** | Creates Win32 target window for UIA tests; provides zero OS isolation |
| `ExecutionGate` batched call | **Bypass gap** | `harness.rs:4606–4609` sets `consequential_authorized: draft.map_or(true, \|d\| !d.held_by_user)` |
| `confirm_handler` missing | **Fail-open** | `harness.rs:5075–5110` silently proceeds when `None` (except Linux `repeat_game`) |
| `updates.rs` Ed25519 verification | **Disabled in releases** | `PINNED_RELEASE_PUBKEY_HEX = ""` (`updates.rs:36`); CI never signs |
| `config.json` API keys on Windows | **Plaintext** | `0o600` on Linux only (`config.rs:1043–1064`) |
| `silero.rs` ONNX DLL search | **Hardcoded dev paths** | `C:\Users\alish\...`, `C:\AppsNew\LocalJarvis\...` (`silero.rs:19–24`) |
| `echo.rs` hardware AEC | **macOS-only** | Windows uses time-window suppression (`+350ms`/`+260ms`) + substring check |
| `tts.rs` Piper | **Windows x64-only** | Defaults to `Silent`; spawns `piper.exe --output_raw` |
| Dedicated neural wake-word | **Does NOT exist** | Runs full STT transcript matching via `steerer::hey_dive()` (`capture.rs:1129–1155`) |
| Live benchmarks (`interruptions.rs`, `latency.rs`, `precompact_bench.rs`) | **`#[ignore]` manual only** | No CI-verified numbers stored |

---

## 3. Comparative Gap Analysis (14 Dimensions)

### 1. Voice Responsiveness and Hands-Free Operation
- **Wingsuit:** Split across **two disconnected pipelines**: (a) JS `createScriptProcessor(2048)` inside WebView2 (`ui.html:4010, 4207, 5243`) feeding WAV chunks to Rust `win/sapi_stt.rs` (persistent PowerShell `System.Speech.Recognition`, `46 ms` warm, **`3,984 ms` cold warmup**), and (b) Python `src/wingsuit/audio/voice.py` + `vad.py` (`EnergyVAD`, `1000× feed = 41.25 ms` for 20s audio) + `early.py` (`EarlyTranscriber`, starts STT 250 ms into pause). **The Windows desktop app does not use Python's `EarlyTranscriber` or adaptive `EnergyVAD`.**
- **BUADive:** Unified native `buadive-voice` crate with Silero ONNX neural VAD (32 ms frames, threshold `0.53`, RMS fallback in `vad.rs`/`silero.rs`), `transcribe_cpp_native` FFI, and `SessionPreparer::prepare_concurrent` (`prepare.rs:51–125`) overlapping UIA snapshot + readiness + network checks while the user speaks.
- **Actual gap:** Windows desktop app lacks native VAD/early transcription, uses deprecated main-thread `ScriptProcessorNode` in WebView2, and incurs a ~4 s PowerShell SAPI cold start.
- **User impact:** High (faster, smoother hands-free response; eliminates WebView2 audio-thread jank and cold-start delay).
- **Complexity:** Medium | **Risk:** Low–Medium | **Zero new deps?** Yes (AudioWorklet + Rust/Python reuse; optional Silero ONNX later).

### 2. Partial Transcript Processing and Incremental Intent
- **Wingsuit:** Python `VoicePipeline` (`src/wingsuit/audio/voice.py:121–150`) runs partial STT every `1.0s`, batches `addressed_to_agent` + `INTENT_COMPLETE`, and fires `on_intent` once `p >= 0.7` (`min_words_for_intent = 4`). However, `ui.html:4098–4101` disables partials for SAPI and `whisper-local` (only `parakeet`/`canary`/`fake`), and has **no LCP/revision-tracked incremental steerer or `DirectLocal` 2-word early launch**.
- **BUADive:** `IncrementalWordSteerer` (`buadive-voice/src/steerer.rs:19–360`) handles both voice partials and live text with ~3-word stride, LCP divergence check before stride (catches equal-length target swaps), `agreed_twice` 2-word `DirectLocal` dispatch, filler stripping, `PrepareSession` prewarm, `may_become` prefix hold (`app_command.rs:193`), and monotonic `revision` allocation.
- **Actual gap:** No unified steerer across voice/text, no `revision`/`intent_generation` fencing, and no early 2-word safe-local dispatch.
- **User impact:** High | **Complexity:** Medium | **Risk:** Low | **Zero new deps?** Yes (pure Python/Rust logic).

### 3. Wake-Word Reliability
- **Wingsuit:** JS RMS threshold loop (`ui.html:5243–5355`) sends buffered audio to `win/sapi_stt.rs` (`allow_dictation: false`, grammar-only Pass 1, **`46 ms` warm**, `conf=0.94`). Works offline with zero API calls, and avoids false dictation hallucinations, **but** suffers from PowerShell cold-start (`3,984 ms`), simple JS energy gating (noisy room false triggers), and cloud-warning fallback if user selects cloud STT (`ui.html:2150`).
- **BUADive:** Also has **no** neural wake-word engine; runs full STT + `steerer::hey_dive()` grammar/side-talk rejection (`steerer.rs:710–774`) + `speaker_verifier` (`speaker.rs`).
- **Actual gap:** Neither has a tiny neural wake-word model (e.g., openWakeWord); Wingsuit's grammar-guarded SAPI wake is actually *lighter* than BUADive's full-STT standby, but lacks BUADive's side-talk/possessive/compound rejection rules (`classify_dormant_wake`) and speaker/noise resilience.
- **User impact:** Medium–High | **Complexity:** Low (port side-talk rules + AudioWorklet + persistent prewarm) / Medium (optional neural wake-word) | **Risk:** Low | **Zero new deps?** Yes for rules/prewarm.

### 4. Speech Interruption and Barge-In
- **Wingsuit:** Real WinRT PCM16 RMS amplitude emission (`clients/windows/src/win/tts.rs`, `worker.rs` `UiEvent::SpeechAmplitude`), instant `clearPlayQueue()` reset (`ui.html:3926–3936`), `is_stop()` multilingual dictionary (`src/wingsuit/audio/utterance.py:56–143`), and `Esc×2` killswitch (`hooks.rs`, `safety/killswitch.py`). **Gap:** While TTS plays on Windows, wake/mic is **not** full-duplex with echo suppression (no playback-window guard distinguishing user `"stop"` from self-echo; `sapi_stt.rs` doesn't run continuous barge-in checks during `PlaySoundW`).
- **BUADive:** `SpeechFeedbackGuard` (`buadive-voice/src/speech_out.rs:174–250`, `capture.rs:1128–1145`) allows `Stop`/`Cancel`/`"shush"` even during playback (+350 ms / +260 ms tail) while suppressing self-echo; macOS also has hardware `VoiceProcessingIO` AEC (`echo.rs`).
- **Actual gap:** Missing Windows self-echo suppression guard (`SpeechFeedbackGuard` equivalent) and continuous barge-in listening during non-Live WinRT TTS playback.
- **User impact:** High | **Complexity:** Low–Medium | **Risk:** Low | **Zero new deps?** Yes.

### 5. Task Steering and Resumption
- **Wingsuit:** Live Mode supports mid-task steering (`live/agent.py`), and `src/wingsuit/tasks/workflow.py` (397 L, untracked) + `task_checkpoints` SQLite table (`tasks/__init__.py`) implement checkpointing and `is_continue_intent()`, **but `WorkflowRunner` is completely unwired in production**. Also `Session` has no bounded paused-task stack or `intent_generation` fencing for late/stale transcripts.
- **BUADive:** `SteeringHub` (`steer.rs:439–610`) tracks `cancel_epoch` + `intent_generation` across all async tasks; `agenda.rs` + `harness.rs:170, 928` maintains `pending_tasks: Vec<Paused>` (capped at 2) with explicit retirement rules (`retires_closed_app`, `retires_game`, `is_ephemeral_paused_goal`, `is_stale_revision`).
- **Actual gap:** Unwired `WorkflowRunner`, no `intent_generation` fencing on async planner/STT/verification callbacks, and no bounded paused-task stack.
- **User impact:** High | **Complexity:** Medium | **Risk:** Low–Medium | **Zero new deps?** Yes.

### 6. Time to First Action
- **Wingsuit:**
  - Single-command zero-LLM local routes (`quick_ctl.rs`: `~1 ms` reported latency; `routing.rs` direct app/URL launch) are **very fast**.
  - **First cloud/agent task** pays: cold Python brain spawn/import (**`1,835.7 ms`** embedded, **`2,668.0 ms`** `.venv`) if not prewarmed + full prompt assembly (**4.6–6.1 KB**) + `800 ms` capture cadence + **Windows prompt bug** (`prompt.py:293` omits `OPEN_COMMAND_LINE` on Windows!).
  - Cold `wingsuit-app.exe` debug startup: **`2,960 ms`** (warm: **`442 ms`**); cold SAPI daemon warmup: **`3,984 ms`**.
- **BUADive:** `early_launch` (`local.rs:842–907`) fires safe launches off 2-word partials; `stream_parser.rs:678–705` executes reversible tools mid-stream; `SessionPreparer::prepare_concurrent` overlaps UIA + readiness + network during speech; `codex_app.rs` prewarms standby threads.
- **Actual gap:** On Windows, Wingsuit omits `open "Name"` from the planner prompt (`prompt.py:293`), doesn't prewarm the Python brain lazily during wake/speech onset, and lacks 2-word safe `early_launch`.
- **User impact:** Very High | **Complexity:** Low–Medium | **Risk:** Low | **Zero new deps?** Yes.

### 7. Multi-Step Desktop Automation
- **Wingsuit:** `Brain._turn` (`loop.py:1809–2095`) streams line-by-line actions cleanly, but `DRIVE_MAX_TURNS = 10` (`config.py:185`), `max_seconds = 120s` (`config.py:209`), Rust timeout `180s` (`worker.rs:4081`). **No terminal/shell/scripting tool**, no MCP client, `routines.py` only records element-based search/press steps (fails on canvas/3D apps), and **Drive mode stops immediately on any single client error or refusal** (`dispatch.py:402–406`, `MAX_RECOVERIES = 2` only applies to `background`/`dry-run`).
- **BUADive:** `harness.rs` (8,522 L) + `plan_guard.rs` (935 L) + `executor.rs` (5,582 L) supports multi-step plans with mid-plan postcondition verification (`verify_step_postcondition`), modal/popup detection, app-specific workspace hints, and bounded task continuation.
- **Actual gap:** Hard 10-turn Drive cap, zero Drive-mode recovery, no mid-plan postcondition assertions, no MCP client or safe scripting bridge, and no `open` verb in Windows prompts.
- **User impact:** Very High | **Complexity:** Medium–High | **Risk:** Medium (preserve consent/confirmations!) | **Zero new deps?** Yes for core loop/recovery/MCP client.

### 8. UIA and Visual Grounding
- **Wingsuit:**
  - `clients/windows/src/win/ax.rs` (299 L): `CUIAutomation`, `MAX_NODES = 3000`, `MAX_DEPTH = 40`, TOCTOU PID+`start_time`+password guard (excellent security!).
  - **Gaps:** No `IUIAutomationCacheRequest` property batching; no Chromium `WM_GETOBJECT` accessibility wake (`chromium.rs`); no `is_zero_uia_gpu_process` short-circuit; no rescue pass for composer/links when heavy web apps hit `MAX_NODES`; **`FrameMeta.changed_rect` is hard-coded to `None`** (`clients/core/src/session.rs:587`), disabling `_small_change()` and `_already_changing()`; `FAST_INPUT_ROLES` in `safety/gate.py:1754` misses Rust's normalized role `"field"`.
  - Capture (`worker.rs:4306–4309`) polls `capture_once()` every **800 ms** with **zero client-side pixel-diff gating** (re-encodes full 1920px WIC JPEG even when screen is static!).
- **BUADive:** Dedicated COM MTA thread, 19-property `IUIAutomationCacheRequest` (`windows.rs:206–235`), `UIA_IsOffscreen == false` pre-filter, Chromium `WM_GETOBJECT` wake (`chromium.rs:53–77`), zero-UIA GPU short-circuit (~2 ms), composer/link rescue passes, `SetWinEventHook` foreground/focus watcher (`watcher/windows.rs`), `cv_watch.rs` 96×54 luma/Sobel 48-tile dirty mask, and `som.rs` (up to 48 Set-of-Marks badges).
- **Actual gap:** Major observation latency, wasted CPU/bandwidth, and disabled small-change replanning on Windows.
- **User impact:** Very High | **Complexity:** Medium | **Risk:** Low | **Zero new deps?** Yes (pure Win32 + existing `windows` crate features).

### 9. Application-Specific Automation
- **Wingsuit:** Has strong local app/website routing (`routing.rs`, `win/routing.rs`) and quick PC controls (`audio_ctl`, `brightness_ctl`, `media_ctl`, `window_ctl`), **but zero app-specific adapters, zero MCP client, and zero scripting bridges** (no Blender, Office, IDE, or browser-tab DOM automation). `window_ctl.rs` lacks aliases for apps like Blender.
- **BUADive:** Has app workspace hints (`blender_workspace_hint`, `excalidraw_canvas_hint`, `paint_palette_hint`, `chess_board_hint`), browser tab enumeration/switching (`windows.rs:1028–1275`), WhatsApp composer rescue & verification, YouTube helpers, and a built-in MCP **server** (`mcp.rs`, 5 tools) + `buadive connect`. (Note: Wingsuit *also* already has an MCP server at `src/wingsuit/mcp/__init__.py`!)
- **Actual gap:** No reusable app-adapter interface (launch + workspace profile + safe scripted bridge + verifier), no browser tab UIA switching, no MCP client. *(Note: Wingsuit must NOT copy BUADive's unsafe `clipboard_write` + `Alt+P` Blender bypass.)*
- **User impact:** High (for power desktop apps like Blender, IDEs, spreadsheets) | **Complexity:** Medium–High | **Risk:** Low (if opt-in & consent-gated) | **Zero new deps?** Yes (stdlib HTTP/stdio JSON-RPC + adapter manifest).

### 10. Execution Verification and Recovery
- **Wingsuit:** `_settle()` (`loop.py:2218–2249`) waits up to `1.5s` for *any* `ring.changes` increment. With default `LocalDecider`, **`_verify_done()` hard-codes `p = 1.0` after any pixel change anywhere** (`loop.py:2337–2341`), falsely claiming `"done"`! `session.py:625` checks raw JPEG byte equality (cursor blink / animation counts as changed). Recovery (`dispatch.py:372–390`) covers only 6 codes and **is disabled in Drive mode**.
- **BUADive:** `settle.rs` filters ticking clocks; `verify.rs` defines a 5-rung `EvidenceLevel` ladder (`LocalState → TargetedSubtree → LocalTargetRegionCv → DirtyCrop → FullScene`), delayed-toggle `Checking` state, scroll direction/boundary verification, and `VerificationTracker` fenced by `(hwnd, scene_generation)`. `plan_guard.rs` verifies postconditions mid-plan.
- **Actual gap:** Rubber-stamped `LocalDecider` completion, byte-equality frame diffing, no clock-tick filter, no region-scoped diff verification, no `scene_generation` fence, no Drive-mode retry/recovery.
- **User impact:** Very High | **Complexity:** Medium | **Risk:** Low | **Zero new deps?** Yes.

### 11. Provider Latency and Context Overhead
- **Wingsuit:** `providers/_http.py` pools `httpx.AsyncClient` properly for Gemini, Anthropic, OpenRouter, and OpenAI-compatible, **except**:
  - **`providers/openai_responses.py:55` creates a brand-new `httpx.AsyncClient(timeout=60)` per `stream()` call** (no keep-alive, no TLS reuse!).
  - **Zero prompt caching** (Anthropic lacks `cache_control: ephemeral`; Gemini lacks `cachedContent`).
  - `system_prompt()` (4,616–6,137 B) + full 1920px JPEG resent **every turn**; `early_done` speculatively fires and sometimes cancels an entire planner turn.
  - `stream_guard.py:52–54` skips deduplication for plain `str` deltas (used by most providers).
  - **Duplicate unpooled synchronous WinHTTP** in `worker.rs:5020–5148` and `win/wifi.rs:774–885` (new `WinHttpOpen`+`WinHttpConnect` per call).
  - `live/gemini.py` and `live/openai.py` already do proper persistent WS reuse with `keep_images=2` / `MEDIA_RESOLUTION_LOW`!
- **BUADive:** HTTP/2 SSE pooling with Anthropic `cache_control: ephemeral` (`byok.rs:360–367`), `detail: "low"` for small images (`282–290`), persistent `claude stream-json` / `codex app-server` processes with standby prewarm, and `engine.rs` sidecar compaction.
- **Actual gap:** Unpooled `openai_responses.py`, unpooled WinHTTP, missing Anthropic/Gemini prompt caching, full 1920px JPEG every turn without dirty-crop reuse.
- **User impact:** High (lower latency & token cost on multi-turn tasks) | **Complexity:** Low–Medium | **Risk:** Low | **Zero new deps?** Yes.

### 12. CPU, Memory and Startup Performance
- **Wingsuit (measured on this machine):**
  - Debug `wingsuit-app.exe`: cold **`2,960 ms`**, warm **`442 ms`**, visible WS **`47.85 MB`** (Priv `31.80 MB`), visible idle CPU **`8.33%`** (animating hero mascot), hidden idle CPU **`0.52%`** (visibility-paused!).
  - Production `wingsuit-app.exe` (PID `25528`): **`19.99 MB`** WS (`7.50 MB` Priv).
  - **WebView2 runtime overhead:** prod alone spawns **`7` `msedgewebview2.exe` processes totaling `424.32 MB` WS** (`10` procs / **`622.37 MB`** when prod + dev run concurrently!).
  - Python brain import: **`1,835.7 ms`** (installed embedded) / **`2,668.0 ms`** (`.venv`).
  - SAPI daemon: **`3,984 ms`** cold, **`46 ms`** warm.
- **BUADive:** Native Rust Rune GUI (no Chromium/WebView2 process tree; compiles to single static binary) — lower baseline RAM, though we did **not** build/run BUADive locally (no speculative comparison numbers).
- **Actual gap:** WebView2 RAM (~424 MB idle) is structural to keeping WebView2 (do **not** replace it!), though trimming duplicate/unpaused animations and keeping one instance helps. Real safe wins are prewarming SAPI & Python brain asynchronously, moving `ui.html` off `ScriptProcessorNode`, and diff-gating capture.
- **User impact:** Medium–High | **Complexity:** Low–Medium | **Risk:** Low | **Zero new deps?** Yes.

### 13. Binary, Installer and Runtime Footprint
- **Wingsuit (measured on this machine):**
  - Release binaries: `wingsuit-app.exe` **`4.47 MB`**, `wingsuit-windows.exe` **`1.50 MB`**, `wingsuit-fixture.exe` **`0.12 MB`**.
  - Installer: `Wingsuit-0.3.2-x64.msi` **`30.71 MB`**.
  - Installed `C:\Program Files\Wingsuit`: **`84.95 MB`** (`bin` `5.97 MB`, `brain\python` `78.97 MB`, `site-packages` `57.38 MB` — note `PIL` `15.42 MB` with `_avif.pyd` **`7.53 MB`**, `cryptography` `10.82 MB`, `pydantic_core` `5.91 MB`, **`PyWin32.chm` `2.52 MB` doc file shipped unnecessarily!**).
  - `LOCALAPPDATA\Wingsuit\WebView2`: **`38.48 MB`**.
  - Dev `.venv`: **`393.35 MB`** (`av.libs` `77.72 MB`, `ctranslate2` `69.48 MB`, `onnxruntime` `52.17 MB`, `numpy`+`numpy.libs` `51.11 MB` — none shipped in MSI!).
  - HuggingFace cache: **`144.30 MB`** (`faster-whisper-base` `141.03 MB` + `SmolLM2-360M` tokenizer leftovers `3.21 MB`).
- **BUADive:** Single self-installing `BUA-Dive-Setup.exe` (copies binary to `%LOCALAPPDATA%\Programs\BUA Dive\buadive.exe`), plus optional pinned downloads (Piper TTS, STT models, `Dive-Reflex-0.6B` 378 MiB, `Dive-Vision-0.8B` 620 MiB, `OneJev-0.8B` 751 MiB).
- **Actual gap:** Wingsuit's `30.71 MB` MSI is **very lean** already; concrete waste includes `PyWin32.chm` (`2.52 MB`), `PIL\_avif` (`7.53 MB` if unused), and keeping optional STT/ONNX models strictly out of base MSI.
- **User impact:** Low–Medium (~5–10 MB off unpacked brain / ~3–5 MB off MSI without removing features) | **Complexity:** Low | **Risk:** Low | **Zero new deps?** Yes.

### 14. Security and Privacy
- **Wingsuit (STRONGER):**
  - OS Credential Manager (`creds.rs`).
  - 4-layer fail-closed `safety/gate.py` + parity-tested Rust `clients/brain/gate/`.
  - `acting.lock` exclusive file lock (`safety/acting.py`).
  - `egress.py` loopback/provider enforcement (`keep_local()`, `--only-named-hosted`).
  - Authenticode-verified embedded Python (`build-msi.ps1`) + signed Ed25519 update manifests (`update.py`).
  - `WinCapture` blacks out `ES_PASSWORD`, `CurrentIsPassword()`, and 7+ password managers.
  - TOCTOU PID + `start_time` + password re-check in `win/ax.rs` before acting.
  - Shell-blocking `launcher.rs` deny list (`cmd`, `powershell`, `python`, etc.).
- **BUADive (mixed; concrete gaps):**
  - Good ideas worth noting: `mcp.rs` Host/Origin/constant-time Bearer checks + redirect key-stripping in `byok.rs` + `pointer` `#[serde(skip)]` in traces.
  - Serious gaps to **avoid copying**: plaintext Windows API keys, `harness.rs:4606–4609` consequential bypass, fail-open missing `confirm_handler`, unsigned auto-updates, Blender `clipboard_write` + `Alt+P` arbitrary-code prompt, hardcoded dev DLL path in `silero.rs`.
- **Action for Wingsuit:** Keep **100%** of Wingsuit's security model. Fix the one small parity hole we found: add `"field"` to `FAST_INPUT_ROLES` only if audited for password/sensitive exclusion (or leave strict until verified!).

---

## 4. Blender End-to-End Trace (Representative Complex App)

> Note: Blender is **not installed** on this machine; trace is derived directly from source code (`routing.rs`, `win/routing.rs`, `win/launch.rs`, `win/ax.rs`, `win/input.rs`, `ocr.rs`, `prompt.py`, `loop.py`, `dispatch.py`, `config.py`).

Prompt: **"Open Blender and model a low-poly mug"** (or add cube → subdivide → material → render).

| Step | What Actually Happens Today | Root Cause / Exact Evidence |
|---|---|---|
| 1. Launch `"Open Blender"` (alone) | **WORKS** (if installed) | `win/routing.rs` resolves Start Menu `.lnk` or Registry `App Paths` without LLM |
| 2. Launch inside multi-step prompt | **PASSES TO PLANNER → FRICTION** | `routing.rs:1678–1718` passes trailing clause to agent; `instant.py` rejects `_TASKY` (`"and"`); **`prompt.py:293` omits `OPEN_COMMAND_LINE` on Windows**, so planner guesses `Win` + type + `Enter` (blocked in Background/Private Drive by `global_shortcut`, burns 2–3 of 10 turns in Drive) |
| 3. Identify window / workspace | **PARTIAL** | Drive full-screen capture works (1920px JPEG / 800 ms); `window_ctl.rs` has no Blender alias |
| 4. Inspect scene state | **FAILS** | Blender renders Viewport/Outliner/Properties/Nodes via OpenGL/Vulkan → `< 3` UIA nodes → triggers read-only `Windows.Media.Ocr` (`clients/windows/src/ocr.rs:416–419`), which cannot inspect 3D geometry, modifiers, materials, or camera |
| 5. Execute in Background mode | **FAILS** | `win/input.rs:138–150` requires explicit `hwndFocus`/`hwndCaret` → returns `background_no_focus` |
| 6. Execute in Drive mode | **STOPS MID-TASK** | Only raw `SendInput` hotkeys/clicks; **no `bpy`, no shell, no MCP client** (`launcher.rs:14–48` blocks `python`/`cmd`/`powershell`). `DRIVE_MAX_TURNS = 10` (`config.py:185`), `max_seconds = 120s`, `changed_rect = None` (`session.rs:587`), no modal-drag axis precision |
| 7. Verify mug / render | **FALSE POSITIVE / FAILS** | Default `LocalDecider` returns `p = 1.0` on *any* pixel change (`loop.py:2337–2341`); no render-file or scene-graph check |
| 8. Recover from error | **FAILS** | Drive mode triggers `killswitch.trigger()` on first refusal/error (`dispatch.py:402–406`); `WorkflowRunner` is unwired |

### Recommended Reusable App-Automation Architecture (Zero Rewrite)
Instead of hard-coding app prompts or copying BUADive's unsafe `clipboard_write` + `Alt+P` bypass, add a **consent-gated App Adapter Protocol** inside Python `src/wingsuit/adapters/` (exposed to `SessionBrain` alongside existing `act` tools):
1. **Tier 1 — Native / API / Scripting Bridge (preferred, structured, verifiable):**
   - For Blender: an **opt-in, localhost-only authenticated Blender addon** (or approved `blender --background --python` subprocess after explicit user confirmation) exposing typed, schema-validated operations (`scene_inspect`, `mesh_add`, `modifier_apply`, `material_assign`, `camera_frame`, `render_to_file`). Every mutating op emits a structured JSON scene diff + output file check.
   - For VS Code / Office / CAD / media apps: same `AppAdapter` interface (`detect()`, `inspect_state()`, `execute(op)`, `verify(expectation)`, `undo()`).
2. **Tier 2 — UIA + Chromium Accessibility Wake + Window/Tab Control:**
   - For Electron/browser/standard Win32 apps (Chrome, Edge, Brave, Slack, Notion, Explorer).
3. **Tier 3 — Visual Grounding + Set-of-Marks + Dirty-Crop Verification:**
   - Fallback for custom canvases without adapters/UIA, with region-scoped pixel diff (`FrameMeta.changed_rect`) and explicit user-confirmation gates.
4. **Opt-in MCP Client (future P2/P4):** Let Wingsuit connect to user-approved local MCP servers (e.g., community Blender MCP) through the **same** consent/egress gate rather than bypassing `launcher.rs`.

---

## 5. Top 5 Highest-Impact Improvements

1. **Fix Windows `OPEN_COMMAND_LINE` prompt bug + `FrameMeta.changed_rect` + client-side pixel-diff gating (P0/P1)**
   - Massive instant win with tiny code surface: unlocks `open "App"` on Windows (saves 2–3 turns immediately), stops uploading identical 1920px JPEGs every 800 ms, and reactivates `_small_change()`/`_already_changing()`.
2. **Upgrade Windows UIA + observation pipeline (`IUIAutomationCacheRequest`, Chromium `WM_GETOBJECT` wake, zero-UIA GPU short-circuit, clock-tick `settle` filter) (P1)**
   - Cuts UIA latency dramatically on heavy web/Electron apps and prevents false settles / redundant replans.
3. **Replace `LocalDecider`'s `p = 1.0` rubber-stamp + enable bounded Drive-mode recovery + wire `WorkflowRunner` (P1)**
   - Fixes Wingsuit's #1 reliability bug (claiming `"done"` on any changed pixel) and lets multi-step tasks recover cleanly without losing confirmations.
4. **Unify voice steering (`IncrementalWordSteerer` semantics + `intent_generation` fencing + Windows `SpeechFeedbackGuard` echo/barge-in guard + AudioWorklet) (P0)**
   - Turns Wingsuit's split JS/SAPI/Python voice pipeline into a responsive, interruptible, hands-free experience with zero new dependencies.
5. **Fix `openai_responses.py:55` unpooled HTTP + pool WinHTTP + add Anthropic/Gemini prompt caching + safe `AppAdapter` (Blender reference) (P2/P3)**
   - Cuts multi-turn LLM latency & token cost across providers and gives Wingsuit real, verifiable automation for complex 3D/creative apps like Blender.

---

## 6. Safest Implementation Order

1. **Stage 1 (Low risk, immediate value):** Windows `prompt.py:293` fix → `openai_responses.py:55` HTTP pool fix → Rust `win/capture.rs` pixel-diff gate & `FrameMeta.changed_rect` → `PyWin32.chm` MSI trim.
2. **Stage 2 (P0 Voice):** Port `SpeechFeedbackGuard` echo/barge-in guard + dormant side-talk wake rejection → add `intent_generation` fencing → migrate `ui.html` off `ScriptProcessorNode` to `AudioWorklet` → wire `EarlyTranscriber`/partial steering for fast local STT.
3. **Stage 3 (P1 Execution Reliability):** UIA `IUIAutomationCacheRequest` + Chromium `WM_GETOBJECT` + GPU short-circuit + composer rescue → `settle` clock-tick filter → region-scoped verification replacing `LocalDecider` `p = 1.0` → wire `WorkflowRunner` + bounded Drive-mode recovery (keeping all confirmations!).
4. **Stage 4 (P2 App Adapters & Blender):** Implement `AppAdapter` protocol + opt-in consent-gated Blender addon (`inspect`/`mutate`/`verify`/`render`/`undo`) + adaptive turn budget for verified multi-step workflows.
5. **Stage 5 (P3 Optimization):** Shared pooled WinHTTP client, Anthropic/Gemini prompt caching, `PIL\_avif` audit, optional component packaging for local STT/VAD.
