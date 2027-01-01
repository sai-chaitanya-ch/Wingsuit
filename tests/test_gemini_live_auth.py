"""Regression tests for Gemini API key isolation & Gemini Live WebSocket auth."""

from __future__ import annotations

import asyncio
from unittest.mock import AsyncMock, MagicMock, patch

from wingsuit.config import Config
from wingsuit.live import DEFAULT_LIVE, fallbacks, make_backend
from wingsuit.providers.gemini_live import GeminiLiveSession
from websockets.exceptions import ConnectionClosedError
from websockets.frames import Close


def test_gemini_api_key_isolated_from_omniroute_key(monkeypatch):
    monkeypatch.delenv("GEMINI_API_KEY", raising=False)
    monkeypatch.delenv("GOOGLE_API_KEY", raising=False)
    monkeypatch.setenv("OPENAI_COMPATIBLE_API_KEY", "omniroute-only-key")

    cfg = Config()
    assert cfg.api_key("gemini") is None
    assert cfg.api_key("openai-compatible") == "omniroute-only-key"

    monkeypatch.setenv("GEMINI_API_KEY", "fake-gemini-key-for-test")
    assert cfg.api_key("gemini") == "fake-gemini-key-for-test"
    assert cfg.api_key_source("gemini") == "GEMINI_API_KEY"

    backend = make_backend(DEFAULT_LIVE, cfg)
    assert backend._key == "fake-gemini-key-for-test"
    assert backend.model == "gemini-live-1"
    assert "gemini-live:gemini-4-live" in fallbacks(DEFAULT_LIVE)


def test_gemini_live_connect_uses_x_goog_api_key_and_redacts_1007_error():
    async def run():
        secret = "fake-secret-token-never-print"
        captured_headers = {}

        class FakeCM:
            async def __aenter__(self):
                ws = MagicMock()
                ws.send = AsyncMock()
                ws.recv = AsyncMock(
                    side_effect=ConnectionClosedError(
                        Close(1007, f"API key not valid for {secret}"),
                        None,
                    )
                )
                return ws

            async def __aexit__(self, *args):
                return False

        def fake_connect(url, **kwargs):
            captured_headers.update(kwargs.get("additional_headers") or {})
            return FakeCM()

        session = GeminiLiveSession(model="gemini-live-1", api_key=secret)
        with patch("wingsuit.providers.gemini_live.connect", side_effect=fake_connect):
            try:
                await session.connect()
                raise AssertionError("expected ProviderError on code 1007")
            except Exception as exc:
                msg = str(exc)
                assert "1007" in msg
                assert "API key not valid" in msg
                assert secret not in msg

        assert captured_headers == {"x-goog-api-key": secret}

    asyncio.run(run())
