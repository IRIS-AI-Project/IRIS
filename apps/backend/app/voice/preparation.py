import asyncio
import logging
from collections.abc import Awaitable, Callable
from typing import Literal

VoicePreparationMode = Literal["background", "startup", "ask", "dialog"]
VoicePreparationAction = Literal["interface", "dialog", "start", "stop"]

logger = logging.getLogger(__name__)


class VoicePreparation:
    """Run local model initialization in sequence, with a pause between models."""

    def __init__(
        self,
        steps: dict[str, Callable[[], Awaitable[bool]]],
        mode: Callable[[], VoicePreparationMode],
        *,
        fast_startup: bool,
        disabled: bool,
        on_change: Callable[[], None] = lambda: None,
    ) -> None:
        self.steps = steps
        self.mode = mode
        self.fast_startup = fast_startup
        self._on_change = on_change
        self.phase = "disabled" if disabled else "waiting"
        self.current: str | None = None
        self.task: asyncio.Task[None] | None = None
        self._ui_ready = False
        self._results: dict[str, bool] = {}
        self._versions: dict[str, int] = {}
        self._pause_target = "paused"
        self._automatic = False

    def snapshot(self) -> dict[str, object]:
        return {
            "phase": self.phase,
            "mode": self.mode(),
            "current": self.current,
            "completed": len(self._results),
            "total": len(self.steps),
        }

    def preferences_changed(self, *, voice_changed: bool = False) -> None:
        if self.phase == "disabled":
            return
        mode = self.mode()
        if voice_changed and "tts" in self.steps:
            self._versions["tts"] = self._versions.get("tts", 0) + 1
            self._results.pop("tts", None)
            if self.phase in {"ready", "failed"}:
                self.phase = "waiting"
        if self.phase == "loading" and self._automatic and mode in {"ask", "dialog"}:
            self.phase = "stopping"
            self._pause_target = "waiting"
        if self.phase == "stopping" and self._pause_target == "waiting" and self._can_start_automatically():
            self.phase = "loading"
        if self.phase == "waiting" and self._can_start_automatically():
            self._start(automatic=True)
        else:
            self._on_change()

    def command(self, action: VoicePreparationAction) -> None:
        if action == "interface":
            self._ui_ready = True
            self.preferences_changed()
        elif action == "dialog":
            if self.mode() == "dialog" and self.phase == "waiting":
                self._start(automatic=False)
        elif action == "start" and self.phase in {"waiting", "paused", "failed"}:
            self._start(automatic=False)
        elif action == "stop" and self.phase in {"loading", "stopping"}:
            self._pause_target = "paused"
            self.phase = "stopping"
            self._on_change()

    def _can_start_automatically(self) -> bool:
        mode = self.mode()
        return mode == "startup" or (mode == "background" and self._ui_ready)

    def _start(self, *, automatic: bool) -> None:
        self._results = {step: ok for step, ok in self._results.items() if ok}
        self._automatic = automatic
        self.phase = "loading"
        self.task = asyncio.create_task(self._run(), name="voice:preparation")
        self._on_change()

    async def _run(self) -> None:
        try:
            while len(self._results) < len(self.steps) and self.phase == "loading":
                step = next(name for name in self.steps if name not in self._results)
                self.current = step
                self._on_change()
                version = self._versions.get(step, 0)
                try:
                    ok = await self.steps[step]()
                except Exception:
                    logger.exception("Voice preparation failed at %s", step)
                    ok = False
                if version == self._versions.get(step, 0):
                    self._results[step] = ok
            if len(self._results) == len(self.steps):
                self.phase = "ready" if all(self._results.values()) else "failed"
            elif self.phase == "stopping":
                self.phase = self._pause_target
        finally:
            self.current = None
            self._on_change()
