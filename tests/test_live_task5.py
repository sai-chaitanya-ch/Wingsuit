"""Task 5 tests: Live mid-task steering, routing, local-voice privacy guard,
Gemini Live config/resilience, and credential scrubbing (all mocked/offline)."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from wingsuit.config import Config
from wingsuit.live.agent import LiveAgent, classify_steering
from wingsuit.live.fake import FakeLiveBackend
from wingsuit.live.gemini import GeminiLiveBackend
from wingsuit.providers.gemini_live import MAX_VIDEO_FPS, ProviderError
from wingsuit.server.session import Session


class _Clock:
    def __init__(self):
        self.t = 10.0

    def now(self) -> float:
        return self.t


class _FakeSession:
    def __init__(self):
        self.clock = _Clock()
        self.emitted: list[tuple[str, dict]] = []
        self.stopped = 0

    async def emit(self, kind: str, **data) -> None:
        self.emitted.append((kind, data))

    async def emit_media(self, kind: int, payload: bytes) -> None:
        pass

    async def stop(self) -> None:
        self.stopped += 1


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        ("Wait.", "stop"),
        ("hold on", "stop"),
        ("Stop and show me first.", "stop"),
        ("ruko", "stop"),
        ("Continue.", "continue"),
        ("resume", "continue"),
        ("Explain what you're doing.", "explain"),
        ("what are you doing?", "explain"),
        ("Don't click that.", "steer"),
        ("Use the other button.", "steer"),
        ("Go back.", "steer"),
        ("What apps are open?", "normal"),
    ],
)
def test_classify_steering_covers_live_mid_task_phrases(text: str, expected: str):
    assert classify_steering(text) == expected


def test_live_agent_send_user_text_interrupts_steers_and_resumes():
    async def run():
        backend = FakeLiveBackend("fixture")
        sent: list[str] = []
        orig_send_text = backend.send_text

        async def spy_send_text(t: str) -> None:
            sent.append(t)
            await orig_send_text(t)

        backend.send_text = spy_send_text
        s = _FakeSession()
        agent = LiveAgent(s, backend, resolver=SimpleNamespace(), decider=None, speak=True)

        # Simulate an in-flight tool call.
        cancelled = False

        async def slow_tool():
            nonlocal cancelled
            try:
                await asyncio.sleep(5)
            except asyncio.CancelledError:
                cancelled = True
                raise

        t = asyncio.create_task(slow_tool())
        agent._tool_tasks["c1"] = t
        await asyncio.sleep(0)

        # "Explain what you're doing." cancels pending tool + sends explain-first prompt.
        k = await agent.send_user_text("Explain what you're doing.")
        await asyncio.sleep(0.01)
        assert k == "explain"
        assert cancelled is True
        assert any(kind == "live.activity" and data.get("interrupted") is True for kind, data in s.emitted)
        assert sent[-1].startswith("The user paused actions and asked you to explain first")

        # "Wait." pauses actions via _spoken_stop while keeping Live session alive.
        k2 = await agent.send_user_text("Wait.")
        assert k2 == "stop"
        assert agent.heard_stop is True
        assert s.stopped == 1

        # "Continue." clears heard_stop cleanly.
        k3 = await agent.send_user_text("Continue.")
        assert k3 == "continue"
        assert agent.heard_stop is False

    asyncio.run(run())


def test_gemini_live_backend_requires_key_and_enforces_video_cap_and_resumption():
    with pytest.raises(ProviderError, match="no Gemini API key"):
        GeminiLiveBackend("gemini-live-1", api_key=None)

    b = GeminiLiveBackend("gemini-live-1", api_key="secret-test-key")
    assert b.max_fps == MAX_VIDEO_FPS == 1.0
    assert b.config.enable_context_compression is True
    assert b.config.enable_session_resumption is True
    assert "secret-test-key" not in b.name
    assert "secret-test-key" not in repr(b.config)


def test_session_refuses_live_when_voice_stays_local():
    async def run():
        emitted: list[tuple[str, dict]] = []
        cfg = Config(stt="whisper-local", live_provider="gemini-live:gemini-live-1")
        s = Session(cfg)

        async def cap_emit(kind: str, **data):
            emitted.append((kind, data))

        s.emit = cap_emit
        with pytest.raises(ValueError, match="voice stays on this Mac"):
            await s.live_start("gemini-live:gemini-live-1", speak=True)
        assert emitted and emitted[0][0] == "live.state" and emitted[0][1]["on"] is False

    asyncio.run(run())
