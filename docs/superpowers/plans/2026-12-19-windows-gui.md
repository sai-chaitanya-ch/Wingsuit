# Wingsuit Windows GUI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build and package a native Windows 11 system-tray & compact floating launcher (`wingsuit-app.exe`) using Win32 + Edge WebView2 on top of `wingsuit-client-core` and `wingsuit-windows`, with interactive Drive consent, confirmation dialogs, Credential Manager key storage, live steps/history, and Start Menu MSI packaging.

**Architecture:** `wingsuit-app.exe` (`#![windows_subsystem = "windows"]`) manages a Windows tray icon, DWM-rounded popup window hosting Edge WebView2 (locked to `NavigateToString` + JSON `WebMessage`), and a background session worker calling `wingsuit-client-core::Client` + `wingsuit-windows::win::backends` + `CREATE_NO_WINDOW` bundled brain lifecycle.

**Tech Stack:** Rust 1.85+ (edition 2024), `windows = "=0.62.2"`, `webview2-com = "=0.39.1"`, HTML/CSS/JS embedded UI, WiX Toolset `5.0.2`.

**Spec:** `docs/superpowers/specs/2026-12-19-windows-gui-design.md`

## Global Constraints
- Zero console windows when launching Wingsuit or its bundled Python brain (`windows_subsystem = "windows"` + `CREATE_NO_WINDOW`).
- Both `wingsuit-windows.exe` and `wingsuit-app.exe` must link statically against MSVC CRT (`+crt-static`) and pass `scripts/ci/check_msi.py imports` with zero Visual C++ runtime DLL dependencies.
- API keys are never written to `config.toml`, never logged, and never read back to WebView JS (Windows Credential Manager only).
- `Mode::Drive` remains blocked on headless `wingsuit-windows.exe` CLI; enabled in `wingsuit-app.exe` only after explicit interactive Drive Consent confirmation.
- `ConfirmRequest` from the brain must prompt the user in UI and default/fail closed to `approved = false` on deny or `Esc x2` stop.

---

### Task 1: Extend `wingsuit-core` & `wingsuit-windows` Backend Hooks for Interactive GUI
- [ ] Add `ConfirmHandler` support to `clients/core/src/session.rs` (`Client::set_confirm_handler`) and expose `ClientConfig`, `BrainEvent` live observers/hooks for step status (`Label`, `Say`, `Commands`, `TaskUpdated`, `Error`, `CommandResult`) without altering existing CLI behavior.
- [ ] Export `pub mod brain` / `pub mod winlist` / `pub mod win` items needed by `wingsuit-app` cleanly in `clients/windows/src/lib.rs` (including `CREATE_NO_WINDOW` in `clients/windows/src/brain.rs` when launching Python on Windows, and env overrides for saved API keys).
- [ ] Add unit tests in `clients/core/src/session.rs` verifying interactive `ConfirmHandler` approves/denies and fails closed when stopped.
- [ ] Run `cargo test -p wingsuit-client-core -p wingsuit-windows --lib`.

### Task 2: Windows Credential Manager, App Config (`config.toml`), and Persistent GUI History
- [ ] Create `clients/windows/src/app/creds.rs`: `CredWriteW` / `CredReadW` / `CredDeleteW` wrapper (`Wingsuit:<ENV_VAR>`), returning boolean presence (`has`) to UI and full map only to brain launcher env.
- [ ] Create `clients/windows/src/app/config.rs`: non-destructive reader/writer for `~/.config/wingsuit/config.toml` (`provider`, `decider`, `stt`, `drive_allowed`) + `~/.wingsuit/ui-history.json` capped task history persistence (with `harden_private_dir` owner-only ACL check reuse from `consent`).
- [ ] Add unit tests for `app::config` and `app::creds` round-trip (`WINGSUIT_CRED_PREFIX` test isolation).

### Task 3: Win32 Tray Host, Edge WebView2 Bridge, and App Controller
- [ ] Add `webview2-com = "=0.39.1"` and required `windows` Win32 features (`Win32_Security_Credentials`, `Win32_UI_Shell`, `Win32_Graphics_Gdi`, `Win32_System_Registry`, `Win32_UI_Controls`) to `clients/Cargo.toml` / `clients/windows/Cargo.toml`.
- [ ] Create `clients/windows/src/bin/app.rs` (`#![cfg_attr(windows, windows_subsystem = "windows")]`) + `clients/windows/src/app/{mod,tray,webview,worker}.rs`:
  - Tray icon + context menu (`Open`, `Stop Task`, `Settings`, `History`, `Quit`) + minimize-to-tray + `Ctrl+Alt+Space` hotkey.
  - Edge WebView2 host (`DWMWA_WINDOW_CORNER_PREFERENCE`, external URL blocking, system dark/light detection, window drag message).
  - Dedicated background worker thread managing bundled brain start/restart (with injected Credential Manager env vars), disclosure consent gate (`~/.wingsuit/client-consent.json`), live `Client` session loop (`DryRun`, `Guide`, `Background`, `Drive` with interactive consent + `ConfirmHandler` modal), and real-time step/log streaming to WebView.

### Task 4: Native Windows 11 UI (`index.html` / CSS / JS) Matching macOS Design Tokens
- [ ] Create `clients/windows/src/app/ui.html`: single self-contained responsive UI using `Theme.swift` palette, `Segoe UI Variable` typography, Light/Dark CSS variables, floating header with status pill/Stop/Minimize/Settings/History controls, screen-share disclosure banner & Private app picker, task composer, clickable 4-mode pills (`Dry-run`, `Guide`, `Background`, `Drive`), live execution timeline, confirmation modal (`Allow` / `Deny`), Drive consent modal, Settings drawer (Provider/Model/Decider/API keys via Credential Manager), and searchable Task History drawer with Replay-in-Dry-run.
- [ ] Verify release compilation with `+crt-static` and `check_msi.py imports` on `wingsuit-app.exe`.

### Task 5: Update Windows MSI Packaging, Tests & Re-install
- [ ] Update `clients/windows/packaging/Wingsuit.wxs`, `build-msi.ps1`, `check-msi.ps1`, `scripts/ci/check_msi.py`, `tests/test_check_msi.py`, and `tests/test_windows_msi_installer.py` so `bin\wingsuit-app.exe` ships and becomes the Start Menu target `Wingsuit.lnk` (while `bin\wingsuit-windows.exe` and `bin\wingsuit-brain.cmd` stay on Machine `PATH`).
- [ ] Run `cargo test --locked --workspace`, `build-msi.ps1`, `check_msi.py tables`, Python MSI/gate tests, and reinstall `Wingsuit-0.3.0-x64.msi` cleanly on Windows and launch-verify `wingsuit-app.exe`.
