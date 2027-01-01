"""What Wingsuit.app itself is missing, for `wingsuit doctor`.

`wingsuit doctor` runs in a terminal, and macOS gives that terminal its own
permissions. After an install done by an AI agent, the grants often end up
on the terminal while Wingsuit.app has none, and the app "does not take
input". The app records its own grants in
~/Library/Application Support/Wingsuit/readiness.json (written by
WingsuitCore/InputReadiness.swift at launch and on each request: no keys, no
request text). This module reads that file and words the fixes for the app,
not for the terminal.
"""

from __future__ import annotations

import json
import os
import sys
import time
from datetime import datetime
from pathlib import Path

STATUS_FILE = Path("Library/Application Support/Wingsuit/readiness.json")
WIN_STATUS_REL = Path("AppData/Local/Wingsuit/readiness.json")
APP_PLACES = (Path("/Applications/Wingsuit.app"), Path("Applications/Wingsuit.app"))
WIN_APP_PLACES = (
    Path("Wingsuit/bin/wingsuit-app.exe"),
    Path("Programs/Wingsuit/bin/wingsuit-app.exe"),
)
SETTINGS = "System Settings > Privacy & Security"


def status_path(home: Path | None = None, platform: str | None = None) -> Path:
    plat = platform or sys.platform
    if plat == "win32":
        if home is not None:
            return home / WIN_STATUS_REL
        local = os.environ.get("LOCALAPPDATA")
        if local:
            return Path(local) / "Wingsuit" / "readiness.json"
        return Path.home() / WIN_STATUS_REL
    return (home or Path.home()) / STATUS_FILE


def installed_app(home: Path | None = None, platform: str | None = None) -> Path | None:
    """Wingsuit.app on macOS or wingsuit-app.exe on Windows, else None."""
    plat = platform or sys.platform
    home = home or Path.home()
    if plat == "win32":
        candidates = []
        pf = os.environ.get("ProgramFiles")
        if pf:
            candidates.append(Path(pf) / "Wingsuit" / "bin" / "wingsuit-app.exe")
        local = os.environ.get("LOCALAPPDATA")
        if local:
            candidates.append(Path(local) / "Programs" / "Wingsuit" / "bin" / "wingsuit-app.exe")
        candidates.extend(home / "AppData/Local" / p for p in WIN_APP_PLACES)
        for path in candidates:
            if path.is_file():
                return path
        return None
    for place in APP_PLACES:
        path = place if place.is_absolute() else home / place
        if path.is_dir():
            return path
    return None


def read_status(path: Path) -> dict | None:
    """The app's last check, or None when missing or not readable as one."""
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    if not isinstance(data, dict) or data.get("version") != 1:
        return None
    if data.get("platform") == "windows":
        needed = {
            "checked_at": str,
            "capture_ready": bool,
            "uia_ready": bool,
            "microphone": str,
        }
        if any(not isinstance(data.get(k), t) for k, t in needed.items()):
            return None
        return data
    needed = {"checked_at": str, "screen_recording": bool, "accessibility": bool, "microphone": str}
    if any(not isinstance(data.get(k), t) for k, t in needed.items()):
        return None
    return data


def _age(checked_at: str, now: float) -> str:
    try:
        then = datetime.fromisoformat(checked_at.replace("Z", "+00:00")).timestamp()
    except ValueError:
        return "at an unknown time"
    s = max(0, int(now - then))
    if s < 90:
        return "just now"
    if s < 90 * 60:
        return f"{round(s / 60)} min ago"
    if s < 36 * 3600:
        return f"{round(s / 3600)} h ago"
    return f"{round(s / 86400)} days ago"


MIC_WORDS = {
    "allowed": "ok",
    "not-asked": "not asked yet (asked when you first hold the talk key)",
    "denied": "DENIED",
    "restricted": "restricted",
}


def report_windows(status: dict | None, app: Path | None, now: float | None = None) -> tuple[list[str], list[str]]:
    """(lines to print, fixes) for Windows wingsuit-app.exe readiness."""
    now = time.time() if now is None else now
    if status is None:
        if app is None:
            return ["wingsuit-app.exe: not found in Program Files or LocalAppData (CLI only)."], []
        return [f"wingsuit-app.exe at {app}: no check recorded yet."], [
            "Open Wingsuit from the Start menu once so it records its readiness status, then run wingsuit doctor again."
        ]
    where = status.get("app_path") or (str(app) if app else "wingsuit-app.exe")
    lines = [f"Wingsuit for Windows readiness (recorded {_age(status['checked_at'], now)}, {where}):"]
    lines.append(f"  {'Screen capture':<17} {'ok' if status['capture_ready'] else 'UNAVAILABLE'}")
    lines.append(f"  {'UI Automation':<17} {'ok' if status['uia_ready'] else 'UNAVAILABLE'}")
    lines.append(f"  {'Microphone':<17} {MIC_WORDS.get(status['microphone'], status['microphone'])}")
    if isinstance(status.get("brain_status"), str):
        lines.append(f"  {'Brain':<17} {status['brain_status']}")
    if isinstance(status.get("provider"), str) and status["provider"]:
        key_state = status.get("model_key")
        label = (
            f"{status['provider']} ({key_state})" if isinstance(key_state, str) and key_state else status["provider"]
        )
        lines.append(f"  {'Provider':<17} {label}")
    hk_problem = status.get("talk_shortcut_problem")
    lines.append(f"  {'Shortcuts':<17} {'ok' if not hk_problem else 'ATTENTION: ' + str(hk_problem)}")
    if isinstance(status.get("app_notes_enabled"), bool):
        lines.append(f"  {'Per-app notes':<17} {'on' if status['app_notes_enabled'] else 'off'}")

    fixes = []
    if not status["capture_ready"]:
        fixes.append(
            "Windows screen capture (Windows.Graphics.Capture) is unavailable. Run Wingsuit from an interactive "
            "signed-in desktop session (not session 0/SSH)."
        )
    if not status["uia_ready"]:
        fixes.append(
            "Windows UI Automation did not initialize cleanly. Restart Wingsuit from your normal desktop session."
        )
    if status["microphone"] == "denied":
        fixes.append(
            "Microphone access is blocked for Wingsuit. Enable Microphone access in Windows Settings > Privacy & security > Microphone."
        )
    if status.get("model_key") == "missing":
        fixes.append(
            "No API key is saved for the active cloud provider. Open Wingsuit > Settings > AI Providers to save a key "
            "in Windows Credential Manager, or choose a local/demo provider."
        )
    if hk_problem:
        fixes.append(
            f"A global shortcut needs attention: {hk_problem} Change it in Wingsuit > Settings > Voice & Shortcuts."
        )
    return lines, fixes


def report(
    status: dict | None, app: Path | None, now: float | None = None, platform: str | None = None
) -> tuple[list[str], list[str]]:
    """(lines to print, fixes) for the desktop app's own readiness."""
    plat = platform or ("win32" if isinstance(status, dict) and status.get("platform") == "windows" else sys.platform)
    if plat == "win32":
        return report_windows(status, app, now=now)
    now = time.time() if now is None else now
    if status is None:
        if app is None:
            return ["Wingsuit.app: not found in /Applications or ~/Applications (CLI only)."], []
        return [f"Wingsuit.app at {app}: no check recorded yet."], [
            "Open Wingsuit.app once (open -a Wingsuit) so it records its own permissions, then run wingsuit doctor again. "
            "The permissions listed at the top belong to this terminal, not to Wingsuit.app."
        ]
    where = status.get("app_path") or (str(app) if app else "Wingsuit.app")
    lines = [f"Wingsuit.app's own permissions (recorded by the app {_age(status['checked_at'], now)}, {where}):"]
    lines.append(f"  {'Screen Recording':<17} {'ok' if status['screen_recording'] else 'MISSING'}")
    lines.append(f"  {'Accessibility':<17} {'ok' if status['accessibility'] else 'MISSING'}")
    lines.append(f"  {'Microphone':<17} {MIC_WORDS.get(status['microphone'], status['microphone'])}")
    talk = status.get("talk_shortcut_problem")
    lines.append(f"  {'Talk shortcut':<17} {'ok' if not talk else 'NOT WORKING: ' + str(talk)}")

    fixes = []
    tail = "turn on Wingsuit (not this terminal), then quit and reopen Wingsuit."
    if not status["screen_recording"]:
        fixes.append(
            "Wingsuit.app cannot see the screen: Screen Recording is off for Wingsuit. Open "
            f"{SETTINGS} > Screen & System Audio Recording, {tail}"
        )
    if not status["accessibility"]:
        fixes.append(
            "Wingsuit.app cannot read or use other apps, so no screen is sent and nothing is clicked or typed: "
            f"Accessibility is off for Wingsuit. Open {SETTINGS} > Accessibility (on macOS 27.3 and later: System & "
            f"App Protection Override), {tail} Already on? Remove Wingsuit with - and add this copy with +."
        )
    if status["microphone"] == "denied":
        fixes.append(
            f"Wingsuit.app cannot hear you: the microphone is off for Wingsuit. Open {SETTINGS} > Microphone and "
            "turn on Wingsuit, or type your request instead."
        )
    if talk:
        fixes.append(
            f"Wingsuit.app's talk shortcut does not work: {talk} Pick another in Wingsuit > Settings > Shortcuts."
        )
    return lines, fixes


def check(
    home: Path | None = None, now: float | None = None, platform: str | None = None
) -> tuple[list[str], list[str], bool]:
    """(lines, fixes, the app is installed or has recorded a check)."""
    plat = platform or sys.platform
    app = installed_app(home, platform=plat)
    status = read_status(status_path(home, platform=plat))
    lines, fixes = report(status, app, now, platform=plat)
    return lines, fixes, app is not None or status is not None
