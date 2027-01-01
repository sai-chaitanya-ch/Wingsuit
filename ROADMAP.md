# Wingsuit — Master Improvements Backlog, Architecture & UI Blueprint

> **LIVING BACKLOG REMINDER (MAINTAIN THIS FILE)**
> Whenever a new improvement idea, bug, benchmark, or user preference is discussed in any session:
> 1. **Add it here immediately** under the right batch with a status (`[ ]` Planned, `[~]` In Progress, `[x]` Done) and priority (`P0`–`P3`).
> 2. **Mark shipped items `[x]`** with the date, measured metrics, and primary file links.
> 3. **Never delete historical metrics** — append updated timings so speed/quality gains stay provable.
> 4. **Zero-cost & privacy-first default**: Prefer free/open-source/built-in Windows capabilities, keep personal data 100% local, and store secrets/credentials in Windows Credential Manager (never plaintext in `config.toml` or Git).

*Last updated: 2026-12-27*

---

## 0. Current Baseline (Already Built & Verified)

- [x] **Phase 1 — Local App & Website Routing Engine** (`clients/windows/src/routing.rs`, `win/routing.rs`)
  - Cached Windows app/browser discovery (`229` apps, `8` Chrome profiles, `0.68ms` reload).
  - Route matching (`0.30–0.54ms`) via `~/.wingsuit/routing_preferences.json`, explicit-over-default rules, compound commands (`"Open Brave, Open Chrome, Open Edge"`), filler stripping, active window reuse, fire-and-forget spawning.
- [x] **Phase 2 — Glassy Floating Minimalist UI** (`clients/windows/src/app/ui.html`, `webview.rs`, `tray.rs`)
  - 4 responsive shell modes: Floating Pill, Voice Capsule, Execution Drawer, Expanded Workspace.
  - `window.wingsuitRouting` bindings, App & Web Routing modal, App Discovery inspector, My Computer Memory, Double-Esc stop, DWM border/ghost-rect fixes, single unified Pill status dot, dynamic non-clipping Pill toast.
- [x] **Offline-First Command Voice STT (`windows-native:sapi`)** (`clients/windows/src/win/sapi_stt.rs`)
  - Warm PowerShell + `System.Speech.Recognition` dynamic `GrammarBuilder` (`37ms` steady-state, `0.99` confidence, zero cloud quota, zero HTTP 429).
  - Adaptive noise-floor VAD, `700ms` Balanced pause endpointing, wake-word (`"Hey Wingsuit"`), HTTP 429 exponential backoff + cloud warning banner.
- [x] **Existing Core Agent Infrastructure**
  - MCP server (`src/wingsuit/mcp/__init__.py`), safety gate (`src/wingsuit/safety/gate.py`), Private App isolation (`src/wingsuit/privacy.py`), password-*field* blackout (`clients/windows/src/win/capture.rs`), background UIA/PostMessage lane (`clients/windows/src/background.rs`), overlay software rasterizer (`clients/windows/src/overlay.rs`), `OpenAICompatibleProvider` (`src/wingsuit/providers/openai_compatible.py`), Gemini Live architecture (`docs/LIVE_MODE_ARCHITECTURE.md`).
- [x] **Test & Build Health**
  - `node --check` on `ui.html` → `JS_SYNTAX_OK`
  - Python provider tests (`test_providers.py`, `test_openrouter_reasoning.py`, `test_ollama_api_key_1276.py`) → `50 passed; 0 failed`
  - `cargo test --locked -p wingsuit-windows --lib` → `173 passed; 0 failed` (up from `165` → `+8` new tests)
  - Binary: `clients/target/debug/wingsuit-app.exe` *(note: older copies exist in `target/release/` and `C:\Program Files\Wingsuit\bin\`)*

---

## 1. Boot Automation & Priority Sequence Engine *(NEW — User Requested)*

> **Goal:** When the laptop boots, restarts, wakes from sleep, or Wingsuit launches, run user-defined preparation tasks automatically **in the exact priority order chosen by the user**.

### 1.1 Priority Sequence Runner & Dependency Orchestrator (`P0`)
- [x] *(2026-12-27)* Reorderable task queue (`#1`, `#2`, `#3`… via Up/Down controls) stored in `~/.wingsuit/startup_sequence.json` (`clients/windows/src/win/startup.rs`, Settings → `Startup, Wi-Fi & Mail`).
- [x] *(2026-12-27)* Each startup task defines: `enabled`, `priority`, `depends_on`, `timeout_sec`, `restart_on_crash`, `on_failure`.
- [x] *(2026-12-27)* Windows auto-start registration toggle (`HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run\Wingsuit` — no admin required).
- [~] Live startup progress card (`StartupStep` toast + status line shipped; dedicated animated drawer card planned in polish pass).

### 1.2 Auto Wi-Fi Detection & Captive Portal Auto-Login (`P0`)
- [x] *(2026-12-27)* **Step 1 — Detect Wi-Fi & Internet State**: `netsh wlan show interfaces` + Windows NCSI connectivity check (`clients/windows/src/win/wifi.rs`).
- [x] *(2026-12-27)* **Step 2 — Auto-Select Pre-Defined Wi-Fi**: iterates preferred SSID list in priority order (`netsh wlan connect name="<SSID>"`).
- [x] *(2026-12-27)* **Step 3 — Captive Portal Static URL Fallback**: opens static portal URL in chosen browser + profile (Brave / Chrome / Edge).
- [x] *(2026-12-27)* **Step 4 — Sequential Field-by-Field Autofill & Connect**: ordered `Text` / `Password` / `Button` / `WaitMs` builder in Settings with Tab counts, Enter toggle, and WinForms SendKeys escaping (CDP upgrade optional later for headless portals).
- [x] *(2026-12-27)* **Step 5 — Auto-Close Portal Tab**: verifies connectivity and sends `Ctrl+W` to close only the portal tab.
- [x] *(2026-12-27)* **Credential Storage**: `WIFI_PORTAL_PASSWORD` stored in Windows Credential Manager via allowlisted `creds::save_custom` / `read_custom` (`clients/windows/src/app/creds.rs`).

### 1.3 Auto-Run Boot Commands & Local Service Watchdog (`P0`)
- [x] *(2026-12-27)* Built-in templates: **OmniRoute (`:20128`)**, **Ollama (`:11434`)**, plus custom commands/scripts (`clients/windows/src/win/startup.rs`).
- [x] *(2026-12-27)* **Port/Health Check First**: TCP + HTTP `/v1/models` & `/api/tags` probe with latency (`ms`) before spawning — never starts duplicates.
- [x] *(2026-12-27)* **Silent Background Execution**: `CREATE_NO_WINDOW` with ring-buffered local log buffer, `Start` / `Stop` / `Stop All` controls.
- [ ] Auto-restart watchdog loop on crash + full log viewer drawer (next polish pass).

---

## 2. Custom APIs & Provider Excellence (`Ollama`, `OmniRoute`, `OpenRouter`)

- [x] *(2026-12-27)* **Fix OmniRoute Default URL Mismatch (`P0` Bugfix)**
  - Added **`omniroute`** as a first-class vendor alias in `src/wingsuit/providers/__init__.py`, `src/wingsuit/config.py`, `clients/windows/src/app/config.rs`, `creds.rs` (`OMNIROUTE_API_KEY`), `worker.rs`, and `ui.html`, defaulting to `http://localhost:20128/v1` (while `openai-compatible` keeps `http://localhost:8000/v1`).
- [~] **Live Model Discovery (`GET /v1/models`) & Connection Ping (`P0`)** — Existing `FetchCompatModels` + `TestProvider` wired to `omniroute`; Ollama `/api/tags` vision badge next.
- [ ] **Provider Fallback Chain (`P1`)**
  - Replace single-provider blip retry with a user-ordered fallback chain (e.g., `OmniRoute` → `OpenRouter` → `Ollama local`). Auto-failover on HTTP `429`, `502`, `503`, `504`, or connection refused.
- [ ] **Planner vs. Grounder Model Split (`P1`)** *(Agent-S pattern)*
  - Separate high-level reasoning model (`Planner`) from precise UI-clicking vision model (`Grounder` / Dexter / UI-TARS).
- [x] *(2026-12-27)* **Ollama Performance Tuning (`P1`)**
  - Sends `keep_alive: "10m"` in `src/wingsuit/providers/openai_compatible.py` so local VLMs stay warm in VRAM instead of cold-reloading.
- [ ] **Fast / Disable Reasoning Toggle for Custom Gateways (`P1`)**
  - Extend `OLLAMA_THINK_OFF` / OpenRouter `reasoning: { enabled: false }` pattern as an optional toggle for OmniRoute & custom OpenAI-compatible endpoints.
- [~] **OpenRouter Routing Options (`P2`)** — Added `http-referer: https://wingsuit.local` header in `src/wingsuit/providers/openrouter.py`; latency/price sort selector next.
- [ ] **LAN HTTP Hint (`P2`)**
  - Surface a clear inline hint when entering a non-loopback `http://` address explaining `WINGSUIT_ALLOW_CLEARTEXT_BASE_URL=1` vs. HTTPS.

---

## 3. Auto-Start Voice, Always-Ready Live Mode & Smart Media Pause *(NEW — User Requested)*

### 3.1 Fix Slow Auto-Run Voice Transcript (`P0`)
- [x] *(2026-12-27)* Pre-warm `SapiDaemon` asynchronously on `UiCommand::Init` (`clients/windows/src/win/sapi_stt.rs::prewarm`).
- [x] *(2026-12-27)* Added **`450ms` Ultra-Fast** endpointing preset in `ui.html` alongside `500 / 700 / 1200ms`.
- [x] *(2026-12-27)* Extended offline SAPI dynamic grammar with mode switching, PC quick controls, and agenda query phrases.
- [ ] Full stage-waterfall chart in History → Diagnostics.

### 3.2 Automatic Voice Activation from Boot / App Launch (`P0`)
- [ ] Auto-start Voice Listener (hands-free wake word / PTT-ready arming) automatically when Wingsuit launches (opt-in toggle default ON in Settings).
- [ ] Single click / hotkey (`Ctrl+Alt+V`) OR wake word (`"Hey Wingsuit"`) works immediately without opening the full window.
- [ ] Respect active TTS playback (auto-duck/pause mic capture during Wingsuit speech so it never triggers itself).

### 3.3 Two-Tier Always-On Screen Observation & Live Mode from Start (`P1`)
- [ ] **Important architectural rule (zero wasted quota!)**: Never blindly stream raw 1fps video to a paid cloud API 24/7 on boot. Use a **Two-Tier Observer**:
  - **Tier 1 — Local Free Observer (Auto-Starts on Boot, `$0`, 0 tokens, 100% private)**: Low-CPU active-window title + process watcher + local frame-diff detector (`< 1%` CPU). Tracks current app context, detects YouTube/fullscreen video playback, and prepares instant context snapshots locally.
  - **Tier 2 — AI Live Vision Observer (On-Demand / Consent-Gated)**: Connects Gemini Live (`docs/LIVE_MODE_ARCHITECTURE.md`) or configured Vision LLM automatically when invoked by voice/task/hotkey, and cleanly disconnects/pauses when idle or watching media.
- [ ] Reconcile `voice_stays_local()` guard so users can run **local offline SAPI for fast commands** while optionally invoking **Live Mode on demand** (with clear egress badge when cloud is active).

### 3.4 Voice-Controlled Automatic Mode Switching (`P1`)
- [x] *(2026-12-27)* Intercepts mode-switch phrases locally (`<1ms`, zero LLM) in `clients/windows/src/win/quick_ctl.rs`: `guide mode`, `drive mode`, `background mode`, `dry run`, `live mode`, `pause observing`, `resume observing`, `stop watching` → emits `QuickModeSwitched` / `ObservationState` to update the Pill chip live.

### 3.5 Smart Media / YouTube Pause & Auto-Resume (`P1`)
- [x] *(2026-12-27)* Detects YouTube / video playback commands (`should_pause_observation_for_media`), automatically pauses screen observation (`ObservationState { observing: false }`), and resumes on the next `WakeTriggered` event.
- [ ] Windows SMTC (`GlobalSystemMediaTransportControls`) background media detection for already-playing fullscreen video + audio ducking.

---

## 4. Google Mail & Calendar Personal Briefing *(NEW — User Requested)*

- [~] *(2026-12-27)* **Read-Only Google Calendar (Zero-GCP `.ics`) & Gmail Vault Slot** — Shipped `clients/windows/src/win/agenda.rs` with RFC 5545 `.ics` parsing, Meet/Zoom extraction, Credential Manager slots (`GOOGLE_CALENDAR_ICAL_URL`, `GMAIL_APP_PASSWORD`), voice queries (`"check my calendar"`, `"any reminders"`), and Settings UI card. Live Gmail IMAP inbox fetch & OAuth loopback pending.
  - Connect via Google OAuth 2.0 **Desktop Loopback Flow** (`gmail.readonly` + `calendar.readonly` scopes by default); tokens stored exclusively in **Windows Credential Manager**.
  - **Zero-GCP Free Alternative** *(optional)*: Support standard **IMAP (Gmail App Password)** + **Secret iCal `.ics` URL** for users who don't want to set up a Google Cloud Console project!
- [ ] **Smart Proactive Features**:
  - **Morning / Boot Digest Card**: Shows unread priority emails, today's calendar events, and upcoming reminders in a compact Home card.
  - **Voice Queries**: `"Hey Wingsuit, what's on my calendar today?"`, `"Any important emails?"`, `"What's my next reminder?"`
  - **Upcoming Event Nudges**: Optional local Windows toast reminder `10 min` before a meeting (with 1-click `Join Meet/Zoom` routed to the user's preferred browser!).
  - **Safety Boundary**: Sending/replying to emails or creating/deleting calendar events ALWAYS requires an inline amber **Approval Card** (never silent auto-send).
- [ ] **Local-First Caching**: Cache fetched headers/events briefly in `~/.wingsuit/agenda_cache.json` (zero cloud LLM upload unless the user explicitly asks to summarize/draft).

---

## 5. Parity Features from Skydive, OpenSky, FreeFall, Cua, UI-TARS & OmniParser

- [x] *(2026-12-27)* **Whole-Window Password-Manager & Auth Blackout (`P0`)** *(FreeFall)* — Added `is_sensitive_window()` in `clients/windows/src/win/capture.rs` masking full windows for Bitwarden, 1Password, KeePass/KeePassXC, Dashlane, LastPass, Enpass, Proton Pass, RoboForm, Credential Manager, and Windows Security before frames leave the machine or hit OCR.
- [ ] **Click-Through Live Guide Overlays (`P1`)** *(Skydive / OpenSky)* — Expose `overlay.rs` end-to-end with animated pointing arrows, spotlight rings, step callouts, and `WDA_EXCLUDEFROMCAPTURE`.
- [ ] **Browser CDP Background Control Lane (`P1`)** *(Cua Driver)* — Control Brave/Chrome/Edge tabs directly in background (modifier shortcuts, clicks, forms, YouTube/WhatsApp Web/captive portal login) without stealing focus or moving the physical mouse.
- [ ] **Full-Duplex Barge-In Steering (`P1`)** *(Skydive)* — Interrupt/redirect running actions mid-sentence while talking.
- [ ] **Hybrid Pixel-to-Token Grounding / Set-of-Mark (`P2`)** *(OmniParser V2)* — Optional local icon/control detector with numbered badges for Electron/canvas/game UIs.
- [ ] **Local Multi-Language Dictation Option (`P2`)** *(OpenSky / FreeFall)* — Optional 1-click downloadable `whisper.cpp` / `faster-whisper` / ONNX Parakeet model for offline dictation + Hindi/Hinglish.
- [ ] **"Watch Me Do It" Workflow Recorder (`P2`)** *(Cua / Shortcuts)* — Record user actions into reusable parameterized workflows.
- [ ] **Trajectory Replay & Model Eval Bench (`P2`)** *(UI-TARS / Cua Bench)* — Scrubbed step-by-step replay with redacted thumbnails + compare Ollama vs. OmniRoute vs. OpenRouter speed/accuracy.
- [ ] **Isolated Sandbox Mode (`P3`)** *(Cua Spaces / OmniTool)* — Optional isolated browser profile or Windows Sandbox execution target for untrusted tasks.

---

## 6. Un-Discussed FREE High-Value Improvements (Features, Metrics & Efficiency)

*Every item below costs **\$0** using built-in Windows APIs, Rust crates, or open-source local tooling:*

### Free Features
- [x] *(2026-12-27)* **Instant Zero-LLM PC Quick Controls (`< 5ms`)**: Voice/text commands in `clients/windows/src/win/quick_ctl.rs` for `volume up/down/mute/unmute`, `play/pause`, `next/previous track`, and `lock pc` (`rundll32.exe user32.dll,LockWorkStation`).
- [ ] **Audio Ducking While Listening**: Automatically lower YouTube/music volume to 15% via Windows Core Audio (`IAudioSessionControl2`) while Wingsuit is listening, and restore right after.
- [ ] **Smart Window Tiling & Workspace Presets**: `"Coding setup"` → opens VS Code left half, Terminal bottom-right, Brave docs right; `"Focus mode"` → minimizes distractions & enables DND.
- [ ] **Local Clipboard History & Smart Paste**: Ring buffer (text-only, password-manager excluded!) for `"paste my previous link"` / `"summarize what I just copied"`.
- [ ] **Active-App Context Profiles**: Auto-adapt quick actions/suggestions depending on foreground app (Excel, VS Code, Brave, WhatsApp).
- [ ] **Windows Notification Digest**: Optional WinRT notification listener so `"what did I miss?"` summarizes unread Slack/Teams/Mail toasts locally.
- [ ] **Portable Non-Secret Backup (Export/Import JSON)**: Backup/restore routing rules, workflows, startup priority sequence, and UI theme across PCs (secrets stay excluded in Credential Manager).
- [ ] **SQLite FTS5 Instant Local Search**: Unified fuzzy command palette (`Ctrl+Alt+Space`) searching apps, websites, workflows, history, calendar cache, and aliases in `< 2ms`.
- [ ] **Single-Binary Sync & Stale-Build Warning**: Detect when an older `wingsuit-app.exe` exists in `C:\Program Files\Wingsuit\bin\` or `target\release\` and alert once in Diagnostics.

### Free Metrics & Telemetry (100% Local — Never Uploaded)
- [ ] **Per-Command Latency Waterfall**: Track & chart `vad_ms`, `stt_ms`, `route_ms`, `llm_ttft_ms`, `action_ms`, `total_ms` with p50 / p95 rolling stats.
- [ ] **Tokens & "\$ Saved by Local Routing" Counter**: Aggregate `input_tokens` / `output_tokens` from `StreamTiming`, count local zero-LLM routes vs. cloud LLM calls, and display estimated monthly API savings.
- [ ] **Boot Readiness Score & Service Uptime**: Show total boot-to-ready seconds (Wi-Fi → Portal → OmniRoute → Ollama → Voice Ready) and watchdog restart counts.
- [ ] **Reliability Breakdown**: Success rate by provider/model, HTTP 429 count, and auto-failover saves.
- [ ] **Battery / CPU / RAM Guardrail Telemetry**: Automatically reduce Tier-1 frame-diff polling and skip heavy local models when on battery saver or >85% RAM/CPU.

### Free Efficiency Gains
- [ ] **Adaptive Screenshot Resolution & Region Zoom**: Low-res frame for planning, high-res crop around target region only for small clicks (**40–70% fewer vision tokens**).
- [ ] **Strict Frame-Diff Gating**: Skip duplicate cloud VLM calls when pixels didn't change after an action.
- [ ] **Local OCR-First Routing**: Answer text-reading questions via Windows OCR / UIA before ever sending a screenshot to a cloud VLM.
- [ ] **Pre-allocated Startup Parallelism**: Run independent startup tasks (e.g., `SapiDaemon` pre-warm + app cache load) concurrently with Wi-Fi check instead of waiting serially.

---

## 7. Theme, GUI & Feature Placement Blueprint ("Smoked Glass Aurora")

### Visual Theme System
- **Default Theme**: **Smoked Glass Aurora** (deep charcoal acrylic `rgba(12, 15, 22, 0.80)`, subtle warm coral-amber aurora radial glow behind active states, crisp `1px` specular inner hairline `rgba(255,255,255,0.09)`, `backdrop-filter: blur(28px) saturate(145%)`).
- **2 Additional Free Themes**: **Frosted Daylight** (clean translucent light glass for bright rooms) + **OLED Obsidian** (pure `#050608` low-power contrast mode).
- **Accent Semantics** (consistent everywhere):
  - **Wingsuit Coral (`#FF6A3D`)**: Primary actions, Run, Drive Mode.
  - **Signal Emerald (`#22C55E`)**: Ready, Local / `$0` Offline, Healthy Service, Privacy Safe.
  - **Electric Cyan (`#38BDF8`)**: Live Observing, Network/Wi-Fi, Browser CDP.
  - **Amber Gold (`#F59E0B`)**: Approval Required, Captive Portal Login, Paused for Media.
  - **Crimson (`#EF4444`)**: Stop / Emergency `Esc×2`, Error.
- **Typography**: `Segoe UI Variable` (UI) + `Cascadia Mono` (ports, paths, commands, `ms` metrics).
- **Micro-Motion** (respects `prefers-reduced-motion`): Single fluid state-dot morph, smooth Pill ↔ Capsule ↔ Drawer height transitions, subtle aurora breathing when listening, instant click feedback.

### Clean Top-Level Navigation (5 Tabs — Zero Clutter)
| Top Nav Tab | Purpose |
| :--- | :--- |
| **Home** | Calm centered command bar + single Mode/Scope chip + compact live cards: **Startup Status Strip** (only while booting/errors), **Today's Agenda** (Gmail/Calendar digest if connected), **Recent Activity** + collapsible **Diagnostics/Savings pill**. |
| **Automations** | Combines **Workflows** + **Boot & Priority Queue** (replaces hunting across scattered tabs) — drag/reorder `#1 Wi-Fi & Portal` → `#2 OmniRoute` → `#3 Ollama` → `#4 Voice Ready`, plus workspace presets & workflow recorder. |
| **Services** | Live **Control Deck** for local APIs & background daemons (OmniRoute `:20128`, Ollama `:11434`, LM Studio `:1234`, Whisper `:8178`), custom commands, live logs, CPU/RAM/VRAM pills, and one-click Start/Restart/Stop. |
| **History** | Date-grouped task log, **Trajectory Replay**, **Latency Waterfall**, **Token & \$ Saved Metrics**, filters (`Local` / `Cloud` / `Failed` / `Replay`), and confirmation-gated Clear History. |
| **Settings** | Clean 6-item sidebar (below). |

### Settings Sidebar Placement (6 Focused Sections)
1. **AI Providers & Routing** — Cloud / Ollama / LM Studio / **OmniRoute** / OpenRouter / OpenAI-Compatible tabs, live **Fetch Models**, **Ping (`ms`)**, **Fallback Chain**, **Planner vs. Grounder split**, Ollama `keep_alive`, Fast/No-Thinking toggle.
2. **Voice, Live & Modes** — STT engine (`Local Offline SAPI` top default + optional downloadable Whisper/Parakeet), auto-start on boot, wake word, pause endpointing (`450 / 700 / 1200ms`), **Audio Ducking**, **Auto Live Observation (Tier-1 local vs Tier-2 cloud)**, **Voice Mode Switching phrases**, **Auto-Pause on YouTube/Media**.
3. **Startup, Wi-Fi & Network** — Auto-start with Windows toggle, **Priority Queue**, **Preferred Wi-Fi SSIDs**, **Captive Portal Static URL + Browser/Profile picker + Sequential Field Builder** (Field `#1` → Field `#2` → Button → Auto-Close Tab, Credential Manager/DPAPI storage), link to boot commands.
4. **App & Web Routing** — Detected browsers & profiles, Website-to-Browser mappings, Installed App Discovery + Manual Path & Aliases, Workspace Tiling presets.
5. **Connected Accounts** — **Gmail & Google Calendar** (Read-only OAuth or free IMAP/iCal alternative), morning briefing schedule, meeting reminder lead time, `Join Meeting` browser rule.
6. **Appearance, Privacy & Safety** — Theme switcher (Smoked Glass Aurora / Frosted Daylight / OLED Obsidian), Glass opacity slider, Whole-Window Password-Manager Blackout list, `Private App` rules, **Local Memory & Backup Export/Import**, Reset controls.

### Persistent Floating Shell Placement
- **Floating Pill (`62px` slim)**: Single morphed status dot (`Ready` / `Wake` / `Observing` / `Media Paused` / `Busy` / `Error`) | Live mini-waveform | Input (`"Ask Wingsuit or speak…"`) | Compact **Mode + Scope** chip (click to switch, updates live on voice mode change) | Mic | Run | Expand.
- **Toast Expansion (`106px`)**: Compact single-line auto-dismiss notifications (e.g., `"Wi-Fi logged in · tab closed"`, `"Paused observing for YouTube"`, `"OmniRoute ready · 4ms"`, `"Meeting in 10m: Standup"`).
- **Execution Drawer (corner)**: Step timeline + inline amber Approval Card (for Drive/email send/destructive actions) + `Esc×2` stop pill.

---

## 8. Recommended Execution Order (Phased)

1. **Phase A — Quick Speed & API Wins**: Pre-warm `SapiDaemon` on boot + `450ms` endpointing preset + `omniroute` first-class vendor (`localhost:20128/v1`) + live `/v1/models` fetch & Ping + Ollama `keep_alive` + whole-window password-manager blackout.
2. **Phase B — Startup Priority Queue & Boot Services**: Reorderable `#1..#N` startup engine + Auto-Run background commands watchdog (`OmniRoute`, `Ollama`, custom scripts) + Windows auto-start toggle.
3. **Phase C — Auto Wi-Fi & Captive Portal Login**: Preferred SSID connect + portal detection/static URL fallback + browser/profile picker + sequential field-by-field autofill + auto-close tab (CDP-powered).
4. **Phase D — Voice-First Auto-Live & Media Pause**: Boot-time voice arming + Tier-1 local always-on observer + voice-driven mode switching + YouTube/SMTC auto-pause & wake resume + audio ducking.
5. **Phase E — Google Mail & Calendar Digest**: Read-only OAuth (or free IMAP/iCal) + morning card + voice queries + meeting toast reminders.
6. **Phase F — Smoked Glass Aurora UI Polish, Metrics & Phase 3 Overlays**: 5-tab IA, 3 themes, latency/savings dashboard, FTS5 search, PC quick controls, live Guide click-through overlays, and optional offline dictation.
