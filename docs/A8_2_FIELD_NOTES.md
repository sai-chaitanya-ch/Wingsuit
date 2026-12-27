# Wingsuit A8.2 Field Testing Notes & Backlog

Recorded during real-world desktop acceptance testing on Windows (`Wingsuit 0.3.1` → `0.3.2`).
Hold implementation until the user finishes testing other features so all polish fixes can be batched cleanly.

## Current A8.2 Test Matrix

| # | Test | Status | Evidence / Notes |
|---|---|---|---|
| 1 | Launch Wingsuit (MSI upgrade) | **PASS** | `0.3.0` → `0.3.1` → `0.3.2` (`{5D823CA6-586B-4BC1-B252-3F67D288175D}`) installed cleanly with single Apps & Features entry, settings and Credential Manager keys preserved. |
| 2 | Connect Gemini Live | **PASS** | Real `gemini-live:gemini-live-1` connected with bidirectional audio and live Telugu transcripts (`Speaking`). Also fixed Gemini tile selection revert (`providerDirty`) and `WinHttpAddRequestHeaders` `0x80070057`. |
| 3 | Observe Screen & Live OCR | **PASS** | Real WinRT `Windows.Media.Ocr` (`en-GB`, `150w`) displayed cleanly in `#live-ocr-strip`; zero OCR leakage into `YOU` transcript; Live read screen accurately. |
| 4 | Locate OCR-only text | **PASS (with polish items)** | On `0.3.1`, WPS Office `"description"` circled `22IT102003`, took `10–15 s`, and lasted `~1 s` (`MAX_OCR_ELEMENTS = 60`, dual caches, `ttl_ms = 900`). After `0.3.2` fixes, asking to circle **`"MSI"`** inside ChatGPT landed directly on **`MSI`** in `"Excellent! The MSI registration confirms:"`, with small horizontal drift + fixed-circle clipping. |
| 5 | Password masking | **PASS** | On `wingsuit-fixture.exe` (`Name=DemoVisible123`, `Password=DemoSecret999`), OCR detected `DemoVisible123`, `Name`, `Password`, and `Press me` while **`DemoSecret999` and password chars were 100% absent**. |
| 6 | Stop Observing, Stop Live & `Esc×2` | **PASS** (2 tiny UI polish items) | **Stop Observing** cleared the OCR strip and returned badge to **`Listening`**. **`Esc×2`** immediately killed Live Mode (`Live` button unlit, Live panel closed, overlay cleared). Bonus: local screenshot save also succeeded (`Wingsuit-1798263756868.png`). |

---

## Saved Improvement Backlog (Batch Tomorrow)

### 1. Exact Word-Level OCR Centering & Tighter Bounding Boxes
- **Observed on `0.3.2` (`"MSI"` photo):** In `"Excellent! The MSI registration confirms:"`, the orange ring landed squarely on `MSI`, shifted slightly right onto `SI reg` because `group_ocr_phrases()` merged up to 3 words into one element (`"The MSI registration"`), averaging their bounding-box center.
- **Planned fix:**
  - Keep `OcrWordItem` bounding boxes in `OcrCache` (already captured locally by `win::ocr::recognize_jpeg()`).
  - When a user/model queries a single word or short token (e.g., `"MSI"`, `"description"`), refine the returned center and `[x, y, w, h]` directly to the exact matching word box — not the center of a multi-word phrase.
  - Keep multi-word phrase matching (`"COURSE DESCRIPTION:"`, `"Export PDF"`) tight to the matched contiguous words only.

### 2. Responsive Target-Sized Highlight Shapes (Oval / Rounded Rect / Pill)
- **Observed on `0.3.2` (`"MSI"` photo):** A fixed circular ring cuts right across the letters of short words or wide phrases/buttons.
- **Planned fix:**
  - Extend `Found` in `src/wingsuit/live/resolve.py` to carry target `w` and `h` alongside `(x, y)` (when known from UIA or OCR).
  - Update `tool_find()` and `tool_draw()` in `src/wingsuit/live/agent.py` (and `clients/windows/src/overlay.rs`) to adapt shape & size automatically to the target's actual `[w, h]` with comfortable padding (`~6–8 px` horizontal, `~4–6 px` vertical):
    - **Short/square targets** (`aspect ≤ 1.4`): soft circle or rounded pill.
    - **Wide words / headings / buttons / inputs** (`aspect > 1.4`): **soft rounded rectangle (pill) or oval** wrapping cleanly *outside* the text so letters are never obscured.
  - Preserve Canopy Orange `#FF6433`, subtle glow, and `6–8 s` visibility (`ttl_ms=6000` / `DEFAULT_TTL_MS=8000`).

### 3. Worker Thread Starvation — `Scan Screen` Hangs on `Scanning...` During Active Live Session
- **Observed on `0.3.2` (Settings → Integrations screenshot):** While **Live Mode** (`● Speaking`) was active, clicking **Scan Screen** left the button stuck on **`Scanning...`** indefinitely (and the OCR Language Pack dropdown showed only `Auto (Windows default)`).
- **Root cause:** `clients/windows/src/app/worker.rs` runs both `run_live_session()` and control commands (`RunLocalOcr`, `ListOcrLanguages`, `SaveScreenshot`, `WindowAction`) sequentially on the **same single worker thread**, so UI commands queue until Live exits.
- **Planned fix:** Dispatch non-mutating/read-only local utility commands (`RunLocalOcr`, `ListOcrLanguages`, `SaveScreenshot`) on a lightweight background helper thread (with atomic cancellation via `SharedControls`) so Settings stays 100% responsive even during an active Live session or task.

### 4. Stale `Speaking` Badge After `Esc×2` Kills Live Mode
- **Observed on `0.3.2` (Test 6 screenshot):** After `Esc×2` stopped Live Mode cleanly, the header pill and command dock still showed **`● Speaking`** and **`Stop Speaking`** because `clearPlayQueue()` stopped the WebAudio nodes without calling `setVoiceState(state.running ? "processing" : "idle")` inside `renderLiveStatus()` when `!state.liveActive`.
- **Planned fix:** Reset `setVoiceState(state.running ? "processing" : "idle")` inside `renderLiveStatus()` when `!state.liveActive` (and inside `clearPlayQueue()` when Live is inactive).

### 5. Standalone `Screenshot Saved` Card Shows `"Preparing execution... 0 steps"` Header
- **Observed on `0.3.2` (Test 6 screenshot):** `screenshot_saved` unhides `#live-active-wrap` without updating `#live-title` / `#live-phase` / `#live-badge`, so a stale `"Task · Preparing execution... · 0 steps"` header appears above the green `Result` box.
- **Planned fix:** Set clean header/completed badge state (`Screenshot`, `Done`, `100%` bar or hide progress bar) when displaying a standalone `screenshot_saved` result.

### 6. Additional Items to Check / Test Next
- **Test 5:** Password masking verification on a real password input field.
- **Compact pill width while Speaking:** In the compact floating pill screenshot, showing both `Speaking` and `Stop Speaking` badges leaves tight space for the placeholder (`Ask Wingsuit, open an app, or enter`). Consider hiding the redundant `Speaking` pill inside the input when `Stop Speaking` is shown, or collapsing the placeholder text to `Listening...` / `Ask Wingsuit...`.
- **Test 6:** Stop Observing, Stop Live, and `Esc×2` kill switch verification.
- **App opening / action workflows:** Test `open chrome` / `open notepad` / window controls cleanly in `Drive` mode and `Private app` mode (noting `Background + Whole screen` is intentionally blocked and `Guide` mode is read-only).
- **Capture any other UI/UX or voice/latency mistakes** reported during tomorrow's session and fix the whole batch in one clean milestone.
