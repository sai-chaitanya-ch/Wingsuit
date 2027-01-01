# Wingsuit Live Mode Architecture (Task 5)

This document audits Wingsuit's existing real-time Live backend (`src/wingsuit/live/`), compares available provider APIs, and defines the architecture for **native Windows Live bidirectional voice + screen mode**.

---

## 1. Provider Capability Comparison

| Provider / Adapter | Source | Native Audio In/Out | Native Video Stream | Built-in Transcripts | Barge-In / Interrupt | Session Resumption | Tool Calling | Status / Decision |
|---|---|---|---|---|---|---|---|---|
| **Gemini Live (`gemini-live:gemini-live-1`)** | `src/wingsuit/live/gemini.py`, `src/wingsuit/providers/gemini_live.py` | **Yes** (16 kHz PCM16 in, resampled from 24 kHz; 24 kHz PCM16 out) | **Yes** (`realtimeInput`, ≤ 1 fps, `MEDIA_RESOLUTION_LOW`) | **Yes** (`inputTranscription`, `outputTranscription`) | **Yes** (`interrupted`, `toolCallCancellation`) | **Yes** (context window compression + 2 h resumption handles + GoAway rotation) | **Yes** (`toolCall` / `toolResponse`) | **Selected first provider** (same-vendor fallback: `gemini-live:gemini-4-live`) |
| **Gemini Live Interactions (`gemini-duplex:gemini-live-duplex-1`)** | `src/wingsuit/live/interactions.py` | Yes (full-duplex) | Yes | Yes | Client-side (`LiveAgent._barge_in`) | API-managed | Yes (non-blocking) | Secondary fallback/opt-in (less broadly available; falls back to `gemini-live:gemini-live-1`) |
| **OpenAI Realtime (`openai-realtime:gpt-realtime-2.1`)** | `src/wingsuit/live/openai.py` | **Yes** (24 kHz PCM16 in/out, server VAD) | **No** (still `input_image` items, `max_fps=0.5`, `burst_fps=2.5`, `keep_images=2`) | Yes (`gpt-4o-mini-transcribe` input) | Yes (`server_vad` `interrupt_response`) | Reconnect without video handle | Yes (`response.output_item.done`) | Not selected as first provider (lacks native video streaming; higher per-frame token cost) |
| **Qwen Omni (`qwen:*` / `dashscope:*`)** | `src/wingsuit/live/qwen.py` | Partial / adapter present | Image-based | Limited | Limited | Limited | Limited | Deferred |
| **OpenAI-compatible / Ollama / LM Studio / DeepSeek / Anthropic** | Chat/completions HTTP APIs | **No** | **No** | **No** | **No** | **No** | HTTP only | **Excluded from Live picker** (normal text/vision tasks only) |
| **Fake Live (`fake:fixture`)** | `src/wingsuit/live/fake.py` | Simulated | Simulated | Simulated | Simulated | Simulated | Simulated | Automated tests only (**never** exposed in production UI picker) |

### Why Gemini Live (`gemini-live:gemini-live-1`) First?
1. Already Wingsuit's `DEFAULT_LIVE` backend and thoroughly built (`GeminiLiveSession` handles context compression past 2 min, session resumption past 10 min, GoAway rotation, and 1 fps video pacing).
2. True continuous audio + video streaming over one authenticated WebSocket (`GEMINI_API_KEY` or `GOOGLE_API_KEY` stored in **Windows Credential Manager**, never exposed to WebView2).
3. Same-company automatic fallback (`gemini-live:gemini-4-live`) if quota/availability fails on `gemini-live-1`, without ever switching companies behind the user's back.
4. Built-in input/output transcripts and server-driven `interrupted` / `toolCallCancellation` barge-in.

---

## 2. Existing Protocol & Routing Audit

Existing wire contract (`protocol/wingsuit-protocol.v1.json`):
- **Binary media frames** (`>BdI` 13-byte header):
  - Kind `1` (`ScreenFrame`): Client → Brain JPEG screen frames.
  - Kind `2` (`AudioIn`): Client → Brain PCM16 24 kHz mono microphone chunks (`session.media()` routes directly to `self.live.feed_audio()` when `self.live` is active).
  - Kind `3` (`VoiceOut`): Brain → Client PCM16 24 kHz mono model voice chunks (`Client.voice_out`).
- **JSON events**:
  - Client → Brain: `live.start { provider?, speak? }`, `live.stop {}`, `input.text.append { text }`, `computer.input.nack { scope: "escape" }`.
  - Brain → Client: `live.state { on, provider?, fps?, audio_rate?, error? }`, `live.transcript { role, text, final? }`, `live.activity { who, active, interrupted? }`.
- **Capabilities**: `live`, `voice.out` (plus `ax.query`, `ax.elements`, `draw`).

### Gaps Identified & Closed in Task 5
1. **Rust protocol decoder (`clients/protocol/src/lib.rs`)**: `live.state`, `live.transcript`, and `live.activity` previously fell into `BrainEvent::Other(...)`. Task 5 decodes them into typed structs (`LiveState`, `LiveTranscript`, `LiveActivity`).
2. **Rust client session (`clients/core/src/session.rs`)**: Added `live_start()`, `live_stop()`, `send_audio_in()`, `send_live_text()`, and `CAPABILITY_LIVE` / `CAPABILITY_VOICE_OUT`.
3. **Brain mid-task steering (`src/wingsuit/server/session.py`, `src/wingsuit/live/agent.py`)**: `input.text.append` during an active Live session previously started a separate planner loop (`self.start()`). Task 5 routes typed input straight into `LiveAgent.send_user_text()` with `classify_steering()` so `"Wait."`, `"Don't click that."`, `"Explain what you're doing."`, `"Use the other button."`, `"Go back."`, `"Stop and show me first."`, and `"Continue."` interrupt/steer cleanly while keeping task context alive and preserving every safety gate.
4. **Windows Live session lifecycle (`clients/windows/src/app/worker.rs`)**: Dedicated Live session mode bridging WebView2 mic chunks (24 kHz PCM16, mute/unmute, barge-in cancel), adaptive screen observation (explicit opt-in consent, change-gated duplicate suppression, Private App scope respected, `WDA_EXCLUDEFROMCAPTURE` overlay exclusion), provider-native 24 kHz audio playback (no double-speaking with local WinRT TTS!), reconnect with bounded backoff, and clean shutdown.
5. **Kinetic Canopy Live UI (`clients/windows/src/app/ui.html`)**: Live entry point in the Home command dock, expandable Live panel displaying real event-driven states (`Connecting`, `Listening`, `Observing screen`, `Thinking`, `Speaking`, `Interrupted`, `Reconnecting`, `Stopped`, `Error`), live transcript, mic mute/unmute, screen observation toggle with explicit consent, text steering box, Stop Live button, and reconnect CTA.

---

## 3. Consent, Safety & Privacy Invariants

1. **Explicit egress disclosure** before connecting to Gemini Live (names `Google` as recipient via `disclosure.recipients` / `disclosure.recipient("gemini-live:...")`).
2. **Local-voice guard** (`voice_stays_local()` in `src/wingsuit/server/session.py`): refuses Live mode in code whenever `whisper-local` or an on-device STT model (`parakeet:v3`, `canary:180m-flash`, `whisper:*`) is configured.
3. **Separate screen-observation consent**: Starting Live voice does **not** silently stream the screen. Frame streaming starts only when the user explicitly enables screen observation and approves disclosure. Turning observation off stops frames immediately.
4. **Private App isolation**: When scoped to a Private App, only that bound window's frames (via `FrameGuard` + `CaptureScope::Private`) are sent — never full-screen fallback.
5. **Overlay self-exclusion**: Task 4's overlay uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`, so the Live model never sees its own guidance annotations or creates visual feedback loops.
6. **No credential leakage**: `GEMINI_API_KEY` / `GOOGLE_API_KEY` live exclusively in Windows Credential Manager and are passed to the Python brain subprocess environment; never exposed to WebView2 JS, logs, or history.
7. **No double-speaking**: When Live native audio (`voice_out`) is active (`speak: true`), local WinRT TTS is suppressed for Live replies. Local TTS serves as fallback only if provider audio is explicitly off/unavailable.
8. **Safety gates preserved**: Every Live `act` / `draw` tool call executes through the existing Wingsuit safety gate, Drive confirmation dialog (`#modal-confirm`), and `Esc×2` emergency stop (`computer.input.nack { scope: "escape" }` ends both acting tasks and the Live session).

---

## 4. Real Session State Machine

| State | Trigger (never faked) |
|---|---|
| `connecting` | User starts Live (`live.start` sent, awaiting `live.state { on: true }`) |
| `listening` | `live.state { on: true }` or `live.activity { who: "user", active: true }` |
| `observing` | Screen observation toggle ON + consent approved + frames streaming |
| `thinking` | User utterance ended (`live.activity { who: "user", active: false }` or steering text sent), awaiting model reply |
| `speaking` | Binary `VoiceOut` audio chunk received / playing |
| `interrupted` | `live.activity { who: "agent", active: false, interrupted: true }` or user barge-in / `"Wait."` |
| `reconnecting` | Connection dropped during active session; bounded retry in progress |
| `stopped` | `live.stop` / `live.state { on: false }` without error |
| `error` | `live.state { on: false, error: ... }` or transport/auth/mic permission failure |

---

## 5. Manual Real-API Testing Steps

When testing with a real Gemini API key on a Windows desktop with mic & speakers:
1. Open Wingsuit → **Settings → AI Providers**, select **Gemini**, save `GEMINI_API_KEY` in Windows Credential Manager.
2. Ensure **Speech-to-Text** is NOT set to `whisper-local` / `parakeet` / `canary` / `whisper:*` (local-voice guard intentionally refuses Live then).
3. On Home, click **Live** → review disclosure prompt naming **Google** → approve.
4. Confirm state transitions: `Connecting` → `Listening`.
5. Grant Windows microphone permission and speak: verify live user transcript and spoken Gemini reply (no duplicate WinRT TTS).
6. Interrupt mid-sentence by speaking or clicking **Interrupt**: verify immediate audio cutoff and `Interrupted` badge.
7. Enable **Observe Screen** (separate consent) with Notepad open: ask *"What's on my screen?"* and verify accurate description without seeing Wingsuit's orange overlay marks.
8. Type `"Wait."` or `"Explain what you're doing."` in the Live steering box: verify tool/speech interruption and preserved context.
9. Test **Mute Mic**, **Stop Observation**, **Private App** mode, and **Stop Live** / `Esc×2`.
