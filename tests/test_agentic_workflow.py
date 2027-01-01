"""Tests for checkpointed agentic workflows: Plan -> Execute -> Observe -> Verify -> Recover."""

from __future__ import annotations

import asyncio

from wingsuit.tasks import TaskStore
from wingsuit.tasks.workflow import (
    Observation,
    VerificationResult,
    WorkflowRunner,
    WorkflowStep,
    build_resume_context,
    is_continue_intent,
)


def _plan_three():
    return [
        WorkflowStep(id="s1", action="open_browser", description="Open Brave", verify_hint="window visible"),
        WorkflowStep(
            id="s2",
            action="search_youtube",
            description="Search Blinding Lights on YouTube",
            verify_hint="results shown",
            max_retries=1,
            fallback_action="open_search_url",
        ),
        WorkflowStep(id="s3", action="play_first", description="Play first result", verify_hint="SMTC playing"),
    ]


def test_workflow_runs_full_plan_execute_observe_verify_cycle():
    store = TaskStore(":memory:")
    phases: list[str] = []
    executed: list[str] = []

    async def planner(goal, target_app):
        assert goal == "Play Blinding Lights"
        assert target_app == "Brave"
        return _plan_three()

    async def executor(step, prev_obs):
        executed.append(step.action)

    async def observer(step):
        return Observation(summary=f"observed:{step.action}", data={"ok": True})

    async def verifier(step, obs):
        return VerificationResult(ok=obs.data["ok"], reason="verified")

    runner = WorkflowRunner(
        store,
        planner=planner,
        executor=executor,
        observer=observer,
        verifier=verifier,
        on_event=lambda p, _d: phases.append(p),
    )
    res = asyncio.run(runner.run("Play Blinding Lights", target_app="Brave"))
    assert res.status == "done"
    assert res.next_index == 3 and res.total_steps == 3
    assert executed == ["open_browser", "search_youtube", "play_first"]
    assert phases[0] == "plan"
    assert "execute" in phases and "observe" in phases and "verify" in phases and phases[-1] == "done"
    cp = store.get_checkpoint(res.task_id)
    assert cp is not None and cp.status == "done" and len(cp.completed_steps) == 3
    assert store.latest_resumable_checkpoint() is None
    store.close()


def test_workflow_recovers_after_failed_verification_and_fallback():
    store = TaskStore(":memory:")
    executed: list[str] = []
    events: list[str] = []

    async def planner(_goal, _app):
        return _plan_three()

    async def executor(step, _prev):
        executed.append(step.action)

    async def observer(step):
        # First attempt of s2 fails verification; fallback_action succeeds!
        return Observation(summary=f"state:{step.action}", data={"ready": step.action != "search_youtube"})

    async def verifier(_step, obs):
        return VerificationResult(ok=obs.data["ready"], reason="ready" if obs.data["ready"] else "search bar missed")

    runner = WorkflowRunner(
        store,
        planner=planner,
        executor=executor,
        observer=observer,
        verifier=verifier,
        on_event=lambda p, _d: events.append(p),
    )
    res = asyncio.run(runner.run("Play music"))
    assert res.status == "done"
    assert executed == ["open_browser", "search_youtube", "open_search_url", "play_first"]
    assert "recover" in events
    assert res.completed_steps[1]["attempts"] == 2
    store.close()


def test_workflow_interrupt_and_resume_skips_completed_steps(tmp_path):
    db_path = tmp_path / "tasks.db"
    store1 = TaskStore(db_path)
    executed: list[str] = []
    cancel_flag = {"stop": False}

    async def planner(_goal, _app):
        return _plan_three()

    async def executor(step, _prev):
        executed.append(step.action)
        if step.id == "s2":
            cancel_flag["stop"] = True  # interrupt after s2 completes

    async def observer(step):
        return Observation(summary=f"ok:{step.id}")

    async def verifier(_step, _obs):
        return VerificationResult(ok=True, reason="ok")

    r1 = WorkflowRunner(
        store1,
        planner=planner,
        executor=executor,
        observer=observer,
        verifier=verifier,
        cancel_check=lambda: cancel_flag["stop"],
    )
    first = asyncio.run(r1.run("Play Blinding Lights"))
    assert first.status == "interrupted"
    assert first.next_index == 2
    assert executed == ["open_browser", "search_youtube"]
    store1.close()

    # Reopen from disk in a brand-new TaskStore and resume at step 3 only!
    store2 = TaskStore(db_path)
    cp = store2.latest_resumable_checkpoint()
    assert cp is not None and cp.next_index == 2
    assert "2/3 steps done" in build_resume_context(cp)
    assert "Play first result" in build_resume_context(cp)

    resumed_exec: list[str] = []

    async def exec2(step, _prev):
        resumed_exec.append(step.action)

    r2 = WorkflowRunner(store2, planner=planner, executor=exec2, observer=observer, verifier=verifier)
    second = asyncio.run(r2.resume())
    assert second is not None and second.status == "done"
    assert second.resumed_from == 2
    assert resumed_exec == ["play_first"], "must never re-execute completed steps 1 and 2"
    store2.close()


def test_workflow_default_deny_confirmation_and_secret_redaction():
    store = TaskStore(":memory:")
    executed: list[str] = []

    async def planner(_goal, _app):
        return [
            WorkflowStep(id="s1", action="draft", description="Draft message"),
            WorkflowStep(id="s2", action="send", description="Send email", requires_confirm=True),
        ]

    async def executor(step, _prev):
        executed.append(step.action)

    async def observer(step):
        return Observation(summary=f"done:{step.id}")

    async def verifier(_step, _obs):
        return VerificationResult(ok=True)

    # No confirm_check -> default-deny!
    r_deny = WorkflowRunner(store, planner=planner, executor=executor, observer=observer, verifier=verifier)
    res1 = asyncio.run(r_deny.run("Send update"))
    assert res1.status == "needs_confirm" and res1.next_index == 1
    assert executed == ["draft"]

    # Resume with explicit user approval -> runs s2 only.
    async def approve(_step):
        return True

    r_ok = WorkflowRunner(
        store, planner=planner, executor=executor, observer=observer, verifier=verifier, confirm_check=approve
    )
    res2 = asyncio.run(r_ok.resume(res1.task_id))
    assert res2 is not None and res2.status == "done"
    assert executed == ["draft", "send"]

    # Secret redaction on failing step.
    async def fail_exec(_step, _prev):
        raise RuntimeError("HTTP 401 Authorization: Bearer secret_token_1234567890 sk-1234567890abcdef")

    r_fail = WorkflowRunner(store, planner=planner, executor=fail_exec, observer=observer, verifier=verifier)
    res3 = asyncio.run(r_fail.run("Bad auth call"))
    assert res3.status == "failed" and res3.last_error is not None
    assert "secret_token_1234567890" not in res3.last_error
    assert "sk-1234567890abcdef" not in res3.last_error
    assert "[REDACTED]" in res3.last_error
    store.close()


def test_continue_intent_phrases():
    assert is_continue_intent("Continue the task you were doing.")
    assert is_continue_intent("resume last task")
    assert is_continue_intent("aage badho")
    assert not is_continue_intent("open youtube")
