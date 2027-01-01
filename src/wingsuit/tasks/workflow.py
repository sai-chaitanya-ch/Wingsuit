"""Provider-independent agentic workflow runner: Plan -> Execute -> Observe -> Verify -> Recover.

Checkpoints every step in `TaskStore` (`task_checkpoints` SQLite table) so an
interrupted or failed multi-step workflow can resume cleanly from the next
unfinished step without re-executing completed actions. Confirmation gates are
default-deny: steps marked `requires_confirm=True` never execute without an
explicit approval hook returning True.
"""

from __future__ import annotations

import re
from collections.abc import Awaitable, Callable
from dataclasses import asdict, dataclass, field, replace
from typing import Any

from . import TaskCheckpoint, TaskStore

# Best-effort scrubbing before storing error/observation text in SQLite checkpoints.
_SECRET_PATTERNS = (
    re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._\-]{8,}"),
    re.compile(r"\bsk-[A-Za-z0-9_\-]{12,}"),
    re.compile(r"\bAIza[0-9A-Za-z_\-]{16,}"),
)


def _redact(text: str | None) -> str | None:
    if not text:
        return text
    out = text
    for pat in _SECRET_PATTERNS:
        out = pat.sub("[REDACTED]", out)
    return out


def is_continue_intent(text: str) -> bool:
    """True when the user asks to resume an interrupted/previous task."""
    norm = " ".join((text or "").strip().lower().rstrip(".!?,;").split())
    return norm in {
        "continue",
        "continue the task",
        "continue the task you were doing",
        "resume",
        "resume task",
        "resume the task",
        "resume last task",
        "continue where we left off",
        "pick up where we left off",
        "aage badho",
        "kaam continue karo",
    }


@dataclass(frozen=True)
class WorkflowStep:
    id: str
    action: str
    description: str
    verify_hint: str = ""
    requires_confirm: bool = False
    max_retries: int = 1
    fallback_action: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> WorkflowStep:
        return cls(
            id=str(data["id"]),
            action=str(data["action"]),
            description=str(data.get("description") or data["action"]),
            verify_hint=str(data.get("verify_hint") or ""),
            requires_confirm=bool(data.get("requires_confirm", False)),
            max_retries=max(0, int(data.get("max_retries", 1))),
            fallback_action=data.get("fallback_action"),
        )


@dataclass(frozen=True)
class Observation:
    summary: str
    data: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True)
class VerificationResult:
    ok: bool
    reason: str = ""


@dataclass(frozen=True)
class StepOutcome:
    step_id: str
    status: str  # done | failed | needs_confirm | interrupted
    attempts: int
    observation: str = ""
    verification: str = ""
    error: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass(frozen=True)
class WorkflowResult:
    task_id: int
    goal: str
    status: str  # done | interrupted | needs_confirm | failed
    completed_steps: list[dict[str, Any]]
    next_index: int
    total_steps: int
    last_error: str | None = None
    resumed_from: int = 0


def build_resume_context(cp: TaskCheckpoint) -> str:
    """Summarize checkpoint progress safely for user display or planner context."""
    done = len(cp.completed_steps)
    total = len(cp.plan)
    next_desc = "none"
    if 0 <= cp.next_index < total:
        next_desc = str(cp.plan[cp.next_index].get("description") or cp.plan[cp.next_index].get("action") or "next")
    err = f" Last issue: {cp.last_error}" if cp.last_error else ""
    return f"Resuming '{cp.goal}' ({done}/{total} steps done). Next: {next_desc}.{err}"


PlannerFn = Callable[[str, str | None], Awaitable[list[WorkflowStep]]]
ExecutorFn = Callable[[WorkflowStep, Observation | None], Awaitable[None]]
ObserverFn = Callable[[WorkflowStep], Awaitable[Observation]]
VerifierFn = Callable[[WorkflowStep, Observation], Awaitable[VerificationResult]]
RecovererFn = Callable[[WorkflowStep, Observation | None, str, int], Awaitable[WorkflowStep | None]]
ConfirmFn = Callable[[WorkflowStep], Awaitable[bool]]
CancelFn = Callable[[], bool]
EventFn = Callable[[str, dict[str, Any]], None]


class WorkflowRunner:
    """Runs multi-step agentic workflows with explicit verification, recovery, and checkpoints."""

    def __init__(
        self,
        store: TaskStore,
        *,
        planner: PlannerFn,
        executor: ExecutorFn,
        observer: ObserverFn,
        verifier: VerifierFn,
        recoverer: RecovererFn | None = None,
        confirm_check: ConfirmFn | None = None,
        cancel_check: CancelFn | None = None,
        on_event: EventFn | None = None,
    ):
        self.store = store
        self.planner = planner
        self.executor = executor
        self.observer = observer
        self.verifier = verifier
        self.recoverer = recoverer
        self.confirm_check = confirm_check
        self.cancel_check = cancel_check or (lambda: False)
        self.on_event = on_event or (lambda _phase, _data: None)

    def _emit(self, phase: str, **data: Any) -> None:
        self.on_event(phase, data)

    async def run(self, goal: str, *, target_app: str | None = None, task_id: int | None = None) -> WorkflowResult:
        """Plan and execute a new workflow from scratch."""
        clean_goal = goal.strip()
        if not clean_goal:
            raise ValueError("workflow goal cannot be empty")
        if task_id is None:
            task_id = self.store.add(clean_goal, activate=True).id

        plan = await self.planner(clean_goal, target_app)
        plan_dicts = [s.to_dict() for s in plan]
        self._emit("plan", task_id=task_id, goal=clean_goal, steps=len(plan))
        self.store.save_checkpoint(
            task_id=task_id,
            goal=clean_goal,
            plan=plan_dicts,
            completed_steps=[],
            next_index=0,
            status="running",
            target_app=target_app,
        )
        return await self._run_from(task_id, clean_goal, plan, [], 0, target_app, resumed_from=0)

    async def resume(self, task_id: int | None = None) -> WorkflowResult | None:
        """Resume a specific or latest interrupted/failed checkpoint without redoing completed steps."""
        cp = self.store.get_checkpoint(task_id) if task_id is not None else self.store.latest_resumable_checkpoint()
        if cp is None or cp.status == "done":
            return None
        plan = [WorkflowStep.from_dict(d) for d in cp.plan]
        self._emit("resume", task_id=cp.task_id, context=build_resume_context(cp), next_index=cp.next_index)
        return await self._run_from(
            cp.task_id,
            cp.goal,
            plan,
            list(cp.completed_steps),
            cp.next_index,
            cp.target_app,
            resumed_from=cp.next_index,
        )

    async def _run_from(
        self,
        task_id: int,
        goal: str,
        plan: list[WorkflowStep],
        completed: list[dict[str, Any]],
        start_index: int,
        target_app: str | None,
        *,
        resumed_from: int,
    ) -> WorkflowResult:
        plan_dicts = [s.to_dict() for s in plan]
        last_obs: Observation | None = None

        for idx in range(start_index, len(plan)):
            if self.cancel_check():
                self.store.save_checkpoint(
                    task_id=task_id,
                    goal=goal,
                    plan=plan_dicts,
                    completed_steps=completed,
                    next_index=idx,
                    status="interrupted",
                    target_app=target_app,
                    last_error="Cancelled by user.",
                )
                self._emit("interrupted", task_id=task_id, next_index=idx)
                return WorkflowResult(
                    task_id=task_id,
                    goal=goal,
                    status="interrupted",
                    completed_steps=completed,
                    next_index=idx,
                    total_steps=len(plan),
                    last_error="Cancelled by user.",
                    resumed_from=resumed_from,
                )

            base_step = plan[idx]
            # Default-deny confirmation gate: never execute sensitive steps without explicit approval.
            if base_step.requires_confirm:
                approved = await self.confirm_check(base_step) if self.confirm_check is not None else False
                if not approved:
                    msg = f"Confirmation required for step '{base_step.id}': {base_step.description}"
                    self.store.save_checkpoint(
                        task_id=task_id,
                        goal=goal,
                        plan=plan_dicts,
                        completed_steps=completed,
                        next_index=idx,
                        status="interrupted",
                        target_app=target_app,
                        last_error=msg,
                    )
                    self._emit(
                        "needs_confirm", task_id=task_id, step_id=base_step.id, description=base_step.description
                    )
                    return WorkflowResult(
                        task_id=task_id,
                        goal=goal,
                        status="needs_confirm",
                        completed_steps=completed,
                        next_index=idx,
                        total_steps=len(plan),
                        last_error=msg,
                        resumed_from=resumed_from,
                    )

            step = base_step
            obs: Observation | None = None
            last_err: str | None = None
            max_attempts = 1 + base_step.max_retries
            step_ok = False
            attempts_used = 0
            verify_reason = ""

            for attempt in range(1, max_attempts + 1):
                if self.cancel_check():
                    self.store.save_checkpoint(
                        task_id=task_id,
                        goal=goal,
                        plan=plan_dicts,
                        completed_steps=completed,
                        next_index=idx,
                        status="interrupted",
                        target_app=target_app,
                        last_error="Cancelled by user.",
                    )
                    self._emit("interrupted", task_id=task_id, next_index=idx)
                    return WorkflowResult(
                        task_id=task_id,
                        goal=goal,
                        status="interrupted",
                        completed_steps=completed,
                        next_index=idx,
                        total_steps=len(plan),
                        last_error="Cancelled by user.",
                        resumed_from=resumed_from,
                    )

                attempts_used = attempt
                try:
                    self._emit("execute", task_id=task_id, step_id=step.id, action=step.action, attempt=attempt)
                    await self.executor(step, last_obs)

                    obs = await self.observer(step)
                    obs_summary = _redact(obs.summary) or ""
                    last_obs = Observation(summary=obs_summary, data=obs.data)
                    self._emit("observe", task_id=task_id, step_id=step.id, summary=obs_summary, attempt=attempt)

                    ver = await self.verifier(step, last_obs)
                    verify_reason = _redact(ver.reason) or ""
                    self._emit(
                        "verify", task_id=task_id, step_id=step.id, ok=ver.ok, reason=verify_reason, attempt=attempt
                    )
                    if ver.ok:
                        step_ok = True
                        break
                    last_err = verify_reason or f"verification failed for step '{step.id}'"
                except Exception as exc:
                    last_err = _redact(f"{type(exc).__name__}: {exc}") or "step error"

                if attempt < max_attempts:
                    recovered: WorkflowStep | None = None
                    if self.recoverer is not None:
                        recovered = await self.recoverer(step, last_obs, last_err, attempt)
                    elif base_step.fallback_action and step.action != base_step.fallback_action:
                        recovered = replace(step, action=base_step.fallback_action)
                    if recovered is not None:
                        # Never let recovery silently drop a confirmation requirement.
                        step = replace(recovered, requires_confirm=base_step.requires_confirm)
                    self._emit("recover", task_id=task_id, step_id=step.id, next_action=step.action, reason=last_err)

            if not step_ok:
                safe_err = _redact(last_err) or "step failed"
                self.store.save_checkpoint(
                    task_id=task_id,
                    goal=goal,
                    plan=plan_dicts,
                    completed_steps=completed,
                    next_index=idx,
                    status="failed",
                    target_app=target_app,
                    last_error=safe_err,
                )
                self._emit("failed", task_id=task_id, step_id=base_step.id, error=safe_err)
                return WorkflowResult(
                    task_id=task_id,
                    goal=goal,
                    status="failed",
                    completed_steps=completed,
                    next_index=idx,
                    total_steps=len(plan),
                    last_error=safe_err,
                    resumed_from=resumed_from,
                )

            outcome = StepOutcome(
                step_id=base_step.id,
                status="done",
                attempts=attempts_used,
                observation=last_obs.summary if last_obs else "",
                verification=verify_reason,
            )
            completed.append(outcome.to_dict())
            self.store.save_checkpoint(
                task_id=task_id,
                goal=goal,
                plan=plan_dicts,
                completed_steps=completed,
                next_index=idx + 1,
                status="running",
                target_app=target_app,
            )
            self._emit("checkpoint", task_id=task_id, next_index=idx + 1, total=len(plan))

        self.store.save_checkpoint(
            task_id=task_id,
            goal=goal,
            plan=plan_dicts,
            completed_steps=completed,
            next_index=len(plan),
            status="done",
            target_app=target_app,
        )
        self.store.done(task_id)
        self._emit("done", task_id=task_id, total=len(plan))
        return WorkflowResult(
            task_id=task_id,
            goal=goal,
            status="done",
            completed_steps=completed,
            next_index=len(plan),
            total_steps=len(plan),
            resumed_from=resumed_from,
        )
