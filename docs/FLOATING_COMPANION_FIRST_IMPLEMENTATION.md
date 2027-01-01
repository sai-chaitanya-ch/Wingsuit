# Wingsuit — Floating Companion First: Stage A Audit & Architecture Design

- **Date:** 2026-12-30
- **Stage:** **Stage A (READ-ONLY Audit & Design — Zero Source Code Changes Made)**
- **Git Branch / HEAD:** `feat/gui-redesign` (`38ac5da9526aeee0e760e2156587b503c498efb2`)
- **Working Tree:** 53 modified/untracked items preserved untouched (zero resets, cleans, commits, pushes, or MSI builds).
- **Production App / Personal Config:** Untouched (`C:\Program Files\Wingsuit\bin\wingsuit-app.exe` and `config.toml` unmodified; zero secrets read or logged).

---

## 1. Existing Architecture Audit

| Component | Current File | Current Responsibility | Key Gap / Risk |
| --- | --- | --- | --- |
| Main Win32 host | `clients/windows/src/app/tray.rs` | Hosts `WingsuitTrayWindow` (`WS_POPUP \| WS_THICKFRAME \| WS_MINIMIZEBOX \| WS_MAXIMIZEBOX \| WS_SYSMENU`), tray icon, hotkeys, worker event loop, and owns both `webview` and optional `companion`. | `post_to_ui()` (`tray.rs:938`) **only** posts to `st.webview`, never `st.companion`. `set_shell_mode(Companion)` hides `hwnd` without syncing Companion state or resetting main `opaque_background`. |
| Companion Win32 host | `clients/windows/src/app/companion_win.rs` | Dedicated `WingsuitCompanionWindow` using `WS_EX_NOREDIRECTIONBITMAP \| WS_EX_TOOLWINDOW \| WS_EX_TOPMOST`, `D3D11CreateDevice`, `DCompositionCreateDevice`, and `ICoreWebView2CompositionController` (`DefaultBackgroundColor.A = 0`). | **Missing:** `WS_EX_NOACTIVATE`, `WM_DPICHANGED`, native right-click context menu, click-vs-drag `>=5px` disambiguation (opens Workspace only on `dblclick`), persisted `(x, y)`/monitor info. Uses a `40 ms` `SetTimer` cursor poll toggling `WS_EX_TRANSPARENT`. |
| Main WebView2 host | `clients/windows/src/app/webview.rs` | Embeds `ui.html`, `design-system.css`, `mascot.js`, `companion.js`, `audio-worklet.js` via `https://wingsuit.local/*`. Toggles `SetDefaultBackgroundColor` opaque for Workspace vs `A=0` for Pill/Voice/Drawer. | Calls `CreateCoreWebView2EnvironmentWithOptions(null, user_data, None, ...)` (`webview.rs:65`) — **no** `--autoplay-policy=no-user-gesture-required` flag, so `new AudioContext()` starts **`"suspended"`** until a user clicks! |
| UI & Audio Host | `clients/windows/src/app/ui.html` | Single 6,503-line HTML hosting **all** shells (`companion`, `pill`, `voice`, `drawer`, `workspace`), `AudioWorklet` mic capture (`createMicCaptureNode`), Wake/Barge-In VAD, PTT, and Live audio. | `isCompanionOnly` (`?mode=companion`, `ui.html:6492`) **never** sends `init`, never receives `bootstrap`/`UiEvent`s, and never starts `syncWakeListener()`. Mic indicator sets `state.wakeActive = true` even when `ctx.state === "suspended"`. |
| Mascot & Orchestrator | `clients/windows/src/app/ui/mascot.js`, `companion.js` | GPU-composited Bubble Mascot v2.1 (static SVG + dual DPR `<canvas>` + CSS transforms, 60 FPS, visibility-aware `rAF` pausing) and right-rail real-data renderer. | Tightly coupled to the single Bubble implementation; no pluggable Mascot Renderer registry/contract yet; no ephemeral auto-fading micro-feedback toast anchored beside the floating mascot; no explicit `wake` acknowledgment pop/chime state. |
| Worker, Intent, Guards | `clients/windows/src/app/worker.rs`, `intent.rs`, `win/speech_guard.rs`, `win/sapi_stt.rs`, `win/tts.rs` | `IntentFence`, `ContinuationQueue` (bounded/FIFO/TTL/fenced), `SpeechFeedbackGuard`, WinRT TTS (`33 ms` PCM RMS envelope), local SAPI daemon, Python STT daemon (`whisper-local`). | `WakeProbeAudio` (`worker.rs:2489`) **silently swallows** all `out.error` failures! Startup (`worker.rs:1208`) prewarms SAPI even when `stt` is `whisper-local`. |

---

## 2. Root-Cause Analysis

### A. Why Float Bubble Currently Renders a Large Black/Dark Rectangle
It is **NOT** just a CSS issue — it is **three compounding architectural defects**:

1. **Main window flips to `data-shell="companion"` while keeping its opaque swapchain background (`tray.rs:1317`, `ui.html:3043`):**
   - Clicking `Float Bubble` calls `setShellMode("companion")` on the **main** WebView (`1860×1140` / `1920×1200`), which sets `#app[data-shell="companion"]` **on the main window** before confirming `CompanionWindow::create()` succeeded.
   - If `D3D11CreateDevice` / `DCompositionCreateDevice` / `CreateCoreWebView2CompositionController` fails or lags, `ensure_companion()` returns `None`, leaving the **main** window visible at `1860×1140` with `SetDefaultBackgroundColor(A=255, R=5, G=11, B=31)` (opaque dark rectangle!) and the tiny mascot centered inside.
2. **Duplicate, unsynchronized WebView (`companion_win.rs:116`, `tray.rs:938`):**
   - `CompanionWindow` loads all 6,503 lines of `ui.html` starting with `<div id="app" data-shell="pill">` before JS flips `data-shell="companion"`, causing an initial non-transparent frame/flash.
   - `tray.rs::post_to_ui()` sends **all** `UiEvent`s exclusively to `st.webview`, so `CompanionWindow` never receives live state changes, TTS amplitude, speech errors, or config updates.
3. **Missing native desktop-companion polish:**
   - No `WS_EX_NOACTIVATE` (focus-stealing risk — must be added carefully so drag/click/context-menu still work!).
   - No `WM_DPICHANGED` handling on `WingsuitCompanionWindow`.
   - No persisted `(x, y)` coordinates or monitor affinity across launches.
   - No native Win32 right-click quick-action menu.

> **Safe fallback design:** Keep DirectComposition (`ICoreWebView2CompositionController` + `WS_EX_NOREDIRECTIONBITMAP`) as primary because it delivers true 32-bit per-pixel alpha with soft outer glow and zero color-key halo. Add an explicit startup/create error report (never silently fall back to showing `#app[data-shell="companion"]` inside an opaque `1860×1140` main window!).

### B. P0 Root-Cause: Why Wake Word (`"hey buddy"`) Does Not Work
Complete end-to-end trace (`config.toml` → `config.rs` → `webview.rs` → `ui.html` → `worker.rs` → `routing.rs` → STT backend):

| Step | Verified Finding | Status |
| --- | --- | --- |
| 1. Saved setting (`config.toml`) | Non-secret keys read: `stt = "whisper-local:whisper-1"`, `stt_language = "en"`, `wake_word_enabled = true`, `wake_phrase = "hey buddy"`, `wake_stay_hidden = true`, `speech_output = false`. | Loaded accurately |
| 2. Phrase parsing (`routing.rs:1514`) | `strip_wake_phrase()` normalizes and prioritizes configured `wake_phrase` (`"hey buddy"`) ahead of default aliases. | Correct |
| 3. **STT backend reachability (ROOT CAUSE #1 — FATAL)** | **`stt = "whisper-local:whisper-1"` requires a local server at `http://127.0.0.1:8178/v1`.** Live check: **ZERO** `python*`/`uvicorn*` processes running; **ZERO** listeners on ports `8000, 8080, 8178, 8765, 11434, 20128`. Every wake probe fails connection refused! | **BROKEN (FATAL)** |
| 4. **Silent error swallowing (ROOT CAUSE #2)** | `worker.rs:2489` returns silently on `out.error.is_some()` — zero log toast, zero indicator change, zero fallback offer to offline Windows SAPI! | **BROKEN** |
| 5. **WebView2 autoplay suspension (ROOT CAUSE #3)** | `webview.rs:65` passes `None` for environment options (no `--autoplay-policy=no-user-gesture-required`). `AudioContext` starts `"suspended"` until first user click, starving `AudioWorklet` of frames during hands-free launch. | **BROKEN** |
| 6. **Companion-mode audio orphan (ROOT CAUSE #4)** | `ui.html:6492` (`?mode=companion`) never sends `init` and never runs `syncWakeListener()`. If Workspace WebView is hidden/throttled, Companion has no wake listener of its own. | **BROKEN** |
| 7. **Deceptive mic indicator (ROOT CAUSE #5)** | `ui.html:5423` sets `state.wakeActive = true` even when `ctx.state === "suspended"` or when STT is unreachable. | **BROKEN** |
| 8. SAPI prewarm mismatch | `worker.rs:1208` prewarms SAPI when `wake_word_enabled` is true even though `whisper-local` never calls SAPI. | Minor waste |
| 9. Gemini Live standby check | Zero Gemini Live or cloud session is opened on launch or during local wake-word standby. | **Clean / Safe** |

**Key Architectural Insight (Stage D):**
Because `stt` is user-configured as `whisper-local:whisper-1` (which isn't running), Wingsuit **must NOT** silently mutate `config.toml` or silently open a cloud/Gemini Live session. Instead, Stage D should:
1. Pass `--autoplay-policy=no-user-gesture-required` in `webview.rs` (only when building the environment — safe, local, zero cloud impact).
2. Keep **ONE authoritative audio/wake listener owner** (the persistent hidden/visible main host WebView — OR a dedicated lightweight audio service only if testing proves Chromium still throttles hidden WebView2!).
3. Add **structured, audio-free diagnostic logging** across every stage (`config_loaded`, `mic_requested`, `mic_acquired`, `audiocontext_state`, `worklet_ready`, `vad_speech_start`, `wake_probe_sent`, `stt_backend`, `stt_result_or_error`, `wake_match`, `intent_dispatched`) — **zero raw audio, zero sensitive transcripts stored**.
4. Surface real, truthful wake/mic states (`listening`, `suspended`, `permission_denied`, `no_device`, `disconnected`, `stt_unreachable`, `disabled`) on the Companion dot/tooltip and Workspace Settings.
5. For **local wake-word standby** specifically: either use Windows' **100% offline local SAPI daemon** (already built and measured at `64.6 ms` warm command recognition with `"hey buddy"` grammar!) strictly for the **local wake-word trigger** when `whisper-local` is offline (keeping `whisper-local` for full dictation when running!), **OR** surface an unmistakable `"whisper-local server offline (port 8178) — start server or switch wake engine to offline Windows SAPI"` error with a one-click option. *(Never silently route audio to any cloud provider!)*

---

## 3. Target Authoritative Architecture & Lifecycle Diagram

```mermaid
flowchart TD
    Launch["Wingsuit Launch (wingsuit-app.exe)"] --> Life["Authoritative Lifecycle Manager (tray.rs)"]
    Life --> CompWin["COMPANION — Primary Surface\n(WingsuitCompanionWindow: DirectComposition alpha=0,\nWS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,\nsingle lightweight companion.html)"]
    Life --> WsWin["WORKSPACE — Secondary Control Center\n(WingsuitTrayWindow: full ui.html,\ncreated hidden or on-demand, hosts Settings/Workflows/History)"]
    Life --> Audio["Single Authoritative Wake & Audio Owner\n(never duplicated; obeys wake_word_enabled + mic consent)"]
    Life --> Worker["Existing Worker + IntentFence + ContinuationQueue\n+ SpeechFeedbackGuard + Credential Manager + Gate"]

    Audio -->|"state, rms, errors"| Life
    Worker -->|"UiEvent fan-out (broadcast)"| CompWin
    Worker -->|"UiEvent fan-out (broadcast)"| WsWin
    CompWin -->|"Left click (>=5px drag guard)"| WsWin
    CompWin -->|"Drag (>=5px)"| Move["Native Win32 Drag + Monitor Clamping + Persist (x,y)"]
    CompWin -->|"Right click"| Menu["Compact Native Menu:\nOpen Workspace | Mute/Unmute Mic |\nAlways-on-Top | Mascot | Quit"]
    WsWin -->|"Minimize / Close (pref)"| HideWs["Hide Workspace only\n(Companion & Wake stay alive)"]
    Menu -->|"Quit Wingsuit"| Quit["Clean shutdown: WebViews, Companion,\nPython worker, Audio, Tray icon"]
```

### Authoritative Lifecycle Rules
1. **Launch:** Opens **Companion** as the primary surface (zero blank black startup flash), and keeps **Workspace** hidden until requested (unless user preference opens Workspace too).
2. **Fan-out state:** `post_to_ui()` becomes a broadcast to **both** `st.webview` (Workspace) and `st.companion` (Companion), keeping state, mascot expression, live RMS, TTS amplitude, and errors 100% synchronized.
3. **Click vs. Drag:** On `CompanionWindow`, `< 5 px` pointer move + release = left-click (opens/focuses Workspace); `>= 5 px` = native Win32 drag across monitors with work-area clamping and `(x, y)` persistence.
4. **Right-click:** Native Win32 popup menu (zero focus-steal issues, crisp DPI scaling) with `Open Workspace`, `Mute / Unmute Mic`, `Always on Top`, `Switch Mascot`, `Quit Wingsuit`.
5. **Minimize / Close Workspace:** Never hides or terminates Companion or wake-word standby.
6. **Explicit Quit (Tray or Companion menu):** Cleanly destroys Companion, main WebView, Python worker, SAPI/TTS threads, and tray icon.
7. **Zero duplicates:** Single `CompanionWindow`, single Workspace `WebView`, single authoritative mic/wake pipeline.

---

## 4. Planned Incremental Stages & File Scope

| Stage | Scope | Files Planned | Verification Gate |
| --- | --- | --- | --- |
| **Stage A** *(Current)* | Read-only audit, root-cause diagnosis & architecture doc. | `docs/FLOATING_COMPANION_FIRST_IMPLEMENTATION.md` | **Complete (awaiting sign-off for Stage B)** |
| **Stage B** | Native transparent Companion window only (no audio changes): lightweight transparent boot (no flash), fix `tray.rs` fallback black window, `WS_EX_NOACTIVATE` safety test, `WM_DPICHANGED`, click-vs-drag `>=5px`, native right-click menu, persisted `(x, y)` + bounds clamp. | `companion_win.rs`, `tray.rs`, `config.rs`, `ui/companion.html` *(optional tiny shell)* or immediate `data-shell="companion"` fix in `ui.html`, `design-system.css` | Live Win32 transparency, click-through, drag, click-vs-drag, right-click menu, DPI tests, dev build |
| **Stage C** | Companion-first lifecycle: Companion primary on launch, `post_to_ui` fan-out to both surfaces, Workspace close/hide keeps Companion alive, clean Quit terminates all processes, tray menu dedup. | `tray.rs`, `ui.html`, `companion.js` | Repeated launches, open/hide/close Workspace, zero duplicate windows/WebViews, clean Quit |
| **Stage D** | P0 Wake-Word fix (smallest safe change): `--autoplay-policy=no-user-gesture-required`, structured audio-free diagnostics, truthful mic/STT error states, offline SAPI fallback **for local wake detection only** (or clear `whisper-local` offline notice — no cloud!), avoid SAPI prewarm mismatch. | `webview.rs`, `worker.rs`, `ui.html`, `sapi_stt.rs` | Automated unit + CDP tests + **real physical `"hey buddy"` mic test** |
| **Stage E** | Replaceable Mascot Renderer contract (`{ state, audioLevel, speakingLevel, size, theme, reducedMotion }`), Workspace picker/preview/reset, ephemeral auto-fading micro-feedback toast anchored beside mascot, wake "perk up" ripple + optional chime. | `ui/mascot.js`, `ui/companion.js`, `ui/design-system.css`, `ui.html` | Preview all 8 states, reduced-motion, light/dark wallpaper contrast, FPS check |
| **Stage F** | Full regression, real Windows acceptance, idle/active CPU/RAM/GPU measurements, update this doc with final results. | `docs/FLOATING_COMPANION_FIRST_IMPLEMENTATION.md` | All automated + physical checklist items honestly reported |

### Preserved Security & Safety Guarantees
- `IntentFence`, `ContinuationQueue`, `SpeechFeedbackGuard`, provider independence, OS Credential Manager, microphone consent gates, `default-deny` authorization, and zero raw-audio logging remain **100% intact**.
- Never start mic capture if `wake_word_enabled = false` or consent is missing.
- Never open Gemini Live or any cloud session during local wake-word standby.
- No MSI build, production change, or Git push/merge without explicit approval.

---

## 5. Stage A Gate Report
- **What changed:** Created `docs/FLOATING_COMPANION_FIRST_IMPLEMENTATION.md` only (zero source-code modifications).
- **What passed:** Full read-only source audit of `tray.rs`, `companion_win.rs`, `webview.rs`, `ui.html`, `companion.js`, `mascot.js`, `config.rs`, `routing.rs`, `stt.py`; verified live non-secret config (`stt = "whisper-local:whisper-1"`, `wake_word_enabled = true`, `wake_phrase = "hey buddy"`) and live local port/process state (0 listeners on `8178`/all local AI ports).
- **What failed (identified defects to fix in Stages B–D):**
  1. `Float Bubble` black window fallback/flash (`tray.rs:1317`, `ui.html:3043/6492`, unsynced `post_to_ui`).
  2. Wake word `"hey buddy"` dead because `whisper-local` port `8178` is offline + `worker.rs:2489` silently swallows errors + `webview.rs:65` lacks `--autoplay-policy=no-user-gesture-required` + `CompanionWindow` has no wake/init sync + deceptive `wakeActive` indicator.
- **What remains unverified:** Live DirectComposition transparency rendering on this machine (will be tested in Stage B) and physical microphone `"hey buddy"` activation (Stage D/F).
- **Safe to begin Stage B?** **YES** — root causes are concrete, minimal, and isolated. Ready to proceed with **Stage B** (native transparent Companion window only, zero audio changes) on your go-ahead.

---

## 6. Stage B Implementation & Verification Report (Complete)

**Scope obeyed:** Native transparent Companion window only. **Zero audio / wake-word edits.** No MSI built, production app untouched, personal `config.toml` preserved byte-for-byte (restored in test `finally` blocks), Git untouched.

### Files Changed in Stage B
- [companion_win.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/companion_win.rs):
  - `WNDCLASSEXW` with `NULL` `hbrBackground` + `WM_ERASEBKGND => 1` (zero flash).
  - Hidden until `CompanionReady` (`mark_ready()`) with `750 ms` fallback timer.
  - Extended styles: `WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | (WS_EX_TOPMOST)` with `SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA)` + `WM_MOUSEACTIVATE => MA_NOACTIVATE`.
  - Dynamic hit-zone `WS_EX_TRANSPARENT` toggle (never global) so transparent corners pass real cross-process clicks to underlying windows while keeping DirectComposition outer glow unclipped.
  - Native `>= 5 px` DPI-scaled click-vs-drag disambiguation (`WM_LBUTTONDOWN`/`WM_MOUSEMOVE`/`WM_LBUTTONUP`/`WM_CAPTURECHANGED`): `< 5 px` opens Workspace; `>= 5 px` drags smoothly across monitors without stealing focus, clamps to nearest monitor `MONITORINFO.rcWork` (`MONITOR_DEFAULTTONEAREST`), and persists `(x, y)`.
  - `WM_DPICHANGED` handling using Windows' suggested `RECT`.
  - Native Win32 right-click context menu (`Open Workspace`, `✓ Always on Top`, disabled `Mute / Unmute Mic (Stage D)`, `Quit Wingsuit`) with `SetForegroundWindow` before `TrackPopupMenu` + `PostMessage(WM_NULL)` after.
  - RAII `HwndCleanup` guard preventing leaked `HWND` on init failure; removed unused `DEFAULT_W`/`DEFAULT_H`.
  - Added unit test `drag_threshold_disambiguates_clean_click_from_drag`.
- [tray.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/tray.rs):
  - **Root-cause deadlock fixed:** Deferred `CompanionWindow::create()` out of `WebMessageReceived` via `WM_APP_SHOW_COMPANION` (previously calling `wait_for_async_operation` re-entrantly inside `WebMessageReceived` deadlocked `CreateCoreWebView2CompositionController` at hidden `(0, 0, 208, 212)`!).
  - Added `HostAction::CompanionReady` to hide main Workspace only after Companion paints its first transparent frame (zero blink), and never hides/alters main Workspace if creation fails (logs `error_toast` + `stderr`).
  - Wired `CompanionHooks` (`open_workspace`, `toggle_top`, `quit`, `pos_changed`) and persisted `companion_x`, `companion_y`, `companion_size`.
- [config.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/config.rs) — Added optional `companion_x`, `companion_y`, and `companion_size` (`96..=240`) under `[windows_ui]`, preserving all unrelated TOML sections and comments.
- [worker.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/worker.rs) — Only preserved `prev_cfg.companion_x`, `prev_cfg.companion_y`, `prev_cfg.companion_size` in the `SaveSettings` struct literal (zero audio/wake logic changed).
- [ui.html](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/ui.html) — Pre-paint `data-shell="companion"` lock before first CSS frame, `companion_ready` IPC after two `rAF`s, `requestFloatCompanion()` no longer flips main Workspace DOM to `companion` mode, skipped JS `bindDragRegion` on standalone `CompanionWindow`.
- [design-system.css](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/ui/design-system.css) — Added soft ambient multi-layer `drop-shadow` halo on `.companion-shell .wb-core-svg` for legibility over both pure-white and pure-black windows.

### Win32 / WebView2 Quirks Found & Fixed During Live Testing
1. **Re-entrant `WebMessageReceived` deadlock:** Creating `ICoreWebView2CompositionController` inside `WebMessageReceived` hung silently with `compH` stuck hidden at `(0, 0, 208, 212)`. Fixed by deferring via `PostMessageW(WM_APP_SHOW_COMPANION)`.
2. **`WS_EX_NOREDIRECTIONBITMAP` cross-process click-through:** Without `WS_EX_LAYERED` + `LWA_ALPHA`, `WindowFromPoint` returned `compH` even when `WS_EX_TRANSPARENT` was set. Adding `WS_EX_LAYERED` + `SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA)` fixed cross-process OS click-through while preserving DirectComposition 32-bit alpha and soft glow.

### Stage B Automated & Live Windows Verification Results
- **Rust unit tests** (`cargo test -p wingsuit-windows --lib -- companion_win config hit_test webview window_ctl`): **`15 passed; 0 failed`**.
- **Dev build** (`cargo build -p wingsuit-windows --bin wingsuit-app`): **Clean** (`0` errors, `0` crate warnings; `14.02s`).
- **Live Win32 over pure-white & pure-black windows** (`test_stage_b.ps1`, `144 DPI / 150%`):
  - `COMP_OPEN`: `vis=True`, `mainVis=False`, `size=312×318` (208×212 logical scaled cleanly to 1.5× DPI).
  - `COMP_STYLES`: `topmost=True`, `toolwin=True`, `noactivate=True`, `noredirbitmap=True`.
  - `WHITE_CORNER_PX`: **`R=255 G=255 B=255`** (zero black box, zero fringe, soft halo visible on both white and black backdrops).
  - `CLICK_THROUGH_CORNER`: `backdropClicksBefore=0 after=1` (real WinForms click registered right through the transparent corner!).
  - `ct_check.ps1` `WindowFromPoint`: `CORNER: exTrans=True hitComp=False` (hits underlying window) / `ORB: exTrans=False hitComp=True` (hits companion).
  - `DRAG_TO_CENTER`: moved cleanly `(1578,852) → (744,347)`, `mainVis=False`, **`fgPreserved=True`** (did not steal foreground focus!).
  - Right-click menu (`companion_menu.png`): displayed `Open Workspace`, `✓ Always on Top`, disabled `Mute / Unmute Mic (Stage D)`, `Quit Wingsuit`; dismissed cleanly on outside click.
  - `CLICK_OPENS_WORKSPACE`: clean `< 5 px` left-click opened Workspace (`mainVis=True`, `compVis=False`).

### Flag for Stage D — `whisper-local` on Port `8178`
- **Confirmed:** Wingsuit does **NOT** auto-spawn `scripts/whisper_local_server.py` anywhere in Rust or Python (`config.rs:17` only defines `DEFAULT_WHISPER_LOCAL_BASE_URL = "http://127.0.0.1:8178/v1"`). We will address this cleanly in Stage D (either auto-starting it opt-in / using offline Windows SAPI for local wake standby / surfacing an unmistakable offline status).

### Stage B Gate Report
- **What passed:** Native transparent DirectComposition Companion window, zero black box, zero pill flash, white+black halo contrast, real cross-process click-through, `>= 5 px` click-vs-drag, non-focus-stealing `WS_EX_NOACTIVATE` + `MA_NOACTIVATE`, native right-click menu + dismissal, always-on-top, `(x, y)`/size persistence with `rcWork` clamp, `WM_DPICHANGED` handler, dev build & 15 unit tests.
- **What remains unverified:** Physical mixed-DPI dual-monitor drag (single monitor attached) and all audio/wake-word fixes (deferred strictly to Stage D).
- **Safe to begin Stage C?** **YES** — ready for **Stage C** (Companion-first launch lifecycle, `post_to_ui` fan-out to both Companion & Workspace, Workspace hide/close keeping Companion alive, clean Quit, tray menu dedup) on your confirmation.

---

## 7. Stage C — Companion-First Lifecycle & Zero Startup Flash

### Root Causes Fixed in Stage C
1. **~2s empty black Pill bar on launch (User Pic 3):** `tray.rs::run()` previously called `resize_window(hwnd, PILL_W, PILL_H); show_window(hwnd);` immediately before WebView2 painted, and `ui.html` posted `set_mode: "workspace"` on load. Stage C keeps `WingsuitTrayWindow` hidden on startup (`SW_HIDE`), boots directly into `ShellMode::Companion` via `WM_APP_SHOW_COMPANION`, and initializes the hidden Workspace DOM with `setShellMode("workspace", { skipPost: true })`.
2. **Giant black rectangle on `Float Bubble` (User Pic 1):** Confirmed the user had launched the **old installed `0.3.3`** rather than the Stage B/C dev binary (`D:\Temp\Projects\Wingsuit\clients\target\debug\wingsuit-app.exe`). The dev binary uses the native DirectComposition `CompanionWindow` with zero black rectangle.
3. **Companion hidden behind Workspace after click:** Because both windows carry `WS_EX_TOPMOST`, `SetForegroundWindow(main_hwnd)` promoted Workspace to the top of the topmost band, burying the Companion. Fixed with `CompanionWindow::raise_no_activate()` called right after `SetForegroundWindow(hwnd)` in `tray.rs::show_window()`.
4. **Premature `READY_FALLBACK_TIMER_ID` reveal (`750ms`):** On cold startup the 750ms timer fired before `mark_ready()` painted the first transparent frame, briefly exposing an empty HWND before the orb appeared. Raised `READY_FALLBACK_MS` to `4000ms` and tracked `is_shown` inside `CompanionComState` as the single source of truth for `is_visible()`.

### Files Changed in Stage C
- [tray.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/tray.rs):
  - Companion-first launch: initial `shell_mode: ShellMode::Companion`, `logical_w`/`logical_h` set to saved Workspace dims, `companion_w`/`companion_h` initialized from saved `companion_size`, zero `show_window(hwnd)` on boot; added `set_shell_mode_companion_or_fallback()` so if Companion init ever fails, Workspace opens safely instead of leaving the app invisible.
  - Persistent two-surface lifecycle: removed `comp.hide()` from `hide_window()` and `set_shell_mode(Workspace/Voice/Drawer/Pill)` so Companion remains visible and alive while Workspace opens, minimizes, or closes.
  - `show_window()` calls `comp.raise_no_activate()` after `SetForegroundWindow(hwnd)` so Companion stays visibly floating above Workspace without stealing focus.
  - Event fan-out helper `post_to_companion()` keeps Companion synced on `BrainState`, `SpeechStateChanged`, `SpeechAmplitude`, `TaskStarted`, `TaskFinished`, `ConfirmNeeded`, `DisclosureNeeded`, `ErrorToast`, and `HotkeysStatusUpdated` (without sending Workspace-only navigation/mode payloads to Companion).
  - Deduplicated, state-synced Tray menu: `Open Workspace` / `Hide Workspace`, `Show Companion` / `Hide Companion` (new `toggle_companion()` helper), `Bubble Mouse Pass-Through`, `Voice Command...`, `Stop Current Task`, `Settings...`, `Task History...`, `Quit Wingsuit` (added `PostMessageW(WM_NULL)` dismissal fix).
  - Updated `WM_HOTKEY (voice)`, `IDM_VOICE`, `DisclosureNeeded`, `ConfirmNeeded`, and `toggle_window` to open Workspace mode cleanly without collapsing to Pill.
  - Added `WM_NULL` import and removed unused `COMPANION_W`/`COMPANION_H` constants.
- [companion_win.rs](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/companion_win.rs):
  - Single source of truth `is_shown` inside `CompanionComState`; synced `SetIsVisible(true)`, `dcomp_device.Commit()`, `SetWindowPos`, and `sync_bounds` in `mark_ready()`, `reveal_now()`, and `READY_FALLBACK_TIMER_ID`.
  - Raised `READY_FALLBACK_MS` from `750ms` → `4000ms` so reveal normally waits cleanly for `mark_ready()`.
  - Added `raise_no_activate(&self)` (`HWND_TOPMOST` when `always_on_top`, else `HWND_TOP`, with `SWP_NOACTIVATE`).
- [ui.html](file:///d:/Temp/Projects/Wingsuit/clients/windows/src/app/ui.html):
  - Changed startup `!isCompanionOnly` call to `setShellMode("workspace", { skipPost: true })` so the hidden Workspace initializes without popping open on boot.
  - Renamed sidebar `Float Bubble` button to `Collapse to Bubble` (`title="Hide Workspace and return to the floating companion"`).
  - Changed top-right Workspace `X` (`btn-ws-quit`) to close Workspace back to Companion (`hide_to_tray`, `title="Close to Companion (keep Wingsuit running)"`); explicit full quit lives in Tray → `Quit Wingsuit` and Companion right-click → `Quit Wingsuit`.
  - Guarded `shell_mode_request` with `if (isCompanionOnly) break;` so Workspace mode switches never mutate the Companion DOM.

### Stage C Automated & Live Windows Verification Results
- **Rust unit tests** (`cargo test -p wingsuit-windows --lib -- companion_win config hit_test webview window_ctl`): **`15 passed; 0 failed`**.
- **Dev build** (`cargo build -p wingsuit-windows --bin wingsuit-app`): **Clean** (`0` errors, `0` crate warnings; `17.41s`).
- **Live Win32 (`test_stage_c.ps1`, `144 DPI / 150%`):**
  - `LAUNCH_CHECK`: **`compFirstVisibleMs=2533`**, **`mainEverVisible=False`** (zero ~2s blank Pill bar flash!), `mainVis=False`, `compVis=True`, `mainCount=1`, `compCount=1`.
  - `mark_ready`: `[companion] mark_ready should_reveal=true already_shown=false` (clean first-frame reveal, fallback timer did not fire).
  - `CLICK_COMP_OPENS_WS`: `mainVis=True`, `compVis=True`, `dpi=144`, `wsRect=(30,30,1890,1170)` — Companion visibly floats above Workspace (`workspace_with_companion.png` visually inspected!).
  - `WS_CLOSE_X`: `mainVis=False`, `compVis=True`, `alive=True`.
  - `WS_MINIMIZE`: `mainVis=False`, `compVis=True`, `alive=True`.
  - `SIDEBAR_COLLAPSE`: `mainVis=False`, `compVis=True`, `alive=True`.
  - `NO_DUPLICATES`: `mainCount=1`, `compCount=1`, `procCount=1`.
  - `EXPLICIT_QUIT` (right-click Companion → `Quit Wingsuit`): `alive=False`, **`leftProcs=0`**.
  - `CONFIG_INTACT`: `True` (byte-for-byte SHA-256 verified).
- **Production & config safety:** `C:\Program Files\Wingsuit\bin\wingsuit-app.exe` and personal `config.toml` untouched. No MSI built or installed.

### Post-Stage C Hotfix — Multi-Click Shell Lock (`ui.html`)
- **Root cause:** Clicking multiple times on the Companion fired `dblclick` inside the Companion WebView2 DOM, calling `setView("home")` → `setShellMode("workspace")`, which morphed the `208×212` `WingsuitCompanionWindow` into the Workspace UI (`LIVE · Idle` / `Pill` / `-` / `□` / `X`).
- **Fix:** Hoisted `isCompanionOnly` to the top of the `ui.html` IIFE and locked `setShellMode()`, `setView()`, `compOrbHit` `dblclick`, `disclosure_needed`, and `confirm_needed` so the standalone Companion window can **never** switch its own DOM out of `data-shell="companion"` (Workspace requests forward via IPC to the real full Workspace window).
- **Verified live** (`test_multiclick.ps1`): rapid triple-click opens full Workspace (`mainVis=True compVis=True`); closing Workspace returns to the intact transparent floating bubble (`mainVis=False compVis=True`, `companion_after_multiclick.png`).

### Stage C Gate Report
- **What passed:** Companion-first flash-free launch, `mark_ready` first-frame reveal, click-to-open Workspace keeping Companion visibly floating on top, close (`X`) / minimize (`-`) / `Collapse to Bubble` all returning cleanly to Companion, duplicate prevention, clean explicit Quit (`leftProcs=0`), state-synced deduplicated tray menu, unit tests & dev build.
- **What remains unverified:** Physical mixed-DPI multi-monitor drag (single display attached) and all audio/wake-word fixes (Stage D).
- **Safe to begin Stage D?** **YES** — ready for **Stage D** (P0 `"hey buddy"` wake-word fix: `--autoplay-policy=no-user-gesture-required`, truthful mic/STT error states, audio-free structured diagnostics, handling offline `whisper-local` port `8178` without silent cloud fallback, and skipping mismatched SAPI prewarm) on your confirmation.

---

## 8. Phase 1 — Single-Instance Lock, Worker Self-Init & Native Rust WASAPI Wake Pipeline

- **Date:** 2027-01-01
- **Status:** Automated tests + live Windows process/WASAPI/whisper-local verification **PASSED**; physical human-voice mic checks listed below for user sign-off.
- **Constraints honored:** ZERO new crates added (`Cargo.toml` completely untouched in this phase); `faster-whisper`/`onnxruntime` NOT bundled into the base MSI; `config.toml` SHA-256 unchanged; zero raw audio persisted or logged; zero cloud STT silent fallback; zero Gemini Live session opened on boot; production install (`C:\Program Files\Wingsuit`) and MSI untouched.

### Files Added / Modified
1. **`clients/windows/src/win/mic_capture.rs` (NEW)** — `AudioInput` trait, `WakeAudioState` (`Disabled`, `Starting`, `StandbyListening`, `ActiveCapture`, `Processing`, `Muted`, `PermissionDenied`, `NoDevice`, `DeviceDisconnected`, `AudioInitError`, `EngineUnavailable`), `AdaptiveEnergyVad` (adaptive noise floor, 80 ms onset, 320 ms pre-roll, 580 ms / 920 ms silence endpoints, 8 s cap, 120 ms TTS barge-in), throttled ~27.7 Hz RMS emission, linear downmix/resampler fallback, and real `WasapiAudioInput` (`eCapture`/`eConsole`, `AUTOCONVERTPCM` with `GetMixFormat` fallback, clean `close()` releasing Windows mic-in-use indicator, `AUDCLNT_E_DEVICE_INVALIDATED` reconnect backoff, `E_ACCESSDENIED` / `ERROR_NOT_FOUND` mapping).
2. **`clients/windows/src/win/whisper_supervisor.rs` (NEW)** — Loopback-only (`127.0.0.1` / `localhost`) supervisor for `scripts/whisper_local_server.py`. Reuses `win::http::shared_session(true)` for `GET /health`, spawns hidden from available local runtime (`.venv`, `WINGSUIT_WHISPER_PYTHON`, `WINGSUIT_PYTHON`), polls with bounded backoff up to 30 s, surfaces actionable errors without silent cloud billing, and terminates the full venv process tree (`taskkill /PID <pid> /T /F`) on Quit.
3. **`clients/windows/src/win/mod.rs`** — Registered `mic_capture` and `whisper_supervisor`.
4. **`clients/windows/src/win/sapi_stt.rs`** — Added strict read timeouts (`12 s` startup, `8 s` grammar, `6 s` recognize) via dedicated stdout reader thread + `mpsc::recv_timeout`, captured `stderr` into bounded diagnostics buffer, and surfaced grammar write/parse failures instead of hanging or swallowing errors.
5. **`scripts/whisper_local_server.py`** — Tracked `_WARMUP_ERROR` and `_VAD_ERROR`; `/health` now returns HTTP `503` with `ok: false, ready: false, error: ...` when warmup fails.
6. **`clients/windows/src/app/worker.rs`** — Self-bootstraps backend directly on `worker::spawn()` (idempotent `UiCommand::Init` returns cached snapshot without re-running startup tasks); spawns the single authoritative native WASAPI `WakeController`; adds `resolve_standby_stt_spec()` (routes cloud STT wake standby to local SAPI with explicit warning, zero cloud quota); fixes `WakeProbeAudio` error swallowing; wires `SetWakeMuted` / `SetWakeSessionPaused`, `UiEvent::WakeAudioStateChanged`, `UiEvent::MicAmplitude`, `WakeTriggered.native_capture`, `SpeechFeedbackGuard`, `IntentFence`, `ContinuationQueue`, bare-wake `ActiveCapture`, and Live session pause/resume.
7. **`clients/windows/src/app/companion_win.rs`** — Replaced disabled `"Mute / Unmute Mic (Stage D)"` menu item with live toggling `"Mute Mic"` / `"Unmute Mic"` (`MENU_TOGGLE_MUTE`, `on_toggle_mute`, `set_mic_muted()`).
8. **`clients/windows/src/app/tray.rs`** — Early named mutex `Local\WingsuitSingleInstanceMutex` with RAII `SingleInstanceGuard`, `FindWindowW` + `WM_APP_ACTIVATE_INSTANCE` handoff (default perks Companion; `--workspace` opens existing Workspace) and clean exit code `0`; `WM_DESTROY` calls `stop_wake_controller()` + `whisper_supervisor::shutdown()`; fans out `WakeAudioStateChanged`, `MicAmplitude`, and `WakeTriggered` to `post_to_companion()`; wires `on_toggle_mute`.
9. **`clients/windows/src/app/ui.html`** — Disables duplicate WebView2 `syncWakeListener()` capture when `native_wake_active` is `true`; wires truthful `#wake-status-note`, `#brain-dot`, `mic_amplitude`, `companion_perk`, and keeps Voice Capsule hidden on native bare wake.

### Automated Verification Results
- `python -m py_compile scripts/whisper_local_server.py` → **exit 0**
- `cargo test -p wingsuit-windows --lib` → **`210 passed; 0 failed`** (`+8` new tests covering single-instance mutex handoff, `--workspace` arg parsing, `AdaptiveEnergyVad`, `FakeAudioInput` `PermissionDenied`/`DeviceDisconnected` recovery, stereo 48 kHz float → mono 16 kHz `i16` resampler, loopback/health parser in `whisper_supervisor`, and `wake_standby_never_silently_uses_cloud_stt`)
- `cargo build -p wingsuit-windows --bin wingsuit-app` → **0 errors, 0 crate warnings** (only pre-existing workspace `wingsuit-gate` warning)

### Real Windows Verification Results
1. **Single-instance & Companion-first launch (`verify_phase1.ps1`):**
   - `FIRST_LAUNCH: pid=24728 compFirstVisMs=2627 mainEverVis=False devProcCount=1 wins=WingsuitCompanionWindow:VIS,WingsuitTrayWindow:HID`
   - `SECOND_LAUNCH: exitCode=0 devProcCount=1 wins=WingsuitCompanionWindow:VIS,WingsuitTrayWindow:HID`
   - `THIRD_LAUNCH_WORKSPACE: exitCode=0 devProcCount=1 wins=WingsuitCompanionWindow:VIS,WingsuitTrayWindow:VIS`
   - `[timing] sapi_prewarm_ms=557` (ran before Workspace ever opened)
   - `[companion] mark_ready should_reveal=true already_shown=false`
   - `CONFIG_UNCHANGED: True`
2. **End-to-end `whisper-local` supervision, WASAPI standby & clean Quit (`verify_phase1_wasapi.ps1`):**
   - `STALE_WHISPER_BEFORE=0`
   - `[whisper-supervisor] starting D:\Temp\Projects\Wingsuit\.venv\Scripts\python.exe D:\Temp\Projects\Wingsuit\scripts\whisper_local_server.py on 127.0.0.1:8178`
   - `[whisper-supervisor] ready on http://127.0.0.1:8178/v1`
   - `PORT_8178_HEALTH: ok=True ready=True vad_ready=True err=`
   - `SAW_STANDBY_LISTENING=True elapsedMs=10115` (`[wake-audio] state=starting` → `[wake-audio] state=standby_listening` with Workspace still hidden!)
   - `GRACEFUL_QUIT: appExited=True leftWhisperProcs=0` (process-tree cleanup confirmed — zero orphaned Python workers after Quit)

### Manual Physical Microphone Tests Remaining (User Sign-Off)
1. Launch dev `wingsuit-app.exe` (Workspace closed) and confirm Windows mic-in-use icon lights up after `standby_listening`.
2. Speak `"hey buddy open notepad"` in one breath → confirm Notepad opens with Companion reaction and no mic click.
3. Speak bare `"hey buddy"` → confirm chime + Listening state on Companion, pause, then speak `"open calculator"` → confirm dispatch with Workspace still hidden.
4. Right-click Companion → click `Mute Mic` → confirm Windows mic-in-use indicator turns OFF; click `Unmute Mic` → confirm it resumes.
5. Set `wake_word_enabled = false` in Workspace settings → confirm mic-in-use indicator turns OFF and stays OFF.
6. Play TTS response and say `"stop"` / `"ruko"` → confirm instant barge-in cancellation.

- **Ready for Phase 2?** **YES** — awaiting confirmation before starting Phase 2 (Split `companion.html` + Lazy Workspace WebView).

---

## 9. Phase 2 — Standalone `companion.html`, Anchored Micro-Pill, Lazy Workspace WebView & Dual-Surface Lifecycle FSM

- **Date:** 2027-01-01
- **Status:** Automated unit tests + live Windows verification + screenshot inspection **PASSED**.
- **Constraints honored:** ZERO new crates in `Cargo.toml`; Phase 1 native WASAPI, `whisper-local` supervision, single-instance mutex, `IntentFence`, `ContinuationQueue`, `Esc×2` killswitch, 400 ms confirmation settle guard, Credential Manager, and default-deny gates preserved; personal `config.toml` SHA-256 unchanged; production install & MSI untouched; test scripts kept strictly in scratch directory.

### Files Added / Modified
1. **`clients/windows/src/app/ui/companion.html` (NEW)** — Lightweight standalone Companion shell loading ONLY `/ui/mascot.js` (zero Workspace DOM, zero `ui.html` or `design-system.css` overhead). Implements:
   - Subtle ambient contrast halo for light/dark windows.
   - Simplified **2-button hover bar** (`Mic / Mute` reflecting truthful `WakeAudioState`, `Quick Type` 1-line input). Removed redundant `#comp-btn-open`, `#comp-btn-size`, `#comp-btn-snap`, and misrouted `#comp-btn-hide`.
   - Updated orb tooltip: `"Click to open Workspace · Drag to move · Right-click for menu"`.
   - **Anchored frosted-glass ephemeral micro-pill** supporting `listening` (live `mic_amplitude` waveform + cancel), `working` (status + Stop), `toast`/`speaking`/`success` (auto-fade), `confirm` (Allow/Deny + 60 s countdown + 400 ms settle guard), `quick_type` (`Enter` submits, `Esc` closes), and `error` (amber `WakeAudioState` note + Settings → Voice link).
   - Visibility-aware rAF pause (`document.hidden`) and `prefers-reduced-motion` support.
2. **`clients/windows/src/app/ui/mascot.js`** — Fixed missing closing `}` after `contain: layout style;` in `injectStylesOnce()` AND moved `.wb-badge`, `.wb-mascot[data-state=...] .wb-badge-*`, and `.wb-eyes-layer` visibility rules directly into `mascot.js` so standalone `companion.html` renders cleanly without `design-system.css` (caught via live screenshot inspection).
3. **`clients/windows/src/app/webview.rs`** — Hoisted `create_shared_environment()`, added `WebViewHost::create_with_env()`, registered `https://wingsuit.local/companion.html` in `embedded_asset()` and `is_embedded_origin_uri()`.
4. **`clients/windows/src/app/companion_win.rs`** — Switched URL to `https://wingsuit.local/companion.html`; added pure orb-anchor geometry (`compute_pill_window_rect`, `PillSide`, `PillLayout`) guaranteeing `win_x + orb_offset_x == orb_x` on left/right monitor flips; added `snap_rect_to_edges()` wired directly into `WM_LBUTTONUP` drag end; updated dynamic click-through (`is_point_in_companion_surface`) to cover shifted orb + hover bar + visible micro-pill; updated native right-click menu (`Open Workspace`, `Mute Mic`/`Unmute Mic`, `Always on Top`, `Reset Orb Position`, `Hide Companion`, `Quit Wingsuit`).
5. **`clients/windows/src/app/tray.rs`** — Added authoritative Dual-Surface Lifecycle FSM (`LifecycleState`, `LifecycleEvent`, `apply_lifecycle_event`); hoisted `webview_env: ICoreWebView2Environment` into `AppState`; kept `st.webview = None` at boot with lazy `ensure_workspace_webview()`; added deduplicating `pending_ui_events` queue (`push_pending_ui_event`) flushed on `workspace_ready` (2 s safety fallback); replaced black `WM_ERASEBKGND` brush with theme-matched `RGB(5,11,31)` / `RGB(238,244,255)`; redirected `Ctrl+Alt+V` & Tray `Voice Command...` directly to Companion `ActiveCapture` (no Workspace popup); wired real `Hide Companion` & `Reset Orb Position`; expanded `post_to_companion()` fan-out to all 16 required events.
6. **`clients/windows/src/app/ui.html`** — Hid retired legacy `#btn-collapse` (`Pill`) button; emitted `workspace_ready` via `setTimeout(..., 0)` (fixed Chromium `SW_HIDE` `rAF` throttling caught on first live run); skipped `#pill-inline-toast` churn when Workspace is hidden.

### Automated Verification Results
- `cargo test -p wingsuit-windows --lib` → **`214 passed; 0 failed`** (`+4` new tests: `lifecycle_fsm_enforces_companion_first_dual_surface_rules`, `pending_ui_event_queue_dedupes_navigate_intents_without_dropping_latest`, `orb_anchor_micro_pill_flips_cleanly_without_shifting_orb`, `magnetic_edge_snap_snaps_within_threshold_and_respects_work_area`).
- `cargo build -p wingsuit-windows --bin wingsuit-app` → **0 errors, 0 crate warnings**.

### Measured Before / After (Live Windows, 150% DPI)
| Metric | Phase 1 (Eager Workspace WebView) | Phase 2 (Split `companion.html` + Lazy Workspace) | Delta / Notes |
| --- | ---: | ---: | --- |
| `wsCreatedAtBoot` | `true` | **`false`** | Workspace DOM/WebView not created until opened |
| Boot `msedgewebview2.exe` processes | `7` | **`6`** | `-1` Chromium renderer process at boot |
| Boot `msedgewebview2.exe` Working Set | `424.32 MB` *(baseline)* / `458–465 MB` *(with WS open)* | **`363.09–363.40 MB`** | **`-94.7 to -97.1 MB` RAM saved at boot** |
| `compFirstVisMs` | `2,627 ms` | **`2,616 ms`** *(run 1)* / `3,456 ms` *(run 2 under rebuild load)* | Matches Phase 1 cold WebView2 env init |
| Micro-pill flip orb-anchor check | N/A | Boot `1052,568,208x212` → Left-flip `1140,852,750x318` (phys px @150%) | Exact pixel-invariant anchor (`1578-438=1140`) |
| Voice command (`IDM_VOICE` / `Ctrl+Alt+V`) | Popped Workspace | Workspace stayed **`HID`** | Triggers Companion directly |
| `Hide Companion` (`IDM_COMPANION`) | N/A | Companion **`HID`**, Workspace **`HID`** | Independent toggle verified |
| Lazy Workspace open (`IDM_SETTINGS`) | Already loaded | `wsCreatedNow=True`, `VIS:30,30,1860x1140`, `wvProcs=7` (`460.19 MB`) | Zero black flash; closes back to Companion |
| Graceful Quit (`WM_APP_QUIT`) | `exited=True`, `leftWhisperProcs=0` | **`exited=True`, `leftWhisperProcs=0`** | Clean tree shutdown verified |
| `config.toml` SHA-256 | Unchanged | **Unchanged (`True`)** | Zero personal config edits |

### Visual Captures Inspected
- `scratch/phase2/companion_boot.png` — True transparent floating bubble over dark UI, zero black rectangle, clean eyes/smile/orbit/sparkles after moving `.wb-badge`/`.wb-eyes-layer` CSS into `mascot.js`.
- `scratch/phase2/companion_micropill.png` — Frosted-glass Quick Command micro-pill flipped cleanly to the left with full readable placeholder (`Type a command · Enter to run`), orb pinned in place, 2-button hover bar (`Mic` + `Keyboard`) below.

### Bugs Caught & Fixed During Live Testing
1. **Hidden-window `rAF` stall:** First Phase 2 run kept `WingsuitTrayWindow` hidden past 2.5 s because Chromium pauses `requestAnimationFrame` on `SW_HIDE` windows. Switched `workspace_ready` to `setTimeout(..., 0)` + 2 s safety fallback timer.
2. **Missing standalone mascot CSS:** First screenshot showed all `.wb-badge-*` overlays and eye layers stacked because those rules only lived in `design-system.css`. Moved them into `mascot.js::injectStylesOnce()`.
3. **Quick Command placeholder clipping:** Tightened placeholder text and boosted micro-pill opacity (`0.94`) for legibility over code.

- **Ready for Phase 3?** **YES** — awaiting confirmation before starting Phase 3 (Control Center UI consolidation & audit bug cleanup).

---

## 10. Phase 3 — Control Center UI Consolidation, Replaceable Mascot Registry & Audit Bug/Hygiene Cleanup

- **Date:** 2027-01-01
- **Status:** Automated unit tests + zero-warning dev build + live Windows verification + visual screenshot inspection **PASSED**.
- **Constraints honored:** ZERO new crates in `Cargo.toml`; Phase 1 & Phase 2 invariants preserved (`Local\WingsuitSingleInstanceMutex`, native WASAPI capture + supervised `whisper-local:8178`, standalone `companion.html`, hoisted `ICoreWebView2Environment`, lazy Workspace WebView + pending queue, orb-anchor micro-pill, `IntentFence`, `ContinuationQueue`, `Esc×2` killswitch, 400 ms confirmation settle guard, Credential Manager, default-deny gates); personal `config.toml` SHA-256 unchanged (`DE8F81FACF209B6FFD1D803BFC4CAD74895CE844EC58F57C5C5C8B03A3BC55EB`); production install & MSI untouched; zero `verify_phase*.ps1` scripts in repo root.

### Files Modified
1. **`clients/windows/src/app/config.rs`** — Added `companion_mascot: String` (default `"wingsuit-orb"`), `companion_edge_snap: bool` (default `true`), `normalize_companion_mascot()`, fixed `normalize_theme()` to preserve `"oled"`, wired serde/TOML round-trip with backwards-compatible defaults, and added `oled_theme_and_companion_mascot_and_edge_snap_round_trip`.
2. **`clients/windows/src/routing.rs`** — Hardened `sanitize_url()` to reject `'&', '|', ';', '$', '(', ')'` (alongside quotes, backslashes, angle brackets, backticks, control chars, and whitespace) and added `sanitize_url_rejects_shell_metacharacters_and_keeps_normal_query_params`.
3. **`clients/windows/src/win/tts.rs`** — Added 10 s bounded timeouts to both WinRT polling loops (`SynthesizeTextToStreamAsync` and `DataReader::LoadAsync`).
4. **`clients/windows/src/app/worker.rs`** — Added `companion_size`, `companion_mascot`, `companion_edge_snap` to `SaveSettingsPayload`; added `needs_brain_restart()` (skips Python brain restart on pure UI/Companion edits); added `UiCommand::WhisperAction` + `UiEvent::WhisperStatusUpdated` + `UiEvent::CompanionPrefsUpdated`; removed orphaned `UiEvent::OverlayStatus`, `UiCommand::SpeakText`, `UiCommand::SetOverlayInteractive`; fixed stale `"Settings > Integrations"` strings → `"Settings > Safety & Privacy"`; added `save_settings_skips_brain_restart_on_ui_only_changes`.
5. **`clients/windows/src/app/tray.rs`** — Removed orphaned `HostAction::{ResizeWindow, OpenUrl, ShowCompanion}` and dead helpers (`resize_current_mode`, `open_url_safely`, unused `ShellExecuteW` and `w` imports, unused `h` binding); handled `UiEvent::CompanionPrefsUpdated` (resizes native Companion HWND, updates `edge_snap`, forwards to `companion.html`); handled `HostAction::SetMode("companion", Some(w), ..)` resizing native HWND & persisting `companion_size`; pushes initial `companion_prefs_updated` on `CompanionReady`.
6. **`clients/windows/src/app/ui/mascot.js`** — Added internal safe Mascot Renderer Registry (`REGISTRY`, `listRenderers`, `createById`) shipping 3 built-in renderers: `wingsuit-orb` (default expressive cyan bubble), `aurora-prism` (frosted geometric prism), and `ember-spark` (warm glowing core). All respect `state`, `audioLevel`, `speakingLevel`, `size`, `reducedMotion`, and visibility pause.
7. **`clients/windows/src/app/ui/companion.html`** — Wired live `companion_prefs_updated` handling (swaps mascot renderer, size, and reduced-motion live).
8. **`clients/windows/src/app/ui/companion.js`** — Fixed `#cfg-companion-size` slider passing `null` for `postFn` (now passes live `postFn` so native HWND resizes); removed misleading green `on` dot on Gmail tile (`status: "avail"`, tooltip `"Credentials stored · Live Gmail sync coming soon"`).
9. **`clients/windows/src/app/ui/design-system.css`** — Switched `.ws-shell-grid` to permanent 2-column layout (hid retired `.ws-right-rail`); added `.activity-summary-grid`, `.mascot-picker-grid`, `.mascot-card` styles; added missing `:root[data-theme="light"]`, `:root[data-theme="oled"]`, and `@media (prefers-color-scheme: light)` overrides.
10. **`clients/windows/src/app/ui.html`** — Consolidated sidebar to 5 sections (`Command`, `Workflows`, `Activity`, `PC Knowledge`, `Settings`; removed fake `#tab-integrations` and duplicate `#side-dark-toggle`); removed giant duplicate hero orb column; fixed `"Open YouTube"` suggested prompt, dynamic `Local Only` / `Hybrid Cloud` profile subtitle, and dynamic Live provider tag; merged Productivity & Today's Agenda summary strip into `Activity` (`#act-prod-pct`, `#act-prod-summary`, `#act-agenda-list`, `#act-prod-range`, `#act-sync-cal`); moved `#stab-routing` and `#stab-memory` cleanly into `PC Knowledge` with 3 sub-tabs (`Apps & Websites`, `App Notes`, `Session Memory` — removing duplicate `#notes-view-grid` and redirecting `setSettingsTab("routing"|"memory")` cleanly); consolidated Settings sidebar to 5 tabs (`AI Models & Keys`, `Voice & Wake`, `Companion & Look`, `Safety & Privacy`, `System & Startup`); added `whisper-local` Start/Restart/Stop buttons, `gemini-live:gemini-live-duplex-1` option, all 12 `window_ctl.rs` apps, honest `Reset Routing Rules` label, Mascot Picker grid + `Restore Default` + `Reset Companion Position`; aligned `#cfg-endpoint-pause` default to `700`; fixed starter workflows (`"drive"` → `"dry-run"`), startup mode (`"guide"` instead of silent `"drive"`), `quick_mode_switched` selector (`.seg button[data-mode]`), and `#btn-preview-close` clearing preview state.

### Automated Verification Results
- `cargo test --manifest-path 'd:\Temp\Projects\Wingsuit\clients\Cargo.toml' -p wingsuit-windows --lib` → **`217 passed; 0 failed`** (`+3` new Phase 3 unit tests: `oled_theme_and_companion_mascot_and_edge_snap_round_trip`, `sanitize_url_rejects_shell_metacharacters_and_keeps_normal_query_params`, `save_settings_skips_brain_restart_on_ui_only_changes`).
- `cargo build --manifest-path 'd:\Temp\Projects\Wingsuit\clients\Cargo.toml' -p wingsuit-windows --bin wingsuit-app` → **0 errors, 0 crate warnings** *(only the pre-existing unrelated workspace warning on `wingsuit-gate`)*.
- JS syntax check (`node --check` on `mascot.js` & `companion.js`, `vm.Script` on all inline `<script>` blocks in `ui.html` and `companion.html`) → **OK**.

### Live Windows Verification & Visual Inspection (150% DPI)
- `scratch/verify_phase3.ps1`:
  - `BOOT: compFirstVisMs=2747 mainEverVis=False wsCreatedAtBoot=False appMB=59.77 wvProcs=6 wvMB=358.41`
  - `OPEN_WS: wsCreatedNow=True wvProcs=7 wvMB=447.75 WingsuitTrayWindow:VIS:30,30,1860x1140`
  - UIA navigation: `NAV_ACTIVITY=True`, `NAV_PC_KNOWLEDGE=True`, `NAV_PK_NOTES=True`, `NAV_PK_MEMORY=True`, `NAV_SETTINGS=True`, `NAV_COMPANION_TAB=True`
  - `AFTER_CLOSE_WS: WingsuitTrayWindow:HID | WingsuitCompanionWindow:VIS`
  - `GRACEFUL_QUIT: exited=True leftWhisperProcs=0`
  - `CONFIG_UNCHANGED: True`
- Screenshots inspected:
  - `scratch/phase3/companion_boot.png` — Transparent floating bubble over dark UI, zero black rectangle.
  - `scratch/phase3/ws_command.png` — 5-tab sidebar, no permanent Right Rail, clean 2×2 prompt cards, `Guide` default, `Hybrid Cloud` chip, `Minimize to Orb`.
  - `scratch/phase3/ws_activity.png` — Productivity strip (`70% · 33 / 47 completed · 4m 9s run time · 0 saved workflows`), `Today's Agenda`, searchable Task History.
  - `scratch/phase3/ws_pcknowledge.png`, `ws_pcknowledge_notes.png`, `ws_pcknowledge_memory.png` — All 3 sub-tabs (`Apps & Websites`, `App Notes`, `Session Memory`) render cleanly with zero duplicate cards or orphaned panes.
  - `scratch/phase3/ws_settings_companion.png` — 5-tab Settings sidebar, Midnight Navy Aurora theme, Companion Size slider, Magnetic Edge Snap, Reduced Motion, and 3-card Mascot Picker (`Wingsuit Orb`, `Aurora Prism`, `Ember Spark`).
  - `scratch/phase3/mascots_3up.png` *(headless Edge preview)* — All 3 built-in renderers (`wingsuit-orb` idle, `aurora-prism` thinking, `ember-spark` listening) render cleanly with zero JS errors.

### Manual Sign-Off (Before MSI Build)
- **Physical hardware sign-off (2027-01-01): PASSED** — User verified physical mic wake-word (`"hey buddy"`), bare-wake follow-up, barge-in, mute/unmute, micro-pill, OLED/mascot/size persistence, and clean Quit on Windows hardware.
- Mixed-DPI multi-monitor drag test remains optional/hardware-dependent (single display attached in automated verification).
- **Note:** Production installation (`C:\Program Files\Wingsuit\bin\wingsuit-app.exe`) remains untouched pending explicit approval after MSI packaging and verification.
