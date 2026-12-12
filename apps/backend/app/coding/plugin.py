from __future__ import annotations

import asyncio
import re

from apps.backend.app.skills.plugins import BuiltinSkill, DisableMode, SkillBusy, SkillHost, SkillPlugin, SkillUnavailable

SKILL_ID = "coding-agent"
_EXPLICIT_REFERENCE = re.compile(r"\b(?:coding[ -]*agent|кодинг[ -]*агент\w*|агент\w*\s+(?:для\s+)?код\w*|кодовый\s+агент\w*)\b", re.I)


def disabled_notice(text: str) -> str | None:
    if not _EXPLICIT_REFERENCE.search(text):
        return None
    if re.search(r"[а-яё]", text, re.I):
        return "Coding Agent сейчас выключен. Включи его в разделе «Навыки» и отправь запрос ещё раз."
    return "Coding Agent is turned off. Enable it in Skills and send your request again."


def builtin(host: SkillHost) -> BuiltinSkill:
    from apps.backend.app.coding.routes import router

    def factory() -> SkillPlugin:
        if not host.settings.coding_agent_enabled:
            raise SkillUnavailable("Coding Agent отключён в конфигурации приложения.")
        if not host.settings.coding_llm_api_key:
            raise SkillUnavailable("Добавьте API-ключ Coding Agent в настройках.")
        return CodingPlugin(host)

    return BuiltinSkill(SKILL_ID, "Coding Agent", True, factory, router, disabled_notice)


class CodingPlugin(SkillPlugin):
    def __init__(self, host: SkillHost) -> None:
        from apps.backend.app.coding.orchestration import CodingBridge
        from apps.backend.app.coding.service import CodingAgentService, NotificationSpeechDelivery
        from apps.backend.app.coding.setup import CodingImagePreparation

        def notify(session_id: str, text: str):
            result = host.speak(session_id, text, "coding_task_notification")
            return NotificationSpeechDelivery(*result) if result is not None else None

        self.service = CodingAgentService(
            host.settings, host.runtime, host.timeline, host.publish, notification_speaker=notify,
        )
        self.image = CodingImagePreparation(host.settings)
        self.chat = CodingBridge(self.service, self._cancel_from_chat)
        self._cancellations: set[asyncio.Task] = set()
        self._start_worker = host.start_worker
        self._worker: asyncio.Task | None = None
        self._worker_lock = asyncio.Lock()
        self._closing = False
        self._stop_requested = False

    async def start(self) -> None:
        self._loop = asyncio.get_running_loop()
        if self.service.store is not None:
            await asyncio.to_thread(self.service.store.recover_coding_task_jobs)
            await asyncio.to_thread(self.service.recover_apply_transactions)
        self._worker = self._start_worker("coding", self._run_once)

    def _cancel_from_chat(self, task_id: str) -> None:
        self._loop.call_soon_threadsafe(self._schedule_cancellation, task_id)

    def _schedule_cancellation(self, task_id: str) -> None:
        if not self._closing:
            task = asyncio.create_task(self.service.runner.cancel(task_id))
            self._cancellations.add(task)
            task.add_done_callback(self._cancellations.discard)

    async def _run_once(self) -> bool:
        async with self._worker_lock:
            return False if self._closing or self._stop_requested else await self.service.run_once()

    async def begin_disable(self, mode: DisableMode | None) -> None:
        self._stop_requested = mode == "stop"
        try:
            await asyncio.to_thread(self.service.pause_admission, allow_instructions=mode == "wait")
            if mode is None and (await self._active_tasks() or self._preparing_image()):
                raise SkillBusy("Дождитесь завершения работы Coding Agent или остановите её.")
        except BaseException:
            self.resume()
            raise

    async def finish_disable(self, mode: DisableMode | None) -> None:
        if mode == "stop":
            await self.image.close()
            for task_id in await self._active_tasks():
                await self.service.cancel(task_id)
        while await self._active_tasks() or self._preparing_image():
            await asyncio.sleep(0.25)
        self._closing = True
        # The worker may still be recording a final notification or completing
        # a lease after the task status changed.
        async with self._worker_lock:
            pass

    def resume(self) -> None:
        self._closing = False
        self._stop_requested = False
        self.service.resume_admission()

    async def _active_tasks(self) -> list[str]:
        if self.service.store is None:
            return []
        return await asyncio.to_thread(self.service.store.active_coding_task_ids)

    def _preparing_image(self) -> bool:
        return self.image.task is not None and not self.image.task.done()

    async def close(self) -> None:
        self._closing = True
        await self.image.close()
        await asyncio.gather(*self._cancellations, return_exceptions=True)
        if self._worker is not None:
            self._worker.cancel()
            await asyncio.gather(self._worker, return_exceptions=True)
