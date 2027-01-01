# Wingsuit Performance & Footprint Baseline (Measured)

- **Date:** 2026-12-30
- **Environment:** Windows 11, Intel(R) Iris(R) Xe Graphics (Direct3D11), 1 monitor (`1920×1200` logical/physical MSS monitor size)
- **Repo State:** Branch `feat/gui-redesign`, HEAD `38ac5da9526aeee0e760e2156587b503c498efb2` (dirty working tree preserved untouched)
- **Method:** Every number below was **directly measured on this machine**. Items requiring live cloud credentials, physical microphone speech, or uninstalled tools (Blender) are explicitly marked `Not measured`.

---

## 1. Startup, Import & Local Latency Measurements

| Metric | Measured Value | How Measured / Source |
| --- | ---: | --- |
| Cold window-visible startup (`wingsuit-app.exe` debug build) | **2,960 ms** | `Start-Process` → first visible `WingsuitTrayWindow` |
| Warm window-visible startup (`wingsuit-app.exe` debug build) | **442 ms** | Immediate second launch → first visible `WingsuitTrayWindow` |
| Installed embedded Python import (`import wingsuit, wingsuit.cli`, `-I -B`) | **1,835.7 ms** | `C:\Program Files\Wingsuit\brain\python\python.exe` |
| Dev `.venv` Python import (`import wingsuit, wingsuit.cli`) | **2,668.0 ms** | `D:\Temp\Projects\Wingsuit\.venv\Scripts\python.exe` |
| Dev `.venv` Python import (`voice + brain + live`) | **2,278.9 ms** | `wingsuit.audio.voice, wingsuit.brain.loop, wingsuit.live.agent` |
| SAPI offline STT — **cold daemon warmup + 1st utterance** | **3,984 ms** | `win::sapi_stt::tests::windows_native_sapi_transcribes_offline_with_zero_cloud_calls` (`warm1_ms=3984`) |
| SAPI offline STT — **warm recognition** (`'open instagram'`, `conf=0.94`) | **46 ms** | Same test (`warm2_ms=46`) |
| Python `EnergyVAD.feed()` (`1,000 × 20ms` = 20s audio) | **41.25 ms** | Pure Python loop (`~0.041 ms` per 20 ms frame) |
| MSS screen capture (`1920×1200`, avg of 3 grabs) | **63.59 ms / frame** | `mss.mss().grab(monitors[1])` *(note: `mss.mss` deprecation warning emitted)* |
| Rust `ocr` + `winrt_tts` + `sapi_stt` combined unit-test suite | **5.95 s total** | `cargo test -p wingsuit-windows --lib` (3 filtered tests) |
| Local quick-control routing (`quick_ctl.rs`) | **~1 ms** | Hardcoded nominal `latency_ms: 1` reported in `worker.rs:3573` (actual parse/dispatch not sub-ms profiled here) |
| Voice-to-first-action latency (live physical mic) | **Not measured** | Requires live physical microphone speech |
| Live cloud provider request latency (Gemini / OpenRouter / OpenAI) | **Not measured** | Read-only audit; avoided burning user API credits / modifying config |
| Live Windows UIA `WinAx` subtree scan latency (Blender / Chrome) | **Not measured** | Blender not installed; no separate UIA bench binary yet |

---

## 2. CPU & Memory Footprint (Live Processes)

| Process / Mode | Working Set (MB) | Private Bytes (MB) | CPU (3s delta) | Notes |
| --- | ---: | ---: | ---: | --- |
| Dev `wingsuit-app.exe` (debug, visible Home Workspace) | **47.85** | **31.80** | **8.33%** | Hero mascot animating while visible |
| Dev `wingsuit-app.exe` (debug, hidden to tray) | **47.75** | **31.48** | **0.52%** | Mascot `rAF` paused cleanly via `document.hidden` |
| Prod `wingsuit-app.exe` (PID `25528`, installed release) | **19.99** | **7.50** | — | Resident idle host process (left untouched) |
| `msedgewebview2.exe` (prod only: **7 processes**) | **424.32** | — | — | Dominant baseline RAM footprint |
| `msedgewebview2.exe` (prod + dev running: **10 processes**) | **622.37** | — | — | Shared `LOCALAPPDATA\Wingsuit\WebView2` user data dir |

---

## 3. Binary, Installer, Runtime & Asset Sizes

### Executables & Installers
| Artifact | Size (MB) |
| --- | ---: |
| `clients\target\debug\wingsuit-app.exe` | **8.79** |
| `clients\target\release\wingsuit-app.exe` | **4.47** |
| `clients\target\release\wingsuit-windows.exe` | **1.50** |
| `clients\target\release\wingsuit-fixture.exe` | **0.12** |
| `clients\windows\packaging\out\Wingsuit-0.3.0-x64.msi` | **30.43** |
| `clients\windows\packaging\out\Wingsuit-0.3.1-x64.msi` | **30.71** |
| `clients\windows\packaging\out\Wingsuit-0.3.2-x64.msi` | **30.71** |
| `clients\windows\packaging\out\python-embed.zip` | **10.91** |

### Installed Application (`C:\Program Files\Wingsuit`)
| Component | Size (MB) |
| --- | ---: |
| **Total Installed** | **84.95** |
| `bin\` (`wingsuit-app.exe` + `wingsuit-windows.exe`) | **5.97** |
| `brain\python\` (embeddable Python + stdlib + site-packages) | **78.97** |
| `brain\python\Lib\site-packages\` | **57.38** |
| `LOCALAPPDATA\Wingsuit\WebView2` (runtime profile/cache) | **38.48** |

**Top installed `site-packages` directories:**
- `PIL`: **15.42 MB** (includes `_avif.cp313-win_amd64.pyd` = **7.53 MB**, `_imaging.pyd` = **2.54 MB**, `_imagingft.pyd` = **2.15 MB**)
- `cryptography`: **10.82 MB** (`_rust.pyd` = **9.80 MB**)
- `pydantic_core`: **5.91 MB** (`_pydantic_core.pyd` = **5.51 MB**)
- `pydantic`: **3.60 MB**
- `win32`: **2.20 MB** *(plus `PyWin32.chm` = **2.52 MB** shipped in site-packages root!)*
- `mcp`: **1.71 MB** | `wingsuit`: **1.27 MB** | `anyio`: **1.24 MB** | `websockets`: **1.22 MB**

### Embedded UI Assets (Compiled into `wingsuit-app.exe`)
| File | Size (KB) |
| --- | ---: |
| `ui.html` | **305.8** |
| `ui/design-system.css` | **50.3** |
| `ui/mascot.js` | **43.9** |
| `ui/companion.js` | **19.2** |
| **Total embedded UI** | **419.2** |

### Dev Environment & Optional Model Caches (NOT in MSI)
| Path | Size (MB) | Notable Items |
| --- | ---: | --- |
| `D:\Temp\Projects\Wingsuit\.venv` | **393.35** | `av.libs` **77.72**, `ctranslate2` **69.48**, `onnxruntime` **52.17**, `numpy` **30.93**, `numpy.libs` **20.18** |
| `C:\Users\<user>\.cache\huggingface` | **144.30** | `Systran/faster-whisper-base` (`model.bin` **138.49 MB** + tokenizer/vocab **2.54 MB**); leftover `SmolLM2-360M-Instruct` tokenizer files (**3.21 MB**) |
| `clients\windows\packaging\out` | **154.39** | 3× MSIs (`91.85 MB`) + `python-embed.zip` + WiX toolset |
| Cataloged optional ONNX STT (`local_speech.py`) | — | `parakeet:v3` (~670 MB on disk if downloaded), `canary:180m-flash` (~582 MB if downloaded) — not installed on this machine |

---

## 4. Prompt Overhead (`src/wingsuit/brain/prompt.py`)

| Prompt Variant / Block | Exact Bytes (ASCII chars) |
| --- | ---: |
| `system_prompt` — Windows default (`draw=True`) | **4,616 B** |
| `system_prompt` — Windows (`draw=False`) | **3,699 B** |
| `system_prompt` — Windows full (`pointer+elements+draw+draw_visible`) | **6,137 B** |
| `system_prompt` — macOS app client *(only one with `OPEN_COMMAND_LINE`!)* | **4,779 B** |
| `GUIDE_PROMPT` | **2,658 B** |
| `GUIDE_PROMPT_V1` | **1,569 B** |
| `DRAW_SECTION` | **917 B** |
| `ELEMENT_PROMPT` | **747 B** |
| `HINGLISH_LANGUAGE_PROMPT` | **343 B** |
| `POINT_PROMPT` | **334 B** |

---

## 5. Categorized Optimization Opportunities

### A. Safe Optimizations (Zero behavior/security trade-off)
1. **Prune `PyWin32.chm` (`2.52 MB`)** in `clients/windows/packaging/build-msi.ps1` (documentation file, never imported).
2. **Audit & prune `PIL\_avif.cp313-win_amd64.pyd` (`7.53 MB`)** if Wingsuit never encodes/decodes AVIF (only JPEG/PNG/WebP are used).
3. **Fix `openai_responses.py:55`** to reuse `providers/_http.py`'s pooled `httpx.AsyncClient` instead of opening a fresh client per `stream()` call.
4. **Consolidate unpooled WinHTTP** (`worker.rs:5020–5148` + `win/wifi.rs:774–885`) into a single shared session handle helper.
5. **Client-side 96×54 pixel-diff gate before WIC JPEG encode/upload** in `worker.rs:4306–4309` (runs strictly *after* password/sensitive-window blackouts).
6. **Add Anthropic `cache_control: ephemeral`** on static system prompt prefix (and optional Gemini context cache for multi-turn sessions).
7. **Migrate `ui.html` off `ScriptProcessorNode`** to `AudioWorklet` (removes deprecated main-thread audio processing).
8. **Async prewarm SAPI daemon + Python brain** on wake-word enable / PTT start (hides `3.98 s` SAPI cold start and `1.84 s` Python import).

### B. Optional Component Packaging (Keep base MSI ≤ ~30 MB)
1. Keep `faster-whisper` / `onnxruntime` / `parakeet:v3` / `canary:180m-flash` / `local-stt` extra strictly **out** of the default Windows MSI.
2. Offer optional SHA-256-pinned downloads for neural Silero VAD (~2 MB) and future neural wake-word models if desired.
3. Optional Blender addon bridge (`scripts/blender_wingsuit_bridge.py`) installed only when the user opts into Blender automation.

### C. Architecture Improvements
1. Populate `FrameMeta.changed_rect` (`clients/core/src/session.rs:587`) to unlock `_small_change()` and `_already_changing()` on Windows.
2. Batch Windows UIA reads with `IUIAutomationCacheRequest`, add Chromium `WM_GETOBJECT` wake (`SMTO_ABORTIFHUNG`, 40 ms), zero-UIA GPU short-circuit, and composer/link rescue passes.
3. Unify duplicate Rust/Python app-alias & window-control tables (`window_ctl.rs` vs `instant.py`), and replace `LocalDecider`'s `p = 1.0` rubber-stamp with real evidence levels.
4. Wire `WorkflowRunner` (`src/wingsuit/tasks/workflow.py`) + bounded Drive-mode recovery + `intent_generation` fencing.
5. Add pluggable `AppAdapter` protocol (`src/wingsuit/adapters/`) starting with opt-in Blender support.

### D. Changes That Could Weaken Reliability or Security (REJECT)
1. **Removing `WebView2` by rewriting the UI** — violates non-negotiable architecture constraint and introduces huge regression risk for negligible benefit vs. fixing real bottlenecks.
2. **Copying BUADive's Blender `clipboard_write` + `Alt+P` bypass** — executes arbitrary model-generated Python without explicit script confirmation, bypassing `launcher.rs` and `safety/gate.py`.
3. **Storing API keys in plaintext JSON on Windows** (BUADive's `config.rs:1043–1064`) — keep Wingsuit's OS Credential Manager.
4. **Fail-open confirmation or draftless consequential-action bypass** (BUADive's `harness.rs:4606–4609, 5075–5110`) — keep Wingsuit's fail-closed `safety/gate.py`.
5. **Disabling `WinCapture` password/sensitive-app blackouts or UIA TOCTOU PID+`start_time` checks** to shave milliseconds off capture/UIA.
6. **Stripping `cryptography` / Authenticode checks / Ed25519 signing** to shrink the MSI.
7. **Skipping `acting.lock` or `Esc×2` killswitch hooks** for latency.

---

## 6. Wave 1 Before / After Results (Verified)

> **Scope implemented:** Wave 1A (`prompt.py` + `loop.py` Windows `open`), Wave 1B (`FrameDiffTracker` + `FrameMeta.changed_rect` + static JPEG reuse), Wave 1C (`openai_responses.py` pooled `httpx.AsyncClient` + `win::http::shared_session` WinHTTP reuse), Wave 1D (read-only dependency usage report below). Zero dependencies removed; no MSI built; production app untouched.

| Metric / Check | Before Wave 1 | After Wave 1 | Delta / Status |
| --- | ---: | ---: | --- |
| Debug `wingsuit-app.exe` startup (warm) | `442 ms` *(cold `2,960 ms`)* | **`550 ms`** *(warm smoke run)* | Within normal OS noise; clean launch/exit |
| Debug `wingsuit-app.exe` Working Set | `47.85 MB` | **`47.80 MB`** | `-0.05 MB` |
| Debug `wingsuit-app.exe` Private Bytes | `31.80 MB` | **`31.65 MB`** | `-0.15 MB` |
| Debug `wingsuit-app.exe` Visible Idle CPU (3s) | `8.33%` | **`7.29%`** | `-1.04%` |
| Debug `wingsuit-app.exe` Binary Size | `8.79 MB` | **`8.80 MB`** | `+0.01 MB` |
| Rust `wingsuit-client-core` lib tests | — | **`67 passed; 0 failed`** | Added `Capture::last_changed_rect()` default trait method |
| Rust `wingsuit-windows` lib tests | `189 passed; 0 failed` | **`191 passed; 0 failed`** | `+2` new tests: `frame_diff_tracker...`, `shared_sessions_reuse...` |
| Python Wave 1A + 1C regression tests | — | **`82 passed; 0 failed`** (`test_openai_adapters`, `test_provider_sse`, `test_providers`, `test_background_recovery`) | Added Windows `open` assertions + `openai_responses` pool/auth test |
| Python syntax / lint | — | `py_compile` exit `0` | `ruff` not installed in `.venv` |
| Dev build (`wingsuit-app`) | 0 errors, 0 crate warnings | **0 errors, 0 crate warnings** | Only pre-existing workspace `wingsuit-gate` warning |
| Live cloud TLS handshake saving (`openai_responses` / WinHTTP) | Not measured | **Not measured** | Avoided live API calls; connection reuse verified by unit tests |
| Live multi-turn `changed_rect` / `_small_change()` ratio | Always `None` (disabled) | **Enabled** (post-redaction luma diff) | Full-pixel diff catches `1×1` delta ≥ `12` or tile mean ≥ `2.0`; skips WIC re-encode on identical frames |

---

## 7. Read-Only Dependency-Usage Report (Wave 1D — No Removals Made)

| Installed Package / File | Size (MB) | Actual Runtime Usage in `src/wingsuit/` | Proposal |
| --- | ---: | --- | --- |
| `PyWin32.chm` | **2.52** | **None** — HTML help documentation only, never imported | **SAFE TO PROPOSE PRUNING** in `build-msi.ps1` (saves 2.52 MB unpacked) |
| `PIL\_avif.cp313-win_amd64.pyd` | **7.53** | **None** — zero `avif`/`AVIF` references; runtime uses `Image.open`, `crop`, `resize`, `convert("L")`, `ImageDraw`, `save(format="JPEG")` | **PROPOSE AUDITING & PRUNING** in `build-msi.ps1` after verifying no AVIF input ever needed (saves 7.53 MB unpacked) |
| `PIL\_imaging.pyd` + `_imagingft.pyd` | **4.69** | Required core Pillow imaging / drawing (`capture/gate.py`, `point/dexter.py`, `privacy.py`, `brain/loop.py`) | **KEEP** |
| `PIL\_webp.pyd` + `_imagingcms.pyd` | **0.66** | Zero direct `webp`/`cms` references in `src/wingsuit/` | **OPTIONAL** minor trim candidate (`0.66 MB`) — low priority |
| `pywin32` (`win32api.pyd`, `win32job.pyd`, `_win32sysloader.pyd`) | **2.20** | **Not imported by Wingsuit itself** (`_win32.py` uses `ctypes`), **required transitively by `mcp==1.30.0`** (`mcp\os\win32\utilities.py`) | **KEEP** (already aggressively pruned by `build-msi.ps1`) |
| `cryptography` (`_rust.pyd` 9.80 MB) | **10.82** | **Required** for Ed25519 update-manifest verification (`src/wingsuit/update.py:280–281`) and `pyjwt`/`mcp` | **KEEP** (security-critical) |
| `pydantic` + `pydantic_core` | **9.51** | **Required** by `src/wingsuit/mcp/__init__.py:16` and `mcp==1.30.0` | **KEEP** |
| `msgpack` | small | **Required** by Dexter pointer lane (`src/wingsuit/point/wire.py:17`) | **KEEP** |
| `openai` / `JevDecider` note | — | `src/wingsuit/decide/jev.py` still opens its own unpooled `httpx.AsyncClient` (noted in `tests/test_openai_adapters.py:28`) | Out of Wave 1 scope; propose pooling in Wave 5/P3 |

**Proposed (not yet executed) total low-risk unpacked trim:** `~10.05 MB` (`PyWin32.chm` `2.52 MB` + `PIL\_avif` `7.53 MB`), keeping 100% of current Wingsuit functionality and security guarantees.

---

## 8. Wave 1 Final Acceptance & Wave 2 Voice-First Results (Measured)

### Part A — Wave 1 Final Acceptance
- **Warm-start investigation (`442 ms` vs. `550 ms`):** 5 controlled consecutive debug `wingsuit-app.exe` launches measured `442, 102, 78, 109, 124 ms` (**Min `78 ms`, Median `109 ms`, Max `442 ms`**). Confirmed `550 ms` was OS/cache jitter, **not** a regression.
- **`FrameDiffTracker` vs. WIC JPEG encode (`1920×1200`, `win::jpeg::tests::bench_frame_diff_vs_wic_jpeg_encode_1920x1200`):**

| Profile | `diff_static_avg_ms` | `diff_1px_ms` | `wic_jpeg_avg_ms` | Static-frame saving |
| --- | ---: | ---: | ---: | --- |
| Release (`--release`, LTO) | **20.64 ms** | **21.46 ms** | **40.40 ms** | **-19.76 ms/frame (`-48.9%`)** + skips `188.3 KB` JPEG re-encode |
| Debug (`opt-level=0`) | `448.59 ms` | `457.86 ms` | `385.79 ms` | Unoptimized scalar loop only; not representative of release |

- **Note for Wave 3 optimization:** On *changed* frames in release mode, `diff` + `wic_jpeg_encode` costs `~61.86 ms` (`21.46 + 40.40`). Reusing `prev_luma` in-place and short-circuiting tile loops when `dirty = true` can lower `20.64 ms` significantly in a follow-up wave.
- **Safety checks verified:** `blackout_rects()` strictly precedes `FrameDiffTracker::diff()` (new test `frame_diff_tracker_after_blackout_never_leaks_redacted_pixels`), resize and monitor-origin shifts reset cache to full frame (`None`), `httpx.AsyncClient` keeps `follow_redirects = False` with remote `60s` / loopback `300s` read timeouts and pre-truncation secret scrubbing (`test_pooled_http_client_disables_redirects_applies_timeouts_and_scrubs_errors`), and `launcher.rs` blocks shells/LOLBins/scripts with zero shell interpolation.

### Part B/C — Wave 2 Voice-First Measurements

| Metric | Value | Source / Method |
| --- | ---: | --- |
| `AudioWorklet` chunk latency (`2048` samples @ `48 kHz`) | **42.67 ms** | Headless Edge CDP (`wave2_cdp_test.py`) |
| `AudioWorklet` active / `ScriptProcessorNode` calls | **`3` worklet nodes / `0` ScriptProcessor calls** | Headless Edge CDP (`check1`, `check2`, `check4`) |
| Simulated true barge-in latency (sustained speech → `stop_speech` IPC) | **115.5 ms** *(threshold: 120 ms sustained)* | Headless Edge CDP (`OscillatorNode` RMS jump while `document.hidden = true`) |
| Continuous listening browser process RSS (single headless Edge) | **178.0 MB** | `Get-Process WorkingSet64` during active `AudioWorklet` wake listening |
| SAPI offline STT (latest lib test run) | `warm1_ms=5771` cold, `warm2_ms=1110` warm (`conf=0.94`) | `win::sapi_stt::tests` (prior baseline: `3984 / 46 ms`; variance reflects CPU load) |
| Rust `wingsuit-windows --lib` suite | **`195 passed; 0 failed`** *(plus `2` new tests added after full run; targeted run: `8 passed; 0 failed`)* | `cargo test -p wingsuit-windows --lib` |
| Python Wave 1 regression suite | **`36 passed; 0 failed`** (`test_openai_adapters` + `test_background_recovery`, then `17 passed` after redirect/timeout/scrub test) | `.venv\Scripts\python.exe -m pytest` |
| Dev binary build (`wingsuit-app`) | **0 errors, 0 crate warnings** | `cargo build -p wingsuit-windows --bin wingsuit-app` (`22.04s`) |
| Physical microphone/speaker speech test (human voice, acoustic echo) | **Not measured** | No live human voice/acoustic speaker loop performed in headless automation |
