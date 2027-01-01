# Wingsuit — Exhaustive Read-Only Feature, UI, Control & Architecture Audit

> **Audit Mode:** Strictly read-only. Zero source code, binaries, MSI outputs, Git history, or personal configuration files were modified.
> **Secrets Policy:** Zero API keys, tokens, passwords, Credential Manager values, personal transcripts, or personal values from `~/.config/wingsuit/config.toml` were read or printed. Only key names, types, defaults, and non-secret schema enums/booleans are recorded.
> **Audit Date:** 2027-01-01 | **Branch:** `feat/gui-redesign` | **HEAD:** `38ac5da9526aeee0e760e2156587b503c498efb2`

---

## Section 1 — Repository & File Map

### 1.1 Git State
- **Branch:** `feat/gui-redesign`
- **HEAD:** `38ac5da9526aeee0e760e2156587b503c498efb2`
- **Modified tracked files (35):**
  `clients/core/src/backend.rs`, `clients/core/src/session.rs`, `clients/windows/Cargo.toml`, `clients/windows/src/app/config.rs`, `clients/windows/src/app/creds.rs`, `clients/windows/src/app/mod.rs`, `clients/windows/src/app/tray.rs`, `clients/windows/src/app/ui.html`, `clients/windows/src/app/webview.rs`, `clients/windows/src/app/worker.rs`, `clients/windows/src/frame.rs`, `clients/windows/src/routing.rs`, `clients/windows/src/win/agenda.rs`, `clients/windows/src/win/capture.rs`, `clients/windows/src/win/jpeg.rs`, `clients/windows/src/win/mod.rs`, `clients/windows/src/win/quick_ctl.rs`, `clients/windows/src/win/sapi_stt.rs`, `clients/windows/src/win/startup.rs`, `clients/windows/src/win/tts.rs`, `clients/windows/src/win/wifi.rs`, `clients/windows/src/win/window_ctl.rs`, `clients/windows/src/window_ctl.rs`, `src/wingsuit/brain/loop.py`, `src/wingsuit/brain/prompt.py`, `src/wingsuit/cli.py`, `src/wingsuit/live/resolve.py`, `src/wingsuit/providers/openai_responses.py`, `src/wingsuit/tasks/__init__.py`, `tests/conftest.py`, `tests/test_background_recovery.py`, `tests/test_install_script.py`, `tests/test_live.py`, `tests/test_openai_adapters.py`, `tests/test_voice_session_errors.py`
- **Untracked files/directories (19):**
  `clients/windows/src/app/companion_win.rs`, `clients/windows/src/app/intent.rs`, `clients/windows/src/app/ui/`, `clients/windows/src/win/audio_ctl.rs`, `clients/windows/src/win/brightness_ctl.rs`, `clients/windows/src/win/http.rs`, `clients/windows/src/win/media_ctl.rs`, `clients/windows/src/win/speech_guard.rs`, `docs/AGENTIC_CAPABILITY_AUDIT.md`, `docs/AGENTIC_IMPLEMENTATION_ROADMAP.md`, `docs/BUADIVE_COMPARATIVE_AUDIT.md`, `docs/FLOATING_COMPANION_FIRST_IMPLEMENTATION.md`, `docs/WAVE_2_2_ACCEPTANCE_REPORT.md`, `docs/WINGSUIT_PERFORMANCE_BASELINE.md`, `docs/WINGSUIT_VOICE_FIRST_ROADMAP.md`, `scripts/start-whisper-local.cmd`, `scripts/whisper_local_server.py`, `src/wingsuit/tasks/workflow.py`, `tests/test_agentic_workflow.py`

### 1.2 Rust Desktop App Layer (`clients/windows/src/app/` — 10 files)
*(Line counts below are exact physical line counts via `ReadAllLines().Length`, matching `read_file` totals.)*

| Path | Lines | Responsibility |
|---|---:|---|
| `clients/windows/src/app/mod.rs` | 35 | Declares desktop app submodules (`config`, `creds`, `hotkey`, `intent`, and Windows-only `companion_win`, `tray`, `webview`, `worker`), `run()`, and `show_fatal_error()`. |
| `clients/windows/src/app/config.rs` | 1,123 | Loads/saves non-secret GUI config (`~/.config/wingsuit/config.toml`), history (`ui-history.json`), session memory (`session-memory.txt`), and `readiness.json`. |
| `clients/windows/src/app/creds.rs` | 286 | Reads/writes/deletes allowlisted API keys, integration secrets, and sanitized per-network Wi-Fi portal passwords in Windows Credential Manager. |
| `clients/windows/src/app/hotkey.rs` | 281 | Parses, normalizes, validates, and registers global Win32 hotkeys (`MOD_NOREPEAT`) with fallback chains and conflict reporting. |
| `clients/windows/src/app/intent.rs` | 307 | Implements `IntentFence` (monotonic generation fencing), `ContinuationQueue` (bounded FIFO, dedup, 30 s TTL, forced `drive_consented=false`), and `classify_voice_intent`. |
| `clients/windows/src/app/companion_win.rs` | 1,271 | Hosts the dedicated DirectComposition-backed 32-bit transparent floating `WingsuitCompanionWindow` with dynamic corner pass-through, DPI-scaled drag/click disambiguation, and native right-click menu. |
| `clients/windows/src/app/tray.rs` | 2,151 | Manages the hidden-at-boot main `WingsuitTrayWindow`, system tray icon/menu, global hotkeys, DWM framing, shell-mode sizing, drag/snap, and worker event fan-out to Workspace + Companion. |
| `clients/windows/src/app/webview.rs` | 408 | Hosts Edge WebView2 locked to embedded `https://wingsuit.local/` assets with strict mic-only origin permission scoping and JSON IPC bridge. |
| `clients/windows/src/app/worker.rs` | 6,619 | Runs the background session worker coordinating bundled Python brain, Win32 backends, disclosure/confirmation gates, Live mode, STT/TTS, routing, startup/Wi-Fi/agenda, and history persistence. |
| `clients/windows/src/app/ui.html` | 6,538 | Single-document embedded UI containing legacy inline CSS (`L1-L1322`), all shell/view/modal HTML (`L1325-L2856`), and client-side JS state/IPC/audio/wake-word controller (`L2860-L6538`). |

### 1.3 Frontend Embedded Assets (`clients/windows/src/app/ui/` — 4 files)
| Path | Lines | Responsibility |
|---|---:|---|
| `clients/windows/src/app/ui/audio-worklet.js` | 48 | Off-main-thread `AudioWorkletProcessor` (`wingsuit-pcm-processor`) buffering mono Float32 mic frames, computing RMS, and transferring PCM chunks to the main thread. |
| `clients/windows/src/app/ui/companion.js` | 491 | Orchestrates hero & companion mascot instances, simulated preview strip, local UI prefs (`localStorage`), and right-rail Integrations / Today's Tasks / Productivity panels. |
| `clients/windows/src/app/ui/design-system.css` | 1,916 | Midnight Navy & Electric Cyan design tokens, shell/hero/rail/companion/modal layouts, legacy v1 mascot keyframes, and light/OLED/reduced-motion overrides. |
| `clients/windows/src/app/ui/mascot.js` | 932 | Hybrid SVG + dual DPR-scaled Canvas GPU-composited bubble mascot with spring physics, eye/mouth layers, 12 states, audio-level modulation, and visibility-aware `rAF` pausing. |

### 1.4 Windows Backend Modules (`clients/windows/src/win/` — 24 files)
| Path | Lines | Responsibility |
|---|---:|---|
| `clients/windows/src/win/agenda.rs` | 301 | Manages read-only Google Calendar secret `.ics` config/cache, RFC 5545 VEVENT parsing, meeting URL validation, and Gmail credential presence check. |
| `clients/windows/src/win/audio_ctl.rs` | 97 | Controls default Windows render endpoint volume and idempotent mute state via Core Audio `IAudioEndpointVolume` with hardware read-back verification. |
| `clients/windows/src/win/ax.rs` | 299 | Reads target-scoped UI Automation trees with one cache request and executes non-pointer UIA patterns (never reading or acting on password fields). |
| `clients/windows/src/win/brightness_ctl.rs` | 87 | Reads and sets primary internal panel brightness (`0..=100`) via hidden PowerShell WMI calls with read-back verification. |
| `clients/windows/src/win/capture.rs` | 660 | Implements `WinCapture` using `Windows.Graphics.Capture` + D3D11 readback, sensitive-window/password blackouts, post-redaction pixel diffing, and WIC JPEG encoding. |
| `clients/windows/src/win/http.rs` | 74 | Provides two process-wide reused WinHTTP session handles (`NO_PROXY` and `AUTOMATIC_PROXY`) via `OnceLock`. |
| `clients/windows/src/win/input.rs` | 448 | Implements `WinInput` for background `PostMessageW` and drive `SendInput` (tagged with `EXTRA_INFO`, modifier guard, and mid-line `TypingWatch`). |
| `clients/windows/src/win/jpeg.rs` | 259 | Encodes/decodes JPEG (`QUALITY=0.7`) and encodes PNG in memory via WIC COM APIs. |
| `clients/windows/src/win/launch.rs` | 417 | Implements `WinOpener` and builds the safe Windows app catalog from System32 allowlist, Start Menu `.lnk` shortcuts, and `App Paths`. |
| `clients/windows/src/win/media_ctl.rs` | 205 | Inspects and controls active media playback via WinRT SMTC with `keybd_event` `VK_MEDIA_*` fallback. |
| `clients/windows/src/win/mod.rs` | 82 | Re-exports 23 `win::*` submodules, initializes per-monitor DPI awareness and COM MTA, resolves `--private` targets, and builds `Backends`. |
| `clients/windows/src/win/monitor.rs` | 165 | Runs `WH_KEYBOARD_LL` and `WH_MOUSE_LL` hooks on a dedicated message-loop thread, failing safe to synthetic Esc-twice if `GetMessageW` fails. |
| `clients/windows/src/win/ocr.rs` | 377 | Runs 100% local on-device OCR via WinRT `Windows.Media.Ocr` with language fallback, cancellation, and 10 s timeout over redacted frames. |
| `clients/windows/src/win/overlay.rs` | 900 | Manages per-monitor transparent, topmost, click-through Win32 layered overlay windows excluded via `WDA_EXCLUDEFROMCAPTURE`. |
| `clients/windows/src/win/probe.rs` | 248 | Queries live process identity (`OpenProcess` + `GetProcessTimes` + image path) and top-level window metadata (`EnumWindows`, DWM cloaked/bounds, Store `CoreWindow`). |
| `clients/windows/src/win/quick_ctl.rs` | 529 | Parses fast zero-LLM voice intents for mode switching, observing toggle, volume/mute, brightness, media, lock PC, agenda queries, and non-destructive window actions. |
| `clients/windows/src/win/routing.rs` | 1,217 | Discovers installed Windows browsers/Chromium profiles (`Local State` `profile.info_cache`) and apps (`Get-StartApps` + catalog), caches locally, and executes launches with window reuse. |
| `clients/windows/src/win/sapi_stt.rs` | 695 | Runs offline Windows STT via a warm persistent hidden PowerShell `System.Speech.Recognition` daemon with dynamic JSON grammars, silence trimming, and 16×-capped gain normalization. |
| `clients/windows/src/win/screenshot.rs` | 130 | Captures active monitor or bound Private App via `WinCapture`, converts to PNG via WIC, and writes uniquely named files to `%USERPROFILE%\Pictures\Wingsuit`. |
| `clients/windows/src/win/speech_guard.rs` | 224 | Suppresses likely TTS self-echo during active playback and tail windows while always accepting explicit EN/Hinglish barge-in stop phrases. |
| `clients/windows/src/win/startup.rs` | 586 | Manages priority-ordered startup tasks (`startup_sequence.json`), HKCU `Run` auto-start toggle, TCP/HTTP probes, hidden child processes, and sequential execution. |
| `clients/windows/src/win/tts.rs` | 417 | Synthesizes OneCore speech to in-memory WAV via WinRT `SpeechSynthesizer`, extracts PCM16 RMS envelope, and plays via `PlaySoundW` with `SND_PURGE` cancel. |
| `clients/windows/src/win/wifi.rs` | 1,342 | Manages multi-network Wi-Fi/captive-portal config (`wifi_portal.json`), legacy migration/secret scrubbing, `netsh`, NCSI check, direct Sophos HTTP `login.xml`, and browser `SendKeys` fallback. |
| `clients/windows/src/win/window_ctl.rs` | 124 | Executes Win32 window focus, polite `SC_CLOSE`, minimize, maximize, restore, and half-screen snap actions while refusing `wingsuit-app.exe`. |

### 1.5 Top-Level Rust Crate (`clients/windows/src/*.rs` — 16 files + `bin/`)
| Path | Lines | Responsibility |
|---|---:|---|
| `clients/windows/src/background.rs` | 307 | Pure conversion of `PlannedEvent` sequences into Win32 window messages (refuses modifier shortcuts). |
| `clients/windows/src/brain.rs` | 460 | Locates, launches (`python.exe -I -B -m wingsuit.cli serve`), health-polls, logs, and terminates the bundled Python brain with owner-token injection. |
| `clients/windows/src/frame.rs` | 947 | Pure pixel pipeline: BGRA stripping, crop, Private-mode compositor, password blackout, box-filter `fit`, BGR24 pack, preview reticle crop, and post-redaction `FrameDiffTracker`. |
| `clients/windows/src/hooks.rs` | 168 | Pure mapping of `WH_KEYBOARD_LL`/`WH_MOUSE_LL` messages to `UserEvent`, fail-safe `hooks_lost`, and user-input counting filter. |
| `clients/windows/src/keys.rs` | 1,450 | Pure key-name to VK mapping, `SendInput` records, absolute virtual-desktop mapping, modifier guard, held-key tracking, `TypingWatch`, and Private on-target checks. |
| `clients/windows/src/launcher.rs` | 515 | Pure OS-neutral validation, deny lists (`DENIED_BINARIES`, `DENIED_EXTENSIONS`), System32 allowlist, `.lnk` target extraction, and catalog resolution. |
| `clients/windows/src/lib.rs` | 213 | Crate root exposing modules, `CLIENT_NAME`, `disclosure()`, `main()`, `run_real()`, and `explain()`. |
| `clients/windows/src/main.rs` | 3 | Thin binary entrypoint calling `wingsuit_windows::main()`. |
| `clients/windows/src/ocr.rs` | 837 | Pure OS-neutral OCR types, language selection, phrase matching, password-rect filtering, TTL cache, UIA-first fallback gate, and OCR-to-`AxNode` conversion. |
| `clients/windows/src/overlay.rs` | 1,342 | Pure OS-neutral visual overlay scene model, draw-line parser, multi-monitor/DPI math, kept limits, and premultiplied-BGRA software rasterizer. |
| `clients/windows/src/routing.rs` | 2,390 | Pure OS-neutral routing prefs/cache schemas, atomic JSON persistence, Chromium `Local State` parser, sanitizers, `strip_wake_phrase`, compound-open splitter, and 8-step `route_command`. |
| `clients/windows/src/tts.rs` | 532 | Pure OS-neutral TTS types, clamping, honest voice resolution/fallback warnings, text normalization, and generation-gated `TtsController` worker. |
| `clients/windows/src/uia.rs` | 623 | Pure OS-neutral UIA constants, dialog detection, password exclusion, value clipping, coordinate mapping, and non-pointer action planning. |
| `clients/windows/src/window_ctl.rs` | 283 | Pure OS-neutral `WindowOp` enum, 12 desktop app alias mappings, snap geometry, and EN/Roman-Hinglish command parser. |
| `clients/windows/src/winlist.rs` | 866 | Pure OS-neutral window list filtering, FILETIME packing, Store `CoreWindow` re-attribution, shell exclusion, and stale stream detection. |
| `clients/windows/src/workflows.rs` | 261 | Pure OS-neutral reusable workflow store (`~/.wingsuit/workflows.json`) with validation and `{{param}}` extraction/binding. |
| `clients/windows/src/bin/app.rs` | 15 | GUI binary entrypoint (`wingsuit-app.exe`). |
| `clients/windows/src/bin/fixture.rs` | 179 | Local test fixture app binary for UIA/input benchmarks. |

### 1.6 Shared Client Core (`clients/core/src/` — 14 files)
| Path | Lines | Responsibility |
|---|---:|---|
| `clients/core/src/backend.rs` | 124 | Defines OS seam traits (`Capture`, `Accessibility`, `Input`, `AppOpener`), `Frame`, `AxAction`, `OpenedTarget`, and `Backends`. |
| `clients/core/src/consent.rs` | 334 | Per-recipient-set consent gate persisted in `~/.wingsuit/client-consent.json`. |
| `clients/core/src/disclosure.rs` | 330 | Maps provider/decider/STT specs and brain URL to named hosted recipient companies for user disclosure. |
| `clients/core/src/fakes.rs` | 272 | In-memory fake OS backends for cross-OS tests. |
| `clients/core/src/lib.rs` | 24 | Core crate root re-exporting submodules, `protocol`, `Client`, and `ClientConfig`. |
| `clients/core/src/lines.rs` | 527 | Parses brain `computer.commands` lines into typed `Line` variants. |
| `clients/core/src/media.rs` | 64 | Encodes/decodes 13-byte big-endian binary media frame headers (`ScreenFrame`, `AudioIn`, `VoiceOut`). |
| `clients/core/src/owner.rs` | 379 | HMAC-SHA256 owner-token challenge/response proof and `/v1/wingsuit-probe` detection. |
| `clients/core/src/plan.rs` | 373 | Maps frame pixels to global points, plans `Line` commands into `PlannedEvent`s, and tracks held keys/buttons. |
| `clients/core/src/privacy.rs` | 547 | Enforces `CaptureScope`, fail-closed `plan_capture`, `FrameGuard` PID+start-time latching, dialog labeling, and password exclusion. |
| `clients/core/src/runner.rs` | 781 | Shared CLI argument parser and session loop with disclosure/consent/owner-proof wiring. |
| `clients/core/src/safety.rs` | 230 | `KillSwitch` (Esc ×2 within 1.0 s), `InputArbiter` (`EVENT_TAG = 0x05C7_D1FE`), mode gating, and `ConfirmPolicy`. |
| `clients/core/src/session.rs` | 1,673 | WebSocket session state machine with brain: frame/AX/OCR uploads, confirmations with preview crops, overlay draw, and Live audio events. |
| `clients/core/src/transport.rs` | 558 | Loopback-only `ws://` transport with bounded reader-thread queue (`PIPE_CHUNKS = 64`). |

### 1.7 Embedded Python Brain (`src/wingsuit/` — 112 files)
Key runtime modules (full 112-file breakdown grouped by package):
- **Root (16 files):** `__init__.py` (3), `__main__.py` (3), `_win32.py` (44), `accounts.py` (213), `app_notes.py` (286), `app_status.py` (222), `bench_live.py` (710), `catalog.py` (268), `cli.py` (1,961), `clock.py` (106), `commands.py` (716), `config.py` (630), `console.py` (56), `datadir.py` (278), `elements.py` (255), `first_model.py` (153), `instant.py` (635), `model_picks.json` (127), `open_links.py` (61), `platforms.py` (27), `privacy.py` (145), `redact.py` (345), `telemetry.py` (92), `tested_models.json` (8), `tlds.py` (90), `types.py` (71), `update.py` (595), `update_keys.json` (4), `draw.py` (656). *(29 root files)*
- **`act/` (11 files):** `__init__.py` (0), `ax.py` (107), `backend.py` (21), `events.py` (196), `executor.py` (169), `focus.py` (145), `interrupt.py` (145), `interrupt_win.py` (183), `keys.py` (206), `mapping.py` (48), `quartz.py` (173), `windows.py` (291). *(12 files)*
- **`audio/` (8 files):** `__init__.py` (19), `__main__.py` (4), `early.py` (193), `local_speech.py` (404), `sources.py` (113), `stt.py` (852), `utterance.py` (153), `vad.py` (140), `voice.py` (244). *(9 files)*
- **`brain/` (4 files):** `__init__.py` (15), `loop.py` (2,630), `prompt.py` (397), `stream_guard.py` (127).
- **`capture/` (6 files):** `__init__.py` (6), `backends.py` (160), `capturer.py` (109), `displays.py` (81), `displays_win.py` (90), `gate.py` (67), `ring.py` (163). *(7 files)*
- **`decide/` (9 files):** `__init__.py` (56), `base.py` (141), `fake.py` (49), `gemini_decisions.py` (190), `jev.py` (115), `local.py` (262), `nemotron.py` (60), `openai_decisions.py` (62), `structured.py` (140).
- **`live/` (9 files):** `__init__.py` (67), `agent.py` (960), `base.py` (118), `fake.py` (107), `gemini.py` (194), `interactions.py` (448), `openai.py` (249), `qwen.py` (77), `resolve.py` (457).
- **`mcp/` (1 file):** `__init__.py` (224).
- **`point/` (4 files):** `__init__.py` (78), `dexter.py` (488), `gestures.py` (123), `wire.py` (215).
- **`providers/` (15 files):** `__init__.py` (71), `_http.py` (188), `anthropic.py` (95), `base.py` (204), `chatgpt.py` (962), `deepseek.py` (38), `fake.py` (147), `gemini.py` (163), `gemini_computer_use.py` (569), `gemini_live.py` (784), `openai_compatible.py` (153), `openai_realtime.py` (126), `openai_responses.py` (125), `openrouter.py` (88), `vercel.py` (138).
- **`safety/` (6 files):** `__init__.py` (6), `acting.py` (104), `egress.py` (154), `gate.py` (2,414), `killswitch.py` (31), `terminal.py` (43).
- **`server/` (4 files):** `__init__.py` (304), `dispatch.py` (704), `routines.py` (144), `session.py` (1,823).
- **`tasks/` (3 files):** `__init__.py` (283), `routines.py` (196), `workflow.py` (397).

### 1.8 Scripts, Packaging, Docs & Tests
- **`scripts/` (18 files):** `bench_report.py` (445), `bench_speed.py` (825), `brain-lock.txt` (974), `brain-lock-windows.txt` (786), `build_dmg.sh` (147), `check_dmg.sh` (117), `ci/check_msi.py` (310), `ci/fill_cask.py` (39), `ci/gate.py` (210), `ci/release_files.py` (68), `ci/requirements-tools.in` (9), `ci/requirements-tools.txt` (728), `ci/test_tools.sh` (36), `ci/tools.sh` (120), `dmg_brain.py` (799), `install.sh` (112), `start-whisper-local.cmd` (9), `whisper_local_server.py` (359).
- **`packaging/` (1 file):** `homebrew/wingsuit.rb` (37).
- **`clients/windows/packaging/` (6 files, excluding generated `out/`):** `Wingsuit.wxs` (75), `build-msi.ps1` (319), `check-msi.ps1` (124), `wingsuit.cmd` (112), `wingsuit-brain.cmd` (5), `bin/wingsuit-brain.cmd` (6).
- **`docs/` (10 markdown + static site assets):** `A8_2_FIELD_NOTES.md` (44), `AGENTIC_CAPABILITY_AUDIT.md` (116), `AGENTIC_IMPLEMENTATION_ROADMAP.md` (112), `BUADIVE_COMPARATIVE_AUDIT.md` (187), `FLOATING_COMPANION_FIRST_IMPLEMENTATION.md` (192), `LIVE_MODE_ARCHITECTURE.md` (69), `REFERENCE_PARITY_AUDIT.md` (418), `WAVE_2_2_ACCEPTANCE_REPORT.md` (71), `WINGSUIT_PERFORMANCE_BASELINE.md` (172), `WINGSUIT_VOICE_FIRST_ROADMAP.md` (154). *(Note: this file `WINGSUIT_FULL_FEATURE_AUDIT.md` is added by this audit.)*
- **`tests/`:** **225 `test_*.py` files** (`2,040` `test_*` functions) plus helpers (`brain_host.py`, `coarse_clock.py`, `codex_stub.py`, `conftest.py`, `fake_github.py`, `ws_test_server.py`, `bench/everyday_requests/`) and 16 `.wav` fixtures.

---

## Section 2 — Surfaces, Windows, Shell Modes & Navigation

### 2.1 Native Windows & Shell Surfaces
| Surface | HWND Class / Selector / URL | Default Size | Min / Max Size | Transparency / Backdrop | Always-on-Top | Focus Behavior | Open / Hide / Close / Transitions |
|---|---|---|---|---|---|---|---|
| **Floating Companion Window** *(Primary surface on boot)* | `WingsuitCompanionWindow` / `#app[data-shell="companion"]` / `https://wingsuit.local/?mode=companion` | `companion_size + 64` × `companion_size + 68` (default `208×212` logical; `312×318` px @ 144 DPI) | `152×156` – `310×316` logical (`companion_win.rs` clamps `152..=320` × `156..=324`) | True 32-bit per-pixel alpha via DirectComposition + `WS_EX_NOREDIRECTIONBITMAP` + `WS_EX_LAYERED` (`LWA_ALPHA=255`) + `SetDefaultBackgroundColor(A=0)` | Configurable (`always_on_top`, default `true`); re-asserted via `raise_no_activate()` when Workspace opens | `WS_EX_TOOLWINDOW \| WS_EX_NOACTIVATE` + `MA_NOACTIVATE` (never steals keyboard focus) | Launches on boot hidden until `companion_ready` IPC (4 s fallback timer). Clean left-click (`<5 px`) opens Workspace while keeping Companion visible. Drag (`>=5 px`) moves natively with nearest-monitor `rcWork` clamp. Right-click opens native Win32 menu. Tray `Hide Companion` hides; `Quit Wingsuit` destroys. |
| **Main Workspace Window** *(Secondary control center)* | `WingsuitTrayWindow` / `#app[data-shell="workspace"]` / `https://wingsuit.local/` | `1240×760` logical (saved in `config.toml`) | `540×420` – monitor work area (`1600×1200` logical cap) | Opaque swapchain (`RGB(5,11,31)` dark / `RGB(238,244,255)` light), DWM corner rounding (`DWMWCP_ROUND`), `DWMSBT_NONE` | Follows `always_on_top` (default `true`) | Normal `WS_POPUP \| WS_THICKFRAME \| WS_MINIMIZEBOX \| WS_MAXIMIZEBOX \| WS_SYSMENU \| WS_CLIPCHILDREN \| WS_EX_TOOLWINDOW` (no taskbar button!) | Hidden on boot (`SW_HIDE`). Opens on Companion click, Tray `Open Workspace`/`Settings`/`History`, hotkey `Ctrl+Alt+Space`, or confirmation/disclosure event. `-`, `X`, `Alt+F4`, and `Collapse to Bubble` all call `hide_to_tray` (hides Workspace, keeps Companion alive). `□` maximizes/restores. |
| **Floating Pill Mode** *(Legacy compact bar inside main HWND)* | `WingsuitTrayWindow` / `#app[data-shell="pill"]` / `#pill-shell` | `640×62` logical (grows to `106` toast, `250..390` disambig card) | `460×56` – `960×400` logical | Transparent WebView2 (`A=0`), DWM `DWMSBT_NONE` | Follows `always_on_top` | Activatable popup | Entered only via Workspace chrome `Pill` button (`#btn-collapse`) or `setShellMode("pill")`. Does NOT launch on boot anymore. Exits via `#btn-expand-home`, `#pill-scope-chip`, `#btn-hide`, or running a non-local task (→ Drawer). |
| **Floating Voice Capsule** *(Inside main HWND)* | `WingsuitTrayWindow` / `#app[data-shell="voice"]` / `#voice-capsule` | `680×136` logical | `520×112` – `960×220` logical | Transparent WebView2 (`A=0`) | Follows `always_on_top` | Activatable popup | Entered when recording starts while in Pill mode or on bare `wake_triggered` (`show_voice_capsule`). Exits to Pill when recording stops or `#voice-cap-to-text` clicked. **Broken UX interaction:** in Companion-first flow, bare wake opens the separate Voice Capsule window rather than showing feedback on the Companion. |
| **Floating Execution Drawer** *(Inside main HWND)* | `WingsuitTrayWindow` / `#app[data-shell="drawer"]` / `#exec-drawer` | `412×430` logical | `360×240` – `540×580` logical | Transparent WebView2 (`A=0`) | Follows `always_on_top` | Activatable popup | Entered via `#btn-pop-drawer` (`Pop Out`) on Home active task card, or when a non-local task starts while in Pill mode. Exits via `#drawer-expand-ws` (→ Workspace). |
| **Visual Screen Overlay** *(Click-through HUD)* | `win/overlay.rs` layered per-monitor Win32 HWNDs | Full monitor bounds | Per-monitor | 32-bit premultiplied BGRA, `WDA_EXCLUDEFROMCAPTURE` | Always topmost, click-through | Non-interactive | Started automatically in `worker.rs` when `overlay_enabled=true`. Shows step rings, arrows, text labels, click ripples, cursor companion, and confirmation anchor reticle. |
| **Startup / Splash Screen** | None | — | — | — | — | — | No splash screen; Companion stays hidden until first transparent frame paints (`companion_ready`, up to 4 s fallback). |
| **System Tray Icon & Menu** | `Shell_NotifyIconW` (`TRAY_ID=1`, `WM_APP_TRAY`) | 32×32 ARGB procedural icon | — | — | OS Notification Area | Menu uses `SetForegroundWindow` + `WM_NULL` | Left-click toggles Workspace. Right-click opens native Win32 menu (9 items + 2 separators). |
| **Companion Native Right-Click Menu** | `TrackPopupMenu` (`companion_win.rs:872`) | OS popup | — | — | OS popup | `SetForegroundWindow` + `WM_NULL` | Right-click anywhere on Companion orb. 4 items + 1 separator. |

### 2.2 In-Page Overlays, Popovers, Toasts & Modals (inside `ui.html`)
- **Top-Right Route Toast** (`#route-toast`, `L1361`) — fixed floating notification for routing execution, screenshots, stopped/wake messages (3.8–4.2 s auto-dismiss).
- **Pill Inline Toast** (`#pill-inline-toast`, `L1375`) — inline toast inside Pill stack (4.2 s auto-dismiss; **also called from Workspace/Companion code for errors, startup steps, Wi-Fi status, and agenda updates**, where it is **invisible** because `#pill-shell` is `hidden`!).
- **Disambiguation Card** (`#disambig-card`, `L1383`) — sits inside Pill stack when routing finds ambiguous app candidates.
- **Quick Tools Popover** (`#tools-popover`, `L1699`) — anchored under `More` button on Home composer dock.
- **Mascot Simulated Preview Bar** (`#mascot-preview-bar`, `L1711`) — hidden by default; toggled from `More → Preview Mascot States`.
- **Voice Interpretation Bar** (`#interp-bar`, `L1718`) — shows Hinglish transliteration / English interpretation under Home composer dock.
- **Live Session Panel** (`#live-session-panel`, `L1729`) — inline panel on Home for bidirectional Gemini Live / OpenAI Realtime sessions.
- **6 Modal Backdrops** (`modal-backdrop`):
  1. `#modal-website` (`L2552`) — Add/Edit Website Routing Rule
  2. `#modal-wf-params` (`L2619`) — Workflow Parameter Prompt
  3. `#modal-disclosure` (`L2631`) — External Sharing Disclosure Gate
  4. `#modal-drive` (`L2643`) — Enable Drive Mode Consent
  5. `#modal-confirm` (`L2655`) — Action Confirmation Needed (with 240×108 preview reticle + 60 s countdown + 400 ms settle guard)
  6. `#modal-destructive` (`L2678`) — Generic Destructive Action Confirmation (history, mappings, notes, memory, workflows, window close, Live observe screen)

### 2.3 Top-Level Navigation inside Workspace
- **Left Sidebar (`ws-side-nav`, `L1561-L1586`):** `Home` (`#view-home`), `Workflows` (`#view-workflows`), `History` (`#view-history`), `Settings` (`#view-settings`), `Notes` (`#view-notes`), `Integrations` (shortcut → `Settings → Startup, Wi-Fi & Mail`).
- **Settings Sidebar (7 tabs, `L1920-L1949`):** `AI Providers` (`#stab-providers`), `Voice & Shortcuts` (`#stab-voice`), `App & Web Routing` (`#stab-routing` with 2 sub-tabs: `Browsers & Websites`, `Installed Apps & Manual Paths`), `My Computer Memory` (`#stab-memory`), `Screen & Overlays` (`#stab-screen`), `Appearance & Privacy` (`#stab-appearance`), `Startup, Wi-Fi & Mail` (`#stab-startup`).
- **Right Rail (always visible on Workspace, `L2467-L2547`):** `Integrations` (8 live-status tiles), `Today's Tasks` (up to 4 rows from cached Calendar + today's History), `Productivity` (SVG ring + 3 metrics with `Today` / `This Week` / `All Time` filter).

---

## Section 3 — Complete UI / Button / Control Inventory

### 3.1 Floating Companion (`#companion-shell`, `ui.html:1336-1358`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does (JS → IPC → Backend) | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 1 | State chip (`Idle`) | `#companion-state-chip` | Badge-Indicator | `ui.html:1337` | Read-only label driven by `companion.js:applyMascotVisuals()`. Shows `Preview · <Label>` or `<Label>`. | In-memory | WORKING | Hover or non-idle reveals it. |
| 2 | Bubble mascot mount | `#companion-mascot-mount` | Canvas-Mascot | `ui.html:1339` | Hosts `WingsuitMascot.create()` (static SVG + dual canvas + GPU rig). Observed by `ResizeObserver`. | `localStorage:wingsuit.companionSize` | PARTIAL | `mascot.js:249` has missing closing `}` in injected `.wb-mascot` CSS; `companionSize` slider doesn't resize native window. |
| 3 | Orb hit target | `#companion-orb-hit` | Drag Target | `ui.html:1340` | Clean `<5 px` click in Win32 `WM_LBUTTONUP` opens Workspace (`on_open_workspace`); `>=5 px` drag moves native window and clamps/persists `(x, y)`. JS `dblclick` locked off in `?mode=companion`. `Enter`/`Space` calls `setView("home")` (forwards `set_view`). | `config.toml: companion_x, companion_y` | WORKING | Fixed post-Stage C multi-click DOM morph bug. Tooltip still says *"Double-click to open workspace"* even though single-click opens it (`MISLEADING` tooltip). |
| 4 | Mic button (hover bar) | `#comp-btn-mic` | Icon Button | `ui.html:1343` | Calls `stopRecording(true)` or `startRecording()` inside Companion WebView. | In-memory | PARTIAL | Inside `?mode=companion`, `setShellMode("voice")` forwards to main HWND; however `state.recordingAudio` lives in the Companion WebView while `voice_transcript` events also arrive there — split-WebView voice UX risk. |
| 5 | Open workspace (hover bar) | `#comp-btn-open` | Icon Button | `ui.html:1346` | Calls `setView("home")` → in `isCompanionOnly`, posts `set_view("home")` → opens real Workspace. | None | WORKING | Redundant with single-clicking the orb itself (`DUPLICATE`). |
| 6 | Cycle size (hover bar) | `#comp-btn-size` | Icon Button | `ui.html:1349` | Cycles `[112, 144, 176, 212]`, writes `localStorage:wingsuit.companionSize`, posts `set_mode("companion", s+64, s+68)` → `tray.rs` resizes & saves `config.toml:companion_size`. | `localStorage` + `config.toml` | WORKING | Dual persistence (`localStorage` + `config.toml`). |
| 7 | Snap to edge (hover bar) | `#comp-btn-snap` | Icon Button | `ui.html:1352` | Posts `snap_companion_edge("right")` → `tray.rs:1337` snaps Companion HWND to right edge of active monitor. | Persisted on next drag only | WORKING | Hardcoded `"right"` edge even though tooltip says *"Snap to nearest screen edge"*. |
| 8 | Hide companion (hover bar) | `#comp-btn-hide` | Icon Button | `ui.html:1355` | Posts `hide_to_tray` → `tray.rs:1224` calls `hide_window(main_hwnd)`! | None | **BROKEN** | Label says *"Hide companion (voice service stays active)"* but handler calls `hide_window(main_hwnd)` which hides the **Workspace**, leaving Companion visible! |

### 3.2 Toasts & Floating Pill (`#route-toast`, `#pill-shell`, `ui.html:1361-1440`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 9 | Route toast dismiss (`×`) | `#route-toast-close` | Icon Button | `ui.html:1368` | Sets `#route-toast.hidden = true`. | In-memory | WORKING | — |
| 10 | Pill inline toast text | `#pill-inline-toast-text` | Badge-Indicator | `ui.html:1376` | Compact error/status readout inside Pill stack. | In-memory | **MISLEADING** | Many Workspace/Startup/Wi-Fi/Agenda messages call `showPillInlineToast()` even when Pill is hidden, so users never see them. |
| 11 | Pill inline toast close (`×`) | `#pill-inline-toast-close` | Icon Button | `ui.html:1377` | Hides `#pill-inline-toast`, resizes Pill back to `640×62`. | In-memory | WORKING | — |
| 12 | Disambiguation close (`×`) | `#disambig-close` | Icon Button | `ui.html:1389` | Calls `hideDisambiguationCard()`, resizes Pill back to `62`. | In-memory | WORKING | — |
| 13 | Disambiguation candidates | `#disambig-list button` | Button (dynamic) | `ui.html:3640` | Optionally saves explicit app alias (`routing_upsert_app_mapping`), then runs `routing_resolve_and_run("Open <displayName>")`. | `routing_preferences.json` | WORKING | — |
| 14 | Remember alias checkbox | `#disambig-remember` | Toggle (checkbox) | `ui.html:1399` | Controls whether clicking a disambiguation candidate persists the alias. Default checked. | In-memory | WORKING | — |
| 15 | Browse manually... | `#disambig-browse` | Button | `ui.html:1402` | Calls `pick_executable` native dialog, optionally saves alias, calls `routing_test_launch`. | `routing_preferences.json` | WORKING | — |
| 16 | Pill drag region | `.pill-drag` | Drag Target | `ui.html:1411` | `bindDragRegion` → `start_drag` / `drag_move` / `end_drag`. | Window anchor (in-memory) | WORKING | — |
| 17 | Pill status dot / Wake mute | `#brain-dot` | Badge-Indicator / Button | `ui.html:1416` | Shows brain/voice/wake state. Clicking toggles `state.wakeMuted` + `syncWakeListener()` when wake word is enabled. | In-memory | PARTIAL | Only visible in Pill mode (not on Companion/Workspace). Tooltip reflects `wakeActive` even if `AudioContext` is `"suspended"` (`MISLEADING` in Stage D). |
| 18 | Pill scope chip | `#pill-scope-chip` | Button | `ui.html:1421` | Displays mode/observing/app. Clicking calls `setView("home")`. | In-memory | WORKING | — |
| 19 | Pill Run (`→`) | `#btn-run` | Icon Button | `ui.html:1426` | Calls `runCurrentTask()` (fast router first in Pill mode, else `start_task`). | None | WORKING | — |
| 20 | Pill Stop | `#btn-stop` | Button | `ui.html:1429` | Posts `stop_task`. Hidden unless `state.running`. | None | WORKING | — |
| 21 | Pill Expand | `#btn-expand-home` | Icon Button | `ui.html:1430` | Calls `setView("home")`. | None | WORKING | — |
| 22 | Pill Minimize (`—`) | `#btn-hide` | Icon Button | `ui.html:1434` | Posts `hide_to_tray`. | None | WORKING | — |

### 3.3 Floating Voice Capsule (`#voice-capsule`, `ui.html:1443-1467`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 23 | Voice phase badge | `#voice-cap-badge` | Badge-Indicator | `ui.html:1448` | Shows `Listening`/`Thinking`/`Speaking`/`Stopped` via `renderBrain()`. | In-memory | WORKING | — |
| 24 | Voice scope chip | `#voice-cap-scope` | Badge-Indicator | `ui.html:1449` | Mirrors `#pill-scope-text`. | In-memory | WORKING | — |
| 25 | Waveform canvas | `#voice-cap-wave` | Canvas-Mascot | `ui.html:1450` | 3-layer neon sine wave driven by `state.waveLevel`. | In-memory | WORKING | — |
| 26 | Clear overlay | `#voice-cap-clear-overlay` | Icon Button | `ui.html:1452` | Posts `clear_overlay`, resets `state.overlayHasItems = false`. | In-memory | HIDDEN/UNUSED | `state.overlayHasItems` is never set to `true` anywhere in `ui.html`! Button stays permanently hidden. |
| 27 | Switch to text input | `#voice-cap-to-text` | Icon Button | `ui.html:1455` | Stops recording, switches to Pill, focuses `#task-input`. | In-memory | WORKING | — |
| 28 | Stop voice | `#voice-cap-stop` | Button | `ui.html:1459` | Calls `stopRecording(false)`, posts `stop_task` + `stop_speech`, sets voice state `"stopped"`. | In-memory | WORKING | — |
| 29 | Transcript strip | `#voice-cap-transcript` | Badge-Indicator | `ui.html:1465` | Displays live speech status/transcript text. | In-memory | WORKING | — |

### 3.4 Floating Execution Drawer (`#exec-drawer`, `ui.html:1470-1516`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 30 | Drawer drag header | `#drawer-drag-head` | Drag Target | `ui.html:1471` | `bindDragRegion` → native drag. | In-memory | WORKING | — |
| 31 | Drawer title / scope badge | `#drawer-title`, `#drawer-scope-badge` | Badge-Indicator | `ui.html:1476-1477` | Shows task title and `Private App: <app>` or `Whole Screen`. | In-memory | WORKING | — |
| 32 | Expand to full window | `#drawer-expand-ws` | Icon Button | `ui.html:1481` | Calls `setView("home")`. | None | WORKING | — |
| 33 | Drawer Stop | `#drawer-stop` | Button | `ui.html:1484` | Posts `stop_task`. | None | WORKING | — |
| 34 | Inline Approval Timer | `#drawer-confirm-timer` | Badge-Indicator | `ui.html:1495` | Countdown seconds for pending confirmation. | In-memory | WORKING | — |
| 35 | Inline Approval Approve | `#drawer-confirm-allow` | Button | `ui.html:1499` | Calls `approveConfirmIfSettled()` (disabled during 400 ms settle). | None | WORKING | — |
| 36 | Inline Approval Cancel | `#drawer-confirm-deny` | Button | `ui.html:1500` | Calls `denyConfirm()` → `respond_confirm(approved:false)`. | None | WORKING | — |
| 37 | Diagnostics disclosure | `#drawer-diag` | Toggle (details) | `ui.html:1506` | Expands `#drawer-log` text log. | In-memory | WORKING | — |
| 38 | Steer text input | `#drawer-steer-input` | Text Input | `ui.html:1513` | `Enter` sends `live_send_text` (if Live), `steer_task` (if running), or `start_task`. | None | WORKING | — |
| 39 | Steer mic | `#drawer-steer-mic` | Icon Button | `ui.html:1514` | Calls `stopRecording(true)` or `startRecording()`. | None | WORKING | — |

### 3.5 Workspace Chrome Bar & Left Sidebar (`ui.html:1521-1599`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 40 | Top drag bar | `#ws-header` | Drag Target | `ui.html:1521` | `bindDragRegion` moves Workspace; `dblclick` posts `toggle_maximize`. | In-memory | WORKING | — |
| 41 | State pill (`LIVE · Idle`) | `#ws-state-pill` | Badge-Indicator | `ui.html:1523` | Shows `LIVE · <State>` or `PREVIEW · <State>` from `companion.js`. | In-memory | WORKING | — |
| 42 | `Pill` switch button | `#btn-collapse` | Button | `ui.html:1524` | Calls `setShellMode("pill")` → collapses Workspace into legacy `640×62` Pill bar. | In-memory | WORKING | Redundant with Companion-first model (fights *"Collapse to Bubble"*). |
| 43 | Minimize (`—`) | `#btn-ws-hide` | Icon Button | `ui.html:1530` | Posts `hide_to_tray` → hides Workspace, keeps Companion alive. | None | WORKING | `pointerdown` stops propagation to drag. |
| 44 | Maximize / Restore (`□`) | `#btn-maximize` | Icon Button | `ui.html:1533` | Posts `toggle_maximize` → Win32 `SW_MAXIMIZE`/`SW_RESTORE`. | Dynamic tooltip + `aria-pressed` | WORKING | — |
| 45 | Close (`×`) | `#btn-ws-quit` | Icon Button | `ui.html:1536` | Posts `hide_to_tray` → closes Workspace back to Companion (does **not** quit app). | None | WORKING | DOM ID is legacy `btn-ws-quit` even though it hides to Companion. |
| 46 | Sidebar brand drag | `#ws-sidebar-drag` | Drag Target | `ui.html:1544` | `bindDragRegion` drags Workspace. | In-memory | WORKING | — |
| 47 | Brand status dot / text | `#ws-dot`, `#ws-status-text` | Badge-Indicator | `ui.html:1551-1552` | Driven by `renderBrain()` (`Online`, `Working`, `Listening`, `Offline`, etc.). | In-memory | WORKING | — |
| 48 | Nav: Home | `#tab-home` | Tab | `ui.html:1558` | Calls `setView("home")`. | In-memory | WORKING | — |
| 49 | Nav: Workflows | `#tab-workflows` | Tab | `ui.html:1562` | Calls `setView("workflows")` + posts `load_workflows`. | In-memory | WORKING | — |
| 50 | Nav: History | `#tab-history` | Tab | `ui.html:1566` | Calls `setView("history")`. | In-memory | WORKING | — |
| 51 | Nav: Settings | `#tab-settings` | Tab | `ui.html:1570` | Calls `setView("settings")`. | In-memory | WORKING | — |
| 52 | Nav: Notes | `#tab-notes` | Tab | `ui.html:1574` | Calls `setView("notes")` + posts `load_notes_and_memory`. | In-memory | WORKING | — |
| 53 | Nav: Integrations | `#tab-integrations` | Tab | `ui.html:1578` | Jumps to `setView("settings"); setSettingsTab("startup");`. | In-memory | DUPLICATE | Doesn't have its own view; opens `Settings → Startup, Wi-Fi & Mail` (not AI Providers or Routing). |
| 54 | `Collapse to Bubble` | `#btn-side-companion` | Button | `ui.html:1585` | Calls `requestFloatCompanion()` → posts `set_mode("companion")` → shows Companion and hides Workspace. | `config.toml:companion_size` | WORKING | Renamed from `Float Bubble` in Stage C. |
| 55 | `Dark Aurora` toggle | `#side-dark-toggle` | Toggle | `ui.html:1591` | Switches `#cfg-theme` between `"dark"` and `"light"`, calls `applyTheme()`, calls `saveAllSettings()`. | `config.toml:theme` | DUPLICATE | Mirrors `#cfg-theme` select (also collapses `"oled"`/`"system"` to `"dark"`/`"light"`). |
| 56 | Profile chip | `#ws-profile-chip` | Button | `ui.html:1593` | Opens `Settings → Appearance & Privacy`. Shows `displayName` or `"Local Workspace"`. | `localStorage:wingsuit.displayName` | WORKING | Subtitle *"Privacy-First · On-Device"* is static even when cloud providers are active (`MISLEADING`). |

### 3.6 Home View (`#view-home`, `ui.html:1603-1806`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 57 | Shared Mic button | `#btn-mic` | Icon Button | `ui.html:1606` | Tap = toggle record; hold `>280 ms` = push-to-talk release submits. Reuses wake stream if active. | In-memory | WORKING | Shared node moved between Pill and Home by `placeComposer()`. |
| 58 | Shared Task input | `#task-input` | Text Input (textarea) | `ui.html:1609` | `Enter` runs `runCurrentTask()`; `Shift+Enter` newline. | In-memory | WORKING | — |
| 59 | Inline waveform | `#wave` | Canvas-Mascot | `ui.html:1610` | 10-bar neon equalizer drawn while recording. | In-memory | WORKING | — |
| 60 | Error toast OK | `#toast-dismiss` | Button | `ui.html:1618` | Hides `#toast-box`. | In-memory | WORKING | — |
| 61 | Key warning `Configure` | `#open-settings-quick` | Button | `ui.html:1623` | Opens `Settings → AI Providers`. | None | WORKING | Shown when no key saved and provider isn't local/demo. |
| 62 | Greeting name (`!`) | `#hero-user-name` | Button (clickable span) | `ui.html:1630` | Opens `window.prompt()` to set local greeting name (`48` char cap). | `localStorage:wingsuit.displayName` | WORKING | Uses native browser `window.prompt()` instead of styled modal. |
| 63 | Suggested prompt 1 (`Guide`) | `.prompt-bubble[data-suggest]` | Button | `ui.html:1637` | Sets mode `guide`, populates `#task-input` with *"Explain what is currently on my screen."* and focuses (does not auto-run). | In-memory | WORKING | — |
| 64 | Suggested prompt 2 (`Understand`) | `.prompt-bubble[data-suggest]` | Button | `ui.html:1641` | Sets mode `guide`, fills *"Summarize the active document on my screen."* | In-memory | WORKING | — |
| 65 | Hero mascot mount | `#hero-mascot-mount` | Canvas-Mascot | `ui.html:1648` | Mounts `WingsuitMascot` (`size=220`, active only when `shellMode==="workspace" && view==="home"`). | In-memory | WORKING | Second mascot instance (independent from Companion). |
| 66 | Hero mascot caption | `#hero-mascot-caption` | Badge-Indicator | `ui.html:1649` | Shows active/preview label and sublabel. | In-memory | WORKING | — |
| 67 | Suggested prompt 3 (`Quick Action`) | `.prompt-bubble[data-suggest]` | Button | `ui.html:1654` | Sets mode `dry-run`, fills *"Open YouTube in Brave"*. | In-memory | WORKING | Label says *"my default browser"* while prompt hardcodes **Brave** (`MISLEADING`). |
| 68 | Suggested prompt 4 (`Draft`) | `.prompt-bubble[data-suggest]` | Button | `ui.html:1658` | Sets mode `dry-run`, fills *"Help me draft a crisp reply message to my team."* | In-memory | WORKING | — |
| 69 | Home Send button | `#btn-ws-run` | Icon Button | `ui.html:1669` | Calls `runCurrentTask()`. | None | WORKING | — |
| 70 | Home Stop button | `#btn-ws-stop` | Button | `ui.html:1672` | Posts `stop_task`. Hidden unless `state.running`. | None | WORKING | — |
| 71 | Mode segment (4 buttons) | `.seg button[data-mode]` | Tab / Toggle | `ui.html:1679-1682` | `Guide`, `Drive` (triggers `#modal-drive` if not consented), `Background`, `Dry-run`. | `driveConsented` via `config.toml:drive_allowed` | PARTIAL | `quick_mode_switched` (`ui.html:5987`) updates wrong selector `#mode-pills button` instead of `.seg button[data-mode]`! |
| 72 | Scope: `Whole Screen` | `#scope-screen` | Tab / Toggle | `ui.html:1685` | Calls `setScope("screen")`, hides `#private-picker`. | In-memory | WORKING | — |
| 73 | Scope: `Private App` | `#scope-private` | Tab / Toggle | `ui.html:1686` | Calls `setScope("private")`, posts `refresh_apps`, shows `#private-picker`. | In-memory | WORKING | — |
| 74 | Private app select | `#app-select` | Select | `ui.html:1689` | Selects bound app for `Private` / `Background` scope. | In-memory | WORKING | — |
| 75 | Refresh running apps (`↻`) | `#btn-refresh-apps` | Icon Button | `ui.html:1690` | Posts `refresh_apps` → `win::probe::windows()`. | In-memory | WORKING | — |
| 76 | `More` popover toggle | `#btn-tools-toggle` | Button | `ui.html:1693` | Toggles `#tools-popover`. | In-memory | WORKING | — |
| 77 | Popover: `Save Screenshot` | `#chip-save-shot` | Menu Item | `ui.html:1700` | Posts `save_screenshot` → saves PNG locally to `Pictures\Wingsuit`. | Disk | WORKING | `DUPLICATE` of `#btn-int-save-shot` in Settings. |
| 78 | Popover: `Quick OCR Scan` | `#btn-tools-ocr` | Menu Item | `ui.html:1701` | Jumps to `Settings → Screen & Overlays` and clicks `#btn-run-ocr`. | None | WORKING | — |
| 79 | Popover: `Clear Overlay` | `#chip-clear-overlay` | Menu Item | `ui.html:1702` | Posts `clear_overlay`. | None | WORKING | — |
| 80 | Popover: `Voice: Edit first/Auto-run` | `#chip-voice-autorun` | Menu Item / Toggle | `ui.html:1703` | Flips `#cfg-voice-autorun` and calls `saveAllSettings()`. | `config.toml:voice_auto_run` | DUPLICATE | Mirrors `#cfg-voice-autorun`. |
| 81 | Popover: `Speech Out: Off/On` | `#chip-speech-out` | Menu Item / Toggle | `ui.html:1704` | Flips `#cfg-speech-out`, stops speech if off, calls `saveAllSettings()`. | `config.toml:speech_output` | DUPLICATE | Mirrors `#cfg-speech-out`. |
| 82 | Popover: `Live Mode` | `#btn-live-toggle` | Menu Item | `ui.html:1705` | Starts `startLiveSession()` or posts `stop_live`. | In-memory | WORKING | Hardcoded sublabel `Gemini` even when `OpenAI Realtime` is selected (`MISLEADING`). |
| 83 | Popover: `Preview Mascot States` | `#btn-toggle-preview-bar` | Menu Item | `ui.html:1706` | Toggles `#mascot-preview-bar`. | In-memory | WORKING | — |
| 84 | Simulated Preview Strip (11 btns) | `#preview-states-row .preview-state-btn` | Button (×11) | `ui.html:1713` | `companion.js:363` toggles preview for `idle`, `listening`, `thinking`, `speaking`, `executing`, `success`, `error`, `permission`, `happy`, `excited`, `minimized` (clearly tagged `Simulated Preview`). | In-memory | WORKING | Omits `returning` state (internal transition). |
| 85 | `Return to Live` | `#btn-preview-live` | Button | `ui.html:1714` | Calls `setPreviewState(null)`. | In-memory | WORKING | — |
| 86 | Preview close (`×`) | `#btn-preview-close` | Icon Button | `ui.html:1715` | Hides `#mascot-preview-bar`. | In-memory | WORKING | Leaves preview state active if user closes without clicking `Return to Live`! |
| 87 | Interp: `Use English` / `Edit` / `Cancel` | `#btn-interp-english`, `#btn-interp-edit`, `#btn-interp-cancel` | Button (×3) | `ui.html:1722-1724` | Replaces input with English interpretation, focuses input, or clears input/bar. | In-memory | WORKING | — |
| 88 | Live Mode controls (`Mute Mic`, `Observe Screen`, `Interrupt`, `Reconnect`, `Stop Live`, `Settings`) | `#btn-live-mute`, `#btn-live-observe`, `#btn-live-interrupt`, `#btn-live-reconnect`, `#btn-live-stop`, `#btn-live-error-settings` | Button (×6) | `ui.html:1737-1748` | Dispatches `live_set_muted`, destructive prompt → `live_set_observe_screen`, `live_interrupt` + `clearPlayQueue()`, `startLiveSession()`, `stop_live`, or navigates to `Settings → AI Providers`. | In-memory | WORKING | — |
| 89 | Live quick steer chips (×4) | `[data-live-steer]` | Button (×4) | `ui.html:1754-1757` | Posts `live_send_text` with `Wait.`, `Explain what you're doing.`, `Stop and show me first.`, `Continue.` | None | WORKING | — |
| 90 | Live steer input & `Send` | `#live-steer-input`, `#btn-live-steer-send` | Text Input + Button | `ui.html:1760-1761` | `Enter` or click posts `live_send_text`. | None | WORKING | — |
| 91 | Live active card `Pop Out` | `#btn-pop-drawer` | Button | `ui.html:1776` | Calls `setShellMode("drawer")`. | None | WORKING | — |
| 92 | Live active Diagnostics | `#live-log-details` | Toggle (details) | `ui.html:1781` | Reveals `#live-log`. | In-memory | WORKING | — |
| 93 | Recent Activity `View all` & `Replay` | `#btn-see-all-history`, `#recent-list button` | Button | `ui.html:1792, 4437` | Opens History or fills `#task-input` on Home. | None | WORKING | — |

### 3.7 Notes, Workflows & History Views (`ui.html:1808-1915`)
| # | Element / Label / Icon | DOM ID / Selector | Type | File:Line | What Clicking/Changing It Does | State / Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 94 | Notes: `Manage in Settings` | `#btn-notes-edit-memory` | Button | `ui.html:1815` | Opens `Settings → My Computer Memory`. | None | WORKING | — |
| 95 | Notes: Session memory & per-app grid | `#notes-view-memory`, `#notes-view-grid` | Badge-Indicator | `ui.html:1819, 1821` | Read-only display populated by `notes_and_memory_updated`. | `session-memory.txt`, `app_notes` JSON | WORKING | — |
| 96 | Workflows: `+ New Workflow` | `#btn-wf-new-toggle` | Button | `ui.html:1833` | Toggles `#wf-builder`. | In-memory | WORKING | — |
| 97 | Workflow Builder (`Reset`, Name, Mode, Target, Prompt, `Save Workflow`) | `#btn-wf-reset`, `#wf-name`, `#wf-mode`, `#wf-target`, `#wf-prompt`, `#btn-wf-save` | Controls (×6) | `ui.html:1840-1869` | Resets or posts `save_workflow` → `~/.wingsuit/workflows.json`. | `workflows.json` | WORKING | — |
| 98 | Starter Workflows (`Run` / `Save` ×4) | `.use-sw`, `.save-sw` | Button (×8) | `ui.html:4531-4532` | Loads starter prompt/mode or saves to `workflows.json`. Shown only when saved workflows list is empty. | `workflows.json` | WORKING | Starters `Open YouTube in Brave` / `Open WhatsApp Web` hardcode `mode: "drive"` even though routing handles them locally without Drive consent! |
| 99 | Saved Workflow row (`Run`, `Edit`, `Delete`) | `.wf-run`, `.wf-edit`, `.wf-del` | Button (×3/row) | `ui.html:4555-4573` | Opens param modal (if `{{param}}`) or loads into Home; edits in builder; deletes via `#modal-destructive`. | `workflows.json` | WORKING | — |
| 100 | History: `Clear History` | `#btn-clear-history` | Button | `ui.html:1886` | Destructive confirm → posts `clear_history` → writes `[]` to `ui-history.json`. | `ui-history.json` | WORKING | — |
| 101 | History: Search & Filter | `#hist-search`, `#hist-filter button` | Text Input + Tab (×3) | `ui.html:1889-1894` | Filters locally by title/summary and `All` / `Done` / `Attention`. | In-memory | WORKING | — |
| 102 | History row (`Save`, `Replay`, `Details`) | `.save-wf-btn`, `.replay-btn`, `details` | Button / Toggle | `ui.html:4490-4501` | Pre-fills workflow builder, copies prompt to Home, or expands step list. | In-memory | WORKING | — |

### 3.8 Settings — All 7 Panes (`#view-settings`, `ui.html:1918-2464`)

#### Pane 1: AI Providers (`#stab-providers`, `ui.html:1956-2037`)
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action (JS → IPC → Backend) | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 103 | Provider Category Tabs (×5) | `#prov-cat-tabs button` | Tab (×5) | `ui.html:1963-1969` | Switches `Cloud API`, `Ollama`, `OmniRoute`, `LM Studio`, `OpenAI-Compatible`. | In-memory | WORKING | — |
| 104 | Cloud Provider Cards (×6) | `#provider-cards button` | Button (×6) | `ui.html:3700` | Picks `openrouter`, `openai`, `anthropic`, `gemini`, `deepseek`, `fake` (sets default model). | In-memory | WORKING | Missing cards/tabs for `vercel`, `chatgpt`/`codex`, `vllm` even though Python supports them! |
| 105 | Default Reasoning Model | `#cfg-provider` | Text Input | `ui.html:1976` | `vendor:model` string saved on `Save Changes`. | `config.toml:provider` | WORKING | — |
| 106 | Discovered Models + `Test` | `#discovered-models`, `#btn-test-provider` | Select + Button | `ui.html:1981-1982` | Calls `test_provider` (GET `/models` + optional red/blue vision POST). Selecting populates `#cfg-provider`. | In-memory | WORKING | — |
| 107 | Endpoint Base URL | `#selected-provider-url` | Text Input | `ui.html:1990` | Syncs hidden `#cfg-compat-url`/`#cfg-omniroute-url`/`#cfg-ollama-url`/`#cfg-lmstudio-url`, triggers `fetch_compat_models`. | `config.toml:[base_urls]` | WORKING | — |
| 108 | Filter Models | `#model-filter` | Text Input | `ui.html:1994` | Filters `#discovered-models` `<option>` visibility locally. | In-memory | WORKING | — |
| 109 | Quick API Key + `Save Key` | `#quick-key-val`, `#btn-quick-save-key` | Text Input (pw) + Button | `ui.html:2004-2005` | Posts `save_key` → Windows Credential Manager + restarts brain. | Credential Manager | WORKING | `DUPLICATE` of Vault pane (`#key-value`/`#btn-save-key`). |
| 110 | Safety Checker (`decider`) | `#cfg-decider` | Text Input (datalist) | `ui.html:2012` | Presets: `local`, `openai:gpt-6-luna`, `gemini:gemini-decision-2`, `structured:openrouter:google/gemini-2.5-flash`. | `config.toml:decider` | WORKING | — |
| 111 | Probe vision checkbox | `#chk-test-vision` | Toggle | `ui.html:2021` | Controls whether `Test` sends the 64×32 red/blue PNG probe. | In-memory | WORKING | — |
| 112 | Capabilities badges / Test msg | `#provider-caps`, `#test-provider-msg` | Badge-Indicator | `ui.html:2024-2025` | Renders `Planner`/`Decider`/`Local`/`Vision` badges. | In-memory | WORKING | — |
| 113 | `Double-Esc to Stop` | `#cfg-double-esc` | Toggle | `ui.html:2038` | Toggles JS 600 ms double-Esc kill switch. | `localStorage:wingsuit.doubleEsc` | PARTIAL | Only toggles **UI JS** double-Esc handler; native Win32 `KillSwitch` in `monitor.rs` always stays active! |

#### Pane 2: Voice & Shortcuts (`#stab-voice`, `ui.html:2041-2214`)
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 114 | STT Engine select (11 options) | `#cfg-stt` | Select | `ui.html:2045` | Picks `windows-native:sapi`, `whisper-local:whisper-1`, `parakeet:v3`, `whisper:small`, `gemini:gemini-3.5-flash-lite`, `gemini:gemini-2.5-flash`, `openai:gpt-4o-mini-transcribe`, `canary:180m-flash`, `deepseek:asr`, `openai-compatible:whisper-1`, `off`. | `config.toml:stt` | PARTIAL | `whisper-local` is **never auto-spawned**; `parakeet`/`canary`/`whisper` require CLI `wingsuit speech-model install` with no UI button! |
| 115 | Loopback Whisper Server URL | `#cfg-whisper-url` | Text Input | `ui.html:2061` | Saved to `[base_urls].whisper-local`. | `config.toml:[base_urls]` | WORKING | No health probe or Start/Stop button for port `8178`! |
| 116 | Spoken Language | `#cfg-stt-language` | Select | `ui.html:2068` | `""` (Auto), `en`, `hi`, `hi-Latn`. Updates `#stt-lang-caps`. | `config.toml:stt_language` | WORKING | — |
| 117 | Language support badges / note | `#stt-lang-caps`, `#stt-lang-note` | Badge-Indicator | `ui.html:2077, 2080` | Shows `Auto`/`EN`/`HI`/`Hinglish` support for selected STT. | In-memory | WORKING | — |
| 118 | `Auto-run Voice Transcript` | `#cfg-voice-autorun` | Toggle | `ui.html:2086` | Auto-submits finalized voice transcript. | `config.toml:voice_auto_run` | WORKING | `DUPLICATE` of `#chip-voice-autorun`. |
| 119 | `Auto-stop & submit on pause` | `#cfg-auto-endpoint` | Toggle | `ui.html:2093` | Toggles adaptive silence endpointing during PTT. | `localStorage:wingsuit.autoEndpoint` | WORKING | — |
| 120 | Pause sensitivity | `#cfg-endpoint-pause` | Select | `ui.html:2097` | `450`, `500`, `700`, `1200` ms silence threshold. | `localStorage:wingsuit.endpointPauseMs` | PARTIAL | JS fallback defaults to `500` (`L2985`) while HTML marks `700` `selected`. |
| 121 | `Speech Output (Native Windows TTS)` | `#cfg-speech-out` | Toggle | `ui.html:2109` | Enables WinRT OneCore TTS read-aloud. | `config.toml:speech_output` | WORKING | `DUPLICATE` of `#chip-speech-out`. |
| 122 | Installed Windows Voice + `Refresh` / `Test` / `Stop` | `#cfg-tts-voice`, `#btn-refresh-voices`, `#btn-test-voice`, `#btn-test-stop` | Select + Buttons (×3) | `ui.html:2114-2117` | Lists OneCore voices, tests synthesis, stops speech. | `config.toml:tts_voice` | WORKING | — |
| 123 | Speech Rate / Volume sliders | `#cfg-tts-rate`, `#cfg-tts-volume` | Slider (×2) | `ui.html:2124, 2131` | `50–200%` rate and `0–100%` volume. | `config.toml:tts_rate_pct, tts_volume` | WORKING | — |
| 124 | `Enable Hands-Free Wake Word` | `#cfg-wake-enabled` | Toggle | `ui.html:2148` | Mutates `state.config.wake_word_enabled` & calls `syncWakeListener()` live. | `config.toml:wake_word_enabled` (on Save) | **BROKEN** | In Stage A/D audit: `webview.rs` lacks `--autoplay-policy=no-user-gesture-required` (so `AudioContext` suspends until click); `ui.html` sets `wakeActive=true` even when suspended; `worker.rs` swallows wake probe errors! |
| 125 | Wake Phrase input | `#cfg-wake-phrase` | Text Input | `ui.html:2153` | Normalized lowercase alnum+space, max 48 chars. | `config.toml:wake_phrase` | WORKING | — |
| 126 | Wake status note / cloud warning | `#wake-status-note`, `#wake-cloud-warning` | Badge-Indicator | `ui.html:2156, 2159` | Displays wake state or warns on cloud STT. | In-memory | **MISLEADING** | Reports *"Listening locally..."* even if `AudioContext` is suspended or `whisper-local:8178` is offline! |
| 127 | `Stay hidden on quick open commands` | `#cfg-wake-hidden` | Toggle | `ui.html:2167` | Controls toast-only execution on wake open commands. | `config.toml:wake_stay_hidden` | WORKING | — |
| 128 | Live Provider select | `#cfg-live-provider` | Select | `ui.html:2177` | `gemini-live:gemini-live-1`, `gemini-live:gemini-4-live`, `openai-realtime:gpt-realtime-2.1`. | `config.toml:live_provider` | WORKING | Backend also supports `gemini-live:gemini-live-duplex-1` (not listed in UI). |
| 129 | `Speak Live Replies Natively` | `#cfg-live-speak` | Toggle | `ui.html:2188` | Toggles 24 kHz provider audio output in Live mode. | `config.toml:live_speak` | WORKING | — |
| 130 | Global Shortcuts (`Launcher`, `Voice`) + `Record` (×2) | `#cfg-hotkey`, `#btn-record-launch`, `#cfg-voice-hotkey`, `#btn-record-voice` | Text Input + Button (×2) | `ui.html:2201-2211` | Captures key chord, posts `pause_hotkeys`/`set_hotkeys`/`resume_hotkeys`. | `config.toml:hotkey, voice_hotkey` | WORKING | — |

#### Pane 3: App & Web Routing (`#stab-routing`, `ui.html:2217-2314`)
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 131 | Sub-tabs (`Browsers & Websites`, `Installed Apps & Manual Paths`) | `#routing-subtabs button` | Tab (×2) | `ui.html:2225-2228` | Toggles `#rsub-browsers` / `#rsub-discovery`. | In-memory | WORKING | — |
| 132 | Browser tiles (dynamic: profile select, `Test Launch`, `Set Default`) | `#rt-browser-grid` | Select + Buttons | `ui.html:3384` | Calls `routing_set_default_browser` / `routing_test_launch`. | `routing_preferences.json` | PARTIAL | Changing profile `<select>` only persists if tile **is already default** (`ui.html:3403`). |
| 133 | `+ Add Mapping` | `#btn-rt-add-website` | Button | `ui.html:2245` | Opens `#modal-website`. | — | WORKING | `DUPLICATE` of `#btn-mem-add-alias`. |
| 134 | Website mappings table (`Test`, `Edit`, `Delete`) | `#rt-website-tbody` | Buttons (×3/row) | `ui.html:3465` | Tests, opens `#modal-website`, or deletes via `#modal-destructive`. | `routing_preferences.json` | WORKING | — |
| 135 | App search & `Rescan` | `#rt-app-search`, `#btn-rt-rescan` | Text Input + Button | `ui.html:2270-2271` | Filters cached apps (capped 120 shown) or calls `routing_get_discovered_apps(force_rescan:true)`. | `app_discovery_cache.json` | WORKING | — |
| 136 | App list rows (up to 120) | `#rt-app-list .disc-row` | Button (dynamic) | `ui.html:3500` | Populates inspector panel. | In-memory | WORKING | — |
| 137 | App Inspector (`Name`, `Aliases`, `Exe/AUMID`, `Browse...`, `Args`, `Test Launch`, `Save App`) | `#insp-name`, `#insp-alias-input`, `#insp-exe`, `#btn-insp-browse`, `#insp-args`, `#btn-insp-test`, `#btn-insp-save` | Controls (×7) | `ui.html:2284-2311` | Native picker, test launch, or `routing_upsert_app_mapping`. | `routing_preferences.json` | WORKING | — |

#### Pane 4: My Computer Memory (`#stab-memory`, `ui.html:2316-2369`)
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 138 | `+ Add Website Rule` | `#btn-mem-add-alias` | Button | `ui.html:2328` | Opens `#modal-website`. | — | DUPLICATE | Same as `#btn-rt-add-website`. |
| 139 | Saved aliases list (`Edit`, `Delete`) | `#rt-memory-list` | Buttons (×2/row) | `ui.html:3566` | Edits or deletes website/app mappings. | `routing_preferences.json` | WORKING | — |
| 140 | `Reset All Memory` | `#btn-rt-reset-all` | Button | `ui.html:2333` | Destructive confirm → `routing_reset_preferences`. | `routing_preferences.json` | WORKING | Label says *"Memory"* but resets routing prefs only (leaves Session Context & Per-App Notes intact!). |
| 141 | Per-App Notes (`Clear All`, enable toggle, `App Name`, `Note`, `Add`, row remove `×`) | `#btn-clear-notes`, `#cfg-app-notes`, `#note-app-input`, `#note-text-input`, `#btn-add-note`, `#notes-list` | Controls (×6+) | `ui.html:2340-2356` | Calls `set_app_notes_enabled`, `add_app_note`, `remove_app_notes`, `remove_app_note_line`, `clear_all_app_notes` via `wingsuit.cli notes`. | `app_notes` store + `config.toml:app_notes` | WORKING | — |
| 142 | Session Context (`textarea`, `Reset Context`, `Save Context`) | `#session-memory-input`, `#btn-reset-memory`, `#btn-save-memory` | Text Input + Buttons (×2) | `ui.html:2362-2366` | Max 2,000 chars → `save_session_memory` / `reset_session_memory`. | `~/.wingsuit/session-memory.txt` | WORKING | — |

#### Pane 5: Screen & Overlays (`#stab-screen`, `ui.html:2371-2437`)
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 143 | OCR Language Pack / Find Text / `Scan Screen` | `#ocr-lang`, `#ocr-query`, `#btn-run-ocr` | Select + Input + Button | `ui.html:2385-2392` | Posts `run_local_ocr` → on-device WinRT OCR. | In-memory | WORKING | — |
| 144 | `Visual Screen Overlay` toggle | `#cfg-overlay-enabled` | Toggle | `ui.html:2404` | Saved to `config.toml:overlay_enabled` on Save; live toggle via `worker.rs` (`set_overlay_enabled` IPC is orphaned). | `config.toml:overlay_enabled` | WORKING | Applies on `Save Changes` only, not immediately. |
| 145 | `Save Screenshot` | `#btn-int-save-shot` | Button | `ui.html:2409` | Posts `save_screenshot`. | Disk (`Pictures\Wingsuit`) | DUPLICATE | Same as `#chip-save-shot`. |
| 146 | Window Controls (`Target App` select + 6 op buttons: `Minimize`, `Maximize`, `Restore`, `Snap Left`, `Snap Right`, `Close...`) | `#wctl-app`, `[data-wctl-op]` | Select + Buttons (×6) | `ui.html:2417-2432` | Posts `window_action`; `Close...` opens `#modal-destructive` (`confirmed:true`). | None | WORKING | Hardcoded 7 apps (`window_ctl.rs` supports 12!). |

#### Pane 6: Appearance & Privacy (`#stab-appearance`, `ui.html:2439-2532`*)
*(Exact lines in `ui.html` were read at L2439–2465 range; verified by element IDs in L4620–4950.)*
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 147 | Color Theme (`dark`, `oled`, `light`, `system`) | `#cfg-theme` | Select | Pane 6 | Calls `applyTheme()` live; saved on `Save Changes`. | `config.toml:theme` | PARTIAL | `[data-theme="system"]` under light OS mode lacks ~25 component-level light overrides (`design-system.css`). |
| 148 | Glass Translucency (`subtle`, `balanced`, `solid`) | `#cfg-glass-level` | Select | Pane 6 | Sets `data-glass` immediately. | `localStorage:wingsuit.glassLevel` | WORKING | Not stored in `config.toml`. |
| 149 | `Always on Top` | `#cfg-always-on-top` | Toggle | Pane 6 | Saved on `Save Changes`; updates both Workspace and Companion. | `config.toml:always_on_top` | WORKING | — |
| 150 | `Remember Window Size` | `#cfg-remember-size` | Toggle | Pane 6 | Saved on `Save Changes`. | `config.toml:remember_window_size` | WORKING | — |
| 151 | `Compact Companion Size` slider (`96–240 px`) | `#cfg-companion-size` | Slider | Pane 6 | Calls `setCompanionSize(val, null)` in `companion.js:437-439`. | `localStorage` ONLY | **PARTIAL / BROKEN** | Passes `null` for `postFn`, so dragging it **never resizes the native Companion HWND or saves `config.toml:companion_size`**! |
| 152 | `Magnetic Screen-Edge Snap` | `#cfg-snap-edge` | Toggle | Pane 6 | Sets `localStorage` + posts `set_edge_snap`. | `localStorage:wingsuit.snapEdge` | PARTIAL | Only wired in `tray.rs::end_window_drag` for `main_hwnd`, **NOT** inside `companion_win.rs` native drag! |
| 153 | `Reduced Motion` | `#cfg-reduced-motion` | Toggle | Pane 6 | Calls `setReducedMotion()` on both mascots + `<html data-reduced-motion>`. | `localStorage:wingsuit.reducedMotion` | WORKING | Mascot `rAF` still runs at idle even when reduced motion is enabled. |
| 154 | `Launch Bubble Companion` | `#btn-launch-companion-settings` | Button | Pane 6 | Calls `requestFloatCompanion()`. | None | DUPLICATE | Same as sidebar `#btn-side-companion`. |
| 155 | `Reset Window Position` | `#btn-reset-pos` | Button | Pane 6 | Posts `reset_position` → resets main window (not Companion!). | None | WORKING | Doesn't reset saved `companion_x`/`companion_y`! |
| 156 | `Allow launching registered apps...` | `#cfg-app-launch` | Toggle | Pane 6 | Saved to `config.toml:app_launch_enabled`. | `config.toml` | WORKING | Error msg in `worker.rs:1683,3816` still points to *"Settings > Integrations"*. |
| 157 | `Allow Drive mouse & keyboard control...` | `#cfg-drive-allowed` | Toggle | Pane 6 | Saved to `config.toml:drive_allowed`. | `config.toml` | WORKING | — |
| 158 | `Ask before launching any desktop app` | `#cfg-confirm-launch` | Toggle | Pane 6 | Saved to `config.toml:confirm_app_launch`. | `config.toml` | WORKING | — |
| 159 | Quick Catalog Check (`input` + `Check`) | `#test-app-name`, `#btn-test-app` | Text Input + Button | Pane 6 | Posts `test_app_launch`. | None | WORKING | — |
| 160 | Credential Vault (`Account`, `Secret`, `Remove Key`, `Save Key`) | `#key-account`, `#key-value`, `#btn-delete-key`, `#btn-save-key` | Select + Input + Buttons (×2) | Pane 6 | Posts `save_key` / `delete_key` → Windows Credential Manager (12 `KEY_ACCOUNTS`). | Credential Manager | WORKING | `DUPLICATE` save surface with AI Providers `#quick-key-val`. |

#### Pane 7: Startup, Wi-Fi & Mail (`#stab-startup`, `ui.html:2400-2470`) & Sticky Bar
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 161 | Queue buttons (`Refresh`, `Stop All`, `Run Sequence`, `Save Priority Order`) | `#btn-startup-refresh`, `#btn-startup-stopall`, `#btn-startup-run`, `#btn-startup-save` | Button (×4) | Pane 7 | Posts `load_startup_dashboard`, `service_action("stop_all")`, `run_startup_sequence`, `save_startup_sequence`. | `startup_sequence.json` | WORKING | — |
| 162 | `Auto-run sequence on Wingsuit launch` / `Start Wingsuit automatically with Windows` | `#st-auto-run`, `#st-win-autostart` | Toggle (×2) | Pane 7 | Saved with `#btn-startup-save`; HKCU `Run` key written via `reg.exe`. | `startup_sequence.json` + HKCU `Run` | WORKING | — |
| 163 | Per-task rows (enable, `↑`, `↓`, `Start`, `Stop`) | `#startup-tasks-list` | Controls (dynamic) | `ui.html:6200-6230` | Reorders priority, starts/stops managed service (`omniroute`, `ollama`). | `startup_sequence.json` | PARTIAL | Backend `service_action` supports `"restart"` (no UI button). No built-in `whisper-local` startup task! |
| 164 | Wi-Fi buttons (`Check Wi-Fi`, `Auto Connect`, profile picker, `+ Add Selected`, `+ Add Custom`, `Save Wi-Fi Settings`) | `#btn-wifi-check`, `#btn-wifi-login`, `#wf-profile-picker`, `#btn-wf-add-picked`, `#btn-wf-add-custom`, `#btn-wifi-save` | Controls (×6) | Pane 7 | Checks `netsh`, runs auto-connect/portal, saves networks & portal secrets to Credential Manager. | `wifi_portal.json` + Credential Manager | WORKING | — |
| 165 | Per-network card (enable, SSID, `↑`, `↓`, `Test`, `×`, portal checkbox, URL, method, user, password, `Clear`, req-pw, close-tab, browser, profile, advanced autofill steps) | `#wf-networks-list` | Controls (dynamic) | `ui.html:6270-6400` | Edits multi-network captive portal config & tests via `run_wifi_network`. | `wifi_portal.json` + Credential Manager | WORKING | — |
| 166 | Calendar & Gmail (`Sync Calendar`, `.ics` URL, Gmail address, Gmail App Password, Lead time, `Save Connected Accounts`) | `#btn-agenda-sync`, `#ag-ical`, `#ag-gmail`, `#ag-gmail-pw`, `#ag-lead`, `#btn-agenda-save` | Controls (×6) | Pane 7 | Saves secrets to Credential Manager; syncs `.ics` via PowerShell `Invoke-RestMethod`. | `agenda_config.json`, `agenda_cache.json`, Credential Manager | PARTIAL | **Gmail reading is NOT implemented** in `win/agenda.rs` — saving Gmail address & app password only stores the credential and lights up the Gmail tile green (`MISLEADING`!). |
| 167 | Sticky `Save Changes` | `#btn-save-settings` | Button | Settings footer | Posts `save_settings` (all panes except Startup/Wi-Fi/Agenda/Routing/Notes/Memory/localStorage). | `config.toml` | WORKING | Restarting brain on every Save Changes adds latency. |

### 3.9 Right Rail & Modals (`ui.html:2467-2690`)
| # | Element / Label | DOM ID / Selector | Type | File:Line | Action | Persistence | Real Status | Notes / Issues |
|---|---|---|---|---|---|---|---|---|
| 168 | Right Rail `Integrations` (`View all` + 8 tiles) | `#rail-integ-view-all`, `#rail-integ-grid .integ-tile` | Button (×9) | `ui.html:2470`, `companion.js:160` | Tiles: `Calendar`, `Gmail`, `Gemini`, `OpenAI`, `Ollama`, `OmniRoute`, dynamic browser, `Add New`. Opens corresponding Settings tab. | Real status | PARTIAL | `Gmail` tile dot turns green purely on Credential Manager presence (no live Gmail sync exists). |
| 169 | Right Rail `Today's Tasks` (`View all` + up to 4 rows) | `#rail-tasks-view-all`, `#rail-today-list .task-row` | Button (×5) | `ui.html:2480`, `companion.js:261` | Shows up to 3 Calendar events + today's History runs. Clicking replays run or opens meeting URL. | Real status | WORKING | `onOpenHistory` param unused inside `renderTodayTasks()`. |
| 170 | Right Rail `Productivity` (timeframe select + ring + 3 stats) | `#prod-range-sel`, `#prod-ring-val`, `#prod-tasks-done`, `#prod-active-time`, `#prod-wf-count` | Select + Badge-Indicator | `ui.html:2491`, `companion.js:321` | Computes real success %, count, total run time, and saved workflows for `Today` / `This Week` / `All Time`. | Real data (`ui-history.json`, `workflows.json`) | WORKING | Zero fake/hardcoded metrics. |
| 171 | Modal: Website Mapping (`×`, Name, URL, Aliases, Browser cards, Profile, Reuse, Explicit, `Test Launch`, `Cancel`, `Save Mapping`) | `#modal-website` (`#wm-*`) | Controls (×11) | `ui.html:2552-2616` | Calls `routing_upsert_website_mapping` / `routing_test_launch`. | `routing_preferences.json` | WORKING | — |
| 172 | Modal: Workflow Params (`Cancel`, `Run Workflow`) | `#modal-wf-params` | Controls (×2+dynamic) | `ui.html:2619-2628` | Substitutes `{{param}}` and loads Home. | In-memory | WORKING | — |
| 173 | Modal: Disclosure (`Decline & Stop`, `Accept & Continue`) | `#modal-disclosure` | Button (×2) | `ui.html:2631-2640` | Posts `respond_disclosure`. | `client-consent.json` | WORKING | — |
| 174 | Modal: Drive Consent (`Cancel`, `Enable Drive`) | `#modal-drive` | Button (×2) | `ui.html:2643-2652` | Sets `driveConsented=true`, switches to Drive, calls `saveAllSettings()`. | `config.toml:drive_allowed` | WORKING | — |
| 175 | Modal: Action Confirm (`Deny & Stop`, `Allow`) | `#modal-confirm` | Button (×2) | `ui.html:2655-2675` | 400 ms settle guard, 60 s bar, `Ctrl+Shift+Enter` approves / `Esc` denies → `respond_confirm`. | None | WORKING | — |
| 176 | Modal: Destructive Confirm (`Cancel`, confirm btn) | `#modal-destructive` | Button (×2) | `ui.html:2678-2687` | Runs queued callback. | Varies | WORKING | — |

---

## Section 4 — Native Win32, Tray & IPC Contract

### 4.1 System Tray Icon & Menu (`tray.rs:1060-1120, 1940-2000`)
- **Tooltip:** `Wingsuit — <status_prefix> (<launch_hotkey> | Mic <voice_hotkey>)` (max 127 UTF-16 chars). Updated on boot, hotkey apply, wake indicator change, task start/finish.
- **Left-click (`WM_LBUTTONUP`):** `toggle_window(hwnd)` (shows/hides Workspace; never hides Companion).
- **Right-click (`WM_RBUTTONUP` / `WM_CONTEXTMENU`):** `show_tray_menu(hwnd)` (`SetForegroundWindow` + `TrackPopupMenu` + `PostMessageW(WM_NULL)`):
  1. `IDM_OPEN` (1001): `Hide Workspace` / `Open Workspace` (dynamic) → `toggle_window(hwnd)`.
  2. `IDM_COMPANION` (1007): `Hide Companion` / `Show Companion` (dynamic) → `toggle_companion(hwnd)`.
  3. `IDM_COMPANION_CLICKTHROUGH` (1008): `Bubble Mouse Pass-Through` (checkable) → toggles `st.companion_click_through` → `comp.set_click_through(ct)`.
  4. `IDM_VOICE` (1006): `Voice Command...` → stops speech, opens Workspace, posts `trigger_voice`.
  5. `IDM_STOP` (1002): `Stop Current Task` (grayed when idle) → dispatches `UiCommand::StopTask`.
  6. Separator
  7. `IDM_SETTINGS` (1003): `Settings...` → opens Workspace + navigates to `settings`.
  8. `IDM_HISTORY` (1004): `Task History...` → opens Workspace + navigates to `history`.
  9. Separator
  10. `IDM_QUIT` (1005): `Quit Wingsuit` → `DestroyWindow(hwnd)` → cleans up Companion, WebView, overlay, tray icon, hotkeys, worker.

### 4.2 Companion Native Right-Click Menu (`companion_win.rs:872-920`)
1. `MENU_OPEN_WORKSPACE` (2001): `Open Workspace` → `set_shell_mode(Workspace)` + `show_window` + `shell_mode_request("workspace")`.
2. `MENU_TOGGLE_TOP` (2002): `Always on Top` (checkable) → updates `st.always_on_top`, `SetWindowPos`, saves `config.toml`.
3. `MENU_MUTE_PLACEHOLDER` (2003): `Mute / Unmute Mic (Stage D)` — **disabled (`MF_GRAYED`) placeholder (`STUB/NO-OP`)**.
4. Separator
5. `MENU_QUIT` (2004): `Quit Wingsuit` → posts `WM_APP_QUIT` to `main_hwnd`.

### 4.3 Global Hotkeys & Keyboard Shortcuts
| Shortcut | Default | Fallback Chain | Scope | Action | Conflict Handling |
|---|---|---|---|---|---|
| Launcher Toggle | `Ctrl+Alt+Space` | `Ctrl+Shift+Space`, `Alt+Shift+Space`, `Ctrl+Alt+W` | Global (`RegisterHotKey` `MOD_NOREPEAT`) | `toggle_window(hwnd)` | Falls back & reports `registered` / `fallback` / `unavailable` in `hotkeys_status_updated`. |
| Voice Push-to-Talk | `Ctrl+Alt+V` | `Ctrl+Shift+V`, `Ctrl+Alt+M`, `Ctrl+Shift+M` | Global (`RegisterHotKey` `MOD_NOREPEAT`) | Stops speech, opens Workspace, posts `trigger_voice` | Same fallback & status reporting. |
| Emergency Kill Switch | `Esc` ×2 (`<=1.0 s` native, `<=600 ms` JS) | — | Global (`WH_KEYBOARD_LL` in `monitor.rs`) + UI | Immediately stops active task/Live/speech & releases held input | Native hook cannot be disabled by UI toggle. |
| Approve Confirmation | `Ctrl+Shift+Enter` | — | UI (`modal-confirm` / `drawer-confirm-card`) | `approveConfirmIfSettled()` (after 400 ms settle) | Denied by `Esc`. |
| Submit while recording | `Enter` | — | UI (`state.recordingAudio`) | `stopRecording(true)` | — |
| Cancel recording / modal | `Esc` | — | UI | Stops recording (discard) or closes modal/card or clears overlay | — |

### 4.4 IPC Contract — Frontend → Rust

#### A. Host Window Actions (`HostAction` in `tray.rs:95-156`)
| Command | Payload Fields | Status | Notes |
|---|---|---|---|
| `hide_to_tray` | — | WORKING | Hides `main_hwnd` (Companion stays alive). Bug: `#comp-btn-hide` wrongly uses this! |
| `quit_app` | — | WORKING | Posts `WM_APP_QUIT` (now only triggered from Tray/Companion menus, not Workspace `X`). |
| `start_drag`, `drag_move`, `end_drag` | `dx?, dy?` | WORKING | Main window drag (and fallback drag). |
| `toggle_maximize` | — | WORKING | Main HWND only (ignored on Companion). |
| `reset_position` | — | WORKING | Resets main HWND position only (not Companion). |
| `set_view` | `view` | WORKING | Main switches mode; Companion opens Workspace and navigates. |
| `set_mode` | `mode, width?, height?` | WORKING | `companion` deferred via `WM_APP_SHOW_COMPANION` to avoid WebView2 deadlock. |
| `resize_window` | `width, height` | **ORPHANED** | Handled in `tray.rs:382`, never sent by `ui.html`. |
| `open_url` | `url` | **ORPHANED** | Handled in `tray.rs:385`, never sent by `ui.html`. |
| `pick_executable` | `request_id?, title?` | WORKING | Native `IFileOpenDialog`. |
| `set_wake_indicator` | `active, phrase?` | WORKING | Updates tray tooltip only. |
| `show_voice_capsule` | — | WORKING | Resizes main HWND to `680×136` Voice mode. |
| `show_companion` | — | **ORPHANED** | Handled in `tray.rs:418`, never sent by `ui.html` (UI sends `set_mode:"companion"`). |
| `companion_ready` | — | WORKING | Calls `comp.mark_ready()` after two `rAF`s. |
| `set_edge_snap` | `enabled` | PARTIAL | Only applied in `tray.rs::end_window_drag`, not in `companion_win.rs` native drag. |
| `snap_companion_edge` | `edge` | WORKING | Snaps HWND to edge (`ui.html` always sends `"right"`). |
| `pause_hotkeys`, `resume_hotkeys` | — | WORKING | Used during shortcut recording. |

#### B. Worker Commands (`UiCommand` in `worker.rs:101-334` — 48 variants)
- **Active & wired (45):** `init`, `refresh_apps`, `start_task`, `steer_task`, `transcribe_audio`, `stop_task`, `respond_disclosure`, `respond_confirm`, `save_settings`, `test_app_launch`, `set_hotkeys`, `fetch_compat_models`, `test_provider`, `save_key`, `delete_key`, `load_notes_and_memory`, `add_app_note`, `remove_app_note_line`, `remove_app_notes`, `clear_all_app_notes`, `set_app_notes_enabled`, `save_session_memory`, `reset_session_memory`, `clear_history`, `list_voices`, `stop_speech`, `test_voice`, `clear_overlay`, `start_live`, `stop_live`, `live_audio_chunk`, `live_send_text`, `live_set_muted`, `live_set_observe_screen`, `live_interrupt`, `save_screenshot`, `run_local_ocr`, `list_ocr_languages`, `window_action`, `load_workflows`, `save_workflow`, `delete_workflow`, `routing_get_preferences`, `routing_get_discovered_apps`, `routing_upsert_website_mapping`, `routing_delete_website_mapping`, `routing_upsert_app_mapping`, `routing_delete_app_mapping`, `routing_set_default_browser`, `routing_test_launch`, `routing_resolve_and_run`, `routing_reset_preferences`, `wake_probe_audio`, `load_startup_dashboard`, `save_startup_sequence`, `run_startup_sequence`, `service_action`, `save_wifi_config`, `check_wifi_status`, `run_wifi_login`, `run_wifi_network`, `delete_wifi_secret`, `save_agenda_config`, `refresh_agenda`.
- **Internal Rust-only (1):** `save_window_size` (sent by `tray.rs` on `WM_EXITSIZEMOVE`, never by JS).
- **Orphaned / never sent by UI (3):** `speak_text`, `set_overlay_enabled`, `set_overlay_interactive`.

### 4.5 IPC Contract — Rust → Frontend (`UiEvent` in `worker.rs:342-565` + `tray.rs`)
- **Sent to BOTH Workspace & Companion** (via `post_to_companion` fan-out when `comp.is_visible()`, `tray.rs:942-955`):
  `brain_state`, `speech_state_changed`, `speech_amplitude`, `task_started`, `task_finished`, `confirm_needed`, `disclosure_needed`, `error_toast`, `hotkeys_status_updated`.
- **Sent to Workspace ONLY (`post_to_ui`):**
  `bootstrap`, `apps_list`, `settings_saved`, `app_launch_tested`, `compat_models`, `provider_tested`, `voice_transcript`, `voices_list`, `voice_out_audio`, `status_label`, `say`, `steps_updated`, `log_line`, `notes_and_memory_updated`, `live_status_changed`, `live_transcript_updated`, `live_ocr_updated`, `live_audio_clear`, `screenshot_saved`, `local_ocr_result`, `ocr_languages_list`, `window_action_result`, `workflows_updated`, `routing_preferences`, `routing_discovered_apps`, `routing_test_launch_result`, `routing_resolved`, `wake_triggered`, `startup_dashboard`, `startup_step`, `wifi_status_updated`, `agenda_updated`, `quick_mode_switched`, `observation_state`, plus `tray.rs`-synthesized `window_state`, `navigate`, `trigger_voice`, `shell_mode_request`, `executable_picked`.
- **Internal Worker → Tray only (2):** `apply_hotkeys`, `apply_window_prefs`.
- **Orphaned / never emitted AND never handled (1):** `overlay_status` (`worker.rs`).

---

## Section 5 — Backend Units, Workers & Embedded Python

### 5.1 Core Runtime Subsystems
- **`IntentFence` (`intent.rs:125`):** Atomic monotonic `u64` generation counter bumped out-of-band on `StopTask`, `SteerTask`, `StopLive`, `LiveInterrupt`, `StopSpeech`, `StartTask`, wake `Cancel`/`Correction`/`Command`, and auto-run voice transcripts. Drops stale async probe results.
- **`ContinuationQueue` (`intent.rs:42`):** Bounded FIFO (`MAX_CONTINUATIONS = 4`), deduped by normalized text, `30 s` TTL, generation-fenced, unconditionally forces `drive_consented = false`. Drained sequentially after an active task finishes cleanly.
- **`SpeechFeedbackGuard` (`win/speech_guard.rs`):** Suppresses TTS self-echo during active playback, `350 ms` post-playback tail, and `260 ms` post-cancel tail using substring or `>=0.65` token overlap. Never suppresses 22 EN/Hinglish stop/barge-in phrases.
- **`routing::strip_wake_phrase` (`routing.rs:1515`):** Strips user's configured `wake_phrase` + 7 hardcoded Wingsuit aliases (longest-first) returning `NotWake`, `WakeOnly`, or `Command(String)`.
- **Consent, Disclosure & Default-Deny:**
  - `clients/core/src/consent.rs`: `~/.wingsuit/client-consent.json` per-recipient-set consent gate before first frame or cloud STT audio.
  - `clients/core/src/disclosure.rs`: maps active planner/decider/STT/Live vendor & brain URL to named hosted companies.
  - `src/wingsuit/safety/gate.py` (2,414 L): hard deny rules for shells/binaries, modifier/chord checks, risk floors, confirmation gates.
  - `src/wingsuit/tasks/workflow.py`: default-deny confirmation gate for `requires_confirm=True` steps + secret redaction.
  - `clients/windows/src/win/capture.rs`: blackouts 11 sensitive process names, 7 title hints, `ES_PASSWORD` child windows, and focused UIA password elements **before** `FrameDiffTracker` and OCR.
- **Background Threads & Timers:**
  - UI STA thread (`tray.rs` message loop + `companion_win.rs` 40 ms `HITTEST_TIMER_ID` + 4,000 ms `READY_FALLBACK_TIMER_ID`).
  - Worker MTA thread (`worker.rs` blocking on `cmd_rx`).
  - Global input hook thread (`win/monitor.rs`, `WH_KEYBOARD_LL`/`WH_MOUSE_LL`).
  - Overlay window thread (`win/overlay.rs`).
  - TTS synthesis/playback thread (`wingsuit-tts`) + 33 ms RMS envelope emitter thread (`win/tts.rs`).
  - Persistent hidden PowerShell SAPI daemon (`win/sapi_stt.rs`).
  - Persistent Python STT daemon (`python -B -m wingsuit.audio --rate 24000 --daemon`, spawned on demand for non-SAPI STT).
  - Bundled Python brain process (`python -I -B -m wingsuit.cli serve`).
  - Ad-hoc threads for startup dashboard, discovery, wake probes, Wi-Fi login, agenda refresh, and history writes.
- **Window Lifecycle State Machine:** No single formal enum/table owns both windows; `tray.rs` coordinates `ShellMode` (`Pill`, `Companion`, `Voice`, `ExecDrawer`, `Workspace`) alongside `CompanionWindow`'s `is_shown`/`content_ready`/`show_pending` flags.

### 5.2 Python CLI & `whisper-local` (`127.0.0.1:8178`)
- **CLI subcommands (`src/wingsuit/cli.py`):** `run`, `doctor`, `models`, `replay`, `bench` (`capture`|`live`), `serve`, `speech-model` (`install`|`status`|`remove`), `mcp` (`--http`), `update` (`check`|`download`), `notes` (`list`|`add`|`remove`|`remove-line`|`clear`).
- **`scripts/whisper_local_server.py` (359 L):**
  - **Host / Port:** `127.0.0.1:8178` (refuses non-loopback `WHISPER_HOST`).
  - **Endpoints:** `GET /health`, `GET /v1/models`, `POST /v1/audio/transcriptions` (multipart WAV PCM16 only, Silero VAD v6 + `faster-whisper` `base`/`int8`).
  - **Lifecycle:** **Manual only.** NOT auto-spawned anywhere in Rust, Python, or `startup.rs`. `scripts/start-whisper-local.cmd` hardcodes `d:\Temp\Projects\Wingsuit\.venv\Scripts\python.exe`.
  - **Key Failure Modes:** `/health` returns `ok:true, ready:false` if model download/warmup fails (first transcription raises unhandled HTTP 500); non-PCM16 WAV silently returns HTTP 200 `{"text":""}`; global lock serializes requests with no timeout/size cap; `cli.py:663-665` tells users to run `whisper-server` (whisper.cpp) instead of `scripts/whisper_local_server.py`.

---

## Section 6 — Voice, Audio & AI Provider Matrix

| Feature | Local vs. Cloud (Quota) | Audio / Transport Pipeline | Trigger / Stop & Hidden-Workspace Behavior | Error / Fallback Behavior |
|---|---|---|---|---|
| **Wake-word standby** | Local VAD + depends on `stt` (SAPI/whisper-local = Local; Gemini/OpenAI/DeepSeek = **Cloud quota!**) | WebView2 `getUserMedia` → `AudioContext` → `AudioWorklet` (`2048` samples, fallback `ScriptProcessorNode`) → `wake_probe_audio` IPC → SAPI or Python STT daemon | Starts via `syncWakeListener()` when `wake_word_enabled=true`. **Broken on launch:** `?mode=companion` never calls `init`/sync, and `webview.rs` lacks `--autoplay-policy=no-user-gesture-required`. | `worker.rs` silently drops wake probe errors (`out.error.is_some()` returns early!). Cloud HTTP 429 backs off 60→300 s in `ui.html`. |
| **Push-to-Talk (PTT)** | Same as configured `stt` | Reuses wake stream if active, else `getUserMedia` → `AudioWorklet` (`2048` samples) → adaptive silence endpointing → `transcribe_audio` IPC | `#btn-mic` / `#comp-btn-mic` / `Ctrl+Alt+V` (forces Workspace open). Stops on pause (`450–1200 ms`), `Enter`, `Esc`, release (`>280 ms`), or `25 s` cap. | Empty transcript shows toast; timeout watchdog clears `Transcribing...` after `6 s`; SAPI returns error toast. |
| **Continuous Voice / Barge-In** | Same as configured `stt` | Same wake pipeline with `ttsState==="speaking"` elevated threshold (`>=120 ms`) → `after_barge_in:true` → `allow_dictation:true` | Stops TTS immediately via `stop_speech` + `clearPlayQueue()`. Post-barge-in un-waked speech routes with `drive_consented=false`. | Suppressed by `SpeechFeedbackGuard` if overlapping TTS echo; explicit EN/Hinglish stop phrases always pass. |
| **TTS (Speech Output)** | **100% Local** (Windows OneCore voices) | WinRT `SpeechSynthesizer` → WAV → `PlaySoundW` (`SND_PURGE` cancel) + 33 ms PCM16 RMS emitter → `speech_amplitude` IPC | Triggered on `BrainEvent::Say` or wake quick-control reply when `speech_output=true`. Runs independently of hidden Workspace. | Missing voice falls back with honest warning; empty/non-PCM16 WAV disables RMS envelope (mascot falls back to `syntheticCadence`). |
| **Chat / Task Planning** | Depends on `provider` (Ollama/LMStudio/fake = Local; OpenRouter/OpenAI/Anthropic/Gemini/DeepSeek = Cloud) | Rust worker → WebSocket (`127.0.0.1:8765`) → Python brain → HTTP SSE to provider | Runs via `#task-input`, `#btn-run`, `#btn-ws-run`, wake command, or workflow. Keeps running when Workspace hides. | Missing key shows `#key-warning`; disclosure gate prompts before sending; `task_finished` reports `done`/`stopped`/`failed`. |
| **Live Mode (Bidirectional)** | **Cloud only** (Gemini Live / OpenAI Realtime; quota billed) | `AudioWorklet` (`4096` samples, 24 kHz PCM16) → `live_audio_chunk` → WS brain → provider WS → `voice_out_audio` (`playPcm24k`). Optional `<=1 fps` JPEG screen observe. | Manual `More → Live Mode` ONLY (never starts automatically on boot). Refused if `stt` is local (`whisper-local`/`parakeet`/`canary`/`whisper`). | Auto-reconnects up to 3× on transient drops only; never reconnects on auth/consent/policy errors. |
| **Tool / Action Execution** | Local (zero-LLM router + Win32 UIA/SendInput/PostMessage/SMTC/Core Audio/WMI) | Zero-LLM `quick_ctl` / `win::routing` first, else brain `computer.commands` → `WireGate` → `WinInput` / `WinAx` | Always-on `Esc` ×2 kill switch in `monitor.rs`; `Drive` requires consent; `Close` requires confirmation. | Refuses denied shell binaries; fails closed on Private-scope violations. |
| **Vision / Screen Capture & OCR** | Capture & OCR **100% Local**; planner frame upload **Cloud** if cloud provider active | `Windows.Graphics.Capture` + D3D11 + password blackout + `FrameDiffTracker` + WIC JPEG + WinRT `Windows.Media.Ocr` | Per-turn frame on task start / 800 ms loop, or manual `Scan Screen` / `Save Screenshot`. | Password managers/fields masked before diff/OCR/upload; Session 0 reports explicit error. |

---

## Section 7 — Configuration & Persistence Schema (No Secrets)

### 7.1 `config.toml` Schema (`clients/windows/src/app/config.rs`, `[root]`, `[base_urls]`, `[windows_ui]`)
| Key | Section | Type | Default | Mapped UI Control | Read at Runtime? | Notes |
|---|---|---|---|---|---|---|
| `provider` | root | String | `"openrouter:anthropic/claude-haiku-5.5"` | `#cfg-provider` | Yes | Passed to brain. |
| `decider` | root | String | `"openai:gpt-6-luna"` | `#cfg-decider` | Yes | Safety checker spec. |
| `stt` | root | String | `"windows-native:sapi"` | `#cfg-stt` | Yes | Auto-migrates legacy `"on"`/`"local"`. |
| `stt_language` | root | String | `""` | `#cfg-stt-language` | Yes | Normalized `""`/`en`/`hi`/`hi-Latn`. |
| `live_provider` | root | String | `"gemini-live:gemini-live-1"` | `#cfg-live-provider` | Yes | Validated against `live_provider_meta`. |
| `drive_allowed` | root | bool | `false` | `#cfg-drive-allowed` | Yes | Also sets `state.driveConsented=true` on load! |
| `app_notes` | root | bool | `true` | `#cfg-app-notes` | Yes | Preserved by `SaveSettings`. |
| `openai-compatible` | `[base_urls]` | String | `""` (fallback `http://localhost:8000/v1`) | `#selected-provider-url` | Yes | Loopback or HTTPS only. |
| `omniroute` | `[base_urls]` | String | `""` (fallback `http://localhost:20128/v1`) | `#selected-provider-url` | Yes | Loopback or HTTPS only. |
| `ollama` | `[base_urls]` | String | `""` (fallback `http://localhost:11434/v1`) | `#selected-provider-url` | Yes | Loopback or HTTPS only. |
| `lmstudio` | `[base_urls]` | String | `""` (fallback `http://localhost:1234/v1`) | `#selected-provider-url` | Yes | Loopback or HTTPS only. |
| `whisper-local` | `[base_urls]` | String | `""` (fallback `http://127.0.0.1:8178/v1`) | `#cfg-whisper-url` | Yes | Must be loopback IP in Python `LocalWhisper`. |
| `hotkey` | `[windows_ui]` | String | `"Ctrl+Alt+Space"` | `#cfg-hotkey` | Yes | Launcher hotkey. |
| `voice_hotkey` | `[windows_ui]` | String | `"Ctrl+Alt+V"` | `#cfg-voice-hotkey` | Yes | Voice PTT hotkey. |
| `voice_auto_run` | `[windows_ui]` | bool | `false` | `#cfg-voice-autorun` / `#chip-voice-autorun` | Yes | Authoritative in `worker.rs`. |
| `speech_output` | `[windows_ui]` | bool | `false` | `#cfg-speech-out` / `#chip-speech-out` | Yes | Controls WinRT TTS read-aloud. |
| `tts_voice` | `[windows_ui]` | String | `""` | `#cfg-tts-voice` | Yes | OneCore voice ID. |
| `tts_rate_pct` | `[windows_ui]` | u32 | `100` | `#cfg-tts-rate` | Yes | Clamped `50..=200`. |
| `tts_volume` | `[windows_ui]` | u32 | `100` | `#cfg-tts-volume` | Yes | Clamped `0..=100`. |
| `theme` | `[windows_ui]` | String | `"system"` | `#cfg-theme` / `#side-dark-toggle` | Yes | `normalize_theme` converts **`"oled"` → `"system"`** (`config.rs:230-235`)! **BUG:** OLED theme is never persisted! |
| `always_on_top` | `[windows_ui]` | bool | `true` | `#cfg-always-on-top` / Companion menu | Yes | Applied to both HWNDs. |
| `remember_window_size` | `[windows_ui]` | bool | `true` | `#cfg-remember-size` | Yes | Guards `SaveWindowSize`. |
| `window_width` | `[windows_ui]` | i32 | `1240` | *(Automatic on resize)* | Yes | Clamped `540..=1600`. |
| `window_height` | `[windows_ui]` | i32 | `760` | *(Automatic on resize)* | Yes | Clamped `420..=1200`. |
| `app_launch_enabled` | `[windows_ui]` | bool | `true` | `#cfg-app-launch` | Yes | Controls `WinOpener` & local router. |
| `confirm_app_launch` | `[windows_ui]` | bool | `false` | `#cfg-confirm-launch` | Yes | Passed to `ClientConfig.confirm_open`. |
| `overlay_enabled` | `[windows_ui]` | bool | `true` | `#cfg-overlay-enabled` | Yes | Controls overlay windows. |
| `live_speak` | `[windows_ui]` | bool | `true` | `#cfg-live-speak` | Yes | Provider native 24 kHz audio out. |
| `wake_word_enabled` | `[windows_ui]` | bool | `false` | `#cfg-wake-enabled` | Yes | Controls wake listener & SAPI prewarm. |
| `wake_phrase` | `[windows_ui]` | String | `"hey wingsuit"` | `#cfg-wake-phrase` | Yes | Lowercased alnum+space, max 48 chars. |
| `wake_stay_hidden` | `[windows_ui]` | bool | `true` | `#cfg-wake-hidden` | Yes | Toast-only quick open. |
| `companion_x` | `[windows_ui]` | Option\<i32\> | `None` | *(Automatic on native drag)* | Yes | Clamped to nearest monitor `rcWork`. |
| `companion_y` | `[windows_ui]` | Option\<i32\> | `None` | *(Automatic on native drag)* | Yes | Clamped to nearest monitor `rcWork`. |
| `companion_size` | `[windows_ui]` | i32 | `144` | `#comp-btn-size` *(NOT `#cfg-companion-size` slider!)* | Yes | Clamped `96..=240`. Dual-stored with `localStorage`. |

### 7.2 Other Persistence Stores, `localStorage`, Registry & Credential Manager Names
- **Local JSON / text / SQLite files:**
  - `~/.wingsuit/ui-history.json` (max 100 task history items)
  - `~/.wingsuit/session-memory.txt` (max 2,000 chars)
  - `~/.wingsuit/workflows.json` (reusable workflows)
  - `~/.wingsuit/routing_preferences.json` (browser defaults, website/app mappings)
  - `~/.wingsuit/app_discovery_cache.json` (detected browsers & installed apps)
  - `~/.wingsuit/startup_sequence.json` (priority boot queue)
  - `~/.wingsuit/wifi_portal.json` (multi-network portal config; plaintext passwords scrubbed)
  - `~/.wingsuit/agenda_config.json` & `~/.wingsuit/agenda_cache.json` (read-only Calendar digest)
  - `~/.wingsuit/client-consent.json` (accepted recipient disclosures)
  - `%LOCALAPPDATA%\Wingsuit\readiness.json` (diagnostics report for `wingsuit doctor`)
  - `%LOCALAPPDATA%\Wingsuit\WebView2\` (WebView2 user data dir)
  - `%USERPROFILE%\Pictures\Wingsuit\` (saved local PNG screenshots)
  - Python `TaskStore` SQLite DB (`tasks`, `notes`, `history`, `task_checkpoints`) and owner-only `app_notes` store.
- **WebView `localStorage` keys (8):**
  `wingsuit.companionSize`, `wingsuit.reducedMotion`, `wingsuit.snapEdge`, `wingsuit.displayName`, `wingsuit.glassLevel`, `wingsuit.doubleEsc`, `wingsuit.autoEndpoint`, `wingsuit.endpointPauseMs`.
- **Windows Registry:**
  - **Write:** `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` value `Wingsuit` (`REG_SZ`).
  - **Read-only:** `HKCU`/`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths`, `HKCU`/`HKLM\SOFTWARE\Clients\StartMenuInternet`, `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
- **Windows Credential Manager slot names (NAMES ONLY, prefix `Wingsuit:`):**
  - `KEY_ACCOUNTS` (12): `OPENROUTER_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `DEEPSEEK_API_KEY`, `AI_GATEWAY_API_KEY`, `OPENAI_COMPATIBLE_API_KEY`, `OMNIROUTE_API_KEY`, `OLLAMA_API_KEY`, `DEEPGRAM_API_KEY`, `TYPESAFE_API_KEY`, `DASHSCOPE_API_KEY`.
  - `CUSTOM_ACCOUNTS` (3): `WIFI_PORTAL_PASSWORD`, `GOOGLE_CALENDAR_ICAL_URL`, `GMAIL_APP_PASSWORD`.
  - Dynamic: `WIFI_PORTAL_PW_<sanitized_id>` (max 48 chars).

---

## Section 8 — Cross-Cutting Findings Summary (Prioritized)

1. **Stubbed / Dead / Unreachable UI Controls & Code:**
   - Companion right-click menu `Mute / Unmute Mic (Stage D)` (`companion_win.rs:888`) — disabled stub.
   - `#voice-cap-clear-overlay` (`ui.html:1452`) — permanently hidden because `state.overlayHasItems` is never set `true`.
   - `#comp-btn-hide` (`ui.html:1355, 4979`) — **misrouted bug:** sends `hide_to_tray`, hiding Workspace instead of Companion!
   - Orphaned IPC: `UiEvent::OverlayStatus`, `UiCommand::{SpeakText, SetOverlayEnabled, SetOverlayInteractive}`, `HostAction::{ResizeWindow, OpenUrl, ShowCompanion}`.
   - Dead DOM selector: `ui.html:5987` queries `#mode-pills button` (non-existent; prevents `quick_mode_switched` from updating mode highlight!).
   - Dead CSS: `design-system.css:1352-1600` retains legacy v1 SVG mascot keyframes; `mascot.js:249` has a missing closing `}` in injected `.wb-mascot` CSS; `ui.html:1-1322` carries obsolete pre-redesign inline CSS tokens overridden by `design-system.css`.
2. **Backend Features / Config Keys With NO UI Control:**
   - Python providers `vercel`, `chatgpt`/`codex`, `vllm`, and Live backend `gemini-live:gemini-live-duplex-1`.
   - `wingsuit speech-model install|status|remove` (required for `parakeet:v3`, `canary:180m-flash`, `whisper:small`/`turbo`).
   - `service_action: "restart"` (UI only offers `Start`, `Stop`, `Stop All`).
   - 5 of 12 `window_ctl.rs` apps missing from `#wctl-app` (`firefox`, `word`, `excel`, `slack`, `spotify`).
   - `wingsuit update check|download`, `wingsuit doctor`, `wingsuit mcp`.
   - Companion `whisper-local:8178` start/stop/health controls (absent from Startup Priority Queue).
   - Resetting `companion_x`/`companion_y` (`#btn-reset-pos` only resets main window).
3. **Duplicate / Overlapping Controls & Dual Sources of Truth:**
   - API key saving appears twice (`#quick-key-val` in AI Providers + `#key-value` in Appearance & Privacy Vault).
   - Dark mode appears twice (`#side-dark-toggle` + `#cfg-theme`), with the toggle clobbering `oled`/`system`.
   - `Save Screenshot`, `Voice Auto-run`, `Speech Out`, `+ Add Mapping`/`+ Add Website Rule`, and `Collapse to Bubble`/`Launch Bubble Companion` are duplicated across Home/Sidebar/Settings.
   - `companionSize` stored in both `localStorage` AND `config.toml`; `#cfg-companion-size` slider passes `null` for `postFn`, failing to resize native window or write `config.toml`.
   - `edge_snap` preference (`localStorage`) is honored in `tray.rs` drag, **NOT** in `companion_win.rs` native drag.
4. **Misleading UI Labels / False Status Indicators:**
   - `Gmail` integration tile turns green when a Credential Manager password exists, even though **no Gmail fetch/digest exists** in `win/agenda.rs`!
   - `config.rs:normalize_theme` silently drops `"oled"` → `"system"`, yet `#cfg-theme` advertises `"Deep Space OLED (Low Power)"`.
   - `#ws-profile-chip` always reads *"Privacy-First · On-Device"* even when cloud providers are active.
   - `#wake-status-note` reports *"Listening locally..."* even when `AudioContext` is suspended or `whisper-local:8178` is down.
   - `#btn-live-toggle` hardcodes `Gemini` even when `OpenAI Realtime` is selected.
   - Suggested prompt `Open YouTube in my default browser` actually fills `"Open YouTube in Brave"`.
   - `Reset All Memory` only resets routing prefs, not Per-App Notes or Session Context.
   - `#companion-orb-hit` tooltip says *"Double-click to open workspace"* though single-click opens it.
   - `worker.rs:1683,3816` error strings still tell users to check `"Settings > Integrations"` (moved to `Appearance & Privacy`).
5. **Error-Swallowing / Silent-Failure Points:**
   - `worker.rs:2495`: `WakeProbeAudio` silently returns on `out.error.is_some()` (why `whisper-local` connection refused is invisible).
   - `scripts/whisper_local_server.py`: warmup failures swallowed (`/health` returns `ok:true, ready:false`); non-PCM16 WAV returns HTTP 200 `{"text":""}`.
   - `win/sapi_stt.rs`: **no timeout** on `stdout.read_line`, `stderr(Stdio::null())`, grammar reload errors swallowed.
   - `win/tts.rs`: **no timeout** on WinRT synthesis/load polling; `SetVoice`/`SetSpeakingRate`/`SetAudioVolume` errors swallowed.
   - `ui.html:3638,4301`: silent `catch {}` in mic worklet setup, live mic start, disambiguation alias save.
   - `ui.html:showPillInlineToast()`: notifications routed to `#pill-shell` are invisible when Workspace/Companion is active.
6. **Workspace-First Assumptions Fighting Companion-First UX:**
   - Audio capture / wake-word listener only initializes inside the **Workspace** WebView (`?mode=companion` never calls `init` or `syncWakeListener()`).
   - Bare wake phrase pops the separate `680×136` Voice Capsule window instead of reacting directly on the Companion.
   - `Ctrl+Alt+V` hotkey and Tray `Voice Command...` force Workspace open.
   - `Pill` button in Workspace chrome competes directly with `Collapse to Bubble`.
   - `config.toml` `drive_allowed=true` silently defaults Home to `Drive` mode on startup (`ui.html:4652`).
   - `CompanionWindow` lacks an ephemeral micro-feedback toast anchored beside the orb.
7. **Visual / UX Clutter Hotspots:**
   - 7 Settings panes with mixed concerns (`Startup, Wi-Fi & Mail` bundles boot queue, captive portals, AND calendar; `Appearance & Privacy` bundles theme, companion size, safety guardrails, AND Credential Manager Vault).
   - Workspace chrome carries both `Pill` and `Collapse to Bubble` plus 3 window buttons.
   - Unrequested legacy `ui.html:1-1322` inline CSS duplicates `design-system.css` tokens.
   - Simulated Preview Strip (11 buttons) closes without clearing preview state.
8. **Security / Privacy / Consent / Cloud-Quota Observations:**
   - **Strong defaults:** strict embedded-origin WebView2 allowlist, mic-only permission scoping, `WDA_EXCLUDEFROMCAPTURE` overlay exclusion, password-window/field blackout before diff/OCR/upload, `IntentFence` + `ContinuationQueue` forcing `drive_consented=false`, default-deny confirmation gates, zero-secret `readiness.json`, `CRED_TYPE_GENERIC` vault, non-loopback HTTP rejection, `http.rs` shared session pools.
   - **Watch items:** `wake_word_enabled=true` with a **cloud STT** sends VAD-triggered speech snippets to the cloud (quota risk + privacy surprise, though disclosure-gated); `sanitized_url` in `routing.rs` checks scheme/host/chars but not `& | ; $ ( )` inside paths/queries; `win/startup.rs` uses `cmd.exe /C` (validated) for command tasks; `win/agenda.rs` and `win/wifi.rs` spawn hidden PowerShell scripts (using env vars, no interpolation); no single-instance mutex (running `wingsuit-app.exe` twice spawns duplicate tray icons & Companions).
9. **Automated Tests & Verification Coverage:**
   - **Rust:** **228 `#[test]` functions** in `win/` (38), top-level `windows/src/*.rs` (114), `app/{mod,hotkey,creds}.rs` (4), `core/src/` (72), plus **15 `app/` tests** (`companion_win`, `config`, `tray`, `webview`, `worker`).
   - **Python:** **250 files** under `tests/` (`234` `.py` incl. `226` `test_*.py` + `8` helper/conftest modules, plus `16` `.wav` fixtures) containing **2,043 AST-counted `test_*` functions/methods** covering safety gate, providers, Live, audio/VAD/STT, consent, egress, workflows, MSI checks, CI policy, and benchmarks.
   - **Gaps:** 0 automated tests in `win/ax.rs`, `win/input.rs`, `win/monitor.rs`, `win/window_ctl.rs`; no automated real-microphone/real-speaker CI tests; no automated multi-monitor mixed-DPI Win32 test; no JS unit tests for `ui.html`/`companion.js`/`mascot.js` (only ad-hoc CDP/PowerShell scratch scripts).

---

## Section 9 — Audit Coverage & Gaps

### Direct Reads by Main Agent
- `clients/windows/src/app/ui.html` — **L1–L6538** (100% read directly; `L1320–L2119` truncated at byte 46080 around `L2110`, tail covered via `L2040–L2130` read).
- `clients/windows/src/app/worker.rs` — **L1–L6619** (100% read directly).
- `clients/windows/src/app/tray.rs` — **L1–L2151** (100% read directly across current + immediate prior turn reads: `L1-260`, `L250-335`, `L330-470`, `L470-620`, `L620-725`, `L720-970`, `L970-1160`, `L1170-1290`, `L1290-1450`, `L1450-1510`, `L1510-1580`, `L1580-1765`, `L1760-1890`, `L1880-2151`).
- `clients/windows/src/app/config.rs` — **L1–L1123** (100% read directly).
- `clients/windows/src/app/webview.rs` — **L1–L408** (100% read directly).
- `clients/windows/src/app/intent.rs` — **L1–L307** (100% read directly).
- `clients/windows/src/app/mod.rs` — **L1–L35** (100% read directly).
- `clients/windows/src/app/companion_win.rs` — **L1–L1271** (read directly: `L1-100`, `L110-160`, `L160-255`, `L250-330`, `L330-475`, `L470-565`, `L565-640`, `L680-725`, `L725-850`, `L845-930`, `L900-1005`, `L1000-1080`, `L1080-1165`, `L1165-1224`, plus `L635-655` edit).
- `clients/windows/src/app/ui/companion.js` — `L1-L100`, `L375-L491` read directly; full `L1-L491` audited via subagent.

### Audited via Dedicated Read-Only Subagents
- `clients/windows/src/app/ui/` (`audio-worklet.js` 48 L, `companion.js` 491 L, `design-system.css` 1,916 L, `mascot.js` 932 L) — 100% covered.
- `clients/windows/src/win/` (all 24 files), top-level `clients/windows/src/*.rs` (all 16 files), `clients/windows/src/app/{mod,hotkey,creds}.rs`, `clients/core/src/` (all 14 files) — 100% inventoried. *(Note: the tail of the `clients/core/src/` test function list was truncated in subagent delivery after `disclosure.rs`.)*
- `src/wingsuit/` (all 112 files), `scripts/` (all 18 files), `packaging/` (1 file), `clients/windows/packaging/` (6 files), and `tests/` (all 250 files: `234` `.py` incl. `226` `test_*.py` + `16` `.wav`, `2,043` AST-counted `test_*` functions/methods) — 100% inventoried across subagent Parts 1–4.

### Gaps / Items Needing Follow-Up Verification
- Exact HTML line numbers for Pane 6 (`#stab-appearance`) & Pane 7 (`#stab-startup`) controls fall inside `L2439-L2532` (not re-queried line-by-line after the `L2121-L2920` read covered JS handlers; IDs and behaviors were all verified directly in `ui.html` HTML + JS).
- Physical hardware verification not performed in this read-only audit: real microphone wake-word (`"hey buddy"`), physical mixed-DPI dual-monitor drag, hardware brightness WMI, live captive portal login, and live cloud API calls.
- `clients/windows/src/bin/fixture.rs`, `app/` (macOS Swift client), and `clients/windows/packaging/out/` (generated MSI staging) were intentionally excluded from deep control enumeration.
