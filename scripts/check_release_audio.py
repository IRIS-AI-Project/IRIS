"""Run short PyAV-backed audio smoke checks used to qualify desktop releases."""

from __future__ import annotations

import array
import argparse
import io
import math
import sys
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from apps.backend.app.voice.audio import StreamingPcm16Normalizer, decode_audio_file
from apps.backend.app.voice.providers import apply_wav_delivery


def tone_pcm16(sample_rate: int, duration: float = 0.25) -> bytes:
    return array.array(
        "h",
        (
            round(8_000 * math.sin(2 * math.pi * 440 * index / sample_rate))
            for index in range(round(sample_rate * duration))
        ),
    ).tobytes()


def wav_bytes(pcm: bytes, sample_rate: int) -> bytes:
    output = io.BytesIO()
    with wave.open(output, "wb") as target:
        target.setnchannels(1)
        target.setsampwidth(2)
        target.setframerate(sample_rate)
        target.writeframes(pcm)
    return output.getvalue()


def main() -> int:
    import av

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--fixture-dir",
        type=Path,
        required=True,
        help="decode local sample.wav, sample.mp3, sample.flac, sample.ogg, sample.webm, and sample.m4a",
    )
    arguments = parser.parse_args()

    pcm = tone_pcm16(48_000)
    normalizer = StreamingPcm16Normalizer(48_000)
    streamed = bytearray()
    chunk_sizes = (642, 1_918, 376, 2_048, 990)
    cursor = 0
    chunk_index = 0
    while cursor < len(pcm):
        size = chunk_sizes[chunk_index % len(chunk_sizes)]
        streamed.extend(normalizer.feed(pcm[cursor:cursor + size]))
        cursor += size
        chunk_index += 1
    streamed.extend(normalizer.flush())
    streamed_samples = len(streamed) // 2
    expected_samples = round(len(pcm) / 2 * 16_000 / 48_000)
    if abs(streamed_samples - expected_samples) > 1 or not any(streamed):
        raise RuntimeError(
            f"Expected {expected_samples} streaming samples with a signal, got {streamed_samples}."
        )
    print(f"PASS streaming resample: 48 kHz to 16 kHz, {streamed_samples} samples")

    source_wav = wav_bytes(tone_pcm16(48_000, 1.0), 48_000)
    delivered_wav = apply_wav_delivery(source_wav, tempo=1.1)
    with wave.open(io.BytesIO(delivered_wav), "rb") as delivered:
        duration = delivered.getnframes() / delivered.getframerate()
    if not 0.86 <= duration <= 0.96:
        raise RuntimeError(f"atempo output duration was {duration:.3f}s, expected about 0.91s.")
    print(f"PASS atempo: 1.0s input became {duration:.3f}s")

    formats = ("wav", "mp3", "flac", "ogg", "webm", "m4a")
    for extension in formats:
        fixture = arguments.fixture_dir / f"sample.{extension}"
        if not fixture.is_file():
            raise FileNotFoundError(f"Missing local audio fixture: {fixture}")
        decoded = decode_audio_file(fixture)
        samples = len(decoded.data) // 2
        if decoded.sample_rate != 16_000 or decoded.channels != 1 or not any(decoded.data):
            raise RuntimeError(f"{extension} decode returned invalid canonical PCM audio.")
        print(f"PASS decode {extension}: canonical mono PCM16, {samples} samples")
    print(f"PyAV {av.__version__}; decoded all {len(formats)} fixture formats")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"FAIL audio smoke: {exc}", file=sys.stderr)
        raise SystemExit(1) from exc
