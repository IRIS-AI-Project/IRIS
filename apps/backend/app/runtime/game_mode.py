import asyncio
import logging
from collections.abc import Awaitable, Callable
from typing import Literal

from pydantic import BaseModel

GameProfile = Literal["tts", "voice", "all"]
logger = logging.getLogger(__name__)


class GameModeTarget(BaseModel):
    profile: GameProfile | None


class GameModeController:
    """Apply the latest desktop target without interrupting an in-progress unload."""

    def __init__(
        self,
        apply: Callable[[GameProfile | None], Awaitable[None]],
        on_target: Callable[[GameProfile | None], None],
    ) -> None:
        self.target: GameProfile | None = None
        self.applied: GameProfile | None = None
        self.error: str | None = None
        self._task: asyncio.Task | None = None
        self._apply = apply
        self._on_target = on_target
        self._dirty = False

    def request(self, target: GameProfile | None) -> dict[str, bool | str | None]:
        if target != self.target:
            self.target = target
            self._dirty = True
            self.error = None
            self._on_target(target)
        if self._dirty and (self._task is None or self._task.done()):
            self._task = asyncio.create_task(self._run(), name="game-mode")
        return {"settled": not self._dirty and self.applied == self.target, "error": self.error}

    @property
    def transitioning(self) -> bool:
        return self._dirty

    async def wait(self) -> None:
        if self._task is not None:
            await asyncio.shield(self._task)

    async def _run(self) -> None:
        while self._dirty:
            target = self.target
            self.error = None
            try:
                await self._apply(target)
            except Exception:
                logger.exception("Could not apply game mode profile %s", target)
                if self.target != target:
                    continue
                self.error = "Game-mode transition failed"
                return
            self.applied = target
            self._dirty = self.target != target
