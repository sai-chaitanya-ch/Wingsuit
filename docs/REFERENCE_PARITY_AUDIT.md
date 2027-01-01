# Wingsuit — Reference Parity Audit (Phase 1)

**Audit date:** 2026-12-24  
**Project:** `D:\Temp\Projects\Wingsuit`  
**Branch / Commit audited:** `feat/gui-redesign` @ `745542f6607da654d220e39e7be15c57c665df9d`  
**Baseline Reference (Mandatory):** [Syam916/syam_skydive](https://github.com/Syam916/syam_skydive) — `Syam v0.6.2` (HEAD `4ab6c84`, cloned read-only and inspected in full)  
**Aspirational Reference:** OpenAI Skydive — [Introducing Skydive](https://openai.com/index/meet-skydive/) and [Using Skydive on Mac and Windows](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows)  
**Scope rule:** Read-only code & documentation audit. No source files modified, no dependencies added, no safety/consent controls weakened, Windows Credential Manager and provider independence preserved, Pillow `13.0.0` `pip-audit` gate preserved.

> **Important status note:** Throughout this document, **`Implemented and verified`** is used only where actual code *and* unit/e2e/build evidence or direct inspection confirm the feature exists and works as scoped. Features present in source without live runtime verification against real services/desktops are labeled **`Partially implemented`** or **`Unknown / needs testing`** where appropriate.

---

## Executive Summary & Honest Assessment

### Has Wingsuit achieved Syam Skydive parity? **No — not yet on Windows desktop UX, voice, and screen-overlay parity (though Wingsuit already surpasses Syam Skydive in safety, architecture, credential security, MCP, protocol discipline, and persistent history).**

On `feat/gui-redesign` (`745542f`), Wingsuit's **core engine, safety gate, Windows Credential Manager vault, task history, and native Win32/WebView2 workspace** are significantly cleaner, safer, and better engineered than Syam Skydive (an Electron fork of Opensky). In fact, Wingsuit already **beats** Syam Skydive on:
- **Consent-first safety & fail-closed design** (Syam defaults to `reviewMode: "never"` hands-free with prompts telling the model never to ask).
- **Persistent searchable task history & step replay** (Syam's Activity tab is an ephemeral 60-item in-memory DOM list cleared on quit).
- **Native Rust/Win32 + WebView2 architecture** (no bundled Chromium/Node runtime; static-CRT binaries; PSF-Authenticode-verified embedded Python `3.13.17`).
- **Windows Credential Manager (`CredWriteW`)** vs Electron `safeStorage` in JSON prefs.
- **MCP server** (9 tools over stdio + Bearer-authenticated HTTP; Syam has zero MCP).
- **Formal wire protocol & Rust/Python safety-gate parity crates** (`clients/brain/gate`, `clients/brain/lines`).
- **Multi-theme support** (System/Dark/Light with Kinetic Canopy; Syam removed its Light/Dark switcher and locked to Doomsday dark green).
- **Model/provider independence including benchmark-informed auto-selection and OmniRoute loopback discovery**.

However, **Wingsuit has NOT reached Syam Skydive parity** for everyday Windows desktop users because of concrete, user-visible capability gaps—primarily:
1. **No Windows transparent click-through screen overlay** (no floating cursor companion, no `circle`/`arrow`/`highlight`/`label` Guide ink, no numbered UI badges, no click ripple).
2. **No Windows Live bidirectional voice mode wired in the GUI** (Python `src/wingsuit/live/` has Gemini Live & OpenAI Realtime backends, but `wingsuit-app.exe` does not start or manage Live sessions—no continuous mic+screen streaming, no live barge-in).
3. **No hands-free wake word** (`"Hey Wingsuit"` / customizable assistant name).
4. **No planner TTS for typed/non-Live replies** (`say` only triggers WebView `window.speechSynthesis` fallback when `Speech Out` is toggled; Python brain has no TTS synthesizer).
5. **No on-device STT bundled on Windows** (`local-stt` extra / ONNX models are excluded from `scripts/brain-lock-windows.txt` and the MSI).
6. **No window-management commands** (snap left/right, minimize, maximize, restore, close named window).
7. **No screenshot-saving / file-attachment / browser file-picker commands** (`save_screenshot`, `select_file`, Windows `#32770` `attach_file`, Gmail compose helper).
8. **No multilingual / Hindi / Hinglish UX & romanization** (Syam has `hinglish.js`, `phrases.json` across 66 locales, and `hi-Latn` response mode; Wingsuit lacks Hindi/Hinglish instant commands and transliteration).
9. **No reusable parameterized workflows UI/persistence** (Wingsuit's `server/routines.py` is session-only in memory with no Windows GUI).
10. **No in-app update checker/UI wired for Windows** (`update.py` exists, but `update_keys.json` has `"keys": []`, and `wingsuit-app.exe` has no update button/progress card).

*(Additional notable gaps: no local OCR fallback pointing for apps with poor UIA trees, no non-modal floating approval pill with target crop preview near the click, no first-run interactive onboarding wizard, no humanized pointer motion option, and no Windows `doctor` readiness file.)*

---

## Phase 1 — Reference Research Findings

### 1.1 Reference 1: Syam Skydive (`Syam916/syam_skydive`, v0.6.2, HEAD `4ab6c84`)

**Lineage & Stack:** Electron `^45.7.0` + Node `>=22.13.0` fork/rebrand of upstream **Opensky** (`422` occurrences of `Opensky` remain in `app/*.js` and `app/*.html`, rewritten at runtime via `tr()` in `app/main.js:119-120`). Uses `koffi@^3.5.0` FFI, `ws@^8.23.2`, `tesseract-wasm@0.11.0`, `@tesseract.js-data/eng@1.0.0`, `electron-updater@6.8.11`.

**Actual Implemented Architecture & Capabilities (code-verified):**
- **Windows GUI (7+ distinct windows/overlays):**
  - **Main Dashboard** (`app/syam.js`, `app/syam.html`, `app/syam-view.js`): `1060×738` (min `920×600`), 216px sidebar (`Home`, `Voice`, `Connections`, `Activity`, `Floating bar`, `Settings`), Doomsday dark-green/brass theme over `doom-bg.jpg`, prompt box (`maxlength=1500`), mic button, 3 starter chips, `Enable "Hey Syam"`, yellow update icon.
  - **Floating Bar** (`app/bar.js`, `app/bar.html`, `app/bar-bounds.js`): frameless transparent top-center bar, rest `240×42`, hover/typing `320px`, listening `190px`, sheets `352px` wide. Hosts live `Wave` canvas, states (`idle`, `listening`, `working`, `done`, `paused`, `recording`, `waiting`), and built-in settings drawer (`app/settings.js`, 775 lines).
  - **Full-screen Click-through Overlay** (`app/overlay.html`, `app/overlay.js`, `app/label.js`): `label` pointer bubble, `box`, `line`, `numbers` (`27×27` element badges), `pulse` click ripple (`44×44`, still hardcoded blue `#1962c6`).
  - **Pulse Status Card** (`app/pulse.html`, `app/pulse.js`): `340×84` bottom-right click-through card (`contentProtection: true`) + Web Audio two-note bell chimes (`on`, `off`, `complete`).
  - **Review/Approval Sheet** (`app/controls/review.html`, `app/controls/review.js`): `352px` wide, `240×108` cropped screenshot target preview, scroll-to-enable `Allow`, `400ms` settle guard, `24s` auto-cancel, global `Ctrl+Shift+Enter` approve hotkey, `contentProtection: true`.
  - **Custom Tray Menu** (`app/menu.html`, `app/menu.js`): `250px` popup (`Opensky` string still hardcoded in `menu.js:12`).
  - **Setup Wizard** (`app/setup-window.js`, `720×596`, 12 steps — bypassed on first launch by `app/main.js:2718` setting `onboarded: true`), **Helper** (`500×112` macOS TCC drag tile), **Coach** (`660×158` practice card).
- **Voice & Speech:**
  - `AudioWorklet` 20ms PCM16 capture (`app/audio.js`); VAD + early speculative transcription (`app/speech.js`).
  - Local `whisper-server` wrapper (`app/whisper.js`, `app/local-services.js`).
  - **Windows-only** wake word (`app/wake.js`, `app/wake.ps1`, `app/wake.json`) via `.NET System.Speech` fixed to `en-US` with customizable name (`app/name.js`), fuzzy aliases, 11 local phrases incl. Hinglish variants, one-shot wake commands (`"Hey Syam, open Chrome"`), 30s follow-up awake window, and auto-rearm after Live sessions.
  - **Windows-only** one-shot dictation (`app/dictate.ps1`) and typed-reply TTS (`app/speak.ps1`, max 450 chars).
  - **OpenAI Realtime** (`app/realtime.js`): `output_modalities: ["text"]` (**no spoken AI audio**).
  - **Gemini Live** (`app/gemini.js`, `app/gemini-wire.js`) & **OpenRouter alpha realtime**: bidirectional 16kHz/24kHz audio with barge-in, transcription, session resumption, and `NON_BLOCKING` tool calls.
  - **MiniCPM** (`app/minicpm.js`): captions only (`use_tts: false`, no desktop actions).
  - **Hindi/Hinglish:** `app/hinglish.js` (304-line Devanagari→Latin transliterator + override dict), `app/languages.js` (`hi-Latn` prompt mode), `app/phrases.json` (66 locales), `app/syam-commands.js`.
- **Providers & Auth:** 15 routes (`chatgpt`/Codex CLI, `openai`, `api`, `google`, `gemini`, `openrouter`, `routerlive`, `vercel`, `deepseek`, `trustedrouter`, `custom`, `ollama`, `studio`, `here`/Qwen3-VL-2B, `minicpm`). Keys encrypted via Electron `safeStorage` in `preferences.json` (`0o600`), with URL-binding for `custom` keys and env scrubbing.
- **Screen Understanding & Automation:**
  - Local OCR (`tesseract-wasm` + `@tesseract.js-data/eng` in `app/pointing.js`, `app/label-worker.js`) — white-text-on-dark/colored-surface bias only, ASCII-only.
  - UIA/AX/AT-SPI control maps (`app/controls/windows.js` via persistent PowerShell C# script, `mac.js` via `koffi`, `linux.js` via Python D-Bus).
  - Window management (`app/window-control.js`): close/min/max/restore/snap-left/snap-right with 240ms eased animation (Win/Mac only).
  - Task files (`app/task-files.js`): `save_screenshot` (`Pictures/Syam`), `select_file`, Windows-only `attach_file` (`#32770` native Open dialog automation for 6 browsers), `gmail_compose` URL launcher.
  - Humanized pointer paths & overshoot (`app/motion.js`), idle stale-key filtering (`app/input-guard.js`).
  - Parameterized workflows (`app/workflows.js`, `{{param}}`, atomic `0o600` save, `wait for`/`expect`/`click`).
  - Headless CLI (`app/headless/cli.js`, unregistered in `package.json` `bin`).
- **Auto-updates:** `app/updates.js` via GitHub Releases API + `electron-updater` with SHA-512 manifest checks and busy-waiting.
- **Release notes reviewed:** `v0.6.0` (update icon, Gemini Live audio/chimes, single-phrase wake, Hinglish, window control, task files, opt-in GA4), `v0.6.1` (Doomsday theme, removed theme switcher), `v0.6.2` (assistant answers with custom saved name).

**Syam Skydive Limitations & Unfinished Items (verified in source):**
- **Unsafe default:** `reviewMode: "never"` (hands-free) executes clicks, typing, sends, uploads, and window closes *without asking*.
- **No persistent history:** Activity tab is a 60-item in-memory DOM log cleared on quit.
- **No MCP server or browser extension/CDP.**
- **Unsigned Windows/ad-hoc Mac builds** (blocked by Windows 11 Smart App Control).
- **Broken/stale packaging:** Linux CI job absent; `package.json` still references nonexistent `packaging/omarchy/opensky.lua` and `Opensky` names.
- **Unbundled local engines in CI:** `vendor/whisper` and `vendor/llama` are not in repo and `release.yml` does not run `scripts/whisper.js` / `scripts/llama.js`.
- **OCR limitation:** `label-worker.js` mask targets white text on dark/colored surfaces only; misses dark text on light UIs.
- **Wake word / Dictation / TTS:** Windows-only and hardcoded `en-US` (`System.Speech`).
- **No Hindi UI translation** in `app/i18n.js` (only `en`, `ko`, `zh-Hans`, `zh-Hant`).
- **Broken offline lab** (`app/lab.py` points to paths outside repo); dead theme-switcher IPC handlers; leftover `Opensky` branding (`menu.js:12`, blue `#1962c6` click pulse in `overlay.html`).
- **Setup wizard bypassed** on first run (`main.js:2718`).

---

### 1.2 Reference 2: OpenAI Skydive (Publicly Documented Capabilities)

**Confirmed Publicly Documented Capabilities** (sources: `openai.com/index/meet-skydive/` and Help Center `20001745-using-skydive-on-mac-and-windows`, as publicly indexed as of Dec 2026):

| Area | Confirmed Capability | Source |
|---|---|---|
| Platforms | Built into ChatGPT desktop app for **macOS** (macOS 26+) and **Windows** (Windows 10 build 19041+ / Windows 11). *(Note: Wingsuit's `README.md` comparison table still lists OpenAI Skydive as "macOS" only — outdated.)* | Help Center `20001745`, OpenAI ChatGPT docs |
| Live video + audio streaming | Streams continuous live video of desktop and live audio tokens from mic directly to model rather than slow screenshot-by-screenshot loops; can begin acting *while the user is still speaking*. | `meet-skydive`, Help Center `20001745` |
| Hybrid voice & text steering | Seamless switch/mix between voice and typed commands inside the Skydive panel; live mid-task interruption and course correction by talking or typing. | Help Center `20001745` |
| Dedicated cursor & speed | Uses a distinct Skydive cursor to click, type, select, scroll, and navigate across native apps much faster than earlier screenshot-loop agents; configurable execution pace (e.g., Deliberate/slow to Fast/Fastest reported in docs/reviews). | `meet-skydive`, Zapier/ChatGPT docs |
| On-screen guidance & annotations | Can teach/assist instead of clicking: overlays graphics, simple visuals, pointers, and annotations directly on screen (e.g. pointing to where dark mode is). | `meet-skydive`, Help Center `20001745` |
| Global shortcut & waveform control | Opens via global shortcut (`Ctrl+Shift+Space` default on Windows); clicking the waveform stops active voice listening (listening counts toward usage limits even during silence). | Help Center `20001745`, desktop docs |
| Interruption & kill switch | Moving mouse/typing yields/pauses agent (user input has priority); Stop button cancels active task; **Esc twice within 1 second** stops on Mac (warned not to use inside text drafts); Quit from dock/taskbar ends background usage. | Help Center `20001745` |
| Permissions | Explicit OS permissions: Mac (Screen Recording, Accessibility, optional Microphone); Windows (desktop display/interaction authorizations during setup). | Help Center `20001745` |
| Privacy & retention | States raw screen images, video recordings, and mic audio are *not* retained after session ends; safety-monitor flags may retain text transcripts, screen summaries, and action logs; includes a *"Reset Skydive's memory"* setting. | Help Center `20001745`, OpenAI privacy summaries |
| Confirmations / safety monitor | Built-in confirmations before high-stakes actions + real-time safety monitor. | `meet-skydive`, Help Center / security reviews |
| Commercial & model gating | Proprietary, OpenAI models only, tied to higher tiers (Pro 100/200/500, Business Premium; limited Plus/Business Standard trial through Jan 2, 2027; regional exclusions for certain plans). | Help Center `20001745` |

**Unconfirmed / Assumptions (NOT claimed as confirmed facts):**
- Exact internal frame rate, codec, bitrate, or quantization of Skydive's video stream.
- Whether Skydive exposes third-party provider switching, local/offline inference, or an MCP server (no public docs indicate it does).
- Exact list of actions that trigger mandatory confirmation prompts on Windows vs macOS.
- Whether Skydive supports isolated per-app "Private mode" capture (public docs describe whole-desktop streaming).
- Exact internal architecture of *"Skydive's memory"* beyond the existence of a reset control in Settings.
- Whether Skydive runs unattended background tasks (distinct from ChatGPT's cloud agents; Skydive itself is documented as live local-machine collaboration while the user is present).

**Realistically Feasible Aspirations for Wingsuit (Model-Agnostic):**
- Live continuous multimodal session (already prototyped in `src/wingsuit/live/` with Gemini Live & OpenAI Realtime — needs Windows GUI wiring!).
- On-screen transparent companion cursor + live annotations/pointers/highlights (already implemented on macOS — needs Windows overlay!).
- Instant voice barge-in & mid-sentence steering while acting.
- Configurable execution speed/pacing slider (Careful / Normal / Fast, bounded by safety checks and target-window verification).
- Seamless hybrid voice+text mid-task steering inside an active session.
- Floating non-modal confirmation pill anchored near the target element (like Wingsuit's own macOS `confirm-light.png`!).
- Explicit session-memory inspector & "Reset memory" control.
- Strong, honest privacy advantage: **Private App mode** + **local/offline models** + **zero vendor lock-in** (things OpenAI Skydive does *not* offer).

---

## Phase 2 — Wingsuit Codebase Audit Summary (`745542f`)

| Subsystem | Source Files Audited | Real Implementation Status |
|---|---|---|
| **Compact & Main GUI (Windows)** | `clients/windows/src/app/tray.rs`, `webview.rs`, `ui.html` | **Strong & polished.** Native frameless resizable/draggable Win32 host (`WS_POPUP \| WS_THICKFRAME`), Kinetic Canopy dark/light/system theme, compact floating pill (`640×64`, resizable `460..960 × 56..112`), expanded workspace (`820×620` default, remembered), maximize/restore, minimize-to-tray persistence, locked HTTPS virtual origin `https://wingsuit.local/` (external nav/popups blocked, mic permission scoped strictly to embedded origin). |
| **Settings & Providers** | `clients/windows/src/app/config.rs`, `creds.rs`, `worker.rs`, `src/wingsuit/providers/`, `first_model.py`, `catalog.py` | **Strong.** 5-tab Settings rail (AI Providers, Voice & Shortcuts, Appearance & Window, Integrations, Privacy & Safety), sticky Save bar, 9 provider cards, loopback OmniRoute/Ollama/LM Studio auto-discovery (`/v1/models`), 2-color PNG vision probe, Windows Credential Manager (`Wingsuit:<ENV_VAR>`), cleartext HTTP blocked outside loopback. *Note:* `tested_models.json` is empty; `model_picks.json` is partial (3 models); README stale in places. |
| **Voice & Speech** | `clients/windows/src/app/ui.html`, `worker.rs`, `src/wingsuit/audio/*` | **Partial.** WebView2 mic capture (24kHz PCM16, live waveform, PTT >280ms or click toggle, `Ctrl+Alt+V`, partial local transcripts, `auto_run` vs edit-first, stop-word abort, consent gate before cloud STT). **Gaps:** no Live mode wired in Windows GUI, no wake word, no bundled `local-stt` ONNX models on Windows MSI, no brain-side TTS for planner `say` (uses browser `speechSynthesis` fallback or Live `voice_out` only). *Note:* `README.md` falsely states Windows GUI has no voice UI! |
| **Screen Understanding** | `clients/windows/src/win/capture.rs`, `uia.rs`, `win/ax.rs`, `src/wingsuit/capture/` | **Strong core, missing visual fallback.** `Windows.Graphics.Capture` + D3D11 + WIC JPEG (full-screen or fail-closed Private mode with yellow OS border), UIA cached tree (`MAX_NODES=3000`, `MAX_DEPTH=40`, dialog detection, password subtrees excluded, `ES_PASSWORD` + focused UIA `IsPassword` blackout). **Gaps:** no local OCR fallback for canvas/custom UIs; no Windows overlay showing numbered badges. |
| **Agent Planning & Streaming** | `src/wingsuit/brain/loop.py`, `prompt.py`, `stream_guard.py`, `instant.py`, `commands.py` | **Strong.** Streaming line-by-line execution, offset/prefix `StreamGuard`, repeat/stuck guards, mid-stream stale-plan watch, `early_done` overlap, instant local regex grammar (EN+ES), platform-specific shortcut prompts, optional Dexter pointer lane. |
| **Tool Execution & Safety Gate** | `src/wingsuit/safety/*`, `clients/brain/gate/`, `clients/brain/lines/`, `clients/core/src/safety.rs` | **Best-in-class.** Cross-platform deny regexes (ReDoS-hardened via `fancy-regex` backtrack limit), always-confirm rules for destructive/close/credential actions, decider risk scoring with timeout + local fallback, `acting.lock`, `redact.py` secret scrubbing, owner-token HMAC proof. |
| **App Launching** | `clients/windows/src/launcher.rs`, `win/launch.rs` | **Strong & safe.** Curated System32 allowlist, Start Menu `.lnk` parser (checks target + args for shells!), App Paths registry, MSIX alias remapping, known user folders, validated `http`/`https`/`mailto` URLs, denied LOLBin/script list, dry-run catalog test in Settings, optional `confirm_app_launch`. |
| **Browser Interaction** | `src/wingsuit/open_links.py`, `instant.py`, `clients/windows/src/win/launch.rs` | **Basic/heuristic only.** Opens URLs via `ShellExecuteExW`, app-name heuristic browser chords (`next tab`, `find`, `reload`, etc.). No browser extension, no CDP/DOM automation, no browser file-picker `attach_file`. |
| **Keyboard & Mouse Automation** | `clients/windows/src/background.rs`, `keys.rs`, `win/input.rs`, `src/wingsuit/act/windows.py` | **Strong.** Background mode uses UIA patterns + scoped `PostMessageW` (10ms gap, `WM_NULL` responsiveness flush, `WM_GETTEXTLENGTH` drop detection, refuses unfocused outer frame, refuses modifier combos in background). Drive mode uses tagged `SendInput` (`EVENT_TAG`), 15ms per-char pacing, `TypingWatch` mid-line abort, modifier guard, held-key release. **Gap:** no humanized curved cursor option, no window-management commands (snap/min/max/close). |
| **Background & Drive Modes** | `clients/windows/src/app/worker.rs`, `clients/core/src/session.rs` | **Implemented.** Four modes selectable (`dry-run`, `guide`, `background`, `drive`), explicit Drive consent modal, Private app selector (`WindowsTerminal` & `ApplicationFrameHost` refused safely). **Gap:** `guide` mode has no Windows overlay to actually draw `point`/`circle`/`arrow`/`highlight`/`clear`! |
| **Confirmations & Interruption** | `clients/windows/src/app/ui.html`, `worker.rs`, `win/monitor.rs` | **Strong.** Out-of-band `StopTask` & prompt resolution, `WH_KEYBOARD_LL`/`WH_MOUSE_LL` monitor, Esc×2 within 1s kill switch, user takeover pauses Drive, countdown Allow/Deny modal (60s), `DisclosureNeeded` before first frame or cloud STT. **Gap:** modal covers center of app window rather than floating near target click with cropped preview; UIPI elevated-window limitation documented. |
| **History & Logs** | `clients/windows/src/app/config.rs`, `ui.html`, `src/wingsuit/server/session.py`, `telemetry.py` | **Strong on Windows GUI, weak on brain.** Windows GUI persists last 100 tasks (`~/.wingsuit/ui-history.json`) with search, filter (`All`/`Done`/`Attention`), expandable step traces, and `Replay` into composer. Brain `server/session.py:271` still uses SQLite `:memory:` (not persisted across restarts). Local-only JSONL telemetry (`0600`). |
| **Error Recovery** | `clients/windows/src/app/worker.rs`, `ui.html`, `src/wingsuit/brain/loop.py` | **Good.** `friendlyError()` translates 9 error classes into clear titles/explanations + raw trace; single retry on model blip/unreadable reply; honest outcome classification (`done` vs `stopped` vs `failed`). **Gap:** no one-click contextual recovery buttons (e.g. "Switch to Whole screen", "Open Settings", "Retry in Drive") inside the error bubble yet. |
| **Permissions & Privacy** | `clients/windows/src/win/capture.rs`, `clients/core/src/consent.rs`, `src/wingsuit/datadir.py` | **Strong.** Persistent recipient disclosure (`~/.wingsuit/client-consent.json`), Private app fail-closed compositing, password masking, Windows DACL hardening (`icacls` SID-only), zero phone-home telemetry, `egress.py` `--only-named-hosted`. **Gap:** `app_status.py` (`readiness.json` for `wingsuit doctor`) is macOS-only. |
| **Integrations** | `src/wingsuit/mcp/__init__.py`, `clients/windows/src/app/ui.html` | **Strong MCP (unused by GUI).** FastMCP server with 9 tools (stdio & Bearer HTTP). **Gaps:** no MCP management UI on Windows, no per-app notes UI on Windows (CLI/macOS only), no external file/clipboard attachment helpers. |
| **Packaging & Installation** | `clients/windows/packaging/*`, `scripts/ci/check_msi.py`, `scripts/brain-lock-windows.txt`, `.github/workflows/ci.yml` | **Strong supply chain; signing & updater pending.** WiX 5 MSI, static CRT (`check_msi.py imports`), PSF/Microsoft Authenticode check on embedded Python `3.13.17`, hash-locked `36` wheels incl. `pillow==13.0.0` audited via `pip-audit` in CI (`ci.yml:224-235`, `gate.py`). **Gaps:** MSI/Rust binaries unsigned; `local-stt` excluded from Windows lock; `update_keys.json` empty (`"keys": []`); stale comments in `check_msi.py`/`Wingsuit.wxs`/`check-msi.ps1` naming `wingsuit.cmd`. |

**Minor Cross-Cutting Bugs / Drift Discovered:**
1. **Protocol schema drift:** `src/wingsuit/server/session.py:786,806` reads `pointer` on `input.audio.end` and `input.text.append`, but `protocol/wingsuit-protocol.v1.json` forbids unknown fields (`additionalProperties: false`) and omits `pointer`.
2. **Stale documentation:** `README.md` says Windows GUI has no voice UI (false as of `745542f`) and lists OpenAI Skydive as macOS-only (outdated). `assets/wingsuit-app-*.png` still show the legacy `"Freefall"` name.
3. **Leftover macOS strings in Python:** `server/session.py:77` (`"user's Mac"`), `audio/local_speech.py` (`make app`), `app_status.py` (macOS paths only).
4. **Update config mismatch:** `src/wingsuit/update.py:45` still sets `FEED_REPO = "wingsuit-app/wingsuit"` while `update_keys.json` has `"keys": []` (spec F-03 asked for empty `FEED_REPO`).
5. **`window.rs`/UI polish:** Windows `wingsuit-app` sets `mode = "guide"` cleanly, yet `clients/core/src/lines.rs` has `TODO(draw)` so `ink.draw` is never advertised or rendered on Windows.

---

## Phase 3 — Feature Parity Matrix

Status legend:
- **Implemented and verified** — present in source code and confirmed by tests/build/direct inspection.
- **Partially implemented** — exists in part (e.g., backend-only, platform-limited, or missing core UX).
- **Not implemented** — absent from codebase / not supported.
- **Unknown / needs testing** — unconfirmed publicly (for OpenAI Skydive) or not runtime-tested against real desktop/APIs.
- **Not applicable** — intentionally out of scope for that project.

### Master Parity Table

| Capability | Syam Skydive | OpenAI Skydive | Wingsuit (Windows `745542f`) | Gap |
|---|---|---|---|---|
| **1. Architecture & Runtime** | Implemented and verified (Electron 45 + Node + `koffi`) | Implemented and verified (ChatGPT desktop app, Mac/Win) | Implemented and verified (Rust + Win32 + WebView2 + Python 3.13) | Wingsuit ahead on footprint & native safety |
| **2. Compact Floating Bar** | Implemented and verified (`240×42`–`352px`, top-center, click-through overlay) | Implemented and verified (ChatGPT panel / overlay shortcut) | Implemented and verified (`640×64`, resizable, draggable, bottom-center) | Small UX gap: no auto-park during clicks |
| **3. Main Workspace / Dashboard** | Implemented and verified (1060×738, 4 tabs + Doomsday) | Implemented and verified (ChatGPT sidebar + panel) | Implemented and verified (820×620+, 3 tabs, Kinetic Canopy) | Minor: no update icon, no first-run onboarding |
| **4. Settings & Theme System** | Partially implemented (Doomsday locked; Light/Dark removed) | Implemented and verified (Settings, speed, memory reset) | Implemented and verified (5-tab rail, System/Dark/Light, window prefs) | Wingsuit ahead on theme & organization |
| **5. Multi-Provider Independence** | Implemented and verified (15 routes + custom gateway) | Not applicable (OpenAI only) | Implemented and verified (9 GUI cards + 12+ Python adapters + Codex) | Minor: GUI lacks Qwen/Vercel/ChatGPT OAuth card |
| **6. Secure Credential Storage** | Implemented and verified (Electron `safeStorage`, URL-bound) | Not applicable (ChatGPT login) | Implemented and verified (Windows Credential Manager) | Wingsuit ahead on OS-native vault |
| **7. Provider Discovery & Vision Probe** | Implemented and verified (`/models` + red/blue PNG probe) | Not applicable | Implemented and verified (auto loopback discovery + 2-color PNG probe) | Parity achieved |
| **8. Push-to-Talk & Mic Capture** | Implemented and verified (`AudioWorklet`, 20ms PCM16) | Implemented and verified (mic + waveform) | Implemented and verified (WebView2 24kHz PCM16, PTT/toggle, `Ctrl+Alt+V`) | Minor: stale README; verify real mic end-to-end |
| **9. Continuous Live Voice (Bidir Audio + Barge-in)** | Implemented and verified (Gemini Live & OpenRouter alpha; OpenAI text-only) | Implemented and verified (native streaming audio+video) | Partially implemented (Python `live/` complete; **not wired in Windows GUI**) | **High gap** — core UX & Level C gap |
| **10. Wake Word (`Hey <Name>`)** | Implemented and verified (Win-only `en-US` `System.Speech`, custom name) | Not implemented / Unknown | Not implemented | **High baseline gap** (Syam core feature) |
| **11. On-Device / Offline STT** | Partially implemented (code complete; CI omits `vendor/whisper`) | Not implemented / Unknown | Partially implemented (Python ONNX + `whisper-local`; MSI omits `local-stt`) | **High gap** on Windows out-of-box offline voice |
| **12. Spoken Replies (TTS)** | Partially implemented (Win-only `speak.ps1` + Gemini Live audio) | Implemented and verified (native voice) | Partially implemented (Live `voice_out` + WebView `speechSynthesis`; no brain TTS) | **Medium baseline gap** |
| **13. Multilingual / Hindi / Hinglish** | Implemented and verified (`hinglish.js`, `hi-Latn`, 66 locales; no Hindi UI) | Unknown / needs testing | Partially implemented (`stt_language`, EN/ES instant, 11-lang stop words; no Hinglish) | **Medium baseline gap** |
| **14. On-Screen Overlay / Annotations / Cursor** | Implemented and verified (`label`, `box`, `line`, `numbers`, blue click ripple) | Implemented and verified (dedicated cursor + annotations + pointers) | Not implemented on Windows (`TODO(draw)`; macOS has companion + ink) | **Critical baseline & aspiration gap** |
| **15. Screen Capture & Private App Isolation** | Partially implemented (desktop capture, no Private app mode) | Unknown / needs testing (docs describe whole desktop) | Implemented and verified (WGC full-screen + fail-closed Private app + password mask) | Wingsuit ahead on privacy |
| **16. Accessibility Tree & Element Targeting** | Implemented and verified (PS C# UIA, Mac AX, Linux AT-SPI) | Unknown / needs testing | Implemented and verified (native Rust `IUIAutomation` cached + patterns) | Wingsuit ahead on speed & security |
| **17. Local OCR Visual Pointing Fallback** | Partially implemented (`tesseract-wasm`, white-on-dark ASCII only) | Not applicable (native vision grounding) | Not implemented (optional Dexter pointer lane only) | **Medium gap** for non-UIA apps |
| **18. Streaming Agent Planning & Instant Commands** | Implemented and verified (local regex + Hinglish + streaming) | Implemented and verified (real-time streaming video→actions) | Implemented and verified (`StreamGuard`, line dispatch, EN+ES instant) | Parity on architecture; add Hinglish/win cmds |
| **19. Application Launching (`open`)** | Implemented and verified (fixed paths + MSIX `shell:AppsFolder`) | Implemented and verified | Implemented and verified (`launcher.rs`, Start Menu, App Paths, LOLBin deny) | Wingsuit ahead on safety & coverage |
| **20. Window Management (Snap/Min/Max/Close)** | Implemented and verified (Win `SetWindowPos` animated, Mac AppleScript) | Unknown / needs testing | Not implemented | **High baseline gap** |
| **21. Browser Interaction & File Upload** | Partially implemented (Chrome `--new-tab`, Gmail URL, Win `#32770` attach) | Implemented and verified (via desktop vision/cursor) | Partially implemented (URL open, heuristic chords; no file-picker attach/CDP) | **Medium baseline gap** |
| **22. Keyboard & Mouse Automation** | Implemented and verified (`koffi` SendInput, humanized curves, idle filter) | Implemented and verified (fast cursor + pace setting) | Implemented and verified (`PostMessageW` bg + tagged `SendInput` 15ms drive) | Minor: no humanized curve / pace slider |
| **23. Background Mode (Non-focus-stealing)** | Not implemented (moves real pointer) | Unknown / needs testing | Implemented and verified (UIA patterns + `PostMessageW` scoped to target) | Wingsuit ahead |
| **24. Drive Mode & Execution Speed Control** | Partially implemented (default hands-free; `slow: true` toggle) | Implemented and verified (fast default; Deliberate↔Fastest) | Implemented and verified (consent-gated Drive, fixed 15ms type pacing) | Minor: no speed/pace selector UI |
| **25. Safety Gate, Consent & Confirmations** | Partially implemented (defaults to `reviewMode: "never"`; optional scroll-to-allow sheet) | Implemented and verified (high-stakes confirms + safety monitor) | Implemented and verified (fail-closed gate, Drive/disclosure/confirm modals) | Wingsuit ahead on default safety; UX can improve |
| **26. Interruption & Kill Switch** | Implemented and verified (Esc, mouse move, Stop) | Implemented and verified (Esc×2 Mac, mouse/type yield, Stop) | Implemented and verified (Esc×2 `WH_*_LL` hook, takeover, out-of-band Stop) | Parity achieved (UIPI caveat documented) |
| **27. Task History & Execution Logs** | Not implemented (ephemeral 60-item DOM list only) | Unknown / needs testing (safety logs + memory reset) | Partially implemented (Windows JSON 100-item history; brain SQLite in-memory) | Wingsuit ahead on GUI; persist brain DB |
| **28. Reusable Workflows / Routines** | Implemented and verified (`workflows.js`, `{{param}}`, `0o600` file) | Unknown / needs testing | Partially implemented (`server/routines.py` in-memory; no Windows GUI) | **Medium baseline gap** |
| **29. Error Recovery & Actionable Notices** | Implemented and verified (`trouble.js` mapped buttons) | Unknown / needs testing | Partially implemented (`friendlyError()` text; no one-click recovery buttons) | **Low-medium UX gap** |
| **30. Task Files (`save_screenshot`, `select_file`)** | Implemented and verified (in-memory file ref + PNG save) | Unknown / needs testing | Not implemented | **Medium baseline gap** |
| **31. Permissions, Privacy & Telemetry** | Implemented and verified (opt-in GA4 isolated session) | Implemented and verified (no raw retention claimed; reset memory) | Implemented and verified (zero phone-home, DACL hardening, disclosure gate) | Wingsuit ahead on local privacy |
| **32. Per-App Notes & Session Memory** | Not implemented (no per-app notes UI) | Partially implemented ("Reset Skydive's memory" in Settings) | Partially implemented (CLI/macOS `app-notes.json`; no Windows GUI/memory reset) | **Low-medium gap** |
| **33. MCP Integration & Headless CLI** | Partially implemented (unregistered headless CLI; **no MCP**) | Not implemented | Implemented and verified (9 MCP tools stdio/HTTP + `wingsuit-windows` CLI) | Wingsuit ahead |
| **34. First-Run Onboarding & Readiness Check** | Partially implemented (wizard exists, bypassed by `onboarded: true`) | Implemented and verified (guided setup permissions) | Partially implemented (empty-key banner; no wizard; `app_status.py` macOS-only) | **Medium UX gap** |
| **35. Packaging, Signing & Auto-Updates** | Partially implemented (unsigned NSIS/portable + working GH updater) | Implemented and verified (signed ChatGPT app + auto-update) | Partially implemented (WiX 5 MSI + locked PSF Python; unsigned; empty `update_keys.json`) | **Medium-High gap** (updates + signing) |

---

### Detailed Per-Feature Breakdown (Items 1–6 per Requirement)

*(Grouped by functional domain; covers every capability in the master matrix.)*

#### A. Desktop Shell, GUI & Settings (Matrix #1–#4, #34)
- **Compact Floating Bar (#2):**
  1. *Reference:* Syam offers a `240×42` top-center bar that auto-parks out of the way during clicks (`visibility.js`) and hosts a pulse card (`340×84`, bottom-right) with chimes. OpenAI Skydive opens via `Ctrl+Shift+Space` with waveform control.
  2. *Wingsuit:* `640×64` bottom-center pill (`tray.rs`), resizable/draggable, stays visible with Stop button and live status dot.
  3. *Difference:* Larger default footprint; does not auto-park when clicking under the bar; no soft audio chimes.
  4. *Needed:* Add optional auto-hide/dodge during Drive clicks near the bar, compact idle width toggle (e.g., pill vs mini-capsule), and subtle Web Audio state chimes (muted by default or toggleable).
  5. *Complexity:* **Low**
  6. *Files:* `clients/windows/src/app/tray.rs`, `clients/windows/src/app/ui.html`.
- **Main Workspace, Settings & First-Run Onboarding (#3, #4, #34):**
  1. *Reference:* Syam has a `1060×738` dashboard with update bell; setup wizard exists but is bypassed (`main.js:2718`). OpenAI Skydive guides users through permissions on setup.
  2. *Wingsuit:* `820×620` 3-tab workspace + 5-tab Settings rail with sticky Save, System/Dark/Light themes, and a key-missing banner. `app_status.py` (`readiness.json`) is macOS-only.
  3. *Difference:* Missing interactive first-run checklist (provider/key, mic test, safe dry-run) and Windows `readiness.json` integration with `wingsuit doctor`.
  4. *Needed:* Add 3-step skippable first-run panel (no forced lock-in), extend `app_status.py` for `%LOCALAPPDATA%\Wingsuit\readiness.json`, and remove stale README/screenshot `"Freefall"` artifacts.
  5. *Complexity:* **Medium**
  6. *Files:* `clients/windows/src/app/ui.html`, `src/wingsuit/app_status.py`, `README.md`, `assets/wingsuit-app-*.png`.

#### B. Providers, Credentials & Vision Probing (Matrix #5–#7)
1. *Reference:* Syam has 15 routes with `safeStorage` encryption, URL-bound custom keys, `/models` discovery, and red/blue PNG probe. OpenAI Skydive is OpenAI-only.
2. *Wingsuit:* Native Windows Credential Manager (`creds.rs`), 9 GUI cards, 12+ Python adapters, auto loopback OmniRoute/Ollama/LM Studio discovery, 2-color PNG vision probe (`worker.rs`).
3. *Difference:* Missing GUI provider cards for `chatgpt` (Codex CLI) and `vercel` (already supported in Python brain!); `tested_models.json` is empty and `model_picks.json` is partial (only 3 models).
4. *Needed:* Add Codex CLI (`chatgpt:`) detection card (opt-in, preserves disclosure) and `vercel:` card; populate `model_picks.json`/`tested_models.json` via benchmark runs.
5. *Complexity:* **Low** (cards) / **Medium** (benchmarks)
6. *Files:* `clients/windows/src/app/ui.html`, `clients/windows/src/app/worker.rs`, `src/wingsuit/accounts.py`, `src/wingsuit/model_picks.json`, `src/wingsuit/tested_models.json`.

#### C. Voice, Live Mode, Wake Word, TTS & Hinglish (Matrix #8–#13)
- **Continuous Live Voice (#9):**
  1. *Reference:* Syam integrates Gemini Live & OpenRouter alpha realtime (bidirectional audio + barge-in + transcription). OpenAI Skydive streams continuous audio+video tokens and acts while you speak.
  2. *Wingsuit:* **Already built in Python** (`src/wingsuit/live/agent.py`, `gemini.py`, `openai.py`, `interactions.py`) and protocol (`live.start`/`live.stop`/`live.state`/`live.transcript`/`voice_out`), **NOT wired in Windows GUI** (`worker.rs` never sends `live.start`).
  3. *Difference:* Windows users cannot use full-duplex voice-and-screen sessions despite the brain already supporting them!
  4. *Needed:* Wire a **Live** toggle on the Windows Home dock/pill sending `live.start`/`live.stop`, streaming 24kHz mic frames via binary `audio_in` while running, playing `voice_out` with barge-in stop, showing live transcript & waveform, and enforcing explicit disclosure consent before enabling.
  5. *Complexity:* **High**
  6. *Files:* `clients/windows/src/app/worker.rs`, `clients/windows/src/app/ui.html`, `clients/core/src/session.rs`, `src/wingsuit/live/*.py`, `src/wingsuit/server/session.py`.
- **Wake Word (#10):**
  1. *Reference:* Syam runs local Windows-only `.NET System.Speech` `en-US` wake listener (`app/wake.ps1`) with customizable name (`Hey <Name>`), fuzzy aliases, 11 local phrases (incl. Hinglish), one-shot wake commands, and rearming after Live sessions.
  2. *Wingsuit:* Not implemented anywhere (zero wake-word code in `src/` or `clients/`).
  3. *Difference:* No hands-free activation without pressing `Ctrl+Alt+V`.
  4. *Needed:* Add an **opt-in, strictly local** Windows wake-word listener (either lightweight local ONNX keyword spotter like openWakeWord / Sherpa-ONNX KWS or isolated Windows `System.Speech` subprocess without cloud egress), customizable wake name, explicit mic privacy indicator in tray/pill, auto-pause during Live/TTS, and one-shot command handoff.
  5. *Complexity:* **Medium–High**
  6. *Files:* New `clients/windows/src/app/wake.rs` (or Python module `src/wingsuit/audio/wake.py`), `clients/windows/src/app/worker.rs`, `config.rs`, `ui.html`.
- **On-Device Offline STT on Windows (#11):**
  1. *Reference:* Syam wraps `whisper-server` (code complete, though `vendor/whisper` is unbundled in CI).
  2. *Wingsuit:* `src/wingsuit/audio/local_speech.py` already supports SHA-256-pinned `parakeet:v3`, `canary:180m-flash`, `whisper:small`, `whisper:turbo` via `onnx-asr` — **but** `scripts/brain-lock-windows.txt` excludes `local-stt`, and Windows Settings has no model downloader/status UI.
  3. *Difference:* Windows MSI users must run an external `whisper-server` or use cloud STT.
  4. *Needed:* Add Windows Settings UI for `whisper-local` health check + optional `local-stt` model manager (or bundle optional `onnxruntime` CPU runtime / separate downloadable pack after verifying license & supply chain without bloating base MSI).
  5. *Complexity:* **Medium**
  6. *Files:* `src/wingsuit/audio/local_speech.py`, `scripts/brain-lock-windows.txt`, `clients/windows/src/app/worker.rs`, `ui.html`.
- **Spoken Replies / TTS (#12):**
  1. *Reference:* Syam offers Windows `System.Speech.SpeechSynthesizer` (`app/speak.ps1`, up to 450 chars) for typed replies + Gemini Live native audio. OpenAI Skydive speaks natively.
  2. *Wingsuit:* Live `voice_out` works at protocol level; non-Live `say` calls WebView2 `window.speechSynthesis` (fragile/unverified across Win10/11 voices) and has no Python TTS backend or barge-in mute when user starts speaking/presses Esc.
  3. *Difference:* Needs reliable OS-native TTS fallback (WinRT `SpeechSynthesizer` or SAPI via Rust `windows` crate — zero PowerShell spawn overhead!), instant cancel on Esc/mic-start, and voice picker in Settings.
  4. *Complexity:* **Low–Medium**
  5. *Files:* `clients/windows/src/app/ui.html`, `clients/windows/src/app/worker.rs`, optional `clients/windows/src/win/tts.rs`.
- **Multilingual / Hindi / Hinglish (#13):**
  1. *Reference:* Syam includes `hinglish.js` (Devanagari→Latin), `hi-Latn` prompt mode, `phrases.json` (66 locales), and Hinglish instant commands (`notepad kholo`, `neeche karo`, `numbers dikhao`).
  2. *Wingsuit:* Supports `stt_language` (ISO 639-1), EN+ES instant commands (`instant.py`), and 11-language stop words (`utterance.py`). No `stt_language` control in Windows Settings GUI; no Hinglish mode or commands.
  3. *Difference:* Users speaking Hindi/Hinglish or non-English languages cannot set language from Windows UI and get no romanized Hinglish replies.
  4. *Needed:* Add `stt_language` & reply-language dropdown in Windows Voice Settings (incl. `auto`, `en`, `hi`, `hi-Latn`, `es`, `fr`, `de`, etc.), optional Devanagari→Latin transliteration helper, and Hinglish instant-command aliases.
  5. *Complexity:* **Medium**
  6. *Files:* `clients/windows/src/app/config.rs`, `ui.html`, `src/wingsuit/instant.py`, `src/wingsuit/brain/prompt.py`.

#### D. Screen Overlay, Guide Annotations & OCR Pointing (Matrix #14, #17)
- **Windows Click-Through Overlay (#14):**
  1. *Reference:* Syam draws `label` bubbles, `box`, `line`, `numbers` badges (`27×27`), and click `pulse` ripple on a transparent click-through overlay. OpenAI Skydive renders its own cursor, pointers, highlights, and step-by-step annotations directly on screen.
  2. *Wingsuit:* macOS has companion cursor + full `ink.draw` suite; **Windows has NO overlay window at all** (`TODO(draw)` in `clients/core/src/lines.rs` and `protocol/wingsuit-protocol.v1.json`). `Guide` mode runs without visual pointing!
  3. *Difference:* Biggest single baseline AND aspiration gap on Windows.
  4. *Needed:* Implement a per-monitor DPI-aware Win32 layered click-through window (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) excluded from capture where supported (`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` on Win10 2004+ so the overlay doesn't pollute the model's own frames!). Render Kinetic Canopy companion cursor, `point`, `circle`, `arrow`, `highlight`, `box`, `label`, `step`, `clear`, numbered element badges (`#N`), and subtle click ripple. Advertise `draw` capability once verified.
  5. *Complexity:* **High**
  6. *Files:* New `clients/windows/src/app/overlay.rs`, `clients/core/src/lines.rs`, `clients/core/src/session.rs`, `clients/windows/src/app/worker.rs`.
- **Local OCR Visual Pointing Fallback (#17):**
  1. *Reference:* Syam runs `tesseract-wasm` in a Node worker (limited to white-on-dark ASCII text).
  2. *Wingsuit:* Relies on UIA tree + vision planner (plus optional Dexter pointer server).
  3. *Difference:* Weak on legacy Win32/game/canvas/PDF apps that expose sparse UIA trees.
  4. *Needed:* Use **built-in Windows Media OCR** (`Windows.Media.Ocr.OcrEngine` via `windows-rs` — zero extra binary size, zero dependencies, handles dark-on-light *and* light-on-dark, multi-language!) as a local fallback resolver for `point`/`label` when UIA misses.
  5. *Complexity:* **Medium**
  6. *Files:* New `clients/windows/src/win/ocr.rs`, `clients/windows/src/win/mod.rs`, `src/wingsuit/live/resolve.py`.

#### E. Automation: Window Management, Task Files, Browser & Pacing (Matrix #18, #20–#22, #24, #30)
- **Window Management (#20):**
  1. *Reference:* Syam supports `close_window` (`SC_CLOSE`), `minimize_window`, `maximize_window`, `restore_window`, `snap_left`, `snap_right` on 10 apps with 240ms eased `SetWindowPos`.
  2. *Wingsuit:* No window-management commands in protocol/brain/Windows client (only keyboard chord workarounds like `win+left` in Drive mode).
  3. *Difference:* Users cannot ask *"Snap Chrome left"* or *"Minimize Notepad"* cleanly, especially in Background mode.
  4. *Needed:* Add a gated `window <op> ["app"]` command (or safe Rust executor verbs: `minimize`, `maximize`, `restore`, `snap-left`, `snap-right`, `close` — where `close` ALWAYS requires confirmation like close shortcuts, and Private mode enforces `off_target_app`). Implement via Win32 `ShowWindow`/`SetWindowPos`/`PostMessageW(WM_SYSCOMMAND, SC_CLOSE)`.
  5. *Complexity:* **Medium**
  6. *Files:* `src/wingsuit/commands.py`, `src/wingsuit/safety/gate.py`, `clients/core/src/lines.rs`, `clients/windows/src/win/window_ctl.rs`, `src/wingsuit/instant.py`.
- **Task Files & Browser Upload (#21, #30):**
  1. *Reference:* Syam supports `save_screenshot` (`Pictures/Syam`), `select_file` (remembered in memory), `gmail_compose` URL launcher, and Windows `#32770` native file-picker `attach_file` (6 browsers).
  2. *Wingsuit:* None of these exist in the Windows client.
  3. *Difference:* Cannot save screenshots by voice or attach a pre-selected file into a browser upload dialog.
  4. *Needed:* (a) Add `screenshot` save command (default `Pictures\Wingsuit`, safe non-overwriting filenames, user-configurable folder); (b) add explicit user-initiated file picker in Settings/composer holding a single remembered path for the session; (c) evaluate `#32770` upload **only** with mandatory user confirmation before clicking Open (unlike Syam's hands-free default). Consider optional Playwright/CDP browser integration as a Level C capability.
  5. *Complexity:* **Medium** (screenshot + file picker) / **High** (optional CDP)
  6. *Files:* `clients/windows/src/app/worker.rs`, `ui.html`, `src/wingsuit/instant.py`, `src/wingsuit/safety/gate.py`.
- **Humanized Pointer / Execution Pace Control (#22, #24):**
  1. *Reference:* Syam uses curved overshoot paths (`slow: true`). OpenAI Skydive lets users tune execution speed (Deliberate ↔ Fast).
  2. *Wingsuit:* Drive mode jumps cleanly and types at fixed 15ms/char (verified safe against Notepad drops).
  3. *Difference:* No user-facing pace selector (`Careful` / `Normal` / `Fast`).
  4. *Needed:* Add a pace setting in Settings -> Privacy & Safety / Execution (keeping 15ms Notepad-safe typing floor on Windows unless proven otherwise, adjusting pointer glide animation & inter-step settle delay).
  5. *Complexity:* **Low**
  6. *Files:* `clients/windows/src/app/config.rs`, `win/input.rs`, `ui.html`.

#### F. Confirmations, Workflows, Error Recovery, History & Updates (Matrix #25, #27–#29, #32, #35)
- **Floating Confirmation Pill (#25):**
  1. *Reference:* Syam drops a `352px` review sheet with `240×108` target crop preview, `400ms` settle guard, scroll-to-allow, and `Ctrl+Shift+Enter`. Wingsuit's own macOS app has a floating countdown pill (`wingsuit-app-confirm-light.png`).
  2. *Wingsuit (Windows):* Modal overlay centered inside the main app window (forces main window to open and cover context), no screenshot crop preview, no click-settle guard against accidental double-clicks.
  3. *Difference:* Harder to see *what* button/coordinate the agent is about to click!
  4. *Needed:* Add cropped target preview thumbnail (`240×108` with ring around target), `400ms` button-enable settle delay (prevents stray click approval), optional `Ctrl+Shift+Enter` keyboard approval when focused, and (after overlay lands) anchor confirmation pill beside the target.
  5. *Complexity:* **Medium**
  6. *Files:* `clients/windows/src/app/worker.rs`, `ui.html`, `clients/core/src/session.rs`.
- **Reusable Workflows / Routines (#28):**
  1. *Reference:* Syam saves parameterized workflows (`{{param}}`, atomic `0o600` JSON) with `wait for`/`expect`/`click`.
  2. *Wingsuit:* `src/wingsuit/server/routines.py` & `tasks/routines.py` exist (with safer role+label steps, never raw coords/secrets!), but are **session-only in memory** and have **zero Windows GUI**.
  3. *Difference:* Users cannot save, parameterize, inspect, or re-run workflows on Windows.
  4. *Needed:* Persist `routines.json` under `~/.wingsuit/` (mode/DACL hardened), sync via existing `routines.set` protocol event, and add a `Routines` section inside History (or tab) with Save/Run/Edit/Delete + confirmation gate intact.
  5. *Complexity:* **Medium**
  6. *Files:* `clients/windows/src/app/config.rs`, `worker.rs`, `ui.html`, `src/wingsuit/server/routines.py`.
- **Actionable Error Recovery & Persistent Brain History (#27, #29):**
  1. *Reference:* Syam's `trouble.js` attaches contextual recovery buttons (`Switch to Type`, `Try again`, `Paste new key`, etc.).
  2. *Wingsuit:* Windows UI persists 100-item history (`ui-history.json`), and `friendlyError()` translates 9 error classes — but shows text only (no quick-fix buttons), and brain `server/session.py:271` uses SQLite `:memory:`.
  3. *Difference:* Extra clicks required to fix common issues (`off_target_app`, `missing_key`, `guide_mode`, `open_not_found`); brain context loses task state across restarts.
  4. *Needed:* Add contextual CTA buttons inside `renderResultBubble()` (`Switch to Whole screen`, `Switch to Drive`, `Open Provider Settings`, `Retry`). Add optional disk-backed SQLite path for `server/session.py` (`harden_windows_dir`) if multi-session continuity is desired, keeping secrets scrubbed.
  5. *Complexity:* **Low** (CTAs) / **Medium** (SQLite persistence)
  6. *Files:* `clients/windows/src/app/ui.html`, `src/wingsuit/server/session.py`, `src/wingsuit/tasks/__init__.py`.
- **Per-App Notes & Memory Reset (#32):**
  1. *Reference:* OpenAI Skydive exposes *"Reset Skydive's memory"* in Settings.
  2. *Wingsuit:* CLI & macOS support `~/.wingsuit/app-notes.json` (max 10 apps, 5 notes each); `server/session.py` holds session `memory` (2000 chars) in memory. Windows GUI has no UI for either.
  3. *Needed:* Add a compact **Per-App Notes & Session Memory** panel under Settings -> Privacy & Safety with CRUD for `app-notes.json` and a one-click **"Clear session memory"** button.
  4. *Complexity:* **Low**
  5. *Files:* `clients/windows/src/app/ui.html`, `worker.rs`, `src/wingsuit/app_notes.py`.
- **Packaging, Code Signing & Auto-Updates (#35):**
  1. *Reference:* Syam ships a working GitHub Releases updater (`electron-updater` + SHA-512 manifest, yellow dashboard icon, busy-wait). Both Syam and Wingsuit currently ship unsigned Windows builds.
  2. *Wingsuit:* `src/wingsuit/update.py` has strong Ed25519 signature verification, no-downgrade, and SHA-256 checks — **but** `update_keys.json` has `"keys": []`, `FEED_REPO` is still `"wingsuit-app/wingsuit"`, and Windows GUI has no update indicator/check UI.
  3. *Needed:* Fix `protocol/wingsuit-protocol.v1.json` `pointer` schema drift; clean stale `wingsuit.cmd` comments in `check_msi.py`/`Wingsuit.wxs`/`check-msi.ps1`; wire a non-intrusive opt-in Update Check button/badge in Windows Settings & header once release repo/Ed25519 signing keys are provisioned; pursue Authenticode signing (reduces SmartScreen/Smart App Control blocks). Keep `pillow==13.0.0` `pip-audit` gate enforced.
  4. *Complexity:* **Medium** (updater UI + repo cleanup) / **External** (Authenticode cert)
  5. *Files:* `src/wingsuit/update.py`, `src/wingsuit/update_keys.json`, `clients/windows/src/app/ui.html`, `protocol/wingsuit-protocol.v1.json`, `scripts/ci/check_msi.py`, `clients/windows/packaging/Wingsuit.wxs`.

---

## Phase 4 — Prioritised Feature Gap List & Roadmap

Ranked by **User Value**, **Feasibility**, **Dependencies**, and **Security Implications**.

### Level A — Reach Syam Skydive Parity (Mandatory Baseline)

| Rank | Feature | User Value | Feasibility | Dependencies | Security Impact | Effort |
|---:|---|---|---|---|---|---|
| A1 | **Windows Transparent Click-Through Overlay** (companion cursor, `point`/`circle`/`arrow`/`highlight`/`label`, numbered `#N` badges, click ripple, `WDA_EXCLUDEFROMCAPTURE`) | Critical | High (native Win32 layered window) | Advertise `draw` in `clients/windows` + resolve `TODO(draw)` in `clients/core` | Low (read-only visual; exclude from own capture) | High |
| A2 | **Confirmations UX Upgrade** (target crop preview `240×108`, `400ms` settle guard, `Ctrl+Shift+Enter` focus-safe shortcut) + **Error Recovery Action Buttons** (`trouble.js` parity) | High | Very High | None | **Positive** (reduces blind approvals & stray clicks) | Low–Med |
| A3 | **Native OS TTS for Non-Live Replies** (WinRT/SAPI synthesizer, cancel on Esc/mic-start, voice selector) | High | High | None | Neutral (strictly local audio) | Low–Med |
| A4 | **Window Management Commands** (`minimize`, `maximize`, `restore`, `snap-left`, `snap-right`, confirmation-gated `close`) | High | High | Protocol/grammar + safety gate parity | Low–Med (`close` always confirms; Private mode enforced) | Medium |
| A5 | **Screenshot Save & Session File Picker** (`save_screenshot` to `Pictures\Wingsuit`, user-selected file slot) | Medium–High | High | None | Low–Med (non-overwrite, explicit folder; confirm before any upload) | Medium |
| A6 | **Multilingual Voice Settings & Hinglish Support** (`stt_language` dropdown, `hi-Latn` reply mode, Devanagari→Latin transliteration, Hinglish instant commands) | High (target parity w/ Syam) | High | `config.toml` `stt_language` sync | Neutral | Medium |
| A7 | **Reusable Workflows / Routines Persistence & GUI** (persist `routines.json`, Save/Run/Edit/Delete with `{{param}}` slots) | Medium–High | High | Existing `server/routines.py` | Positive (Wingsuit stores role+label only, never secrets/coords) | Medium |
| A8 | **Local OCR Fallback (`Windows.Media.Ocr`)** (resolves labels on canvas/legacy apps missing UIA) | Medium–High | High (built-in Windows API) | WinRT `Media_Ocr` feature in `windows-rs` (zero external deps!) | Positive (100% local, zero cloud egress) | Medium |
| A9 | **Opt-In Local Wake Word (`Hey <Name>`)** (custom name, local-only audio, mic badge, auto-mute during TTS/Live) | High (Syam signature feature) | Medium | Dedicated local KWS engine or isolated Windows `System.Speech` helper | **Medium** (always-on local mic requires explicit opt-in + clear tray/pill indicator) | Med–High |
| A10 | **Browser Native File-Picker `attach_file` (Confirmation-Gated)** | Medium | Medium | A5 (session file picker) | **High** (MUST require explicit user confirmation before clicking Open; unlike Syam's hands-free default) | Medium |

### Level B — Close the Gap (Surpass Basic Reference)

| Rank | Feature | User Value | Feasibility | Dependencies | Security Impact | Effort |
|---:|---|---|---|---|---|---|
| B1 | **Protocol, Docs & Packaging Cleanup** (fix `pointer` schema drift, stale README voice/Skydive claims, stale MSI comments, `"Freefall"` screenshots, Windows `readiness.json` in `app_status.py`) | High (trust & maintainability) | Very High | None | Low | Low |
| B2 | **First-Run Onboarding Flow** (provider/key, mic check, Private vs Whole screen explanation, safe Dry-run starter) | High | High | B1 (`readiness.json`) | Positive (teaches safe defaults) | Medium |
| B3 | **Per-App Notes & Session Memory Manager GUI** (`app-notes.json` CRUD + "Reset session memory") | Medium | Very High | Existing `app_notes.py` | Positive (transparency over prompt context) | Low |
| B4 | **Execution Pace / Speed Control & Floating Bar Auto-Park** (Careful/Normal/Fast + dodge clicks under pill + optional chimes) | Medium | High | None | Low (preserve 15ms Notepad-safe floor) | Low |
| B5 | **Windows Offline STT Out-of-Box Story** (guided `whisper-local` setup + optional `local-stt` ONNX pack management) | High | Medium | Packaging/supply-chain review (keep Pillow audit intact) | **Positive** (audio stays local) | Medium |
| B6 | **GUI Cards for `chatgpt` (Codex CLI) & `vercel` + Populated Benchmark Picks** | Medium | High | `accounts.py` + benchmark run | Low (explicit disclosure before routing) | Low–Med |
| B7 | **MCP Server Panel in Settings** (enable/disable stdio/HTTP, view 9 tools, token status without exposing token) | Medium | High | Existing `mcp/__init__.py` | Medium (loopback-only + Bearer token preserved) | Low–Med |
| B8 | **Verified Auto-Updater UI & Release Signing** (provision Ed25519 key or disable cleanly, check-for-updates badge, Authenticode signing) | High (production adoption) | Medium (key/cert external) | Release signing infra | **Positive** (prevents tampered updates & SmartScreen blocks) | Med–High |
| B9 | **Persistent Brain Task Store** (optional hardened SQLite file for `server/session.py` instead of `:memory:`) | Medium | High | `harden_windows_dir` | Medium (scrub secrets before persisting) | Medium |

### Level C — Approach OpenAI Skydive (Advanced Experience, Model-Agnostic)

| Rank | Feature | User Value | Feasibility | Dependencies | Security Impact | Effort |
|---:|---|---|---|---|---|---|
| C1 | **Windows Live Mode GUI (Full-Duplex Voice + Continuous Screen + Barge-In)** — wire existing `src/wingsuit/live/` (`gemini-live`, `openai-realtime`, `gemini-live-duplex-1`) into `wingsuit-app.exe` | **Very High** | **High** (brain already built!) | Disclosure gate + A1 overlay recommended | **High** (continuous screen + mic egress; explicit Live badge + instant Stop + whisper-local refusal guard) | High |
| C2 | **Hybrid Voice + Text Mid-Task Steering** (speak or type follow-up corrections *while* an agent task executes, without full stop/restart) | Very High | Medium | C1 or planner queue hook | Medium (must pass safety gate identically) | High |
| C3 | **Interactive On-Screen Companion Annotations & Target-Anchored Confirm Pill** (fly cursor smoothly to target, anchor Allow/Cancel pill beside the actual button) | Very High | High | A1 (layered overlay) + A2 (crop preview) | **Positive** (impossible to miss what will be clicked) | Medium |
| C4 | **Vision-Grounded Pointer Lane Integration** (optional Dexter-1 or vision grounding fallback in Settings for instant target clicking) | High | Medium | Existing `src/wingsuit/point/` | Low–Med (frames go only to declared loopback/TLS host) | Medium |
| C5 | **Structured Browser Automation (Optional Playwright/CDP Connector)** | High | Medium | Explicit opt-in connector + domain allowlist | **High** (browser session cookies/DOM prompt injection risk; strictly confirmation-gated) | High |
| C6 | **Low-Latency Adaptive Frame Streaming** (burst FPS after actions, idle throttle, dirty-region cropping on Windows mirroring `live/openai.py`) | High | High | C1 + WGC dirty rects | Low (reduces wasted pixels sent to providers) | Medium |

---

## Phase 5 — UX & Visual Comparison Report

Direct visual & code comparison of Syam Skydive (`media/home.png`, `media/voice.png`, `media/connections.png` + `app/*.css/*.js`) against Wingsuit (`clients/windows/src/app/ui.html` + `assets/wingsuit-app-*.png`).

| Screen / Flow | Syam Skydive (`v0.6.2`) | Wingsuit Windows (`745542f`) | Winner & Concrete Improvement |
|---|---|---|---|
| **Compact Interface** | `240×42` top-center bar; super minimal, expands dynamically (`190–400px`) with mountain-ridge waveform & pulse card; auto-parks during clicks. | `640×64` bottom-center command bar; clean Kinetic Canopy styling, drag/resize, mic + wave + Run/Stop, expand/history/settings/hide/quit buttons. | **Tie (different strengths).** Syam is less intrusive visually; Wingsuit gives faster access to controls. *Improve:* offer a compact idle capsule mode (`~320px`) + auto-dodge during Drive clicks. |
| **Main Workspace** | `1060×738` fixed dark green (`doom-bg.jpg` atmospheric backdrop), 216px left rail, centered *"What can I do for you?"* hero, 3 pill suggestions, bottom hotkey & controller status. Strong instant clarity for first-time voice users. | `820×620` Kinetic Canopy Obsidian/Warm-Stone layout, split Execution Stage + Context Rail (`Active Stack` + `Recent Activity`), 4 starter cards, mode/scope dock always visible. Crisp, dense, zero visual clutter. | **Wingsuit stronger** on productivity & theme polish; **Syam stronger** on first-glance voice friendliness. *Improve:* elevate mic/Live CTA gently on the idle stage without sacrificing Kinetic Canopy discipline. |
| **Settings** | Split between sidebar tabs (`Voice`, `Connections`) and floating-bar drawer (`app/settings.js`); **Connections** clearly puts Approvals & Choose file at top. Hardcoded Doomsday theme (removed theme switcher). | Clean 5-tab Settings rail (`AI Providers`, `Voice & Shortcuts`, `Appearance & Window`, `Integrations`, `Privacy & Safety`), sticky Save bar, provider cards with capability badges, inline loopback discovery & vision probe. | **Wingsuit clearly stronger** on IA, clarity, and aesthetics. *Improve:* add `Language`, `Wake Word`, `Per-App Notes`, and `Updates` sub-sections cleanly inside the existing 5-tab structure (avoid tab sprawl). |
| **Voice Interface** | Dedicated **Voice** tab with custom assistant name, `Hey Syam` toggle, mode dropdown (`Local commands` vs AI), visible local phrase list, TTS checkbox, chimes. Live Gemini voice feels natural. | Strong inline pill states (`Listening` / `Transcribing...` / `Processing...` / `Speaking`), PTT >280ms vs click toggle, waveform, `Voice: Edit first / Auto-run` chip, `Speech Out` chip. Missing Live mode toggle, wake word, and language picker. | **Syam stronger** on hands-free completeness; **Wingsuit stronger** on state feedback & transcript edit safety. *Improve:* wire Live mode toggle, `stt_language`, OS TTS, and opt-in wake word. |
| **Live Task Execution** | Bar shows status/reply; pulse card (`340×84`) shows ambient status when unfocused; overlay draws live labels/boxes/numbers/blue click ripple on screen. | Dedicated `exec-summary-card` with progress bar, `Current action` banner, `say-bubble`, live step timeline (`done`/`running`/`failed` + `via` detail), collapsible diagnostic trace. **No on-screen overlay.** | **Wingsuit stronger** inside the app window; **Syam stronger** on the desktop itself. *Improve:* pair Wingsuit's timeline with the Windows transparent click-through overlay (A1) + ambient corner toast when collapsed. |
| **Confirmation Dialogs** | `352px` sheet anchored to bar with **`240×108` cropped screenshot preview**, scroll-to-enable `Allow`, `400ms` settle guard, `Ctrl+Shift+Enter`. *(Only shown if user turns off default hands-free!)* | Centered modal inside app window (`DisclosureNeeded`, `Drive`, `ConfirmNeeded` with 60s countdown bar). Always on for risky actions. No target preview or `400ms` settle guard. | **Wingsuit stronger on safety default; Syam stronger on visual approval UX.** *Improve:* add `240×108` target crop preview, `400ms` settle delay, and eventually target-anchored pill matching macOS `wingsuit-app-confirm-light.png`. |
| **History** | `Activity` tab: ephemeral 60-item DOM log cleared on exit; no search, no filter, no step trace, no replay. | Persistent 100-item `ui-history.json`, search box, `All`/`Done`/`Attention` filter, expandable recorded step traces, one-click `Replay` (restores title, mode, target app). | **Wingsuit decisively stronger.** *Improve:* add one-click "Save as Routine" button right inside history rows (A7). |
| **Screen & App Interaction** | Clickable `numbers` badges, local OCR pointing, window snap/min/max/close, screenshot save, browser `#32770` attach. | Safe `open` resolver (Start Menu + App Paths + System32 + folders + URLs), dry-run `Check` button in Settings, Private app isolation, password masking, Background UIA mode. | **Wingsuit stronger on safety & Background mode; Syam stronger on everyday desktop verbs.** *Improve:* close the gap with A1 (`numbers`/overlay), A4 (window cmds), A5 (screenshot/file), A8 (`Windows.Media.Ocr`). |

> **Identity note:** Keep **Kinetic Canopy** (`#FF6433` canopy accent, Obsidian `#0C0D10` / Warm Stone `#F5F5F2`, `Segoe UI Variable`, crisp hairline separation). Do **not** copy Syam's Doomsday background art, Opensky icons, or dark-green palette. Use Kinetic Canopy consistently on the upcoming Windows overlay (canopy orange `#FF6433` click ripple and pointer, amber `#FBBF24` paused/confirm, emerald `#34D399` verified/landed) so the Windows experience harmonizes with `wingsuit-app-states-dark.png`.

---

## First Five Recommended Engineering Tasks

*(In exact execution order, maximizing immediate user value with clean risk boundaries and zero safety regression.)*

1. **Task 1 — Hygiene, Schema Sync & Windows Readiness Foundation (Level B1, Low effort)**
   - Add missing optional `pointer` field to `input.audio.end` / `input.text.append` in `protocol/wingsuit-protocol.v1.json` (matching `server/session.py:786,806`).
   - Update stale `README.md` notes (Windows GUI now *does* have PTT voice UI; OpenAI Skydive now supports Mac & Windows) and stale `wingsuit.cmd` comments in `check_msi.py`, `Wingsuit.wxs`, `check-msi.ps1`.
   - Extend `src/wingsuit/app_status.py` to write/read Windows readiness (`%LOCALAPPDATA%\Wingsuit\readiness.json`) for `wingsuit doctor`.
   - Verify Pillow `13.0.0` pin & `pip-audit` gate remain untouched.

2. **Task 2 — Confirmation UX & Actionable Error Recovery (Level A2 + B3, Low–Medium effort)**
   - Add `240×108` target screenshot crop preview (with pointer ring) to `ConfirmNeeded` payload & modal, plus `400ms` settle guard before `Allow` accepts clicks and focus-safe `Ctrl+Shift+Enter`.
   - Add one-click contextual recovery buttons in `renderResultBubble()` (`Switch to Whole screen`, `Switch to Drive`, `Open AI Providers`, `Retry`).
   - Add `Per-App Notes` CRUD + `Clear session memory` button in Settings -> Privacy & Safety (`app-notes.json`).

3. **Task 3 — Native Windows TTS, Language Picker & Hinglish Instant Commands (Level A3 + A6, Medium effort)**
   - Replace/augment fragile WebView `speechSynthesis` with native Windows SAPI/WinRT TTS cancelled immediately on Esc/mic-start.
   - Expose `stt_language` (`auto`, `en`, `hi`, `hi-Latn`, `es`, `fr`, `de`, etc.) in Settings -> Voice & Shortcuts and wire it into `config.toml` + brain STT.
   - Add Hindi/Hinglish instant-command aliases (`instant.py`) and optional Roman-script Hinglish transliteration helper.

4. **Task 4 — Windows Transparent Click-Through Overlay & Guide Annotations (Level A1, High effort)**
   - Build `clients/windows/src/app/overlay.rs`: per-monitor DPI-aware layered click-through window with `WDA_EXCLUDEFROMCAPTURE` (excluded from agent capture), Kinetic Canopy cursor companion, `point`/`circle`/`arrow`/`highlight`/`label`/`step`/`clear` rendering, numbered `#N` element badges, and click ripple.
   - Advertise `draw` capability in `clients/windows` and resolve `TODO(draw)` in `clients/core/src/lines.rs` so **Guide mode becomes genuinely visual on Windows**.

5. **Task 5 — Wire Existing Python Live Mode into Windows GUI (Level C1, High effort)**
   - Connect `wingsuit-app.exe` (`worker.rs` + `ui.html`) to the already-implemented `live.start` / `live.stop` / `audio_in` / `voice_out` / `live.transcript` protocol using `gemini-live` or `openai-realtime` (refusing when `whisper-local` / offline STT is selected, matching existing `egress.py` rule).
   - Add explicit disclosure modal before first Live stream, prominent red/canopy Live indicator, instant Esc×2 / Stop kill switch, and full-duplex barge-in.

*(Follow immediately after Tasks 1–5 with Task 6: Window Management Commands + Screenshot Save, Task 7: `Windows.Media.Ocr` fallback, Task 8: Persistent Routines GUI + "Save from History", Task 9: Opt-in local Wake Word, and Task 10: Signed Auto-Updater UI + Authenticode.)*

---

## Final Honest Assessment

1. **Has Wingsuit achieved Syam Skydive parity?**  
   **No.** While Wingsuit already beats Syam Skydive in safety defaults, Windows Credential Manager security, native Rust/Win32/WebView2 architecture, Background UIA mode, Private app capture, MCP tooling, and persistent searchable task history, it still lacks Syam's most visible everyday features on Windows: a **click-through screen overlay** (annotations/badges/ripple), **GUI-wired Live bidirectional voice**, **wake word**, **reliable OS TTS**, **bundled offline STT**, **window-management verbs**, **screenshot/file task actions**, **Hinglish support**, and **parameterized workflows UI**.

2. **What are the ten biggest gaps?**  
   1. Windows transparent click-through overlay (`draw` / `Guide` ink / numbered badges / click ripple).  
   2. Windows GUI wiring for full-duplex **Live mode** (backend already exists in `src/wingsuit/live/`).  
   3. Opt-in local **wake word** (`Hey <Name>`).  
   4. **Window management** commands (`snap-left`, `snap-right`, `minimize`, `maximize`, `restore`, gated `close`).  
   5. **On-device offline STT** packaged/downloadable cleanly for Windows MSI (`local-stt` excluded today).  
   6. **Reliable native OS TTS** for non-Live `say` replies + instant barge-in cancel.  
   7. **Confirmation target preview & `400ms` settle guard** (+ actionable error recovery buttons).  
   8. **Hindi / Hinglish / multilingual** settings UI & instant commands.  
   9. **Reusable workflows / routines** persistence & Windows GUI.  
   10. **Task file helpers** (`save_screenshot`, session file picker, confirmation-gated `attach_file`) + **verified auto-updater UI & code signing**.

3. **Which gaps should be addressed first?**  
   Start with **low-risk, high-leverage foundation & UX wins** (Tasks 1–3: schema/docs/readiness cleanup, confirmation preview + error recovery CTAs, native TTS + language/Hinglish), then unlock the two biggest architectural leaps: **Windows click-through overlay** (Task 4 — fixes Guide mode and lays the foundation for target-anchored confirms & Skydive-class annotations) and **Windows Live mode** (Task 5 — unlocks already-built backend code for real-time voice+screen control).

4. **What would it take to approach OpenAI Skydive?**  
   OpenAI Skydive's signature feel comes from **four combined pillars**: (1) continuous streaming multimodal audio+video acting *while you talk*, (2) ultra-fast action latency with pace control, (3) crisp on-screen cursor + visual annotations, and (4) effortless mid-task human steering & interruption. Wingsuit already has **much of the hardest infrastructure** (change-gated streaming frames, `StreamGuard`, line-by-line execution, `src/wingsuit/live/`, macOS companion/ink, safety gate, Esc×2 kill switch). Approaching Skydive on Windows requires:
   - Shipping the **Windows overlay + cursor companion** (Task 4 / C3).
   - Wiring **Live mode** (`gemini-live-duplex-1` / `openai-realtime` + adaptive burst frame streaming, Task 5 / C6).
   - Adding **hybrid voice+text mid-task steering** (C2) and **target-anchored confirmation pills** (C3).
   - Pairing those with Wingsuit's **unique advantages OpenAI Skydive does not offer**: open-source MIT, model/provider independence, local/offline execution, Windows Credential Manager, Private App fail-closed capture, and MCP interoperability.

---

## Evidence & Source References

- **Wingsuit Windows Client (`745542f`):** `clients/windows/src/app/{mod,config,creds,hotkey,tray,webview,worker}.rs`, `clients/windows/src/app/ui.html`, `clients/windows/src/{launcher,background,keys,uia,winlist,brain,lib}.rs`, `clients/windows/src/win/{mod,ax,capture,input,launch,monitor}.rs`, `clients/windows/Cargo.toml`, `clients/windows/README.md`.
- **Wingsuit Shared Core & Brain Parity:** `clients/core/src/{safety,consent,privacy,lines,session}.rs`, `clients/brain/{gate,lines,pycompat}/`.
- **Wingsuit Python Brain & Protocol:** `src/wingsuit/{brain/loop,brain/prompt,brain/stream_guard,instant,commands,live/agent,live/gemini,live/openai,live/interactions,live/qwen,live/resolve,decide/__init__,providers/__init__,accounts,catalog,first_model,audio/stt,audio/local_speech,audio/early,audio/vad,audio/utterance,audio/voice,capture/backends,capture/displays_win,point/dexter,draw,elements,act/windows,act/interrupt_win,open_links,safety/gate,safety/egress,safety/acting,safety/killswitch,redact,server/__init__,server/session,server/dispatch,server/routines,tasks/routines,tasks/__init__,mcp/__init__,telemetry,update,cli,config,datadir,app_status,platforms}.py`, `src/wingsuit/{model_picks,tested_models,update_keys}.json`, `protocol/wingsuit-protocol.v1.json`.
- **Wingsuit Packaging & Security Audit:** `pyproject.toml:64` (`pillow==13.0.0`), `scripts/brain-lock-windows.txt:299` (`pillow==13.0.0`), `.github/workflows/ci.yml:224-235` (`pip-audit` + `cargo-deny`), `scripts/ci/{gate.py,tools.sh,check_msi.py}`, `clients/windows/packaging/{build-msi.ps1,Wingsuit.wxs,check-msi.ps1}`.
- **Wingsuit Visual Assets Inspected:** `assets/{wingsuit-app-popover-dark,wingsuit-app-states-dark,wingsuit-app-confirm-light}.png` (noting legacy `"Freefall"` label).
- **Syam Skydive (`Syam916/syam_skydive`, v0.6.2, HEAD `4ab6c84`):** `README.md`, `package.json`, `SECURITY.md`, `ANALYTICS.md`, `.github/workflows/release.yml`, `releases/v0.6.{0,1,2}.md`, `media/{home,voice,connections}.png`, `app/{main,preload,syam,syam-view,syam-preload,syam-commands,bar,bar-bounds,settings,overlay,label,label-worker,pointing,pulse,menu,presence,setup-window,trouble,updates,options,providers,connections,ai,openai,realtime,gemini,gemini-wire,codex,openrouter,vercel,deepseek,trustedrouter,local-services,local-vision,on-device,minicpm,whisper,audio,speech,wake,name,hinglish,languages,i18n,phrases.json,commands,windows-apps,window-control,task-files,input-guard,motion,workflows,analytics,permissions,connector,paste}.js/.ps1/.html/.css/.json`, `app/controls/{guard,review,windows,mac,linux}.js`, `app/headless/cli.js`.
- **OpenAI Skydive (Public Documentation Only):** `https://openai.com/index/meet-skydive/` and `https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows` (via web search summaries as of Dec 2026; unconfirmed internals explicitly separated in Section 1.2).
