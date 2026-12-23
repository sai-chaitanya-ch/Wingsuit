"""Phase 0 regressions: Background mode must never report false success when input fails or changes nothing."""

import asyncio
from io import BytesIO

from PIL import Image

from brain_host import as_brain_host
from wingsuit.decide import get_decider
from wingsuit.types import Frame

from test_brain import make


def _jpeg(color: str) -> bytes:
    buf = BytesIO()
    Image.new("RGB", (128, 96), color).save(buf, "JPEG")
    return buf.getvalue()


def test_local_decider_unverified_background_type_never_passes_without_screen_change(monkeypatch):
    """With LocalDecider, a `type` command that leaves the screen unchanged must not return done."""
    as_brain_host(monkeypatch, "windows")
    decider = get_decider("local")
    scripts = [
        'type "hello"\ndone "typed hello"\n',
        'type "hello"\ndone "typed hello"\n',
    ]
    brain, provider, backend, _ = make(
        scripts,
        decider=decider,
        background=True,
        platform="windows",
        app_client=True,
        app_response_timeout_s=0.05,
        early_done_threshold=None,
        max_turns=2,
    )
    brain.cfg.dry_run = False
    # Force constant unchanged frames (Wait-for-change sees 0 screen changes).
    same = _jpeg("white")
    brain.ring.push(Frame(same, 1280, 831, brain.clock.now()))

    result = asyncio.run(brain.run("type hello into Notepad"))
    assert result.status == "unverified", f"expected unverified, got {result.status!r} ({result.error})"
    assert "no verdict" in (result.error or "").lower() or "changed nothing" in (result.error or "").lower()


def test_local_decider_background_type_succeeds_when_screen_changes(monkeypatch):
    """When mutating input produces an actual screen change, LocalDecider + _settle verify success."""
    as_brain_host(monkeypatch, "windows")
    decider = get_decider("local")
    brain, provider, backend, _ = make(
        ['type "hello"\ndone "typed hello"\n'],
        decider=decider,
        background=True,
        platform="windows",
        app_client=True,
        app_response_timeout_s=0.3,
        early_done_threshold=None,
        max_turns=2,
    )
    brain.cfg.dry_run = False
    frame_a = _jpeg("white")
    frame_b = _jpeg("black")
    brain.ring.push(Frame(frame_a, 1280, 831, brain.clock.now()))

    orig_execute = brain.executor.execute

    async def execute_and_paint(cmd, frame):
        res = await orig_execute(cmd, frame)
        if cmd.verb == "type" and res.error is None:
            brain.ring.push(Frame(frame_b, 1280, 831, brain.clock.now() + 0.01))
        return res

    brain.executor.execute = execute_and_paint
    result = asyncio.run(brain.run("type hello into Notepad"))
    assert result.status == "done", f"expected done, got {result.status!r} ({result.error})"
    assert result.summary == "typed hello"


def test_local_decider_rejects_unacted_done_claim_in_live_mode(monkeypatch):
    """Skipping actions and immediately claiming done offline must not succeed in non-dry-run mode."""
    as_brain_host(monkeypatch, "windows")
    decider = get_decider("local")
    brain, _, _, _ = make(
        ['done "already typed"\n'],
        decider=decider,
        background=True,
        platform="windows",
        app_client=True,
        app_response_timeout_s=0.05,
        early_done_threshold=None,
        max_turns=1,
    )
    brain.cfg.dry_run = False
    result = asyncio.run(brain.run("type hello in Notepad"))
    assert result.status == "unverified"
