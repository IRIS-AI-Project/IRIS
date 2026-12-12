from __future__ import annotations

import asyncio
from collections.abc import Awaitable, Callable
from typing import TypeVar


NOT_SUPPORTED = "Я пока не умею это делать"
REMINDERS_TITLE = "Напоминания"
EDITOR_TITLE = "Редактор текста"
UNSUPPORTED_ACTION_RULE = (
    "Если пользователь явно просит выполнить внешнее действие, для которого у тебя нет подходящей возможности, "
    f"ответь ровно «{NOT_SUPPORTED}». Не обещай выполнить действие без результата. "
    "Если непонятно, какое действие нужно, уточни просьбу."
)


def unavailable_reply(title: str) -> str:
    return f"Навык „{title}“ выключен. Его можно включить в разделе „Навыки“"


class SkillInactive(Exception):
    """The operation belongs to an inactive or superseded connection."""


T = TypeVar("T")


class SkillConnection:
    """Owns the active lifetime of an installed skill on the app event loop."""

    def __init__(
        self, enabled: bool, *, revision: int = 0,
        worker: Callable[[], Awaitable[None]] | None = None,
        cleanup: Callable[[], None] | None = None,
    ):
        self.enabled = enabled
        self.revision = revision
        self._worker = worker
        self._cleanup = cleanup
        self._started = False
        self._background: asyncio.Task | None = None
        self._jobs: set[asyncio.Task] = set()

    def matches(self, revision: int) -> bool:
        return self.enabled and self.revision == revision

    def start(self) -> None:
        self._started = True
        if self.enabled and self._worker is not None and self._background is None:
            self._background = asyncio.create_task(self._worker())

    async def set_enabled(self, enabled: bool) -> None:
        if enabled == self.enabled:
            return
        self.revision += 1
        self.enabled = enabled
        if enabled:
            if self._started:
                self.start()
        else:
            await self._stop_work()

    async def close(self) -> None:
        self._started = False
        await self._stop_work()

    async def _stop_work(self) -> None:
        if self._cleanup is not None:
            self._cleanup()
        tasks = list(self._jobs)
        if self._background is not None:
            tasks.append(self._background)
            self._background = None
        for task in tasks:
            if not task.cancelling():
                task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)

    async def run(self, revision: int, operation: Callable[[], Awaitable[T]]) -> T:
        if not self.matches(revision):
            raise SkillInactive

        async def execute() -> T:
            if not self.matches(revision):
                raise SkillInactive
            return await operation()

        task = asyncio.create_task(execute())
        self._jobs.add(task)
        try:
            result = await task
            if not self.matches(revision):
                raise SkillInactive
            return result
        except asyncio.CancelledError:
            if asyncio.current_task().cancelling():
                raise
            raise SkillInactive from None
        finally:
            self._jobs.discard(task)


async def finish_operation(operation: Awaitable[T]) -> T:
    """Wait for an operation that must complete even if its caller is cancelled."""
    task = asyncio.ensure_future(operation)
    try:
        return await asyncio.shield(task)
    except asyncio.CancelledError:
        await asyncio.gather(task, return_exceptions=True)
        raise


async def finish_thread_call(function, /, *args, **kwargs):
    """Drain a transaction already dispatched to SQLite before stopping a skill."""
    return await finish_operation(asyncio.to_thread(function, *args, **kwargs))
