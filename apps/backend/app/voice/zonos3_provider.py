from __future__ import annotations

import asyncio
import atexit
import base64
from collections.abc import Callable
from contextlib import suppress
from dataclasses import dataclass
import http.client
import io
import json
import logging
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import threading
import time
from typing import Any
import urllib.error
import urllib.request
import wave
import weakref

import numpy as np

from apps.backend.app.voice.delivery import MAX_SPEECH_TEMPO, MIN_SPEECH_TEMPO
from apps.backend.app.voice.providers import (
    AudioChunk,
    TTSProvider,
    TTSRequest,
    TTSResult,
    apply_wav_delivery,
    wav_duration_seconds,
)
from apps.backend.app.voice.style import VoiceExpressionLevel, VoiceStyle

logger = logging.getLogger(__name__)

ZONOS3_MODEL_NAME = "Zyphra/ZONOS3-Mini"
ZONOS3_SAMPLE_RATE = 44_100
ZONOS3_TEST_VOICE_ID = "zonos3_test"
DEFAULT_ZONOS3_LANGUAGE = "ru"
DEFAULT_ZONOS3_SEED = 1091803290
DEFAULT_ZONOS3_EMBEDDING_NAME = "53ea28a50308591e044ff737d9cbceb9d78998ed-clip.npy"
DEFAULT_ZONOS3_SPEAKER_CFG_SCALE = 1.4
DEFAULT_ZONOS3_TEMPERATURE = 0.75
DEFAULT_ZONOS3_TOP_P = 0.69
DEFAULT_ZONOS3_CONDITION_LOUDNESS_LUFS = -19.0
DEFAULT_ZONOS3_CONDITION_FMAX_HZ = 17_000.0
DEFAULT_ZONOS3_SILENCE_PREFILL_FRAMES = 2

_TARGET_ACTIVE_RMS = 0.095
_MIN_UTTERANCE_GAIN = 0.84
_MAX_UTTERANCE_GAIN = 1.19
_SOFT_LIMIT_THRESHOLD = 0.82
_SOFT_LIMIT_CEILING = 0.92
_RUSSIAN_WORD_RE = re.compile(r"[а-яё]\u0301?(?:-?[а-яё]\u0301?)*")
_RUSSIAN_VOWELS = "аеёиоуыэюя"

_STREAM_READ_BYTES = 65_536
_STREAM_FIRST_CHUNK_SECONDS = 0.45
_STREAM_FIRST_SEARCH_END_SECONDS = 0.65
_STREAM_FIRST_HOLDBACK_SECONDS = 0.02
_STREAM_SECOND_CHUNK_SECONDS = 0.55
_STREAM_SECOND_CHUNK_MAX_SECONDS = 1.10
_STREAM_LOW_CUSHION_CHUNK_SECONDS = 0.74
_STREAM_LOW_CUSHION_MAX_SECONDS = 1.65
_STREAM_NEXT_CHUNK_SECONDS = 1.35
_STREAM_NEXT_CHUNK_MAX_SECONDS = 2.25
_STREAM_EOF_SINGLE_CHUNK_MAX_SECONDS = 2.65
_STREAM_CUSHION_HIGH_SECONDS = 1.35
_STREAM_EARLY_HOLDBACK_SECONDS = 0.16
_STREAM_SPLIT_HOLDBACK_SECONDS = 0.30
_STREAM_STARVATION_FLUSH_SECONDS = 0.60
_STREAM_STARVATION_CUSHION_SECONDS = 0.40
_STREAM_STARVATION_HOLDBACK_SECONDS = 0.06
_STREAM_START_FADE_MS = 4.0
_STREAM_END_FADE_MS = 12.0


def _pcm16_to_wav_bytes(samples: np.ndarray, sample_rate: int) -> bytes:
    pcm = np.ascontiguousarray(samples, dtype="<i2")
    output = io.BytesIO()
    with wave.open(output, "wb") as target:
        target.setnchannels(1)
        target.setsampwidth(2)
        target.setframerate(sample_rate)
        target.writeframes(pcm.tobytes())
    return output.getvalue()


def _soft_limit_float32(samples: np.ndarray) -> np.ndarray:
    """Apply a smooth soft-knee peak ceiling above threshold while leaving quiet audio untouched."""
    if not len(samples):
        return samples
    out = np.asarray(samples, dtype=np.float32)
    abs_val = np.abs(out)
    over = abs_val - _SOFT_LIMIT_THRESHOLD
    if not np.any(over > 0.0):
        return out
    knee = max(1e-4, _SOFT_LIMIT_CEILING - _SOFT_LIMIT_THRESHOLD)
    limited = out.copy()
    mask = over > 0.0
    limited[mask] = np.sign(out[mask]) * (
        _SOFT_LIMIT_THRESHOLD + knee * np.tanh(over[mask] / knee)
    )
    return limited


def _active_window_rms_values(samples: np.ndarray, sample_rate: int) -> np.ndarray:
    """Measure 25ms RMS across active speech frames, ignoring inter-word silences."""
    win = max(1, int(round(sample_rate * 0.025)))
    usable = (len(samples) // win) * win
    if usable <= 0:
        return np.empty(0, dtype=np.float32)
    frames = samples[:usable].reshape(-1, win)
    rms = np.sqrt(np.mean(frames.astype(np.float64) ** 2, axis=1))
    return rms[rms >= 0.010].astype(np.float32)


def _measure_active_speech_rms(samples: np.ndarray, sample_rate: int) -> float | None:
    active = _active_window_rms_values(samples, sample_rate)
    if len(active) < 3:
        return None
    if len(active) >= 8:
        ordered = np.sort(active)
        trim = max(1, len(ordered) // 10)
        active = ordered[trim:-trim] if len(ordered) > 2 * trim else ordered
    return float(np.sqrt(np.mean(active.astype(np.float64) ** 2)))


def _compute_utterance_gain(
    samples: np.ndarray,
    sample_rate: int,
) -> float:
    """Use a modest, fixed gain from the opening speech for the entire synthesis."""
    opening = samples[: round(sample_rate * _STREAM_FIRST_CHUNK_SECONDS)]
    observed = _measure_active_speech_rms(opening, sample_rate)
    if observed is None:
        return 1.0
    # Anchor quiet openings to the target. A soft first syllable should stay soft.
    weight = min(0.5, len(opening) / (sample_rate * _STREAM_FIRST_CHUNK_SECONDS))
    estimated = _TARGET_ACTIVE_RMS + weight * (observed - _TARGET_ACTIVE_RMS)
    raw_gain = _TARGET_ACTIVE_RMS / estimated
    return float(max(_MIN_UTTERANCE_GAIN, min(_MAX_UTTERANCE_GAIN, raw_gain)))


def _trim_leading_silence_f32(
    samples: np.ndarray,
    sample_rate: int,
    *,
    keep_lead_ms: int = 55,
) -> tuple[np.ndarray, bool]:
    """Trim dead leading silence (> keep_lead_ms) while keeping speech onset intact.

    Returns ``(trimmed_samples, found_active_audio)``. Before speech begins, keeps
    at most ``keep_lead_ms`` samples of silence so long codec prefill zeros do not
    trigger premature first-chunk emission.
    """
    if not len(samples):
        return samples, False
    step = max(1, int(round(sample_rate * 0.010)))
    keep_lead_samples = max(step, int(round(sample_rate * (keep_lead_ms / 1000.0))))
    n_frames = len(samples) // step
    first_active_start: int | None = None
    for idx in range(n_frames):
        frame = samples[idx * step:(idx + 1) * step]
        if float(np.max(np.abs(frame))) >= 0.004:
            first_active_start = idx * step
            break
    if first_active_start is None:
        tail_start = n_frames * step
        if tail_start < len(samples) and float(np.max(np.abs(samples[tail_start:]))) >= 0.004:
            first_active_start = tail_start
    if first_active_start is None:
        if len(samples) <= keep_lead_samples:
            return samples, False
        return samples[-keep_lead_samples:], False
    trim_start = max(0, first_active_start - keep_lead_samples)
    return (samples[trim_start:] if trim_start > 0 else samples), True


def _trim_trailing_silence_f32(
    samples: np.ndarray,
    sample_rate: int,
    *,
    max_tail_ms: int = 85,
    min_tail_ms: int = 0,
) -> np.ndarray:
    """Keep the requested pause, counting quiet audio already present at the end."""
    if not len(samples):
        return samples
    step = max(1, int(round(sample_rate * 0.010)))
    max_tail_samples = max(step, int(round(sample_rate * (max_tail_ms / 1000.0))))
    n_frames = len(samples) // step
    last_active_end = len(samples) if len(samples) % step and float(np.max(np.abs(samples[n_frames * step:]))) >= 0.004 else None
    if last_active_end is None:
        for idx in range(n_frames - 1, -1, -1):
            frame = samples[idx * step:(idx + 1) * step]
            if float(np.max(np.abs(frame))) >= 0.004:
                last_active_end = (idx + 1) * step
                break
    last_active_end = last_active_end or 0
    keep_until = min(len(samples), last_active_end + max_tail_samples)
    min_length = last_active_end + round(sample_rate * min_tail_ms / 1_000)
    trimmed = samples[:keep_until]
    if min_length > keep_until:
        return np.pad(trimmed, (0, min_length - keep_until))
    return trimmed


def _find_valley_split_index(
    samples: np.ndarray,
    sample_rate: int,
    *,
    min_samples: int,
    max_samples: int,
    holdback_samples: int,
) -> int:
    """Find the lowest-energy zero-crossing cut point inside [min_samples, max_samples]."""
    total = len(samples)
    low = max(1, min_samples)
    high = min(max_samples, total - holdback_samples)
    if high <= low:
        return min(total, low)

    half_win = max(1, int(round(sample_rate * 0.0075)))
    step = max(1, int(round(sample_rate * 0.004)))
    centers = np.arange(low, high + 1, step, dtype=np.int64)
    if not len(centers):
        centers = np.array([low], dtype=np.int64)
    csum = np.concatenate(([0.0], np.cumsum(samples.astype(np.float64) ** 2)))
    starts = np.maximum(0, centers - half_win)
    ends = np.minimum(total, centers + half_win)
    rms_sq = (csum[ends] - csum[starts]) / np.maximum(1, ends - starts)
    best_center = int(centers[int(np.argmin(rms_sq))])

    radius = max(1, int(round(sample_rate * 0.005)))
    search_lo = max(low, best_center - radius)
    search_hi = min(high, best_center + radius)
    if search_hi > search_lo + 1:
        segment = samples[search_lo:search_hi + 1]
        crossings = np.flatnonzero(segment[:-1] * segment[1:] <= 0.0)
        if len(crossings):
            rel = best_center - search_lo
            nearest = int(crossings[int(np.argmin(np.abs(crossings - rel)))])
            return max(low, min(high, search_lo + nearest + 1))
        quietest = int(np.argmin(np.abs(segment)))
        return max(low, min(high, search_lo + quietest))
    return best_center


def _apply_edge_fade_f32(
    samples: np.ndarray,
    sample_rate: int,
    *,
    fade_in_ms: float = 0.0,
    fade_out_ms: float = 0.0,
) -> np.ndarray:
    """Shape chunk boundaries with raised-cosine fades and quantize once to int16."""
    if not len(samples):
        return np.empty(0, dtype="<i2")
    out = np.asarray(samples, dtype=np.float32)
    if fade_in_ms > 0.0 or fade_out_ms > 0.0:
        out = out.copy()
    if fade_in_ms > 0.0:
        n = min(max(1, round(sample_rate * (fade_in_ms / 1000.0))), len(out))
        curve = np.sin(np.linspace(0.0, np.pi / 2.0, n, dtype=np.float32)) ** 2
        out[:n] *= curve
    if fade_out_ms > 0.0:
        n = min(max(1, round(sample_rate * (fade_out_ms / 1000.0))), len(out))
        curve = np.sin(np.linspace(np.pi / 2.0, 0.0, n, dtype=np.float32)) ** 2
        out[-n:] *= curve
    return np.round(np.clip(out, -1.0, 1.0) * 32767.0).astype("<i2")


def _stabilize_wav_bytes(wav_bytes: bytes) -> bytes:
    """Match batch WAV loudness and trailing silence trim to the live streaming pipeline."""
    try:
        with wave.open(io.BytesIO(wav_bytes), "rb") as src:
            if src.getnchannels() != 1 or src.getsampwidth() != 2:
                return wav_bytes
            sample_rate = src.getframerate()
            raw = src.readframes(src.getnframes())
    except Exception:
        return wav_bytes
    if not raw:
        return wav_bytes
    f32 = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768.0
    lead_trimmed, found_active = _trim_leading_silence_f32(f32, sample_rate, keep_lead_ms=55)
    trimmed = _trim_trailing_silence_f32(lead_trimmed if found_active else f32, sample_rate, max_tail_ms=90)
    if not len(trimmed):
        return wav_bytes
    gain = _compute_utterance_gain(trimmed, sample_rate)
    stabilized = _soft_limit_float32(trimmed * np.float32(gain))
    pcm16 = _apply_edge_fade_f32(
        stabilized,
        sample_rate,
        fade_in_ms=_STREAM_START_FADE_MS,
        fade_out_ms=_STREAM_END_FADE_MS,
    )
    return _pcm16_to_wav_bytes(pcm16, sample_rate)


class _StreamingTempoProcessor:
    """Stateful pitch-preserving tempo scaler across continuous live PCM chunks."""

    def __init__(self, sample_rate: int, tempo: float) -> None:
        self._sample_rate = sample_rate
        self._tempo = tempo
        self._enabled = abs(tempo - 1.0) >= 0.005
        self._graph = None
        self._sink = None
        if self._enabled:
            try:
                import av

                graph = av.filter.Graph()
                source = graph.add(
                    "abuffer",
                    args=f"sample_rate={sample_rate}:sample_fmt=s16:channel_layout=mono",
                )
                atempo = graph.add("atempo", f"{tempo:.6f}")
                sink = graph.add("abuffersink")
                source.link_to(atempo)
                atempo.link_to(sink)
                graph.configure()
                self._graph = graph
                self._sink = sink
            except Exception:
                logger.warning("Could not initialize streaming atempo for ZONOS3; using original speed", exc_info=True)
                self._enabled = False

    def push(self, pcm16: np.ndarray, *, flush: bool = False) -> np.ndarray:
        if not self._enabled or self._graph is None:
            return pcm16
        import av

        if len(pcm16):
            frame = av.AudioFrame(format="s16", layout="mono", samples=len(pcm16))
            frame.sample_rate = self._sample_rate
            frame.planes[0].update(np.ascontiguousarray(pcm16, dtype="<i2").tobytes())
            self._graph.push(frame)
        if flush:
            self._graph.push(None)
        rendered: list[np.ndarray] = []
        while True:
            try:
                out_frame = self._sink.pull()
            except (av.error.BlockingIOError, EOFError):
                break
            rendered.append(out_frame.to_ndarray().reshape(-1).astype("<i2", copy=False))
        if not rendered:
            return np.empty(0, dtype="<i2")
        if len(rendered) == 1:
            return rendered[0]
        return np.concatenate(rendered)


def _find_free_loopback_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


@dataclass(frozen=True, slots=True)
class Zonos3Assets:
    model_dir: Path
    server_executable: Path
    backbone_path: Path
    zac_path: Path
    speaker_embedding_path: Path

    @property
    def is_ready(self) -> bool:
        return (
            self.server_executable.is_file()
            and self.backbone_path.is_file()
            and self.zac_path.is_file()
            and self.speaker_embedding_path.is_file()
        )


def _first_existing(candidates: list[Path]) -> Path:
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return candidates[0]


def resolve_zonos3_assets(
    model_dir: str | Path,
    *,
    server_executable: str | Path | None = None,
    backbone_path: str | Path | None = None,
    zac_path: str | Path | None = None,
    speaker_embedding_path: str | Path | None = None,
) -> Zonos3Assets:
    base_dir = Path(model_dir).expanduser()

    if server_executable:
        server_path = Path(server_executable).expanduser()
    else:
        server_path = _first_existing(
            [
                base_dir / "bin" / "zonos3-server.exe",
                base_dir / "zonos3-server.exe",
                base_dir / "bin" / "zonos3-server",
                base_dir / "zonos3-server",
            ]
        )

    if backbone_path:
        resolved_backbone = Path(backbone_path).expanduser()
    else:
        resolved_backbone = _first_existing(
            [
                base_dir / "gguf" / "backbone-ptq.gguf",
                base_dir / "backbone-ptq.gguf",
            ]
        )

    if zac_path:
        resolved_zac = Path(zac_path).expanduser()
    else:
        resolved_zac = _first_existing(
            [
                resolved_backbone.parent / "zac-keep2.gguf",
                base_dir / "gguf" / "zac-keep2.gguf",
                base_dir / "zac-keep2.gguf",
            ]
        )

    if speaker_embedding_path:
        resolved_embedding = Path(speaker_embedding_path).expanduser()
    else:
        embedding_candidates = [
            base_dir / "voices" / DEFAULT_ZONOS3_EMBEDDING_NAME,
            base_dir / DEFAULT_ZONOS3_EMBEDDING_NAME,
        ]
        voices_dir = base_dir / "voices"
        if voices_dir.is_dir():
            embedding_candidates.extend(sorted(voices_dir.glob("*.npy")))
        resolved_embedding = _first_existing(embedding_candidates)

    return Zonos3Assets(
        model_dir=base_dir,
        server_executable=server_path,
        backbone_path=resolved_backbone,
        zac_path=resolved_zac,
        speaker_embedding_path=resolved_embedding,
    )


def _terminate_process_sync(process: subprocess.Popen[bytes] | None) -> None:
    if process is None or process.poll() is not None:
        return
    try:
        process.terminate()
        process.wait(timeout=5.0)
    except Exception:
        try:
            process.kill()
            process.wait(timeout=2.0)
        except Exception:
            pass


def _cleanup_weak_process(ref: weakref.ReferenceType["Zonos3TTSProvider"]) -> None:
    provider = ref()
    if provider is not None:
        provider._stop_server_sync()


class Zonos3TTSProvider(TTSProvider):
    """Local Zyphra/ZONOS3-Mini provider backed by a lazy persistent zonos3-server process."""

    name = "zonos3"
    output_format = "wav"
    sample_rate = ZONOS3_SAMPLE_RATE
    file_extension = ".wav"

    def __init__(
        self,
        *,
        model_dir: str | Path,
        server_executable: str | Path | None = None,
        backbone_path: str | Path | None = None,
        zac_path: str | Path | None = None,
        speaker_embedding_path: str | Path | None = None,
        language: str = DEFAULT_ZONOS3_LANGUAGE,
        seed: int = DEFAULT_ZONOS3_SEED,
        voice_id: str = ZONOS3_TEST_VOICE_ID,
        model_name: str = ZONOS3_MODEL_NAME,
        device: str = "cpu",
        timeout_seconds: float = 120.0,
        startup_timeout_seconds: float = 45.0,
        speaker_cfg_scale: float = DEFAULT_ZONOS3_SPEAKER_CFG_SCALE,
        temperature: float = DEFAULT_ZONOS3_TEMPERATURE,
        top_p: float = DEFAULT_ZONOS3_TOP_P,
        condition_loudness_lufs: float = DEFAULT_ZONOS3_CONDITION_LOUDNESS_LUFS,
        condition_fmax_hz: float = DEFAULT_ZONOS3_CONDITION_FMAX_HZ,
        silence_prefill_frames: int = DEFAULT_ZONOS3_SILENCE_PREFILL_FRAMES,
        stabilize_loudness: bool = True,
        postprocess: bool = False,
    ) -> None:
        self._assets = resolve_zonos3_assets(
            model_dir,
            server_executable=server_executable,
            backbone_path=backbone_path,
            zac_path=zac_path,
            speaker_embedding_path=speaker_embedding_path,
        )
        self._language = str(language or DEFAULT_ZONOS3_LANGUAGE).strip() or DEFAULT_ZONOS3_LANGUAGE
        self._seed = int(seed)
        self._voice_id = str(voice_id or ZONOS3_TEST_VOICE_ID).strip() or ZONOS3_TEST_VOICE_ID
        self._model_name = str(model_name or ZONOS3_MODEL_NAME).strip() or ZONOS3_MODEL_NAME
        self._device = str(device or "cpu").strip().lower() or "cpu"
        self._timeout_seconds = max(10.0, float(timeout_seconds))
        self._startup_timeout_seconds = max(5.0, float(startup_timeout_seconds))
        self._speaker_cfg_scale = max(1.0, float(speaker_cfg_scale))
        self._temperature = max(0.05, float(temperature))
        self._top_p = max(0.05, min(1.0, float(top_p)))
        self._condition_loudness_lufs = float(condition_loudness_lufs)
        self._condition_fmax_hz = float(condition_fmax_hz)
        self._silence_prefill_frames = max(0, int(silence_prefill_frames))
        self._stabilize_loudness = bool(stabilize_loudness)
        self._postprocess = bool(postprocess)
        self._http_opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        self._lock = threading.Lock()
        self._process: subprocess.Popen[bytes] | None = None
        self._port: int | None = None
        self._warmed_port: int | None = None
        self._log_file: Any = None
        self._log_path: Path | None = None
        self._embedding_b64: str | None = None
        self._embedding_name: str | None = None
        self._atexit_registered = False

    def _build_generate_payload(
        self,
        *,
        text: str,
        emb_b64: str,
        emb_name: str,
        stream: bool,
        fmt: str,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "text": text,
            "language": self._language,
            "text_normalization": False,
            "seed": self._seed,
            "speaker_mode": "embedding",
            "speaker_embedding_base64": emb_b64,
            "speaker_embedding_name": emb_name,
            "stream": stream,
            "format": fmt,
            "speaker_cfg_scale": self._speaker_cfg_scale,
            "temperature": self._temperature,
            "top_p": self._top_p,
            "silence_prefill_frames": self._silence_prefill_frames,
            "condition_values": {
                "loudness": self._condition_loudness_lufs,
                "fmax": self._condition_fmax_hz,
            },
        }
        short_words = text.casefold().rstrip(".!?…").split()
        if 1 <= len(short_words) <= 3 and all(_RUSSIAN_WORD_RE.fullmatch(word) for word in short_words):
            syllables = sum(char in _RUSSIAN_VOWELS for word in short_words for char in word)
            if syllables:
                # Very short replies can produce a second take after a pause.
                # Allow time for the initial speech, plus the codec delay rows.
                payload["max_tokens"] = 22 + 2 * syllables + (6 if len(short_words) > 1 else 0)
        if stream and fmt == "pcm":
            payload["stream_decode"] = "prefix"
            # Use all residual codebooks from the first frame so the opening
            # has the same acoustic detail as the rest of the stream.
            payload["stream_codebooks"] = 10
        return payload

    @property
    def available_speakers(self) -> list[str]:
        return [self._voice_id]

    @property
    def metadata(self) -> dict[str, Any]:
        return {
            "provider": self.name,
            "model": self._model_name,
            "device": self._device,
            "language": self._language,
            "seed": self._seed,
            "speaker_cfg_scale": self._speaker_cfg_scale,
            "ready": self._assets.is_ready,
            "server_running": self._process is not None and self._process.poll() is None,
        }

    def resolve_voice(self, language: str, requested_voice: str | None = None) -> str:
        return self._voice_id

    def supports_native_streaming(self, voice: str | None = None) -> bool:
        return True

    def sample_rate_for_voice(self, voice: str | None = None) -> int:
        return self.sample_rate

    def live_streaming_profile(self, voice: str | None = None) -> dict[str, Any]:
        return {
            "provider": self.name,
            "native_streaming": True,
            "sample_rate": self.sample_rate,
            "first_segment_chars": 110,
            "next_segment_chars": 240,
            "max_segment_chars": 400,
            "max_segment_words": 65,
            "first_cohesive_min_chars": 95,
            "cohesive_min_chars": 160,
            "idle_flush_ms": 650,
            "tts_concurrency": 1,
            "preserve_uniform_tempo": True,
            "enforce_chunk_min_duration": False,
        }

    def _warmup_server_sync(self, port: int, emb_b64: str, emb_name: str) -> None:
        try:
            payload = self._build_generate_payload(
                text=".",
                emb_b64=emb_b64,
                emb_name=emb_name,
                stream=True,
                fmt="pcm",
            )
            conn, response, _ = self._open_pcm_stream_sync(port, payload)
            try:
                with response:
                    response.read()
                self._warmed_port = port
            finally:
                conn.close()
        except Exception:
            logger.debug("ZONOS3-Mini warmup request skipped after startup", exc_info=True)

    async def preload(self) -> None:
        port, emb_b64, emb_name = await asyncio.to_thread(self._ensure_server_sync)
        if self._warmed_port == port:
            return
        await asyncio.to_thread(self._warmup_server_sync, port, emb_b64, emb_name)

    async def close(self) -> None:
        await asyncio.to_thread(self._stop_server_sync)

    def _stop_server_sync(self) -> None:
        with self._lock:
            process = self._process
            self._process = None
            self._port = None
            self._warmed_port = None
            log_file = self._log_file
            self._log_file = None
        _terminate_process_sync(process)
        if log_file is not None:
            try:
                log_file.close()
            except Exception:
                pass

    def _load_embedding_b64_sync(self) -> tuple[str, str]:
        if self._embedding_b64 is not None and self._embedding_name is not None:
            return self._embedding_b64, self._embedding_name
        embedding_path = self._assets.speaker_embedding_path
        if not embedding_path.is_file():
            raise RuntimeError(
                f"ZONOS3-Mini speaker embedding file is missing: {embedding_path}"
            )
        encoded = base64.b64encode(embedding_path.read_bytes()).decode("ascii")
        self._embedding_b64 = encoded
        self._embedding_name = embedding_path.name
        return encoded, embedding_path.name

    def _read_log_tail(self) -> str:
        if self._log_path is None or not self._log_path.is_file():
            return ""
        try:
            content = self._log_path.read_text(encoding="utf-8", errors="replace").strip()
        except Exception:
            return ""
        if len(content) <= 800:
            return content
        return content[-800:]

    def _ensure_server_sync(self) -> tuple[int, str, str]:
        with self._lock:
            emb_b64, emb_name = self._load_embedding_b64_sync()
            if self._process is not None and self._process.poll() is None and self._port is not None:
                return self._port, emb_b64, emb_name

            missing = [
                label
                for label, path in (
                    ("zonos3-server executable", self._assets.server_executable),
                    ("backbone GGUF", self._assets.backbone_path),
                    ("zac decoder GGUF", self._assets.zac_path),
                    ("speaker embedding .npy", self._assets.speaker_embedding_path),
                )
                if not path.is_file()
            ]
            if missing:
                raise RuntimeError(
                    "ZONOS3-Mini assets are incomplete (" + ", ".join(missing) + ")"
                )

            if self._process is not None:
                _terminate_process_sync(self._process)
                self._process = None
                self._port = None
                self._warmed_port = None

            if self._log_file is not None:
                try:
                    self._log_file.close()
                except Exception:
                    pass
                self._log_file = None

            port = _find_free_loopback_port()
            log_path = Path(tempfile.gettempdir()) / f"iris-zonos3-server-{port}.log"
            self._log_path = log_path
            log_file = open(log_path, "wb")
            self._log_file = log_file

            command = [
                str(self._assets.server_executable),
                str(self._assets.backbone_path),
                "--zac",
                str(self._assets.zac_path),
                "--host",
                "127.0.0.1",
                "--port",
                str(port),
                "--gpu" if self._device.startswith("cuda") or self._device == "gpu" else "--cpu",
                "--batch",
                "2",
                "--zac-threads",
                str(min(8, max(4, (os.cpu_count() or 6) // 2))),
                "--tts-default-voices-dir",
                "",
            ]
            env = os.environ.copy()
            env.setdefault("ZONOS3_PREFIX_STREAM_FIRST_CHUNK_FRAMES", "4")
            env.setdefault("ZONOS3_PREFIX_STREAM_CHUNK_FRAMES", "8")
            env.setdefault("ZONOS3_PREFIX_STREAM_HOLD_BACK_FRAMES", "2")
            creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
            process = subprocess.Popen(
                command,
                cwd=str(self._assets.server_executable.parent),
                stdout=log_file,
                stderr=subprocess.STDOUT,
                env=env,
                creationflags=creationflags,
            )
            self._process = process
            self._port = port
            if not self._atexit_registered:
                atexit.register(_cleanup_weak_process, weakref.ref(self))
                self._atexit_registered = True

            health_url = f"http://127.0.0.1:{port}/v2/health"
            deadline = time.monotonic() + self._startup_timeout_seconds
            last_error: str | None = None
            while time.monotonic() < deadline:
                if process.poll() is not None:
                    log_tail = self._read_log_tail()
                    raise RuntimeError(
                        f"zonos3-server exited during startup (code={process.returncode}): {log_tail}"
                    )
                try:
                    with self._http_opener.open(health_url, timeout=1.0) as response:
                        if response.status == 200:
                            logger.info(
                                "ZONOS3-Mini server started on 127.0.0.1:%s (model=%s)",
                                port,
                                self._assets.backbone_path.name,
                            )
                            return port, emb_b64, emb_name
                except Exception as exc:
                    last_error = str(exc)
                time.sleep(0.2)

            _terminate_process_sync(process)
            self._process = None
            self._port = None
            log_tail = self._read_log_tail()
            raise RuntimeError(
                f"Timed out waiting for zonos3-server startup ({last_error or 'unknown error'}): {log_tail}"
            )

    def _request_wav_sync(self, port: int, payload: dict[str, Any]) -> tuple[bytes, dict[str, Any]]:
        url = f"http://127.0.0.1:{port}/v2/generate"
        encoded_body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        request = urllib.request.Request(
            url,
            data=encoded_body,
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        try:
            with self._http_opener.open(request, timeout=self._timeout_seconds) as response:
                raw_wav = response.read()
                seed_header = response.headers.get("X-Seed")
                decoder_header = response.headers.get("X-Decoder")
                return raw_wav, {
                    "x_seed": seed_header,
                    "x_decoder": decoder_header,
                }
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", errors="replace").strip()
            raise RuntimeError(f"ZONOS3-Mini HTTP {exc.code}: {detail}") from exc

    _pronunciations: dict[str, str] | None = None

    def set_pronunciations(self, pronunciations: dict[str, str]) -> None:
        self._pronunciations = {
            str(source).strip(): str(target).strip()
            for source, target in pronunciations.items()
            if str(source).strip() and str(target).strip()
        }

    def _prepare_text(self, text: str) -> str:
        from apps.backend.app.voice.zonos3_normalizer import normalize_for_zonos3

        collapsed = " ".join(str(text or "").split()).strip()
        if not collapsed:
            return ""
        return normalize_for_zonos3(collapsed, self._pronunciations)

    def _render_sync(self, request: TTSRequest) -> tuple[bytes, dict[str, Any]]:
        prepared_text = self._prepare_text(request.text)
        if not prepared_text:
            raise ValueError("TTS text cannot be empty")

        started = time.perf_counter()
        port, emb_b64, emb_name = self._ensure_server_sync()
        payload = self._build_generate_payload(
            text=prepared_text,
            emb_b64=emb_b64,
            emb_name=emb_name,
            stream=False,
            fmt="wav",
        )
        raw_wav, server_headers = self._request_wav_sync(port, payload)
        if self._stabilize_loudness:
            raw_wav = _stabilize_wav_bytes(raw_wav)
        tempo = max(MIN_SPEECH_TEMPO, min(MAX_SPEECH_TEMPO, float(request.tempo or 1.0)))
        final_wav = apply_wav_delivery(
            raw_wav,
            tempo=tempo,
            pause_before_ms=request.pause_before_ms,
            pause_after_ms=request.pause_after_ms,
            postprocess=self._postprocess,
        )
        duration_ms = int((time.perf_counter() - started) * 1000)
        return final_wav, {
            "provider": self.name,
            "model": self._model_name,
            "voice": self._voice_id,
            "language": self._language,
            "seed": self._seed,
            "text": prepared_text,
            "tempo": tempo,
            "duration_ms": duration_ms,
            "audio_duration_seconds": wav_duration_seconds(final_wav),
            **server_headers,
        }

    def _open_pcm_stream_sync(
        self,
        port: int,
        payload: dict[str, Any],
        *,
        on_socket: Callable[[socket.socket], None] | None = None,
    ) -> tuple[http.client.HTTPConnection, http.client.HTTPResponse, dict[str, Any]]:
        encoded_body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=self._timeout_seconds)
        try:
            conn.request(
                "POST",
                "/v2/generate",
                body=encoded_body,
                headers={"Content-Type": "application/json"},
            )
            sock = getattr(conn, "sock", None)
            if on_socket is not None and sock is not None:
                on_socket(sock)
            response = conn.getresponse()
            if response.status != 200:
                with response:
                    detail = response.read().decode("utf-8", errors="replace").strip()
                raise RuntimeError(f"ZONOS3-Mini HTTP {response.status}: {detail}")
            headers = {
                "x_seed": response.getheader("X-Seed"),
                "x_decoder": response.getheader("X-Decoder"),
            }
            return conn, response, headers
        except Exception:
            conn.close()
            raise

    async def stream(self, request: TTSRequest):
        wav_bytes, metadata = await asyncio.to_thread(self._render_sync, request)
        yield AudioChunk(wav_bytes, "wav", 0, is_final=True, metadata=metadata)

    async def stream_live(self, request: TTSRequest):
        prepared_text = self._prepare_text(request.text)
        if not prepared_text:
            raise ValueError("TTS text cannot be empty")

        loop = asyncio.get_running_loop()
        queue: asyncio.Queue[AudioChunk | Exception | None] = asyncio.Queue()
        cancel_event = threading.Event()
        socket_lock = threading.Lock()
        active_socket: socket.socket | None = None
        tempo = max(MIN_SPEECH_TEMPO, min(MAX_SPEECH_TEMPO, float(request.tempo or 1.0)))

        def register_socket(sock: socket.socket) -> None:
            nonlocal active_socket
            with socket_lock:
                if not cancel_event.is_set():
                    active_socket = sock
                    return
            # Cancellation may have arrived while HTTPConnection was connecting.
            with suppress(OSError):
                sock.shutdown(socket.SHUT_RDWR)

        def put_queue_safe(item: AudioChunk | Exception | None) -> None:
            if cancel_event.is_set() or loop.is_closed():
                return
            try:
                loop.call_soon_threadsafe(queue.put_nowait, item)
            except RuntimeError:
                pass

        def produce() -> None:
            started = time.perf_counter()
            conn = response = None
            try:
                port, emb_b64, emb_name = self._ensure_server_sync()
                if cancel_event.is_set():
                    return
                payload = self._build_generate_payload(
                    text=prepared_text,
                    emb_b64=emb_b64,
                    emb_name=emb_name,
                    stream=True,
                    fmt="pcm",
                )
                conn, response, server_headers = self._open_pcm_stream_sync(
                    port, payload, on_socket=register_socket,
                )
                byte_remainder = bytearray()
                pending_f32: list[np.ndarray] = []
                pending_samples = 0
                sequence = 0
                tempo_processor = _StreamingTempoProcessor(self.sample_rate, tempo)
                tempo_active = abs(tempo - 1.0) >= 0.005
                utterance_gain: float | None = 1.0 if not self._stabilize_loudness else None
                lead_trimmed = False
                first_emit_at: float | None = None
                emitted_audio_seconds = 0.0
                last_emit_at = time.perf_counter()

                def emit_chunk(
                    samples: np.ndarray,
                    *,
                    is_final: bool,
                ) -> None:
                    nonlocal sequence, utterance_gain, first_emit_at, emitted_audio_seconds, last_emit_at
                    if is_final:
                        tail_ms = max(0, request.pause_after_ms)
                        samples = _trim_trailing_silence_f32(
                            samples, self.sample_rate,
                            max_tail_ms=max(25, tail_ms), min_tail_ms=tail_ms,
                        )
                    if not len(samples):
                        return

                    if self._stabilize_loudness:
                        if utterance_gain is None:
                            utterance_gain = _compute_utterance_gain(samples, self.sample_rate)
                        stabilized = _soft_limit_float32(samples * np.float32(utterance_gain))
                    else:
                        stabilized = np.asarray(samples, dtype=np.float32)

                    shaped = _apply_edge_fade_f32(
                        stabilized,
                        self.sample_rate,
                        fade_in_ms=_STREAM_START_FADE_MS if sequence == 0 else 0.0,
                        fade_out_ms=_STREAM_END_FADE_MS if is_final else 0.0,
                    )
                    before = request.pause_before_ms if sequence == 0 else 0
                    if before > 0:
                        shaped = np.pad(shaped, (round(self.sample_rate * before / 1_000), 0))
                    wav_bytes = _pcm16_to_wav_bytes(shaped, self.sample_rate)
                    chunk = AudioChunk(
                        data=wav_bytes,
                        format="wav",
                        sequence=sequence,
                        is_final=is_final,
                        metadata={
                            "provider": self.name,
                            "model": self._model_name,
                            "voice": self._voice_id,
                            "language": self._language,
                            "seed": self._seed,
                            "text": prepared_text,
                            "tempo": tempo,
                            "sample_rate": self.sample_rate,
                            "streaming": True,
                            "duration_ms": int((time.perf_counter() - started) * 1000),
                            "audio_duration_seconds": len(shaped) / self.sample_rate,
                            **server_headers,
                        },
                    )
                    now = time.perf_counter()
                    if first_emit_at is None:
                        first_emit_at = now
                    emitted_audio_seconds += len(shaped) / self.sample_rate
                    sequence += 1
                    last_emit_at = now
                    put_queue_safe(chunk)

                def emit_pending_ready() -> None:
                    nonlocal pending_f32, pending_samples, lead_trimmed
                    while not cancel_event.is_set():
                        if sequence == 0:
                            if not lead_trimmed and pending_samples > 0:
                                buf = pending_f32[0] if len(pending_f32) == 1 else np.concatenate(pending_f32)
                                trimmed, found_active = _trim_leading_silence_f32(buf, self.sample_rate)
                                pending_f32 = [trimmed] if len(trimmed) else []
                                pending_samples = len(trimmed)
                                if found_active:
                                    lead_trimmed = True
                                else:
                                    break
                            first_min = max(1, int(self.sample_rate * _STREAM_FIRST_CHUNK_SECONDS))
                            first_max = max(first_min + 1, int(self.sample_rate * _STREAM_FIRST_SEARCH_END_SECONDS))
                            first_holdback = max(1, int(self.sample_rate * _STREAM_FIRST_HOLDBACK_SECONDS))
                            if pending_samples >= first_min + first_holdback:
                                buf = pending_f32[0] if len(pending_f32) == 1 else np.concatenate(pending_f32)
                                split_at = _find_valley_split_index(
                                    buf,
                                    self.sample_rate,
                                    min_samples=first_min,
                                    max_samples=first_max,
                                    holdback_samples=first_holdback,
                                )
                                head, tail = buf[:split_at], buf[split_at:]
                                pending_f32 = [tail] if len(tail) else []
                                pending_samples = len(tail)
                                emit_chunk(head, is_final=False)
                                continue
                            break

                        now = time.perf_counter()
                        runway = (
                            emitted_audio_seconds - (now - first_emit_at)
                            if first_emit_at is not None
                            else 0.0
                        )
                        if sequence == 1:
                            min_s = max(1, int(self.sample_rate * _STREAM_SECOND_CHUNK_SECONDS))
                            max_s = max(min_s + 1, int(self.sample_rate * _STREAM_SECOND_CHUNK_MAX_SECONDS))
                            holdback_s = max(1, int(self.sample_rate * _STREAM_EARLY_HOLDBACK_SECONDS))
                            starve_min_s = max(1, int(self.sample_rate * 0.45))
                        elif runway < _STREAM_CUSHION_HIGH_SECONDS:
                            min_s = max(1, int(self.sample_rate * _STREAM_LOW_CUSHION_CHUNK_SECONDS))
                            max_s = max(min_s + 1, int(self.sample_rate * _STREAM_LOW_CUSHION_MAX_SECONDS))
                            holdback_s = max(1, int(self.sample_rate * _STREAM_EARLY_HOLDBACK_SECONDS))
                            starve_min_s = max(1, int(self.sample_rate * 0.45))
                        else:
                            min_s = max(1, int(self.sample_rate * _STREAM_NEXT_CHUNK_SECONDS))
                            max_s = max(min_s + 1, int(self.sample_rate * _STREAM_NEXT_CHUNK_MAX_SECONDS))
                            holdback_s = max(1, int(self.sample_rate * _STREAM_SPLIT_HOLDBACK_SECONDS))
                            starve_min_s = max(1, int(self.sample_rate * 0.55))

                        if (
                            runway <= _STREAM_STARVATION_CUSHION_SECONDS
                            or (now - last_emit_at) >= _STREAM_STARVATION_FLUSH_SECONDS
                        ):
                            min_s = min(min_s, starve_min_s)
                            holdback_s = min(
                                holdback_s,
                                max(1, int(self.sample_rate * _STREAM_STARVATION_HOLDBACK_SECONDS)),
                            )
                        if pending_samples < min_s + holdback_s:
                            break
                        buf = pending_f32[0] if len(pending_f32) == 1 else np.concatenate(pending_f32)
                        split_at = _find_valley_split_index(
                            buf,
                            self.sample_rate,
                            min_samples=min_s,
                            max_samples=max_s,
                            holdback_samples=holdback_s,
                        )
                        head, tail = buf[:split_at], buf[split_at:]
                        pending_f32 = [tail] if len(tail) else []
                        pending_samples = len(tail)
                        emit_chunk(head, is_final=False)

                while not cancel_event.is_set():
                    raw = response.read1(_STREAM_READ_BYTES)
                    if not raw:
                        break
                    byte_remainder.extend(raw)
                    aligned = (len(byte_remainder) // 4) * 4
                    if aligned <= 0:
                        continue
                    f32 = np.frombuffer(bytes(byte_remainder[:aligned]), dtype="<f4").copy()
                    del byte_remainder[:aligned]
                    if tempo_active:
                        pcm16 = (np.clip(f32, -1.0, 1.0) * 32767.0).astype("<i2")
                        scaled_pcm16 = tempo_processor.push(pcm16, flush=False)
                        if not len(scaled_pcm16):
                            continue
                        scaled_f32 = scaled_pcm16.astype(np.float32) / 32768.0
                    else:
                        scaled_f32 = np.clip(f32, -1.0, 1.0)
                        if not len(scaled_f32):
                            continue
                    pending_f32.append(scaled_f32)
                    pending_samples += len(scaled_f32)
                    emit_pending_ready()

                if not cancel_event.is_set():
                    if byte_remainder:
                        raise RuntimeError("ZONOS3-Mini returned a truncated PCM sample")
                    if tempo_active:
                        flushed = tempo_processor.push(np.empty(0, dtype="<i2"), flush=True)
                        if len(flushed):
                            flushed_f32 = flushed.astype(np.float32) / 32768.0
                            pending_f32.append(flushed_f32)
                            pending_samples += len(flushed_f32)
                    if pending_samples > 0:
                        buf = pending_f32[0] if len(pending_f32) == 1 else np.concatenate(pending_f32)
                        pending_f32.clear()
                        pending_samples = 0
                        if sequence == 0 and not lead_trimmed:
                            buf, lead_trimmed = _trim_leading_silence_f32(buf, self.sample_rate)
                            if not lead_trimmed:
                                raise RuntimeError("ZONOS3-Mini returned silent audio")
                        eof_single_max = max(1, int(self.sample_rate * _STREAM_EOF_SINGLE_CHUNK_MAX_SECONDS))
                        eof_split_min = max(1, int(self.sample_rate * 1.30))
                        eof_split_max = max(eof_split_min + 1, int(self.sample_rate * 2.15))
                        eof_tail_min = max(1, int(self.sample_rate * 0.55))
                        while len(buf) > eof_single_max:
                            split_at = _find_valley_split_index(
                                buf,
                                self.sample_rate,
                                min_samples=eof_split_min,
                                max_samples=eof_split_max,
                                holdback_samples=eof_tail_min,
                            )
                            if split_at <= 0 or split_at >= len(buf):
                                break
                            emit_chunk(buf[:split_at], is_final=False)
                            buf = buf[split_at:]
                        emit_chunk(buf, is_final=True)
                    else:
                        raise RuntimeError("ZONOS3-Mini returned empty audio stream")
            except Exception as exc:
                if not cancel_event.is_set():
                    put_queue_safe(exc)
            finally:
                if response is not None:
                    with suppress(OSError):
                        response.close()
                if conn is not None:
                    with suppress(OSError):
                        conn.close()
                put_queue_safe(None)

        worker_future = loop.run_in_executor(None, produce)

        def _swallow_future_exception(fut: Any) -> None:
            try:
                fut.exception()
            except Exception:
                pass

        worker_future.add_done_callback(_swallow_future_exception)
        try:
            while True:
                item = await queue.get()
                if item is None:
                    break
                if isinstance(item, Exception):
                    raise item
                yield item
        finally:
            cancel_event.set()
            with socket_lock:
                sock = active_socket
            # HTTPConnection may already have handed the socket to a close-delimited response.
            if sock is not None:
                with suppress(OSError):
                    sock.shutdown(socket.SHUT_RDWR)

    async def synthesize(
        self,
        text: str,
        voice: str,
        output_path: Path,
        style: VoiceStyle | str = VoiceStyle.AUTO,
    ) -> TTSResult:
        started = time.perf_counter()
        request = TTSRequest(text=text, language=self._language, voice=voice, style=style)
        chunks = [chunk async for chunk in self.stream(request)]
        if not chunks:
            raise RuntimeError("ZONOS3-Mini returned no audio chunks")

        output_path = output_path.with_suffix(".wav")
        output_path.parent.mkdir(parents=True, exist_ok=True)
        temp_path = output_path.with_name(f".{output_path.stem}.{threading.get_ident()}.tmp.wav")
        try:
            temp_path.write_bytes(chunks[0].data)
            temp_path.replace(output_path)
        finally:
            if temp_path.exists():
                temp_path.unlink(missing_ok=True)

        metadata = chunks[0].metadata or {}
        audio_duration = metadata.get("audio_duration_seconds")
        if audio_duration is None:
            audio_duration = wav_duration_seconds(chunks[0].data)
        return TTSResult(
            audio_path=output_path,
            duration_ms=int((time.perf_counter() - started) * 1000),
            provider=self.name,
            voice=self._voice_id,
            chunks_count=len(chunks),
            audio_duration_seconds=float(audio_duration),
        )


class RoutingTTSProvider(TTSProvider):
    """Routes synthesis per voice id between primary TTS (TeraTTSv2) and test voices."""

    def __init__(
        self,
        primary: TTSProvider,
        extra_providers: dict[str, TTSProvider] | None = None,
    ) -> None:
        self._primary = primary
        self._routes: dict[str, TTSProvider] = dict(extra_providers or {})

    @property
    def name(self) -> str:
        return self._primary.name

    @property
    def output_format(self) -> str:
        return self._primary.output_format

    @property
    def sample_rate(self) -> int:
        return int(getattr(self._primary, "sample_rate", ZONOS3_SAMPLE_RATE))

    @property
    def file_extension(self) -> str:
        return str(getattr(self._primary, "file_extension", ".wav"))

    @property
    def available_speakers(self) -> list[str]:
        voices = list(getattr(self._primary, "available_speakers", []) or [])
        for voice_id in self._routes:
            if voice_id not in voices:
                voices.append(voice_id)
        return voices

    @property
    def metadata(self) -> dict[str, Any]:
        return dict(getattr(self._primary, "metadata", {}))

    def provider_for_voice(self, voice: str | None) -> TTSProvider:
        if voice and voice in self._routes:
            return self._routes[voice]
        return self._primary

    def metadata_for_voice(self, voice: str | None) -> dict[str, Any]:
        provider = self.provider_for_voice(voice)
        return dict(getattr(provider, "metadata", {"provider": provider.name}))

    def supports_native_streaming(self, voice: str | None = None) -> bool:
        provider = self.provider_for_voice(voice)
        checker = getattr(provider, "supports_native_streaming", None)
        return bool(checker(voice)) if callable(checker) else False

    def live_streaming_profile(self, voice: str | None = None) -> dict[str, Any] | None:
        provider = self.provider_for_voice(voice)
        reader = getattr(provider, "live_streaming_profile", None)
        return reader(voice) if callable(reader) else None

    def sample_rate_for_voice(self, voice: str | None = None) -> int:
        provider = self.provider_for_voice(voice)
        reader = getattr(provider, "sample_rate_for_voice", None)
        if callable(reader):
            return int(reader(voice))
        return int(getattr(provider, "sample_rate", self.sample_rate))

    async def stream_live(self, request: TTSRequest):
        provider = self.provider_for_voice(request.voice)
        live_stream = getattr(provider, "stream_live", None)
        if callable(live_stream):
            async for chunk in live_stream(request):
                yield chunk
            return
        async for chunk in provider.stream(request):
            yield chunk

    def resolve_voice(self, language: str, requested_voice: str | None = None) -> str:
        if requested_voice and requested_voice in self._routes:
            return requested_voice
        resolver = getattr(self._primary, "resolve_voice", None)
        if callable(resolver):
            return resolver(language, requested_voice)
        return requested_voice or language

    def set_pronunciations(self, pronunciations: dict[str, str]) -> None:
        seen: set[int] = set()
        for target in (self._primary, *self._routes.values()):
            if id(target) in seen:
                continue
            seen.add(id(target))
            updater = getattr(target, "set_pronunciations", None)
            if callable(updater):
                updater(pronunciations)

    def set_expression_level(self, level: str | VoiceExpressionLevel) -> None:
        updater = getattr(self._primary, "set_expression_level", None)
        if callable(updater):
            updater(level)
        for route_provider in self._routes.values():
            route_updater = getattr(route_provider, "set_expression_level", None)
            if callable(route_updater):
                route_updater(level)

    async def preload_for_voice(self, voice: str | None = None) -> None:
        provider = self.provider_for_voice(voice)
        preload_fn = getattr(provider, "preload", None)
        if callable(preload_fn):
            await preload_fn()

    async def preload(self, voice: str | None = None) -> None:
        if voice:
            await self.preload_for_voice(voice)
            return
        preload_fn = getattr(self._primary, "preload", None)
        if callable(preload_fn):
            await preload_fn()

    async def close(self) -> None:
        seen: set[int] = set()
        for provider in [self._primary, *self._routes.values()]:
            if id(provider) in seen:
                continue
            seen.add(id(provider))
            closer = getattr(provider, "close", None)
            if callable(closer):
                await closer()

    async def stream(self, request: TTSRequest):
        provider = self.provider_for_voice(request.voice)
        async for chunk in provider.stream(request):
            yield chunk

    async def synthesize(
        self,
        text: str,
        voice: str,
        output_path: Path,
        style: VoiceStyle | str = VoiceStyle.AUTO,
    ) -> TTSResult:
        provider = self.provider_for_voice(voice)
        return await provider.synthesize(text, voice, output_path, style=style)
