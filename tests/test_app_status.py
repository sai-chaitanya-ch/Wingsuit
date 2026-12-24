"""`wingsuit doctor` reports Wingsuit.app's own permissions, not only the terminal's.

X, 16 Dec: an AI agent installed Wingsuit and then it "does not take input".
The agent ran `wingsuit doctor` in its terminal, which checked the terminal's
permissions and said to turn on the terminal. Wingsuit.app had none. The app
now records its own grants (readiness.json) and doctor words the fixes for it.
"""

import json
import sys
from pathlib import Path
from unittest.mock import AsyncMock

import pytest

from wingsuit import app_status, cli
from wingsuit.config import Config

NOW = 1_800_000_000.0  # 2027-01-15


def status(**over):
    base = {
        "version": 1,
        "checked_at": "2027-01-15T07:57:00Z",
        "app_path": "/Applications/Wingsuit.app",
        "screen_recording": True,
        "accessibility": True,
        "microphone": "allowed",
        "model_key": "saved",
        "provider": "OpenAI",
        "problems": [],
    }
    base.update(over)
    return base


def write(home, data, platform="darwin"):
    path = app_status.status_path(home, platform=platform)
    path.parent.mkdir(parents=True)
    path.write_text(json.dumps(data) if not isinstance(data, str) else data)
    return path


def test_all_allowed_reports_ok_and_no_fix(tmp_path):
    lines, fixes = app_status.report(status(), None, now=NOW, platform="darwin")
    assert fixes == []
    assert "recorded by the app 3 min ago, /Applications/Wingsuit.app" in lines[0]
    assert any(line.split() == ["Screen", "Recording", "ok"] for line in lines)
    assert any("Talk shortcut" in line and line.endswith("ok") for line in lines)


def test_missing_grants_name_wingsuit_not_the_terminal():
    s = status(screen_recording=False, accessibility=False, microphone="denied")
    lines, fixes = app_status.report(s, None, now=NOW, platform="darwin")
    text = "\n".join(fixes)
    assert len(fixes) == 3
    assert "Screen Recording is off for Wingsuit" in text
    assert "Accessibility is off for Wingsuit" in text and "System & App Protection Override" in text
    assert "the microphone is off for Wingsuit" in text
    assert text.count("turn on Wingsuit (not this terminal)") == 2
    assert "MISSING" in "\n".join(lines) and "DENIED" in "\n".join(lines)


def test_talk_shortcut_problem_is_a_fix():
    _, fixes = app_status.report(
        status(talk_shortcut_problem="⌥Space is already used by another app."), None, now=NOW, platform="darwin"
    )
    assert fixes == [
        "Wingsuit.app's talk shortcut does not work: ⌥Space is already used by another app. "
        "Pick another in Wingsuit > Settings > Shortcuts."
    ]


def test_mic_not_asked_is_not_a_problem():
    lines, fixes = app_status.report(status(microphone="not-asked"), None, now=NOW, platform="darwin")
    assert fixes == []
    assert any("not asked yet" in line for line in lines)


def test_installed_app_without_a_check_says_to_open_it_once(tmp_path, monkeypatch):
    monkeypatch.setattr(
        app_status, "APP_PLACES", (tmp_path / "nowhere/Wingsuit.app", Path("Applications/Wingsuit.app"))
    )
    assert app_status.installed_app(tmp_path, platform="darwin") is None
    app = tmp_path / "Applications" / "Wingsuit.app"
    app.mkdir(parents=True)
    assert app_status.installed_app(tmp_path, platform="darwin") == app
    lines, fixes = app_status.report(None, app, now=NOW, platform="darwin")
    assert "no check recorded yet" in lines[0]
    assert "open -a Wingsuit" in fixes[0] and "belong to this terminal, not to Wingsuit.app" in fixes[0]


def test_no_app_and_no_check_is_cli_only():
    lines, fixes = app_status.report(None, None, now=NOW, platform="darwin")
    assert fixes == [] and "CLI only" in lines[0]


@pytest.mark.parametrize(
    "bad", ["not json", json.dumps([1]), json.dumps(status(version=2)), json.dumps(status(accessibility="yes"))]
)
def test_unreadable_or_foreign_files_are_ignored(tmp_path, bad):
    assert app_status.read_status(write(tmp_path, bad)) is None


def test_check_reads_the_file_from_home(tmp_path):
    write(tmp_path, status(screen_recording=False))
    lines, fixes, has_app = app_status.check(tmp_path, now=NOW, platform="darwin")
    assert has_app
    assert len(fixes) == 1 and "Screen Recording" in fixes[0]


@pytest.mark.parametrize(("ago", "words"), [(30, "just now"), (3 * 3600, "3 h ago"), (3 * 86400, "3 days ago")])
def test_age_words(ago, words):
    assert app_status._age("2027-01-15T08:00:00Z", NOW + ago) == words


def test_doctor_fixes_leave_the_terminal_out_when_the_app_is_installed(monkeypatch):
    for k in ("OPENROUTER_API_KEY", "OPENAI_API_KEY"):
        monkeypatch.setenv(k, "x")
    perms = [("Screen Recording", "MISSING", ""), ("Accessibility", "MISSING", ""), ("Microphone", "DENIED", "")]
    cfg = Config()
    with_app = cli.doctor_fixes(perms, {"openrouter", "openai"}, set(), cfg, host_app="Ghostty", app_installed=True)
    assert with_app == []
    cli_only = cli.doctor_fixes(perms, {"openrouter", "openai"}, set(), cfg, host_app="Ghostty")
    assert len(cli_only) == 3 and "turn on Ghostty" in "\n".join(cli_only)


def run_doctor(monkeypatch, capsys, tmp_path, app_status_data, perms):
    """`wingsuit doctor` with a stubbed host: the app's status file in tmp_path,
    the terminal's permissions `perms`, keys for the default model."""
    monkeypatch.setenv("OPENROUTER_API_KEY", "x")
    monkeypatch.setenv("OPENAI_API_KEY", "x")
    write(tmp_path, app_status_data)
    real_check = app_status.check  # the conftest's, pinned to an empty home
    monkeypatch.setattr(app_status, "check", lambda: real_check(tmp_path))
    monkeypatch.setattr(cli, "_config_from_args", lambda args: Config())
    monkeypatch.setattr(cli, "_perm_checks", lambda: perms)
    monkeypatch.setattr(cli, "_local_servers", AsyncMock(return_value=[]))
    monkeypatch.setattr(cli, "_port_open", lambda *args: True)
    monkeypatch.setattr(cli, "app_selection", lambda: ("OpenAI", True))
    monkeypatch.setattr(cli, "_host_app", lambda: "Ghostty")
    monkeypatch.setattr(cli, "agent_accounts_check", lambda: [])
    for check in ("pointer_check", "voice_check", "chatgpt_plan_check"):
        monkeypatch.setattr(cli, check, lambda cfg: ("ok", None))
    from wingsuit.capture import displays

    monkeypatch.setattr(displays, "list_displays", lambda: [])
    monkeypatch.setattr(displays, "cursor_position", lambda: (0, 0))
    assert cli.main(["doctor"]) == 0
    return capsys.readouterr().out


@pytest.mark.skipif(sys.platform != "darwin", reason="Wingsuit.app is macOS only")
def test_doctor_prints_the_app_section_and_demotes_terminal_rows(monkeypatch, capsys, tmp_path):
    out = run_doctor(
        monkeypatch, capsys, tmp_path, status(accessibility=False), [("Screen Recording", "MISSING", "capture")]
    )
    # Doctor wraps to the terminal width, and the public CLI name is longer.
    flat = " ".join(out.split())
    assert "Permissions of Ghostty, the app that runs this terminal (only for wingsuit run here):" in flat
    assert "Wingsuit.app's own permissions (recorded by the app" in flat
    fixes = flat.split("To fix (")[1]
    assert "Accessibility is off for Wingsuit" in fixes
    assert "turn on Ghostty" not in fixes
    assert "Note (only for wingsuit run in this terminal, Wingsuit.app does not need it)" in flat


@pytest.mark.skipif(sys.platform != "darwin", reason="Wingsuit.app is macOS only")
def test_app_ready_but_terminal_not_points_to_the_app_not_the_cli_run(monkeypatch, capsys, tmp_path):
    """Review of 971b8853: with the app ready and the terminal lacking grants, doctor said
    "All good. Try ... wingsuit run", which fails in that terminal and sends people back to granting it."""
    out = run_doctor(monkeypatch, capsys, tmp_path, status(), [("Screen Recording", "MISSING", "capture")])
    assert "To fix (" not in out
    assert "All good. Try a request in Wingsuit.app" in out
    assert "wingsuit run --text" not in out.split("All good.")[1]


@pytest.mark.skipif(sys.platform != "darwin", reason="Wingsuit.app is macOS only")
def test_app_and_terminal_ready_offer_both(monkeypatch, capsys, tmp_path):
    out = run_doctor(monkeypatch, capsys, tmp_path, status(), [("Screen Recording", "ok", "capture")])
    line = out.split("All good.")[1]
    assert "Try a request in Wingsuit.app" in line and "From this terminal: wingsuit run --text" in line


def test_all_good_line():
    assert cli.all_good_line(False, True).startswith("All good. Try a safe dry run: wingsuit run")
    assert "wingsuit run" not in cli.all_good_line(True, False)
    assert cli.all_good_line(True, True).endswith(cli.CLI_TRY)


def win_status(**over):
    base = {
        "version": 1,
        "platform": "windows",
        "checked_at": "2027-01-15T07:57:00Z",
        "app_path": r"C:\Program Files\Wingsuit\bin\wingsuit-app.exe",
        "capture_ready": True,
        "uia_ready": True,
        "microphone": "not-asked",
        "brain_status": "connected",
        "provider": "openrouter:anthropic/claude-haiku-5.5",
        "model_key": "saved",
        "app_notes_enabled": True,
        "problems": [],
    }
    base.update(over)
    return base


def test_windows_readiness_ok_and_problems(tmp_path):
    p = app_status.status_path(tmp_path, platform="win32")
    assert p == tmp_path / "AppData/Local/Wingsuit/readiness.json"
    p.parent.mkdir(parents=True)
    p.write_text(json.dumps(win_status()), encoding="utf-8")
    loaded = app_status.read_status(p)
    assert loaded is not None and loaded["platform"] == "windows"
    lines, fixes = app_status.report(loaded, None, now=NOW, platform="win32")
    assert fixes == []
    text = "\n".join(lines)
    assert "Wingsuit for Windows readiness" in text
    assert "Screen capture" in text and "UI Automation" in text

    bad = win_status(
        capture_ready=False,
        uia_ready=False,
        microphone="denied",
        model_key="missing",
        talk_shortcut_problem="Ctrl+Alt+Space was occupied",
    )
    _, fixes = app_status.report(bad, None, now=NOW, platform="win32")
    joined = "\n".join(fixes)
    assert "Windows.Graphics.Capture" in joined
    assert "UI Automation" in joined
    assert "Microphone access is blocked" in joined
    assert "Windows Credential Manager" in joined
    assert "Ctrl+Alt+Space was occupied" in joined


def test_windows_readiness_rejects_bad_schema(tmp_path):
    p = tmp_path / "readiness.json"
    p.write_text(json.dumps(win_status(capture_ready="yes")), encoding="utf-8")
    assert app_status.read_status(p) is None
