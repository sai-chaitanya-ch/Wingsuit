# Wingsuit Windows System-Tray & Floating Launcher Design

Date: 2026-12-19
Target: Windows 11 x64 (`wingsuit-app.exe` in `clients/windows`)

## 1. Goal & User Experience
Replace the console-only `wingsuit.cmd` Start Menu flow with a native Windows 11 desktop experience featuring **zero console windows**, matching macOS `WingsuitApp` design tokens (`Theme.swift`, `PopoverView.swift`, `ShareView.swift`, `SettingsView.swift`, `HistoryView.swift`) while adapting naturally to Windows 11 system tray, taskbar anchoring, dark/light theme, and Windows Credential Manager.

## 2. Architecture
- **Binary (`wingsuit-app.exe`)**: New Rust binary target in `clients/windows` compiled with `#![cfg_attr(windows, windows_subsystem = "windows")]` and `+crt-static`.
- **Console-free Brain**: `clients/windows/src/brain.rs` applies Windows `CREATE_NO_WINDOW` (`0x0800_0000`) when spawning the bundled Python brain (`python.exe -I -B -m wingsuit.cli serve --only-named-hosted`).
- **System Tray & Window Shell (`Win32`)**:
  - `Shell_NotifyIconW` tray icon with programmatically rendered Wingsuit canopy bitmap (`CreateIconIndirect`) and native popup context menu (`Open Wingsuit`, `Stop Current Task (Esc x2)`, `Settings`, `History`, `Quit Wingsuit`).
  - `WS_POPUP | WS_CLIPCHILDREN` host window (`400x580` DPI-scaled compact launcher, expandable for Settings/History views or compact card drawer) anchored cleanly to the primary monitor work area above the taskbar tray with Windows 11 `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`.
  - Closing (`X`) or clicking minimize-to-tray hides the window to the taskbar tray without stopping any running task or closing the brain session.
  - Global hotkey (`Ctrl+Alt+Space`, best-effort `RegisterHotKey`) toggles the launcher.
- **UI Renderer (`Microsoft Edge WebView2` via `webview2-com`)**:
  - Embedded HTML/CSS/JS loaded via `NavigateToString` from compile-time `include_str!`; external navigation (`NavigationStarting`) and popup windows (`NewWindowRequested`) are strictly cancelled so WebView2 cannot leave the local app view.
  - Bidirectional typed JSON IPC over `PostWebMessageAsJson` / `WebMessageReceived` (zero local HTTP UI server needed).
  - Reuses macOS `Theme.swift` palette (`#FF6233` Canopy, `#5E9BFF` Sky, `#F2A600` Hold, `#E3365A` Cutaway, `#1FA971` Landed) and adapts dynamically to Windows 11 Light/Dark theme (`AppsUseLightTheme`).
- **Execution Engine & Safety (`wingsuit-client-core`)**:
  - Reuse `Client`, `ClientConfig`, `Monitor`, `WinCapture`, `WinAx`, `WinInput`, and `consent::Gate` directly on a dedicated session worker thread so UI stays responsive.
  - Add `Client::set_confirm_handler` in `clients/core` so `BrainEvent::ConfirmRequest` surfaces an interactive Allow/Deny confirmation dialog inside the launcher (`ConfirmHandler` blocking only the session worker while polling/respecting `Esc x2` kill switch).
  - Keep CLI `runner::parse_args` blocking `Mode::Drive`, while `wingsuit-app.exe` provides an explicit **Drive Mode Consent Dialog** before enabling `Mode::Drive` (`drive_consent = true`).
  - Surface `ShareConsent` disclosure (`Whole screen` vs `Private: one app` selector populated from live windows) persisted via `consent::Gate` (`~/.wingsuit/client-consent.json`).
- **Secure Credentials & Settings**:
  - API keys (`OPENROUTER_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, etc.) are stored in **Windows Credential Manager** (`CredWriteW` / `CredReadW` / `CredDeleteW`, target prefix `Wingsuit:<ENV_VAR>`)—never written to `config.toml` and never echoed back to the WebView UI (`has_key` boolean + `"Saved in Windows Credential Manager"` only).
  - Saved Credential Manager keys are injected into the child environment when spawning the bundled brain (`brain::command`).
  - Model/provider/decider settings persist cleanly to `~/.config/wingsuit/config.toml`, preserving existing comments and extra TOML sections.
- **MSI & Start Menu**:
  - Install `bin\wingsuit-app.exe` alongside `bin\wingsuit-windows.exe` and `bin\wingsuit-brain.cmd`.
  - Start Menu shortcut `Wingsuit.lnk` launches `[INSTALLFOLDER]bin\wingsuit-app.exe`.
