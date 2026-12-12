"""Small dependency-free embedding provider used only when semantic retrieval is enabled."""

from __future__ import annotations

import gc
import hashlib
import logging
import math
import re
import sys
from contextlib import contextmanager
from contextvars import ContextVar
from pathlib import Path
from threading import RLock
from typing import Protocol


_query_vectors: ContextVar[dict | None] = ContextVar("memory_query_vectors", default=None)
logger = logging.getLogger(__name__)


@contextmanager
def query_embedding_scope():
    """One request-local vector per provider/query, shared across namespaces."""
    if _query_vectors.get() is not None:
        yield
        return
    token = _query_vectors.set({})
    try:
        yield
    finally:
        _query_vectors.reset(token)


def embed_query(provider, text: str) -> list[float]:
    cache = _query_vectors.get()
    key = (id(provider), text)
    if cache is None:
        return getattr(provider, "embed_query", provider.embed)(text)
    if key not in cache:
        cache[key] = getattr(provider, "embed_query", provider.embed)(text)
    return cache[key]


class EmbeddingProvider(Protocol):
    model_id: str
    dimension: int

    def embed(self, text: str) -> list[float]: ...


class HashEmbeddingProvider:
    """Multilingual character/word n-gram projection with deterministic dimensionality.

    It is intentionally a lightweight fallback, not a claim of a trained semantic model.
    Production semantic mode is gated behind benchmark approval, so deployments can replace
    this provider with a model-backed implementation without changing the vector contract.
    """

    def __init__(self, model_id: str = "hash-multilingual-v1", dimension: int = 256) -> None:
        if dimension < 32:
            raise ValueError("Embedding dimension must be at least 32")
        self.model_id = model_id
        self.dimension = dimension

    def embed(self, text: str) -> list[float]:
        vector = [0.0] * self.dimension
        normalized = " ".join(re.findall(r"[\w]+", text.lower(), flags=re.UNICODE))
        tokens = normalized.split()
        features = tokens + [token[index:index + 3] for token in tokens for index in range(max(1, len(token) - 2))]
        for feature in features:
            digest = hashlib.blake2b(feature.encode("utf-8"), digest_size=8).digest()
            slot = int.from_bytes(digest[:4], "big") % self.dimension
            vector[slot] += 1.0 if digest[4] & 1 else -1.0
        magnitude = math.sqrt(sum(value * value for value in vector))
        return [value / magnitude for value in vector] if magnitude else vector


class LocalE5EmbeddingProvider:
    """Offline-only ``multilingual-e5-small`` provider with no remote code.

    Importing sentence-transformers is deferred so a normal FTS-only desktop
    install has no heavyweight model dependency.  Model files must already be
    present in the configured local path; this provider never downloads them.
    """

    def __init__(self, model_path: Path, revision: str | None = None, *, preload: bool = True) -> None:
        if not model_path.is_dir():
            raise FileNotFoundError(f"Local E5 model is not installed: {model_path}")
        self.model_id = f"intfloat/multilingual-e5-small@{revision or 'local'}"
        self._model_path = model_path
        self._revision = revision
        self._model = None
        self._dimension: int | None = None
        self._lock = RLock()
        if preload:
            self._ensure_model()

    def _ensure_model(self):
        if self._model is not None:
            return self._model
        try:
            from sentence_transformers import SentenceTransformer
        except ImportError as exc:  # pragma: no cover - optional runtime dependency
            raise RuntimeError("sentence-transformers is required for local E5 retrieval") from exc
        model = SentenceTransformer(
            str(self._model_path), trust_remote_code=False, local_files_only=True, revision=self._revision,
        )
        self._dimension = int(model.get_sentence_embedding_dimension())
        self._model = model
        return model

    @property
    def dimension(self) -> int:
        with self._lock:
            if self._dimension is None:
                self._ensure_model()
            assert self._dimension is not None
            return self._dimension

    def unload(self) -> None:
        with self._lock:
            if self._model is None:
                return
            on_cuda = getattr(getattr(self._model, "device", None), "type", None) == "cuda"
            self._model = None
            gc.collect()
            torch = sys.modules.get("torch") if on_cuda else None
            if torch is not None and torch.cuda.is_initialized():
                try:
                    torch.cuda.empty_cache()
                except RuntimeError:
                    logger.debug("Could not clear unused CUDA cache after E5 unload", exc_info=True)

    def embed(self, text: str) -> list[float]:
        return self._encode("passage: " + text)

    def embed_query(self, text: str) -> list[float]:
        return self._encode("query: " + text)

    def _encode(self, text: str) -> list[float]:
        with self._lock:
            vector = self._ensure_model().encode(text, normalize_embeddings=True, show_progress_bar=False)
            return [float(value) for value in vector]
