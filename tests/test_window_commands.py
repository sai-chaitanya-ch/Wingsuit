"""Tests for English and Roman Hinglish window-control parsing."""

from __future__ import annotations

from wingsuit.instant import interpret_window_command


def test_english_window_commands_and_close_confirmation():
    m = interpret_window_command("Minimize Notepad")
    assert m is not None and m.op == "minimize" and m.exe_name == "notepad.exe" and not m.requires_confirm

    mx = interpret_window_command("maximize the Google Chrome window")
    assert mx is not None and mx.op == "maximize" and mx.exe_name == "chrome.exe"

    r = interpret_window_command("Restore Edge")
    assert r is not None and r.op == "restore" and r.exe_name == "msedge.exe"

    sl = interpret_window_command("Snap Edge to the left side")
    assert sl is not None and sl.op == "snap_left" and sl.exe_name == "msedge.exe"

    sr = interpret_window_command("move vs code right")
    assert sr is not None and sr.op == "snap_right" and sr.exe_name == "code.exe"

    c = interpret_window_command("Close Notepad")
    assert c is not None and c.op == "close" and c.requires_confirm is True


def test_hinglish_window_commands_and_refusals():
    c = interpret_window_command("notepad band karo")
    assert c is not None and c.op == "close" and c.requires_confirm is True

    m = interpret_window_command("chrome ko minimize karo")
    assert m is not None and m.op == "minimize" and m.exe_name == "chrome.exe"

    s = interpret_window_command("edge left mein lagao")
    assert s is not None and s.op == "snap_left" and s.exe_name == "msedge.exe"

    assert interpret_window_command("close wingsuit") is None
    assert interpret_window_command("minimize unknownapp") is None
    assert interpret_window_command("write a report in notepad") is None
