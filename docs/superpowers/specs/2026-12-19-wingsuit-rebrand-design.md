# Wingsuit Rebrand & Security Hardening Design Spec

Date: 2026-12-19
Upstream Source: `walidboulanouar/freefall` (`67d375713405aab12cea4bc5eadab121d822af71`, MIT License)
Target Brand: **Wingsuit** (`wingsuit`, `WINGSUIT`, `ai.wingsuit`)

## 1. Goals & Priorities
1. **Security-first reverse engineering & hardening** before packaging or runtime use, prioritizing Windows laptops first while keeping macOS and Linux builds coherent in the monorepo.
2. **Complete rebrand to Wingsuit** across Python (`src/wingsuit`), protocol (`protocol/wingsuit-protocol.v1.json`), Rust workspace (`clients/*`), Windows MSI & launchers (`clients/windows/packaging/*`), macOS Swift package (`app/*`), Linux AppImage (`clients/linux/packaging/*`), Homebrew cask, CI/tests, and documentation.
3. **Preserve MIT licensing & attribution**: retain `Copyright (c) 2026 Freefall contributors` alongside `Copyright (c) 2026 Wingsuit contributors` in `LICENSE`, and preserve upstream inspiration/fork notes in `clients/MONOREPO.md` and `clients/windows/src/keys.rs`.

## 2. Security Audit Summary & Windows-First Hardening Plan
Based on the security audit completed in `freefall/run-1`:

| ID | Area | Finding in Upstream | Wingsuit Fix |
|---|---|---|---|
| F-01 | `clients/windows/src/win/ax.rs` (`WinAx::act`) | Checked `e.is_password` and process binding only against cached snapshot `self.last`, creating a focus/PID/attribute TOCTOU window right before `CurrentValue()` / `SetValue()` / `Invoke()`. | Re-verify `live.CurrentIsPassword()` (fail closed if `Err` or `true`), `live.CurrentProcessId() == target.pid`, and `probe::start_time(pid) == Some(target.start_time)` immediately before `CurrentValue()` / `act`. Add unit/policy checks where applicable. |
| F-02 | `src/wingsuit/server/__init__.py` (`socket_path`, `_start_windows_control`, `acting.py`) | POSIX enforced `0o700` on data dir; Windows created `~/.wingsuit` without explicit DACL hardening beyond `%USERPROFILE%` inheritance. | Add Windows DACL hardening helper (`_harden_windows_private_dir`) using built-in Windows `%SystemRoot%\System32\icacls.exe` (via SID inheritance reset + owner-only grant, requiring no extra `pywin32` binary modules that `build-msi.ps1` prunes) when creating `~/.wingsuit` (keeping test-path compatibility). |
| F-03 | `src/wingsuit/update.py` (`FEED_REPO`, `update_keys.json`) | `FEED_REPO` pointed to upstream `walidboulanouar/freefall` and shipped empty `update_keys.json`. | Decouple `FEED_REPO` to `""` (disabled by default until a Wingsuit release repo and Ed25519 signing keys are configured) or fail closed with an explicit unconfigured-feed message, and rebrand `MANIFEST_NAME` (`wingsuit-update.json`) and `USER_AGENT` (`Wingsuit-update-check`). Keep `update_keys.json` empty (`keys: []`) so unsigned updates are impossible by default. |
| F-04 | `clients/windows/src/win/capture.rs` | Windows UIA skips password field text values, whereas raw WGC screen frames do not black out password rectangles (unlike macOS `SecureFieldMask.swift`). | Add best-effort UIA `IsPassword == true` bounding-rectangle masking overlay on captured BGRA frames in `capture.rs` before JPEG encoding/ROI upload (plus explicit disclosure/limitation documentation in `SECURITY.md` for Chromium/custom-drawn fields that omit `IsPassword`). |
| F-05 | `clients/windows/src/win/monitor.rs` & `build-msi.ps1` | `WH_KEYBOARD_LL` subject to Windows UIPI when an elevated window is focused; MSI binaries/wheels are unsigned until publisher Authenticode cert is supplied. | Document UIPI behavior and Authenticode signing pipeline cleanly in `SECURITY.md` and `clients/windows/README.md`; generate brand-new MSI `UpgradeCode` and component GUIDs in `Wingsuit.wxs` so Wingsuit never collides with upstream Freefall installations. |

## 3. Rebrand Mapping
- **Directories & Files**:
  - `src/freefall` -> `src/wingsuit`
  - `protocol/freefall-protocol.v1.json` -> `protocol/wingsuit-protocol.v1.json`
  - `clients/windows/packaging/{freefall.cmd,freefall-brain.cmd,bin/freefall-brain.cmd,Freefall.wxs}` -> `wingsuit*`
  - `clients/linux/packaging/{freefall.desktop,freefall.svg}` -> `wingsuit.desktop`, `wingsuit.svg`
  - `packaging/homebrew/freefall.rb` -> `packaging/homebrew/wingsuit.rb`
  - `app/Sources/{FreefallCore,FreefallClient,FreefallApp,freefall-client}` -> `WingsuitCore`, `WingsuitClient`, `WingsuitApp`, `wingsuit-client`
  - `app/Tests/{FreefallAppTests,FreefallClientTests,FreefallCoreTests}` -> `WingsuitAppTests`, `WingsuitClientTests`, `WingsuitCoreTests`
  - `app/Resources/{Freefall-Info.plist,Freefall.entitlements}` -> `Wingsuit-Info.plist`, `Wingsuit.entitlements`
  - `assets/freefall-*` & `docs/assets/freefall-*` & `docs/freefall-*` -> `wingsuit-*` (preserve actual binary PNG/GIF files renamed cleanly).
- **Identifiers & Config**:
  - Package/CLI/Env: `freefall` -> `wingsuit`, `Freefall` -> `Wingsuit`, `FREEFALL` -> `WINGSUIT`
  - Config/Data: `~/.config/wingsuit/config.toml`, `~/.wingsuit`, `./wingsuit.toml`
  - Bundle/App IDs: `ai.freefall.*` -> `ai.wingsuit.*`, `com.freefall.*` -> `com.wingsuit.*`
  - Self-launch guard (`safety/gate.py`, `clients/brain/gate/`): `_WINGSUIT_AGENT`, `starts_wingsuit_agent`, `WINGSUIT_AGENT`, plus obfuscated tokens in `gate_cases.json` / `lines_cases.json` and exact sync of `clients/brain/gate/src/pypatterns.rs`.
