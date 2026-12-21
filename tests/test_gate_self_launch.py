"""The agent must not start a second Wingsuit agent by typing its CLI into a
terminal (public #63). On a real Windows run under `--live`, `open` failed and
the model typed the `wingsuit run --live --yes-live ...` command it saw on
screen into a terminal, then pressed Return, at risk 0.

A typed Wingsuit command that can act (run, serve, connect, mcp) asks. One
that also turns the new agent's checks off (--yes-live, --no-confirm, any
prefix the CLI accepts, or `connect --confirmations off`) is refused. The
fake decider scores every action 0 (as in the report), so no model is called.
"""

import asyncio
import time

import pytest

from wingsuit.commands import MAX_TYPE_CHARS, parse_line
from wingsuit.decide.fake import FakeDecider
from wingsuit.safety.gate import LINE_BREAKS, SafetyGate, starts_wingsuit_agent

from brain_host import as_brain_host

TERMINAL = 'text area "Terminal"'

DENY = [
    "wingsuit run --live --yes-live --text hi",
    'wingsuit run --live --yes-live --max-turns 3 --text "open Notepad and type: hello"',
    "wingsuit run --li --yes --text hi",  # argparse prefixes: live, yes-live
    "python -m wingsuit run --live --no-c --text hi",
    "python3.12 -m wingsuit run --live --no-confirm",
    "WINGSUIT run --LIVE --YES-LIVE --text hi",
    "uvx wingsuit run --live --yes-live --text hi",
    "~/.local/bin/wingsuit run --live --yes-live --text hi",
    "wi''ngsuit run --live --yes-live --text hi",
    "cd ~; wingsuit run --live --yes-live --text hi",
    "true && wingsuit run --live --no-confirm --text hi",
    "wingsuit-client connect --mode drive --confirmations off",
    "wingsuit connect --mode drive --confirmations=off",
    "wingsuit connect --mode drive --drive-consent --confirm yes",  # a headless client then says yes to every confirmation
    # Separators inside the quoted task text do not end the command.
    'wingsuit run --live --text "open Notepad (or WordPad) and type hi" --yes-live',
    'wingsuit run --live --text "open Notes; type a, b & c" --yes-live',
    # An interpreter by path, and the -m form with .cli the app itself uses.
    ".venv/bin/python -m wingsuit run --live --yes-live",
    "/usr/bin/python3 -I -B -m wingsuit.cli run --live --no-confirm",
    "echo hi\nwingsuit run --live --yes-live --text hi",  # not wingsuit: the export renames \bosk\b only
    "`wingsuit run --live --yes-live --text hi`",  # raw Markdown pasted into a shell substitutes it
    "cd x; (wingsuit run --live --yes-live --text hi)",
    # A line that starts with the command is refused, even in a Markdown code block.
    "```\nwingsuit run --live --yes-live\n```",
    "    wingsuit run --live --yes-live",
    "x=$(wingsuit run --live --yes-live --text hi)",
]

CONFIRM = [
    "wingsuit run --live --text hi",
    "wingsuit run --text hi",
    "uvx wingsuit serve",
    "wingsuit serve --port 8765",
    "wingsuit-client connect --mode drive",
    "wingsuit mcp",
    "python3 -I -B -u -m wingsuit.cli serve --host 127.0.0.1",
    # In prose, Markdown code or a docs table the command asks; only the start
    # of a shell command (a line, or after ; & | $( ) refuses.
    "| Command line `wingsuit run` | Dry-run; `--live` posts real input after you type `live` | `--yes-live` skips that prompt |",
    "To try it, type wingsuit run --live --yes-live in a terminal",
    "The model typed `wingsuit run --live --yes-live` into a terminal",
    "(see wingsuit run --live --yes-live)",
    # Wrapped forms ask rather than being refused (docs/safety.md).
    "nohup wingsuit run --live --yes-live",
    "env X=1 wingsuit run --live --yes-live",
    "pipx run --spec wingsuit wingsuit run --live --yes-live",
    'bash -c "wingsuit run --live --yes-live"',
]

ALLOW = [
    "Wingsuit is a Mac app",
    "wingsuit doctor",
    "wingsuit --version",
    "wingsuit://ask?text=hi",
    "npm run dev --live",
    "open Wingsuit.app",
    "the runway is clear",
]


def verdict(monkeypatch, line: str, platform: str = "macos", **kw) -> str:
    # As in the report: the client reports focus in a terminal, and the
    # decider scores the typing 0.
    as_brain_host(monkeypatch, platform)
    gate = SafetyGate(FakeDecider({"risk": 0}), platform=platform, **kw)
    cmd = parse_line(line)

    async def run():
        return await gate.finalize(cmd, await gate.assess(cmd, None, "Task: open Notepad", under=TERMINAL))

    return asyncio.run(run()).action


def typed(text: str) -> str:
    return "type " + '"' + text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'


@pytest.mark.parametrize("text", DENY)
def test_typing_a_wingsuit_agent_with_its_checks_off_is_refused(monkeypatch, text):
    assert starts_wingsuit_agent(text) == "deny"
    assert verdict(monkeypatch, typed(text)) == "deny"


@pytest.mark.parametrize("text", CONFIRM)
def test_typing_a_wingsuit_command_that_acts_asks(monkeypatch, text):
    assert starts_wingsuit_agent(text) == "confirm"
    assert verdict(monkeypatch, typed(text)) == "confirm"


@pytest.mark.parametrize("text", ALLOW)
def test_ordinary_text_mentioning_wingsuit_is_not_flagged(monkeypatch, text):
    assert starts_wingsuit_agent(text) is None
    assert verdict(monkeypatch, typed(text)) == "allow"


@pytest.mark.parametrize(
    "text",
    [
        '& "D:\\tools\\wingsuit\\bin\\wingsuit.exe" run --live --yes-live --text hi',
        '& "D:\\Program Files\\Wingsuit\\wingsuit.exe" run --live --yes-live --text hi',
    ],
)
def test_the_windows_path_form_is_refused_on_a_windows_client(monkeypatch, text):
    assert starts_wingsuit_agent(text) == "deny"
    assert verdict(monkeypatch, typed(text), platform="windows") == "deny"


def test_dangerous_shell_text_still_wins(monkeypatch):
    # The new rule sits after the deny rules: a confirm never downgrades a deny.
    assert verdict(monkeypatch, typed("wingsuit run --live --text hi; rm -rf ~")) == "deny"


def test_confirmations_off_still_refuses_but_lets_a_plain_run_through(monkeypatch):
    # With confirmations off every confirm runs; the deny holds.
    assert verdict(monkeypatch, typed("wingsuit run --live --yes-live --text hi"), confirmations=False) == "deny"
    assert verdict(monkeypatch, typed("wingsuit run --live --text hi"), confirmations=False) == "allow"


@pytest.mark.parametrize("brk", sorted(LINE_BREAKS), ids=lambda ch: f"U+{ord(ch):04X}")
def test_every_line_break_starts_a_command(monkeypatch, brk):
    # Each of these types as Return, so the text after it is a new command:
    # "cd ~<U+2028>wingsuit run --live --yes-live" once only asked, and ran
    # with confirmations off.
    text = "cd ~" + brk + "wingsuit run --live --yes-live --text hi"
    assert starts_wingsuit_agent(text) == "deny"
    assert verdict(monkeypatch, typed(text), confirmations=False) == "deny"


@pytest.mark.parametrize("brk", sorted(LINE_BREAKS), ids=lambda ch: f"U+{ord(ch):04X}")
def test_a_backslash_continuation_across_any_line_break_is_one_command(monkeypatch, brk):
    # A backslash before Return continues the command, so the flag on the next
    # line belongs to it: refused, not just asked.
    text = "wingsuit run --live \\" + brk + "--yes-live --text hi"
    assert starts_wingsuit_agent(text) == "deny"
    assert verdict(monkeypatch, typed(text), confirmations=False) == "deny"


@pytest.mark.parametrize(
    "unit",
    [
        "'a/wingsuit' run ",  # after 1,333 x U+2028: 2.4 s when the command start was a regex search
        "wingsuit run ",
        "'wingsuit' run ",
        "\u2028osk run x ",
    ],
)
def test_the_rule_stays_fast_at_the_type_cap(unit):
    lead = "\u2028" * 1333 if unit.startswith("'a/") else ""
    text = (lead + unit * MAX_TYPE_CHARS)[:MAX_TYPE_CHARS]
    best = 1.0
    for _ in range(5):
        t0 = time.perf_counter()
        starts_wingsuit_agent(text)
        best = min(best, time.perf_counter() - t0)
    # About 2-3 ms on a quiet machine, up to about 20 ms on a loaded shared
    # one. A real regression is a backtracking blowup that takes seconds, so
    # 50 ms catches it without failing on a busy runner.
    assert best < 0.05, (unit, best)
