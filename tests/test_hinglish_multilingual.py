"""Tests for Task 3: multilingual stt_language, Hinglish transliteration,
backend capability truthfulness, Hinglish stop words & instant commands."""

from __future__ import annotations

import asyncio
import json
import subprocess
import sys

import pytest

from wingsuit import instant
from wingsuit.audio.local_speech import LocalTranscription
from wingsuit.audio.stt import (
    GeminiTranscription,
    OpenAITranscription,
    has_devanagari,
    is_hinglish,
    language_name,
    make_stt,
    normalize_language,
    normalize_stt_language_setting,
    stt_capabilities,
    transcribe_pcm_bytes,
    transliterate_devanagari,
)
from wingsuit.audio.utterance import is_stop
from wingsuit.brain.prompt import _language_hint
from wingsuit.config import Config


def test_stt_language_normalization_preserves_hinglish():
    assert normalize_stt_language_setting("") == ""
    assert normalize_stt_language_setting("auto") == ""
    assert normalize_stt_language_setting("en") == "en"
    assert normalize_stt_language_setting("hi") == "hi"
    assert normalize_stt_language_setting("hi-Latn") == "hi-Latn"
    assert normalize_stt_language_setting("hi_latn") == "hi-Latn"
    assert normalize_stt_language_setting("hinglish") == "hi-Latn"
    assert normalize_stt_language_setting("pt-BR") == "pt"
    assert is_hinglish("hi-Latn")
    assert is_hinglish("hinglish")
    assert not is_hinglish("hi")
    assert not is_hinglish("en")


def test_stt_backends_receive_iso_hi_for_hinglish():
    assert normalize_language("hi-Latn") == "hi"
    assert normalize_language("hinglish") == "hi"
    assert language_name("hi-Latn") == "Hinglish (Hindi in Latin script)"
    assert language_name("hi") == "Hindi"

    cfg = Config(stt="openai:gpt-4o-mini-transcribe", stt_language="hi-Latn")
    oai = make_stt(cfg.stt, cfg)
    assert isinstance(oai, OpenAITranscription)
    assert oai.form()["language"] == "hi"

    gem = make_stt("gemini:gemini-2.5-flash", Config(stt_language="hi-Latn"))
    assert isinstance(gem, GeminiTranscription)
    assert "Hindi" in gem.prompt

    loc = make_stt("whisper:small", Config(stt_language="hi-Latn"))
    assert isinstance(loc, LocalTranscription)
    assert loc.language_hint == "hi"


def test_prompt_language_hint_handles_hinglish_without_translating_commands():
    hint = _language_hint("hi-Latn")
    assert "Hinglish" in hint
    assert "Roman/Latin script" in hint
    assert "Command words stay in English" in hint


def test_devanagari_transliteration_is_explicit_and_never_claims_translation():
    assert has_devanagari("नोटपैड खोलो")
    assert not has_devanagari("Notepad kholo")
    assert transliterate_devanagari("नोटपैड खोलो") == "notepad kholo"
    assert transliterate_devanagari("स्क्रीन दिखाओ") == "screen dikhao"
    assert transliterate_devanagari("रुको") == "ruko"
    assert transliterate_devanagari("hello दुनिया") == "hello duniya"

    res = asyncio.run(
        transcribe_pcm_bytes(
            b"\x01\x00" * 24000,
            rate=24000,
            spec="fake:नोटपैड खोलो",
            config=Config(stt="fake:नोटपैड खोलो", stt_language="hi-Latn"),
        )
    )
    assert res["ok"] is True
    assert res["text"] == "notepad kholo"
    assert res["transliterated"] is True
    assert "not translated" in res["note"].lower()
    assert res["original_text"] == "नोटपैड खोलो"
    assert res["interpreted"] == {"phrase": "notepad kholo", "english": "open notepad", "kind": "instant"}


def test_stt_capabilities_are_truthful_per_backend():
    parakeet = stt_capabilities("parakeet:v3")
    assert parakeet["supports_en"] is True
    assert parakeet["supports_hi"] is False
    assert parakeet["supports_hinglish"] is False

    canary = stt_capabilities("canary:180m-flash")
    assert canary["supports_hi"] is False
    assert canary["explicit_language"] is True

    deepseek = stt_capabilities("deepseek:asr")
    assert deepseek["explicit_language"] is False
    assert deepseek["supports_auto"] is True

    oai = stt_capabilities("openai:gpt-4o-mini-transcribe")
    assert oai["supports_hi"] is True and oai["supports_hinglish"] is True

    gem = stt_capabilities("gemini:gemini-2.5-flash")
    assert gem["supports_hi"] is True and gem["supports_hinglish"] is True

    off = stt_capabilities("off")
    assert off["supports_en"] is False and off["supports_hi"] is False


@pytest.mark.parametrize(
    "phrase",
    ["ruko", "Ruko!", "ruk jao", "band karo", "band kar do", "bas karo", "please ruko", "ruko ruko"],
)
def test_hinglish_stop_words_match(phrase: str):
    assert is_stop(phrase) is True


@pytest.mark.parametrize("phrase", ["notepad band karo", "stop the timer", "ruko and wait for mail"])
def test_non_stop_hinglish_phrases_stay_tasks(phrase: str):
    assert is_stop(phrase) is False


def test_hinglish_instant_commands_and_safety_boundaries():
    assert instant.match("Notepad kholo", platform="windows") == instant.Intent("open", text="notepad")
    assert instant.match("Browser kholo", platform="windows") == instant.Intent("open", text="msedge")
    assert instant.match("Browser kholo", platform="macos") == instant.Intent("open", text="safari")
    assert instant.match("Browser kholo", platform="linux") == instant.Intent("open", text="firefox")
    assert instant.match("Chrome kholo", platform="windows") == instant.Intent("open", text="Chrome")
    assert instant.match("Neeche karo", platform="windows") == instant.Intent("scroll", dy=360)
    assert instant.match("Upar karo", platform="windows") == instant.Intent("scroll", dy=-360)
    assert instant.match("Agla tab", platform="windows", app="msedge") == instant.Intent(
        "press", keys=("control", "tab")
    )
    assert instant.match("Pichla tab", platform="windows", app="msedge") == instant.Intent(
        "press", keys=("control", "shift", "tab")
    )
    assert instant.match("Wapas jao", platform="windows", app="msedge") == instant.Intent("press", keys=("alt", "left"))
    # Browser-only shortcut MUST still refuse non-browser apps!
    assert instant.match("Wapas jao", platform="windows", app="notepad") is None
    assert instant.match("Reload karo", platform="windows", app="chrome") == instant.Intent(
        "press", keys=("control", "r")
    )
    assert instant.match("Naya tab kholo", platform="windows", app="chrome") == instant.Intent(
        "press", keys=("control", "t")
    )
    assert instant.match("Zoom badhao", platform="windows") == instant.Intent("press", keys=("control", "="))
    assert instant.match("Zoom kam karo", platform="windows") == instant.Intent("press", keys=("control", "-"))
    assert instant.match("Click karo", platform="windows") == instant.Intent("click")
    assert instant.match("Undo karo", platform="windows") == instant.Intent("press", keys=("control", "z"))

    # Guide intents MUST NOT run as acting instant commands!
    assert instant.match("Screen dikhao", platform="windows") is None
    assert instant.match("Isko samjhao", platform="windows") is None
    assert instant.interpret_hinglish("Screen dikhao").kind == "guide"
    assert instant.interpret_hinglish("Isko samjhao").kind == "guide"
    assert instant.interpret_hinglish("Ruko").kind == "stop"
    assert instant.interpret_hinglish("Band karo").kind == "stop"

    # Multi-clause Hinglish requests go to the planner, never instant open.
    assert instant.match("chrome aur notepad kholo", platform="windows") is None


def test_audio_cli_capabilities_and_stt_language_flag():
    proc = subprocess.run(
        [sys.executable, "-B", "-m", "wingsuit.audio", "--stt", "parakeet:v3", "--capabilities"],
        capture_output=True,
        text=True,
        check=True,
    )
    data = json.loads(proc.stdout)
    assert data["spec"] == "parakeet:v3"
    assert data["supports_hi"] is False

    proc2 = subprocess.run(
        [
            sys.executable,
            "-B",
            "-m",
            "wingsuit.audio",
            "--rate",
            "24000",
            "--stt",
            "fake:ruko",
            "--stt-language",
            "hi-Latn",
        ],
        input=b"\x01\x00" * 4000,
        capture_output=True,
        check=True,
    )
    out2 = json.loads(proc2.stdout)
    assert out2["ok"] is True
    assert out2["stop"] is True
    assert out2["language"] == "hi-Latn"
