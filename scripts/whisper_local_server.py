"""Fast, 100% local OpenAI-compatible Whisper transcription server for Wingsuit.

Runs `faster-whisper` (int8 CPU) bound strictly to loopback `127.0.0.1:8178` so
Wingsuit's built-in `whisper-local:whisper-1` backend works offline with zero API
keys, zero quota limits, and strong accuracy on Indian English, US English & Hinglish.

Endpoints:
  GET  /v1/models
  POST /v1/audio/transcriptions   (multipart/form-data: `file`, optional `language`)
  GET  /health
"""

from __future__ import annotations

import asyncio
import io
import os
import re
import threading
import time
import wave
from contextlib import asynccontextmanager

os.environ.setdefault("HF_HUB_DISABLE_SYMLINKS_WARNING", "1")

import numpy as np
import uvicorn
from faster_whisper import WhisperModel
from faster_whisper.vad import VadOptions, get_speech_timestamps, get_vad_model
from starlette.applications import Starlette
from starlette.requests import Request
from starlette.responses import JSONResponse
from starlette.routing import Route

HOST = os.environ.get("WHISPER_HOST", "127.0.0.1")
PORT = int(os.environ.get("WHISPER_PORT", "8178"))
MODEL_NAME = os.environ.get("WHISPER_MODEL", "base")
COMPUTE_TYPE = os.environ.get("WHISPER_COMPUTE_TYPE", "int8")
CPU_THREADS = int(os.environ.get("WHISPER_THREADS", str(max(2, min(4, (os.cpu_count() or 4) // 2)))))
VAD_THRESHOLD = float(os.environ.get("WHISPER_VAD_THRESHOLD", "0.55"))
VAD_MIN_SPEECH_MS = int(os.environ.get("WHISPER_VAD_MIN_SPEECH_MS", "250"))
VAD_MIN_SILENCE_MS = int(os.environ.get("WHISPER_VAD_MIN_SILENCE_MS", "250"))
VAD_SPEECH_PAD_MS = int(os.environ.get("WHISPER_VAD_SPEECH_PAD_MS", "120"))
VAD_OPTIONS = VadOptions(
    threshold=VAD_THRESHOLD,
    min_speech_duration_ms=VAD_MIN_SPEECH_MS,
    min_silence_duration_ms=VAD_MIN_SILENCE_MS,
    speech_pad_ms=VAD_SPEECH_PAD_MS,
)
MIN_SPEECH_SAMPLES = int(16000 * 0.22)

_LOAD_LOCK = threading.Lock()
_MODEL_LOCK = threading.Lock()
_VAD_LOCK = threading.Lock()
_STATS_LOCK = threading.Lock()
_STATS: dict[str, int] = {"requests": 0, "peak_skipped": 0, "vad_skipped": 0, "transcribed": 0}
_MODEL: WhisperModel | None = None
_VAD_READY = False
_WARMUP_ERROR: str | None = None
_VAD_ERROR: str | None = None
_START_TIME = time.perf_counter()


def _bump_stat(key: str) -> None:
    with _STATS_LOCK:
        _STATS[key] = _STATS.get(key, 0) + 1


def _get_model() -> WhisperModel:
    global _MODEL
    if _MODEL is not None:
        return _MODEL
    with _LOAD_LOCK:
        if _MODEL is not None:
            return _MODEL
        print(
            f"[whisper-local] Loading faster-whisper '{MODEL_NAME}' ({COMPUTE_TYPE}, threads={CPU_THREADS})...",
            flush=True,
        )
        t0 = time.perf_counter()
        try:
            # Fast offline path: skip Hugging Face Hub network metadata checks.
            model = WhisperModel(
                MODEL_NAME,
                device="cpu",
                compute_type=COMPUTE_TYPE,
                cpu_threads=CPU_THREADS,
                local_files_only=True,
            )
            source = "local-cache"
        except Exception as exc:
            print(f"[whisper-local] Local cache miss ({type(exc).__name__}), downloading '{MODEL_NAME}'...", flush=True)
            model = WhisperModel(
                MODEL_NAME,
                device="cpu",
                compute_type=COMPUTE_TYPE,
                cpu_threads=CPU_THREADS,
                local_files_only=False,
            )
            source = "downloaded"
        _MODEL = model
        print(
            f"[whisper-local] Ready ({source}) in {(time.perf_counter() - t0):.2f}s "
            f"(server up {(time.perf_counter() - _START_TIME):.2f}s) on http://{HOST}:{PORT}/v1",
            flush=True,
        )
        return _MODEL


def _warmup_in_background() -> None:
    global _VAD_READY, _WARMUP_ERROR, _VAD_ERROR
    try:
        t_vad = time.perf_counter()
        with _VAD_LOCK:
            get_vad_model()
            _VAD_READY = True
            _VAD_ERROR = None
        print(f"[whisper-local] Silero VAD ready in {(time.perf_counter() - t_vad):.2f}s", flush=True)
    except Exception as exc:
        _VAD_ERROR = f"{type(exc).__name__}: {exc}"
        print(f"[whisper-local] Silero VAD warmup error: {_VAD_ERROR}", flush=True)
    try:
        model = _get_model()
        # Non-blocking warmup pass after port :8178 is already serving /health.
        with _MODEL_LOCK:
            t0 = time.perf_counter()
            dummy = np.zeros(16000 // 4, dtype=np.float32)
            list(model.transcribe(dummy, beam_size=1, vad_filter=False, without_timestamps=True)[0])
        _WARMUP_ERROR = None
        print(f"[whisper-local] Warmup finished in {(time.perf_counter() - t0):.2f}s", flush=True)
    except Exception as exc:
        _WARMUP_ERROR = f"{type(exc).__name__}: {exc}"
        print(f"[whisper-local] Background warmup error: {_WARMUP_ERROR}", flush=True)


# Normalize common ASR split-word artifacts ("you tube" -> "YouTube", etc.)
_SPLIT_WORD_FIXES: list[tuple[re.Pattern[str], str]] = [
    (re.compile(r"\byou\s+tube\b", re.IGNORECASE), "YouTube"),
    (re.compile(r"\bwhats\s+app\b", re.IGNORECASE), "WhatsApp"),
    (re.compile(r"\bwhat's\s+app\b", re.IGNORECASE), "WhatsApp"),
    (re.compile(r"\binsta\s+gram\b", re.IGNORECASE), "Instagram"),
    (re.compile(r"\bwi\s+fi\b", re.IGNORECASE), "Wi-Fi"),
    (re.compile(r"\bchat\s+gpt\b", re.IGNORECASE), "ChatGPT"),
    (re.compile(r"\bface\s+book\b", re.IGNORECASE), "Facebook"),
    (re.compile(r"\bg\s+mail\b", re.IGNORECASE), "Gmail"),
    (re.compile(r"\bnote\s+pad\b", re.IGNORECASE), "Notepad"),
    (re.compile(r"\bwing\s+suit\b", re.IGNORECASE), "Wingsuit"),
    (re.compile(r"\blinked\s+in\b", re.IGNORECASE), "LinkedIn"),
    (re.compile(r"\bgit\s+hub\b", re.IGNORECASE), "GitHub"),
    (re.compile(r"\bspot\s+ify\b", re.IGNORECASE), "Spotify"),
]

# Classic Whisper hallucinations produced on silent or noisy background clips.
_HALLUCINATIONS = {
    "thank you",
    "thanks for watching",
    "the",
    "you",
    "bye",
    "okay",
    "ok",
    "yeah",
    "uh",
    "um",
    "hmm",
}


# Match runaway repetition like "hey, hey, hey, hey..."
_REPEAT_WORD_RE = re.compile(r"\b(\w+)(?:[\s,]+\1){3,}\b", re.IGNORECASE)


def _clean_transcript(text: str) -> str:
    s = text.strip()
    if not s:
        return ""
    if _REPEAT_WORD_RE.search(s):
        return ""
    for pat, repl in _SPLIT_WORD_FIXES:
        s = pat.sub(repl, s)
    s = re.sub(r"\s+", " ", s).strip()
    words = re.findall(r"[a-z0-9]+", s.lower())
    if not words:
        return ""
    if len(words) >= 6:
        top_count = max(words.count(w) for w in set(words))
        if top_count / len(words) >= 0.60:
            return ""
    stripped_low = " ".join(words)
    if stripped_low in _HALLUCINATIONS:
        return ""
    return s


def _extract_speech(audio: np.ndarray) -> np.ndarray | None:
    """Gate audio with bundled Silero VAD v6 ONNX before invoking Whisper.

    Returns concatenated speech segments (>=220ms total) or None if no speech.
    """
    global _VAD_READY
    with _VAD_LOCK:
        timestamps = get_speech_timestamps(audio, vad_options=VAD_OPTIONS, sampling_rate=16000)
        _VAD_READY = True
    if not timestamps:
        return None
    chunks = [audio[int(ts["start"]) : int(ts["end"])] for ts in timestamps if int(ts["end"]) > int(ts["start"])]
    if not chunks:
        return None
    speech = np.concatenate(chunks) if len(chunks) > 1 else chunks[0]
    if speech.size < MIN_SPEECH_SAMPLES:
        return None
    return speech


def _run_model(audio: np.ndarray, lang: str | None, initial_prompt: str | None) -> str:
    model = _get_model()
    with _MODEL_LOCK:
        segments, _info = model.transcribe(
            audio,
            language=lang,
            beam_size=1,
            best_of=1,
            temperature=0.0,
            vad_filter=False,
            condition_on_previous_text=False,
            without_timestamps=True,
            repetition_penalty=1.15,
            no_repeat_ngram_size=3,
            compression_ratio_threshold=2.2,
            initial_prompt=initial_prompt,
        )
        kept = []
        for seg in segments:
            no_speech = getattr(seg, "no_speech_prob", 0.0) or 0.0
            avg_lp = getattr(seg, "avg_logprob", 0.0) or 0.0
            comp_ratio = getattr(seg, "compression_ratio", 0.0) or 0.0
            if no_speech > 0.60 or avg_lp < -0.95 or comp_ratio > 2.2:
                continue
            txt = seg.text.strip()
            if txt:
                kept.append(txt)
        return _clean_transcript(" ".join(kept))


def _wav_bytes_to_float32(raw: bytes) -> tuple[np.ndarray, int]:
    """Decode standard mono/stereo PCM16 WAV bytes directly into 16kHz float32 numpy array."""
    try:
        with wave.open(io.BytesIO(raw), "rb") as w:
            ch = w.getnchannels()
            sr = w.getframerate()
            sw = w.getsampwidth()
            frames = w.readframes(w.getnframes())
    except wave.Error:
        return np.array([], dtype=np.float32), 16000

    if not frames or sw != 2:
        return np.array([], dtype=np.float32), 16000
    arr = np.frombuffer(frames, dtype=np.int16).astype(np.float32) / 32768.0
    if ch > 1:
        arr = arr.reshape(-1, ch).mean(axis=1)
    if sr != 16000 and sr > 0 and len(arr) > 0:
        n_out = max(1, int(len(arr) * 16000 / sr))
        x_old = np.linspace(0.0, 1.0, len(arr), endpoint=False)
        x_new = np.linspace(0.0, 1.0, n_out, endpoint=False)
        arr = np.interp(x_new, x_old, arr).astype(np.float32)
        sr = 16000
    return arr, sr


async def health(_request: Request) -> JSONResponse:
    with _STATS_LOCK:
        stats = dict(_STATS)
    has_err = _WARMUP_ERROR is not None
    return JSONResponse(
        {
            "ok": not has_err,
            "model": MODEL_NAME,
            "ready": _MODEL is not None and not has_err,
            "vad_ready": _VAD_READY,
            "error": _WARMUP_ERROR,
            "vad_error": _VAD_ERROR,
            "cpu_threads": CPU_THREADS,
            "stats": stats,
        },
        status_code=503 if has_err else 200,
    )


async def list_models(_request: Request) -> JSONResponse:
    return JSONResponse(
        {
            "object": "list",
            "data": [
                {"id": "whisper-1", "object": "model", "owned_by": "local"},
                {"id": MODEL_NAME, "object": "model", "owned_by": "local"},
            ],
        }
    )


async def transcriptions(request: Request) -> JSONResponse:
    t0 = time.perf_counter()
    form = await request.form()
    upload = form.get("file")
    if upload is None:
        return JSONResponse({"error": "missing 'file'"}, status_code=400)
    raw = await upload.read()
    lang_raw = str(form.get("language") or "").strip().lower()
    lang = (
        None
        if lang_raw in ("", "auto", "detect")
        else (
            "en"
            if lang_raw in ("en", "en-us", "en-gb", "en-in")
            else ("hi" if lang_raw.startswith("hi") else lang_raw[:2])
        )
    )
    initial_prompt = None
    if lang_raw in ("hi-latn", "hinglish"):
        lang = "hi"
        initial_prompt = (
            "Transcribe in Roman Hinglish or English. Examples: open YouTube on Brave, notepad kholo, ruko."
        )
    elif lang == "en":
        initial_prompt = (
            "Wingsuit, hey buddy, YouTube, Brave, Chrome, Edge, WhatsApp, Instagram, Gmail, Notepad, Wi-Fi."
        )

    _bump_stat("requests")
    audio, _sr = _wav_bytes_to_float32(raw)
    if audio.size < 1600:
        _bump_stat("peak_skipped")
        return JSONResponse({"text": ""})

    # Skip near-digital silence immediately before ONNX VAD.
    peak = float(np.max(np.abs(audio)))
    if peak < 0.004:
        _bump_stat("peak_skipped")
        return JSONResponse({"text": ""})

    # Gentle pre-VAD boost for quiet mics without blowing up background hiss.
    vad_audio = np.clip(audio * min(4.0, 0.5 / peak), -1.0, 1.0) if peak < 0.25 else audio
    speech = await asyncio.to_thread(_extract_speech, vad_audio)
    if speech is None:
        _bump_stat("vad_skipped")
        ms = (time.perf_counter() - t0) * 1000.0
        print(f"[whisper-local] skip (vad) {ms:.0f}ms peak={peak:.3f}", flush=True)
        return JSONResponse({"text": ""})

    # Normalize detected speech level for Whisper accuracy.
    speech_peak = float(np.max(np.abs(speech)))
    if 0.0 < speech_peak < 0.45:
        speech = np.clip(speech * min(8.0, 0.7 / speech_peak), -1.0, 1.0)

    _bump_stat("transcribed")
    text = await asyncio.to_thread(_run_model, speech, lang, initial_prompt)
    ms = (time.perf_counter() - t0) * 1000.0
    print(
        f"[whisper-local] {ms:.0f}ms lang={lang or 'auto'} peak={peak:.3f} speech={speech.size / 16000:.2f}s text={text!r}",
        flush=True,
    )
    return JSONResponse({"text": text})


@asynccontextmanager
async def _lifespan(_app: Starlette):
    threading.Thread(target=_warmup_in_background, daemon=True).start()
    yield


def main() -> None:
    if HOST not in ("127.0.0.1", "localhost", "::1"):
        raise SystemExit(f"Refusing to bind non-loopback host '{HOST}' for local privacy.")
    app = Starlette(
        lifespan=_lifespan,
        routes=[
            Route("/health", health, methods=["GET"]),
            Route("/v1/models", list_models, methods=["GET"]),
            Route("/v1/audio/transcriptions", transcriptions, methods=["POST"]),
        ],
    )
    uvicorn.run(app, host=HOST, port=PORT, log_level="warning")


if __name__ == "__main__":
    main()
