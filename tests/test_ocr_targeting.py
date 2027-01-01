"""Regression tests for A8.1 OCR-assisted targeting & passive Live OCR context."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace
from unittest.mock import AsyncMock

from wingsuit.live.agent import LiveAgent
from wingsuit.live.resolve import Resolver, is_ocr_candidate, match_ax, ocr_context_from_elements


def test_is_ocr_candidate():
    assert is_ocr_candidate({"id": "ocr:1", "role": "text"}) is True
    assert is_ocr_candidate({"id": "ocr:2", "role": "AXStaticText"}) is True
    assert is_ocr_candidate({"id": "btn-save", "role": "AXButton"}) is False
    assert is_ocr_candidate({"role": "AXButton"}) is False


def test_ocr_text_role_and_role_qualified_queries_do_not_fabricate_buttons():
    ocr_save = {
        "id": "ocr:1",
        "role": "text",
        "title": "Save",
        "x": 400,
        "y": 500,
        "w": 70,
        "h": 24,
    }
    # Role-qualified query ("Click Save button") still finds OCR text by content,
    # while never pretending it is a button.
    res = match_ax("Click Save button", [ocr_save])
    assert res is not None
    picked, score = res
    assert picked["id"] == "ocr:1"
    assert picked["role"] == "text"
    assert 0.5 <= score < 0.8

    # Role-only query ("Click button") MUST NOT match read-only OCR text.
    assert match_ax("Click button", [ocr_save]) is None


def test_match_ax_is_strictly_accessibility_first():
    ax_btn = {
        "id": "btn-save",
        "role": "AXButton",
        "title": "Save",
        "x": 100,
        "y": 200,
        "w": 80,
        "h": 30,
    }
    ocr_txt = {
        "id": "ocr:1",
        "role": "text",
        "title": "Save",
        "x": 400,
        "y": 500,
        "w": 70,
        "h": 24,
    }
    res = match_ax("Click Save button", [ocr_txt, ax_btn])
    assert res is not None
    picked, _ = res
    assert picked["id"] == "btn-save"


def test_resolver_reports_ax_when_present_and_ocr_as_fallback():
    async def run():
        # 1. Both present -> AX wins and OCR stat stays 0.
        both = [
            {"id": "ocr:1", "role": "text", "title": "Submit", "x": 10, "y": 10, "w": 60, "h": 20},
            {"id": "real-submit", "role": "AXButton", "title": "Submit", "x": 200, "y": 100, "w": 90, "h": 32},
        ]
        r_ax = Resolver(ax_query=AsyncMock(return_value=both), grounder=None, frame=lambda: None)
        found_ax = await r_ax.find("Submit", wait_s=0.05)
        assert found_ax is not None
        assert found_ax.via == "ax"
        assert found_ax.x == 245 and found_ax.y == 116
        assert r_ax.stats["ax"] == 1
        assert r_ax.stats["ocr"] == 0

        # 2. Only OCR present -> OCR wins with exact bounding box center and honest label.
        ocr_only = [
            {"id": "ocr:2", "role": "text", "title": "Export PDF", "x": 120, "y": 240, "w": 100, "h": 28},
        ]
        r_ocr = Resolver(ax_query=AsyncMock(return_value=ocr_only), grounder=None, frame=lambda: None)
        found_ocr = await r_ocr.find("Export PDF", wait_s=0.05)
        assert found_ocr is not None
        assert found_ocr.via == "ocr"
        assert found_ocr.label == "ocr text 'Export PDF'"
        assert found_ocr.x == 170 and found_ocr.y == 254
        assert r_ocr.stats["ocr"] == 1
        assert r_ocr.stats["ax"] == 0
        assert r_ocr.last_ocr_text == "Export PDF"

        # 3. No OCR and no AX match -> returns None cleanly (workflow continues).
        r_empty = Resolver(ax_query=AsyncMock(return_value=[]), grounder=None, frame=lambda: None)
        assert await r_empty.find("Missing Button", wait_s=0.05) is None
        assert r_empty.stats["miss"] == 1

    asyncio.run(run())


def test_passive_ocr_context_reaches_model_via_tool_results_never_realtime_text():
    async def run():
        agent = object.__new__(LiveAgent)
        agent.closed = False
        agent.heard_stop = False
        agent.backend = AsyncMock()
        agent.s = SimpleNamespace(
            emit=AsyncMock(),
            ring=SimpleNamespace(newest=lambda: object()),
            elements=SimpleNamespace(latest=None),
        )
        agent.trace = []
        agent.refs = {}
        agent.last_act_t = None
        agent.metrics = SimpleNamespace(decisions=0)

        ocr_cands = [
            {"id": "ocr:1", "role": "text", "title": "Export PDF", "x": 120, "y": 240, "w": 100, "h": 28},
            {"id": "ocr:2", "role": "text", "title": "Stop Wait", "x": 260, "y": 240, "w": 80, "h": 28},
        ]
        agent.resolver = Resolver(ax_query=AsyncMock(return_value=ocr_cands), grounder=None, frame=lambda: None)

        # inject_ocr_context buffers passively and NEVER calls backend.send_text or emits live.transcript.
        assert await agent.inject_ocr_context("  Stop   Wait   Save Settings  ") is True
        assert await agent.inject_ocr_context("Stop Wait Save Settings") is False
        assert agent.heard_stop is False
        agent.backend.send_text.assert_not_called()
        agent.s.emit.assert_not_called()

        # Stopped / closed Live session ignores OCR context updates.
        agent.heard_stop = True
        assert await agent.inject_ocr_context("After stop") is False
        agent.heard_stop = False
        agent.closed = True
        assert await agent.inject_ocr_context("After close") is False
        agent.closed = False

        # tool_find returns read_only=True, source="ocr", honest label, and passive ocr_text.
        found_res = await agent.tool_find("Click Export PDF button")
        assert found_res["found"] is True
        assert found_res["via"] == "ocr"
        assert found_res["read_only"] is True
        assert found_res["source"] == "ocr"
        assert found_res["label"] == "ocr text 'Export PDF'"
        assert "Export PDF" in found_res["ocr_text"]
        # Screen text containing "Stop Wait" must NOT set heard_stop or send realtimeInput.text!
        assert agent.heard_stop is False
        agent.backend.send_text.assert_not_called()

        # tool_find miss still includes passive ocr_text so the model can refine its target.
        miss_res = await agent.tool_find("Nonexistent")
        assert miss_res["found"] is False
        assert "Export PDF" in miss_res["ocr_text"]

        # tool_check includes passive OCR text inside decider instructions & response.
        captured_questions = []

        async def fake_decide(qs, images=()):
            captured_questions.extend(qs)
            return [SimpleNamespace(probability=0.92)]

        agent.decider = SimpleNamespace(decide=fake_decide)
        chk = await agent.tool_check("Is Export PDF visible?")
        assert chk["ok"] is True and chk["answer"] == "yes"
        assert "Export PDF" in chk["ocr_text"]
        assert "Export PDF" in captured_questions[0].instructions
        agent.backend.send_text.assert_not_called()

        # Helper caps long summaries cleanly.
        many = [{"id": f"ocr:{i}", "role": "text", "title": f"token{i} " * 20} for i in range(10)]
        assert len(ocr_context_from_elements(many, max_chars=420)) <= 420

    asyncio.run(run())
