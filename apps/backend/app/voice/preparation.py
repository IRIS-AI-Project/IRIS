import asyncio
import logging
from collections.abc import Awaitable, Callable, Iterable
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
        self._manual_paused = False
        self._suspended = False
        self._skipped_steps: set[str] = set()
        self._resume_requested = False
        self._resume_automatic = False
        self._suspend_lock = asyncio.Lock()
        self.error: str | None = None

    def begin_unload(self, *, restore_steps: dict[str, Callable[[], Awaitable[bool]]]) -> None:
        self.phase = "unloading"
        self.steps.update(restore_steps)
        self._results.clear()
        self.error = None
        self._on_change()

    def finish_unload(self, error: str | None = None) -> None:
        self.error = error
        self.phase = "failed" if error else "unloaded"
        self._on_change()

    def snapshot(self) -> dict[str, object]:
        return {
            "phase": self.phase,
            "mode": self.mode(),
            "current": self.current,
            "completed": len(self._results),
            "total": len(self.steps) - len(self._skipped_steps),
            "suspended": self._suspended,
            "error": self.error,
        }

    def preferences_changed(self, *, voice_changed: bool = False) -> None:
        if self.phase == "disabled":
            return
        if voice_changed and "tts" in self.steps:
            self._versions["tts"] = self._versions.get("tts", 0) + 1
            self._results.pop("tts", None)
            if not self._suspended and "tts" not in self._skipped_steps and self.phase in {"ready", "failed"}:
                self.phase = "waiting"
        if self._suspended:
            self._on_change()
            return

        mode = self.mode()
        if self.phase == "loading" and self._automatic and mode in {"ask", "dialog"}:
            self.phase = "stopping"
            self._pause_target = "waiting"
        if self.phase == "stopping" and self._pause_target == "waiting" and self._can_start_automatically():
            self.phase = "loading"
        if self.phase == "waiting" and not self._manual_paused and self._can_start_automatically():
            self._start(automatic=True)
        else:
            self._on_change()

    def command(self, action: VoicePreparationAction) -> None:
        if action == "interface":
            self._ui_ready = True
            self.preferences_changed()
        elif action == "dialog":
            if self.mode() == "dialog":
                if self._suspended:
                    self._request_manual_resume()
                elif self.phase == "waiting":
                    self._start(automatic=False)
        elif action == "start" and self.phase in {"waiting", "paused", "failed", "suspended", "unloaded"}:
            if self._suspended:
                self._request_manual_resume()
            else:
                self._manual_paused = False
                self._start(automatic=False)
        elif action == "stop" and self.phase in {"loading", "stopping", "suspending", "suspended"}:
            self._manual_paused = True
            self._resume_requested = False
            if self._suspended:
                self._on_change()
            else:
                self._pause_target = "paused"
                self.phase = "stopping"
                self._on_change()

    async def suspend(self, *, unloaded_steps: Iterable[str] = ()) -> None:
        """Gate preparation and wait for its current model step to finish."""
        unloaded_steps = tuple(unloaded_steps)
        async with self._suspend_lock:
            if self.phase == "disabled":
                return
            if not self._suspended:
                phase_before_suspend = self.phase
                self._resume_automatic = self._automatic
                had_loaded_models = any(
                    self._results.get(step) is True for step in unloaded_steps
                )
                self._resume_requested = (
                    not self._manual_paused
                    and (
                        phase_before_suspend in {"loading", "stopping", "ready"}
                        or had_loaded_models
                    )
                )
                if phase_before_suspend == "paused":
                    self._manual_paused = True
                    self._resume_requested = False
                self._suspended = True
                self.phase = "suspending" if self.task is not None and not self.task.done() else "suspended"
                self._on_change()

            task = self.task
            if task is not None and not task.done():
                await asyncio.shield(task)
            for step in unloaded_steps:
                self._results.pop(step, None)
            self.current = None
            self.phase = "suspended"
            self._on_change()

    async def resume(self, *, skipped_steps: Iterable[str] = ()) -> None:
        """Reopen preparation and schedule only work permitted by current preferences."""
        async with self._suspend_lock:
            skipped = self.steps.keys() & set(skipped_steps)
            if self.phase == "disabled" or (not self._suspended and skipped == self._skipped_steps):
                return
            self._skipped_steps = skipped
            if not self._suspended:
                # Restoring a skipped step can extend work already in progress.
                if self.phase in {"ready", "failed"}:
                    self.phase = "waiting"
                    if not self._automatic:
                        self._start(automatic=False)
                        return
                self.preferences_changed()
                return
            self._suspended = False
            if self._manual_paused:
                self.phase = "paused"
                self._on_change()
                return

            should_resume = self._resume_requested
            resume_automatically = self._resume_automatic
            self._resume_requested = False
            if should_resume:
                if not resume_automatically:
                    self._start(automatic=False)
                elif self._can_start_automatically():
                    self._start(automatic=True)
                else:
                    self.phase = "waiting"
                    self._on_change()
            else:
                self.phase = "waiting"
                self.preferences_changed()

    def _request_manual_resume(self) -> None:
        self._manual_paused = False
        self._resume_requested = True
        self._resume_automatic = False
        self._on_change()

    def _can_start_automatically(self) -> bool:
        mode = self.mode()
        return mode == "startup" or (mode == "background" and self._ui_ready)

    def _start(self, *, automatic: bool) -> None:
        if self._suspended or self.phase == "disabled":
            return
        self._results = {step: ok for step, ok in self._results.items() if ok}
        self._automatic = automatic
        self.error = None
        self._manual_paused = False
        self.phase = "loading"
        self.task = asyncio.create_task(self._run(), name="voice:preparation")
        self._on_change()

    async def _run(self) -> None:
        try:
            while self.phase == "loading" and not self._suspended:
                step = next((name for name in self.steps if name not in self._results and name not in self._skipped_steps), None)
                if step is None:
                    break
                self.current = step
                self._on_change()
                version = self._versions.get(step, 0)
                try:
                    ok = await self.steps[step]()
                except Exception as exc:
                    logger.exception("Voice preparation failed at %s", step)
                    ok = False
                    if version == self._versions.get(step, 0):
                        self.error = f"{step}: {exc}"
                if version == self._versions.get(step, 0):
                    self._results[step] = ok
                    if not ok:
                        self.error = self.error or f"{step}: модель не подготовилась"
            if self._suspended:
                self.phase = "suspended"
            elif self.phase == "stopping":
                self.phase = self._pause_target
            elif len(self._results) == len(self.steps) - len(self._skipped_steps):
                self.phase = "ready" if all(self._results.values()) else "failed"
        finally:
            self.current = None
            self._on_change()
