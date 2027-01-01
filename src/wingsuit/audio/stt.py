"""Pluggable speech-to-text. Specs:

  openai:<model>          OpenAI /v1/audio/transcriptions (e.g. gpt-4o-mini-transcribe)
  groq:<model>            any OpenAI-compatible transcription endpoint via base_urls
  gemini:<model>          Google Gemini generateContent with inline WAV audio
  whisper-local[:<model>] a Whisper server on this Mac (whisper.cpp or faster-whisper),
                          loopback only: the audio never leaves the machine (README: Voice that stays on your Mac)
  openai-compatible:<model> a local or self-hosted server; the key is optional
  deepseek:asr            DeepSeek /v1/tools/asr (one model, up to 120 s per request;
                          only when DeepSeek is the model, see cli.serve_notes)
  parakeet:v3, canary:180m-flash, whisper:small, whisper:turbo
                          a speech model on this computer, no key (audio/local_speech.py)
  fake:<text>             returns fixed text (tests)

`stt_language` (config, `--stt-language`) is an ISO 639-1 code such as "es"
sent as the transcription `language` (Gemini: named in its prompt); empty
means the service detects it.
"""

from __future__ import annotations

import base64
import io
import ipaddress
import math
import re
import time
import wave
from typing import Protocol

import httpx

from ..config import Config, split_spec
from ..providers._http import _safe_error_text, client
from .local_speech import LocalSpeechError, LocalTranscription, is_local

LOCAL_VENDOR = "whisper-local"
LOCAL_RATE = 16000  # what Whisper models take; resampling here keeps the server simple
LOCAL_DEFAULT_MODEL = "whisper-1"  # whisper.cpp ignores the name; faster-whisper servers want a real one

# Codes for the languages the docs and the app offer. Any ISO 639-1 code works.
LANGUAGES = {
    "en": "English",
    "es": "Spanish",
    "fr": "French",
    "de": "German",
    "pt": "Portuguese",
    "ar": "Arabic",
    "hi": "Hindi",
    "zh": "Chinese",
    "ja": "Japanese",
    "ko": "Korean",
    "ru": "Russian",
    "it": "Italian",
    "nl": "Dutch",
    "pl": "Polish",
    "tr": "Turkish",
    "uk": "Ukrainian",
}
_CODE = re.compile(r"^[a-z]{2,3}$")


def is_hinglish(code: str | None) -> bool:
    """True when the user selected Roman-script Hinglish (`hi-Latn` / `hinglish`)."""
    raw = (code or "").strip().lower().replace("_", "-")
    return raw in {"hi-latn", "hinglish"}


def normalize_stt_language_setting(code: str | None) -> str:
    """Normalize a user-facing language setting while preserving `hi-Latn`.

    `""` / `"auto"` -> `""`; `"hi-Latn"` / `"hinglish"` -> `"hi-Latn"`;
    any other value delegates to `normalize_language`.
    """
    raw = (code or "").strip().lower().replace("_", "-")
    if raw in {"", "auto", "detect"}:
        return ""
    if raw in {"hi-latn", "hinglish"}:
        return "hi-Latn"
    return normalize_language(raw)


def normalize_language(code: str | None) -> str:
    """ "es", "ES", "pt-BR", "pt_BR" -> "es", "es", "pt", "pt". "" or "auto" -> "".

    Whisper takes the bare ISO 639-1 code; the region only matters to the
    planner, which reads the same language either way. Hinglish (`hi-Latn` /
    `hinglish`) maps to `"hi"` for STT backends that only accept ISO 639-1."""
    raw = (code or "").strip().lower().replace("_", "-")
    if raw in {"", "auto", "detect"}:
        return ""
    if raw == "hinglish":
        return "hi"
    base = raw.split("-", 1)[0]
    if not _CODE.match(base):
        raise ValueError(f"unknown language {code!r}: use an ISO 639-1 code such as es, fr, pt-BR, hi-Latn, or auto")
    return base


def language_name(code: str | None) -> str:
    if is_hinglish(code):
        return "Hinglish (Hindi in Latin script)"
    base = normalize_language(code)
    return LANGUAGES.get(base, base)


# Lightweight deterministic Devanagari -> Roman (Hinglish) transliterator.
# Used only when the user explicitly selects `hi-Latn` (Hinglish) so transcripts
# remain editable in Roman script; it NEVER translates meaning.
_DEV_VOWELS = {
    "अ": "a",
    "आ": "aa",
    "इ": "i",
    "ई": "ee",
    "उ": "u",
    "ऊ": "oo",
    "ऋ": "ri",
    "ए": "e",
    "ऐ": "ai",
    "ओ": "o",
    "औ": "au",
    "ऑ": "o",
}
_DEV_MATRAS = {
    "ा": "a",
    "ि": "i",
    "ी": "ee",
    "ु": "u",
    "ू": "oo",
    "ृ": "ri",
    "े": "e",
    "ै": "ai",
    "ो": "o",
    "ौ": "au",
    "ॉ": "o",
}
_DEV_CONSONANTS = {
    "क": "k",
    "ख": "kh",
    "ग": "g",
    "घ": "gh",
    "ङ": "ng",
    "च": "ch",
    "छ": "chh",
    "ज": "j",
    "झ": "jh",
    "ञ": "ny",
    "ट": "t",
    "ठ": "th",
    "ड": "d",
    "ढ": "dh",
    "ण": "n",
    "त": "t",
    "थ": "th",
    "द": "d",
    "ध": "dh",
    "न": "n",
    "प": "p",
    "फ": "ph",
    "ब": "b",
    "भ": "bh",
    "म": "m",
    "य": "y",
    "र": "r",
    "ल": "l",
    "ळ": "l",
    "व": "v",
    "श": "sh",
    "ष": "sh",
    "स": "s",
    "ह": "h",
    "क़": "q",
    "ख़": "kh",
    "ग़": "gh",
    "ज़": "z",
    "ड़": "r",
    "ढ़": "rh",
    "फ़": "f",
}
_DEV_SIGNS = {"ं": "n", "ँ": "n", "ः": "h", "।": ".", "॥": "."}
_DEV_DIGITS = str.maketrans("०१२३४५६७८९", "0123456789")
_DEV_WORDS = {
    "नोटपैड": "notepad",
    "ब्राउज़र": "browser",
    "ब्राउजर": "browser",
    "खोलो": "kholo",
    "बंद": "band",
    "करो": "karo",
    "रुको": "ruko",
    "स्क्रीन": "screen",
    "दिखाओ": "dikhao",
    "इसको": "isko",
    "इसे": "ise",
    "समझाओ": "samjhao",
    "नीचे": "neeche",
    "ऊपर": "upar",
    "अगला": "agla",
    "पिछला": "pichla",
    "टैब": "tab",
    "नया": "naya",
    "वापस": "wapas",
    "जाओ": "jao",
    "क्लिक": "click",
    "ज़ूम": "zoom",
    "जूम": "zoom",
}
_DEV_RE = re.compile(r"[\u0900-\u097F]")


def has_devanagari(text: str) -> bool:
    return bool(_DEV_RE.search(text or ""))


def transliterate_devanagari(text: str) -> str:
    """Transliterate Devanagari script to readable Roman Hinglish (NOT translation)."""
    if not text or not has_devanagari(text):
        return text
    out_words: list[str] = []
    for token in text.split():
        punct_tail = ""
        core = token
        while core and core[-1] in ".,!?;:।॥":
            punct_tail = ("." if core[-1] in "।॥" else core[-1]) + punct_tail
            core = core[:-1]
        if core in _DEV_WORDS:
            out_words.append(_DEV_WORDS[core] + punct_tail)
            continue
        buf: list[str] = []
        i = 0
        n = len(core)
        while i < n:
            ch = core[i]
            nxt = core[i + 1] if i + 1 < n else ""
            if ch in _DEV_CONSONANTS and nxt == "़" and (ch + nxt) in _DEV_CONSONANTS:
                cons = _DEV_CONSONANTS[ch + nxt]
                i += 2
                nxt2 = core[i] if i < n else ""
                if nxt2 == "्":
                    buf.append(cons)
                    i += 1
                elif nxt2 in _DEV_MATRAS:
                    buf.append(cons + _DEV_MATRAS[nxt2])
                    i += 1
                elif i == n:
                    buf.append(cons)
                else:
                    buf.append(cons + "a")
                continue
            if ch in _DEV_CONSONANTS:
                cons = _DEV_CONSONANTS[ch]
                i += 1
                if nxt == "्":
                    buf.append(cons)
                    i += 1
                elif nxt in _DEV_MATRAS:
                    buf.append(cons + _DEV_MATRAS[nxt])
                    i += 1
                elif i == n:
                    buf.append(cons)
                else:
                    buf.append(cons + "a")
            elif ch in _DEV_VOWELS:
                buf.append(_DEV_VOWELS[ch])
                i += 1
            elif ch in _DEV_MATRAS:
                buf.append(_DEV_MATRAS[ch])
                i += 1
            elif ch in _DEV_SIGNS:
                buf.append(_DEV_SIGNS[ch])
                i += 1
            elif ch == "्" or ch == "़":
                i += 1
            else:
                buf.append(ch.translate(_DEV_DIGITS))
                i += 1
        out_words.append("".join(buf) + punct_tail)
    return " ".join(out_words)


def stt_capabilities(spec: str) -> dict:
    """Accurate language support metadata for an STT spec."""
    vendor, model = split_spec((spec or "").strip())
    if vendor == "off":
        return {
            "spec": spec,
            "supports_auto": False,
            "supports_en": False,
            "supports_hi": False,
            "supports_hinglish": False,
            "explicit_language": False,
            "note": "Speech-to-text is turned off.",
        }
    if vendor == "deepseek":
        return {
            "spec": spec,
            "supports_auto": True,
            "supports_en": True,
            "supports_hi": True,
            "supports_hinglish": False,
            "explicit_language": False,
            "note": "DeepSeek ASR auto-detects language and ignores stt_language. Devanagari output is transliterated locally when Hinglish is selected.",
        }
    if spec == "parakeet:v3":
        return {
            "spec": spec,
            "supports_auto": True,
            "supports_en": True,
            "supports_hi": False,
            "supports_hinglish": False,
            "explicit_language": False,
            "note": "Parakeet v3 targets European languages with auto-detect and does not support Hindi.",
        }
    if spec == "canary:180m-flash":
        return {
            "spec": spec,
            "supports_auto": False,
            "supports_en": True,
            "supports_hi": False,
            "supports_hinglish": False,
            "explicit_language": True,
            "note": "Canary 180M Flash supports only English, German, Spanish, and French (no Hindi).",
        }
    if vendor == "gemini":
        return {
            "spec": spec,
            "supports_auto": True,
            "supports_en": True,
            "supports_hi": True,
            "supports_hinglish": True,
            "explicit_language": True,
            "note": "Gemini transcribes English, Hindi, and mixed Hinglish speech via prompt hint.",
        }
    if vendor in {"openai", "groq", "openai-compatible", LOCAL_VENDOR, "whisper"}:
        return {
            "spec": spec,
            "supports_auto": True,
            "supports_en": True,
            "supports_hi": True,
            "supports_hinglish": True,
            "explicit_language": True,
            "note": "Sends ISO 639-1 'hi' for Hindi/Hinglish. When Hinglish is selected, Devanagari output is transliterated to Roman script locally (not translated).",
        }
    if vendor == "fake":
        return {
            "spec": spec,
            "supports_auto": True,
            "supports_en": True,
            "supports_hi": True,
            "supports_hinglish": True,
            "explicit_language": True,
            "note": "Test STT backend (simulated audio only).",
        }
    return {
        "spec": spec,
        "supports_auto": True,
        "supports_en": True,
        "supports_hi": False,
        "supports_hinglish": False,
        "explicit_language": False,
        "note": "Language support depends on the configured provider; Hindi/Hinglish is unverified.",
    }


VENDOR_LABELS = {"openai": "OpenAI", "groq": "Groq", "deepseek": "DeepSeek", "gemini": "Gemini"}


class MissingSTTKey(RuntimeError):
    """The configured speech-to-text vendor has no key."""

    def __init__(self, name: str):
        super().__init__(f"no API key for STT {name}")
        vendor = split_spec(name)[0]
        self.vendor_label = VENDOR_LABELS.get(vendor, vendor)


def missing_key(stt: object) -> bool:
    """True when `stt` would refuse every utterance for want of a key, so a
    caller can say so before recording instead of after each utterance.
    Local, scripted and keyless backends have no key to miss. The backends'
    own transcribe() checks the same `key_missing`, so the two never disagree."""
    return getattr(stt, "key_missing", False) is True


class STT(Protocol):
    name: str

    async def transcribe(self, pcm: bytes, rate: int) -> str: ...


def pcm_to_wav(pcm: bytes, rate: int) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(pcm)
    return buf.getvalue()


def trim_silence_pcm(pcm: bytes, rate: int, threshold: int = 280, pad_ms: int = 80) -> bytes:
    """Trim leading and trailing silence from mono 16-bit PCM while keeping small padding."""
    if len(pcm) < 4 or rate <= 0:
        return pcm
    import array

    samples = array.array("h")
    samples.frombytes(pcm[: len(pcm) - (len(pcm) % 2)])
    n = len(samples)
    if n == 0:
        return pcm
    # Scan in 10ms frames for speed.
    win = max(1, rate // 100)
    first = -1
    for i in range(0, n, win):
        end = min(n, i + win)
        chunk = samples[i:end]
        if max(chunk) >= threshold or min(chunk) <= -threshold:
            first = i
            break
    if first < 0:
        return pcm
    last = n
    for i in range(n - 1, first - 1, -win):
        start = max(first, i - win + 1)
        chunk = samples[start : i + 1]
        if max(chunk) >= threshold or min(chunk) <= -threshold:
            last = i + 1
            break
    pad = int(rate * pad_ms / 1000)
    s_idx = max(0, first - pad)
    e_idx = min(n, last + pad)
    if s_idx == 0 and e_idx == n:
        return pcm
    return samples[s_idx:e_idx].tobytes()


def compact_wav(pcm: bytes, rate: int, target_rate: int = LOCAL_RATE) -> bytes:
    """Trim silence and downsample mono PCM16 to compact 16kHz WAV for fast upload."""
    from .sources import resample

    trimmed = trim_silence_pcm(pcm, rate)
    compact = resample(trimmed, rate, target_rate) if rate != target_rate else trimmed
    return pcm_to_wav(compact, target_rate)


_LOCAL_WHISPER_CLIENTS: dict[str, httpx.AsyncClient] = {}


def _local_whisper_client(base_url: str, timeout_s: float) -> httpx.AsyncClient:
    c = _LOCAL_WHISPER_CLIENTS.get(base_url)
    if c is None or c.is_closed:
        c = httpx.AsyncClient(
            trust_env=False,
            follow_redirects=False,
            timeout=httpx.Timeout(timeout_s, connect=2.0),
        )
        _LOCAL_WHISPER_CLIENTS[base_url] = c
    return c


# Local OpenAI-compatible servers (LiteLLM, vLLM, faster-whisper-server, ...)
# often run without a key, like the openai-compatible planner provider.
KEYLESS_VENDORS = {"openai-compatible"}


class OpenAITranscription:
    def __init__(self, model: str, api_key: str | None, base_url: str, vendor: str = "openai", language: str = ""):
        self.model = model
        self.vendor = vendor
        self.name = f"{vendor}:{model}"
        self._key = api_key
        self.base_url = base_url
        self.language = normalize_language(language)
        self.last_ms = 0.0
        self.last_request: dict[str, str] = {}  # form fields of the last call (tests, logs); never the key

    def form(self) -> dict[str, str]:
        data = {"model": self.model, "response_format": "json"}
        if self.language:
            data["language"] = self.language
        return data

    @property
    def key_missing(self) -> bool:
        return not self._key and self.vendor not in KEYLESS_VENDORS

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        t0 = time.perf_counter()
        data = self.form()
        self.last_request = data
        resp = await client(self.base_url).post(
            f"{self.base_url}/audio/transcriptions",
            headers={"authorization": f"Bearer {self._key}"} if self._key else {},
            data=data,
            files={"file": ("audio.wav", compact_wav(pcm, rate), "audio/wav")},
            timeout=httpx.Timeout(30.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.status_code >= 400:
            raise RuntimeError(f"STT HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        return (resp.json().get("text") or "").strip()


class GeminiTranscription:
    _PROMPT = "Transcribe verbatim. Output only the spoken words."

    def __init__(self, model: str, api_key: str | None, base_url: str, language: str = ""):
        self.model = (model or "gemini-3.5-flash-lite").removeprefix("models/")
        self.name = f"gemini:{self.model}"
        self._key = api_key
        self.base_url = base_url
        self.language = normalize_language(language)
        self.last_ms = 0.0

    @property
    def prompt(self) -> str:
        if not self.language:
            return self._PROMPT
        return f"The speaker uses {language_name(self.language)}. " + self._PROMPT

    @property
    def key_missing(self) -> bool:
        return not self._key

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        audio_b64 = base64.b64encode(compact_wav(pcm, rate)).decode("ascii")
        gen_cfg: dict = {"temperature": 0.0, "maxOutputTokens": 64}
        # Only set thinkingBudget=0 for Gemini 2.5 models that support thinkingConfig;
        # omit on 3.x/other models so they never return HTTP 400.
        if self.model.startswith("gemini-2.5"):
            gen_cfg["thinkingConfig"] = {"thinkingBudget": 0}
        payload = {
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        {"inline_data": {"mime_type": "audio/wav", "data": audio_b64}},
                        {"text": self.prompt},
                    ],
                }
            ],
            "generationConfig": gen_cfg,
        }
        t0 = time.perf_counter()
        resp = await client(self.base_url).post(
            f"{self.base_url}/models/{self.model}:generateContent",
            headers={"x-goog-api-key": self._key, "content-type": "application/json"},
            json=payload,
            timeout=httpx.Timeout(20.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.status_code >= 400:
            raise RuntimeError(f"STT HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        parts = [
            part.get("text", "")
            for cand in resp.json().get("candidates", [])
            for part in cand.get("content", {}).get("parts", [])
            if part.get("text") and not part.get("thought")
        ]
        return "".join(parts).strip()


class LocalURLError(ValueError):
    """The local speech-to-text URL is not a loopback address."""


def loopback_url(url: str) -> str:
    """The base URL if it points at this Mac's loopback interface, else raise.

    Only literal 127.0.0.0/8 or ::1 pass: a name such as "localhost" could be
    pointed elsewhere in /etc/hosts, and anything else would send the audio
    off the Mac."""
    try:
        u = httpx.URL(url)
    except Exception as exc:
        raise LocalURLError(f"bad local speech-to-text URL {url!r}") from exc
    if u.scheme not in {"http", "https"} or not u.host:
        raise LocalURLError(f"local speech-to-text URL must be http://127.0.0.1:PORT/v1, got {url!r}")
    try:
        ok = ipaddress.ip_address(u.host).is_loopback
    except ValueError:
        ok = False
    if not ok:
        raise LocalURLError(f"local speech-to-text must listen on 127.0.0.1 (this Mac only), got host {u.host!r}")
    if u.userinfo:
        raise LocalURLError("local speech-to-text URL must not carry a user name or password")
    return str(u).rstrip("/")


class LocalWhisper(OpenAITranscription):
    """OpenAI-compatible transcription on a Whisper server bound to loopback.

    Audio stays on this Mac: the URL must be 127.0.0.1 or ::1, redirects are
    refused (never followed), proxy settings from the environment are ignored
    (a proxy would carry the audio off the Mac), and no key is sent."""

    def __init__(self, model: str, base_url: str, language: str = "", timeout_s: float = 60.0):
        super().__init__(model or LOCAL_DEFAULT_MODEL, None, loopback_url(base_url), LOCAL_VENDOR, language)
        self.timeout_s = timeout_s

    @property
    def key_missing(self) -> bool:
        return False  # a Whisper server on this Mac takes no key

    def _client(self) -> httpx.AsyncClient:
        return httpx.AsyncClient(
            trust_env=False, follow_redirects=False, timeout=httpx.Timeout(self.timeout_s, connect=2.0)
        )

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        t0 = time.perf_counter()
        data = self.form()
        self.last_request = data
        wav = compact_wav(pcm, rate)
        url = f"{self.base_url}/audio/transcriptions"
        try:
            c = _local_whisper_client(self.base_url, self.timeout_s)
            resp = await c.post(url, data=data, files={"file": ("audio.wav", wav, "audio/wav")})
        except httpx.TransportError as exc:
            # The message is the whole hint the app's 40-character overlay
            # shows; brain.log gets the detail. Only the loopback host and
            # port are named, never the URL's path or query.
            where = httpx.URL(self.base_url).netloc.decode("ascii")
            raise LocalSpeechError(
                "No local Whisper server. See Settings.",
                f"No local Whisper server answers at {where} ({type(exc).__name__}). Start it as in "
                "the README section Voice that stays on your Mac, pick a speech model on this Mac, or turn off Voice stays on this Mac "
                "in Settings > Voice.",
            ) from exc
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.is_redirect or 300 <= resp.status_code < 400:
            # The audio reached the loopback server; only the redirect is not followed.
            raise LocalSpeechError(
                f"Local Whisper redirected (HTTP {resp.status_code}).",
                f"Local Whisper redirected (HTTP {resp.status_code}); not followed.",
            )
        if resp.status_code >= 400:
            # No server text: it can echo the transcript or the request.
            raise LocalSpeechError(
                f"Local Whisper error (HTTP {resp.status_code}).",
                f"Local Whisper error (HTTP {resp.status_code}). Try again or type.",
            )
        try:
            return (resp.json().get("text") or "").strip()
        except (ValueError, AttributeError):
            raise LocalSpeechError(
                "Local Whisper answer unreadable.", "Local Whisper returned an unreadable answer."
            ) from None


async def probe_local(base_url: str, timeout_s: float = 1.0) -> str:
    """Does a local Whisper server answer? Plain words, never raises.

    Asks for a tiny GET (the model list when the server has one, else its
    front page); sends no audio. Same loopback, no-redirect, no-proxy rules."""
    try:
        base = loopback_url(base_url)
    except LocalURLError as exc:
        return f"REFUSED: {exc}"
    origin = str(httpx.URL(base).copy_with(path="/", query=None, fragment=None))
    async with httpx.AsyncClient(trust_env=False, follow_redirects=False, timeout=timeout_s) as c:
        for url in (f"{base}/models", origin):
            try:
                r = await c.get(url)
            except httpx.TransportError:
                return f"not running ({base})"
            if r.is_redirect:
                return f"REFUSED: {url} redirects elsewhere"
            if r.status_code < 400:
                return f"answers at {base}"
    return f"answers at {base} (HTTP {r.status_code} on GET; transcription not checked)"


class AudioTooLong(RuntimeError):
    """The speech service takes shorter audio than this. Nothing was sent."""

    def __init__(self, vendor_label: str, seconds: float, limit_s: float):
        super().__init__(
            f"{vendor_label} speech-to-text takes at most {limit_s:.0f} s at a time; "
            f"this was {math.ceil(seconds)} s, so nothing was sent"
        )
        self.vendor_label, self.seconds, self.limit_s = vendor_label, seconds, limit_s


def pcm_seconds(pcm: bytes, rate: int) -> float:
    """Length of 16-bit mono PCM."""
    return len(pcm) / (2 * rate) if rate > 0 else 0.0


class DeepSeekTranscription:
    """The endpoint has no model field and detects the language itself."""

    MAX_SECONDS = 120.0  # DeepSeek's per-request audio cap

    def __init__(self, api_key: str | None, base_url: str):
        self.name = "deepseek:asr"
        self._key = api_key
        self.base_url = base_url
        self.last_ms = 0.0

    @property
    def key_missing(self) -> bool:
        return not self._key

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        if self.key_missing:
            raise MissingSTTKey(self.name)
        # Checked before upload: a longer recording would only come back as an
        # error after leaving the Mac. (Push to talk can run past 2 minutes.)
        if (seconds := pcm_seconds(pcm, rate)) > self.MAX_SECONDS:
            raise AudioTooLong("DeepSeek", seconds, self.MAX_SECONDS)
        t0 = time.perf_counter()
        resp = await client(self.base_url).post(
            f"{self.base_url}/v1/tools/asr",
            headers={"authorization": f"Bearer {self._key}"},
            files={"file": ("audio.wav", pcm_to_wav(pcm, rate), "audio/wav")},
            timeout=httpx.Timeout(30.0),
        )
        self.last_ms = (time.perf_counter() - t0) * 1000
        if resp.status_code >= 400:
            raise RuntimeError(f"STT HTTP {resp.status_code}: {_safe_error_text(resp.content, 200)}")
        return (resp.json().get("text") or "").strip()


class SpeechOff(RuntimeError):
    """Push to talk is off: the planner runs on this computer and no speech
    model was picked for it (public #1220, safety/egress.keep_local)."""


class OffSTT:
    """stt = "off": refuses every utterance before any audio goes anywhere."""

    name = "off"

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        raise SpeechOff("push to talk is off: pick a speech model on this computer, or set stt")


class FakeSTT:
    def __init__(self, text: str = ""):
        self.text = text
        self.name = "fake"
        self.calls = 0

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        self.calls += 1
        # Partial transcripts grow with audio length, like a real recognizer.
        words = self.text.split()
        secs = len(pcm) / 2 / rate
        n = max(1, min(len(words), int(secs * 3)))
        return " ".join(words[:n])


def voice_stays_local(config: Config) -> bool:
    """True when speech-to-text is the loopback Whisper server or a speech
    model the brain runs itself ("Voice stays on this Mac"). Live mode, which
    streams the mic to its model, is refused then."""
    return split_spec(config.stt)[0] == LOCAL_VENDOR or is_local(config.stt)


def make_stt(spec: str, config: Config) -> STT:
    vendor, model = split_spec(spec)
    language = getattr(config, "stt_language", "")
    if vendor == "fake":
        return FakeSTT(model)
    if vendor == "off":
        return OffSTT()
    if vendor == LOCAL_VENDOR:
        return LocalWhisper(model, config.base_url_unchecked(LOCAL_VENDOR), language)
    if vendor in {"openai", "groq", "openai-compatible"}:
        return OpenAITranscription(model, config.api_key(vendor), config.base_url(vendor), vendor, language)
    if vendor == "deepseek":
        return DeepSeekTranscription(config.api_key("deepseek"), config.base_url("deepseek"))
    if is_local(spec):
        return LocalTranscription(spec, normalize_language(language))
    if vendor == "gemini":
        return GeminiTranscription(model, config.api_key("gemini"), config.base_url("gemini"), language)
    raise ValueError(f"unknown STT {spec!r}")


async def transcribe_pcm_bytes(
    pcm: bytes,
    rate: int = 24000,
    spec: str | None = None,
    config: Config | None = None,
    language: str | None = None,
) -> dict:
    """Transcribe mono PCM16 bytes through the configured STT backend cleanly."""
    from ..config import load_config
    from ..redact import redact
    from .utterance import clean_transcript, heard_speech, is_stop

    cfg = config or load_config()
    active_spec = spec or cfg.stt
    active_lang = normalize_stt_language_setting(cfg.stt_language if language is None else language)
    if language is not None:
        cfg.stt_language = active_lang
    caps = stt_capabilities(active_spec)
    try:
        stt = make_stt(active_spec, cfg)
        if isinstance(stt, OffSTT):
            await stt.transcribe(pcm, rate)
        if not heard_speech(pcm, rate) and split_spec(active_spec)[0] != "fake":
            return {
                "ok": True,
                "text": "",
                "silent": True,
                "stop": False,
                "local": voice_stays_local(cfg),
                "language": active_lang,
                "transliterated": False,
                "capabilities": caps,
            }
        t_stt = time.perf_counter()
        raw = await stt.transcribe(pcm, rate)
        stt_ms = round((time.perf_counter() - t_stt) * 1000, 1)
        original = clean_transcript(raw)
        text = original
        transliterated = False
        note = ""
        if is_hinglish(active_lang) and has_devanagari(original):
            text = transliterate_devanagari(original)
            transliterated = text != original
            if transliterated:
                note = "Transliterated to Roman Hinglish (not translated)."
        from ..instant import interpret_hinglish

        interp = interpret_hinglish(text) if text else None
        out = {
            "ok": True,
            "text": text,
            "silent": not bool(text),
            "stop": (is_stop(text) or is_stop(original)) if original else False,
            "local": voice_stays_local(cfg),
            "language": active_lang,
            "transliterated": transliterated,
            "stt_ms": stt_ms,
            "capabilities": caps,
        }
        if interp is not None:
            out["interpreted"] = {
                "phrase": interp.phrase,
                "english": interp.english,
                "kind": interp.kind,
            }
        if transliterated:
            out["original_text"] = original
            out["note"] = note
        return out
    except MissingSTTKey as exc:
        return {
            "ok": False,
            "code": "missing_key",
            "error": f"No API key for {exc.vendor_label} speech-to-text.",
        }
    except (SpeechOff, AudioTooLong, LocalSpeechError, LocalURLError, ValueError) as exc:
        return {
            "ok": False,
            "code": type(exc).__name__.lower(),
            "error": redact(str(exc)),
        }
    except Exception as exc:
        return {
            "ok": False,
            "code": "stt_error",
            "error": redact(f"{type(exc).__name__}: {exc}")[:280],
        }


def cli_main() -> int:
    import argparse
    import asyncio
    import json
    import sys

    p = argparse.ArgumentParser(description="Transcribe mono PCM16 from stdin via Wingsuit STT")
    p.add_argument("--rate", type=int, default=24000)
    p.add_argument("--stt", default=None)
    p.add_argument("--stt-language", default=None)
    p.add_argument("--capabilities", action="store_true", help="Print JSON language capabilities for --stt and exit")
    p.add_argument(
        "--daemon", action="store_true", help="Persistent keep-alive JSON-lines STT worker over stdin/stdout"
    )
    args = p.parse_args()
    if args.capabilities:
        sys.stdout.write(json.dumps(stt_capabilities(args.stt or "")))
        return 0
    if args.daemon:

        async def _serve() -> int:
            for line in sys.stdin:
                line = line.strip()
                if not line:
                    continue
                try:
                    req = json.loads(line)
                    pcm_b = base64.b64decode(req.get("pcm_b64", ""))
                    if len(pcm_b) > 24000 * 2 * 120:
                        res = {"ok": False, "code": "audio_too_long", "error": "Recording exceeds 120 seconds."}
                    else:
                        res = await transcribe_pcm_bytes(
                            pcm_b,
                            rate=int(req.get("rate") or args.rate),
                            spec=req.get("stt") or args.stt,
                            language=req.get("stt_language") if "stt_language" in req else args.stt_language,
                        )
                except Exception as exc:
                    res = {"ok": False, "code": "daemon_error", "error": f"{type(exc).__name__}: {exc}"[:200]}
                sys.stdout.write(json.dumps(res) + "\n")
                sys.stdout.flush()
            return 0

        return asyncio.run(_serve())
    pcm = sys.stdin.buffer.read(24000 * 2 * 120 + 1)
    if len(pcm) > 24000 * 2 * 120:
        out = {"ok": False, "code": "audio_too_long", "error": "Recording exceeds 120 seconds."}
    else:
        out = asyncio.run(transcribe_pcm_bytes(pcm, rate=args.rate, spec=args.stt, language=args.stt_language))
    sys.stdout.write(json.dumps(out))
    return 0
