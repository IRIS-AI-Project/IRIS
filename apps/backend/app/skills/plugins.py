from __future__ import annotations

import asyncio
import logging
from dataclasses import dataclass, replace
from collections.abc import Awaitable, Callable
from typing import TYPE_CHECKING, Any, Literal, Protocol

from fastapi import APIRouter

from apps.backend.app.skills.runtime import Skill

if TYPE_CHECKING:
    from apps.backend.app.core.config import Settings
    from apps.backend.app.runtime.settings import RuntimeSettings
    from apps.backend.app.storage.timeline import TimelineStore

logger = logging.getLogger(__name__)
DisableMode = Literal["wait", "stop"]


class SkillBusy(Exception):
    pass


class SkillUnavailable(Exception):
    pass


class ChatSkill(Protocol):
    def observe_user_message(self, session_id: str, text: str, source_message) -> str | None: ...
    def forced_reply(self, observation: str | None) -> str | None: ...
    def should_request_model_delegation(self, text: str) -> bool: ...
    def routing_prompt(self, *, live: bool) -> str: ...
    json_route_field: str
    live_route_prefix: str

    def json_confidence(self, value: object) -> float | None: ...
    def extract_live_route(self, text: str, *, final: bool = False) -> tuple[bool, float | None, str]: ...
    def accept_model_delegation(self, session_id: str, text: str, confidence: float, source_message) -> str | None: ...


class SkillPlugin:
    """Lifecycle and optional conversation contributions of one built-in skill."""

    chat: ChatSkill | None = None
    tools: tuple[Skill, ...] = ()

    async def start(self) -> None:
        pass

    async def begin_disable(self, mode: DisableMode | None) -> None:
        """Close admission or raise SkillBusy. May precede start when resuming."""

    async def finish_disable(self, mode: DisableMode | None) -> None:
        """Wait for admitted work to settle."""

    def resume(self) -> None:
        """Restore admission if a disable could not be saved."""

    async def close(self) -> None:
        pass


@dataclass(frozen=True)
class SkillHost:
    """Profile, storage and delivery interfaces supplied by Iris."""

    settings: Settings
    runtime: RuntimeSettings
    timeline: TimelineStore | None
    publish: Callable[[str, str, str, dict[str, Any]], Any]
    start_worker: Callable[[str, Callable[[], Awaitable[bool]]], asyncio.Task]
    speak: Callable[[str, str, str], tuple[Literal["live", "batch"], str] | None]


@dataclass(frozen=True)
class BuiltinSkill:
    id: str
    title: str
    experimental: bool
    factory: Callable[[], SkillPlugin]
    router: APIRouter | None = None
    disabled_notice: Callable[[str], str | None] | None = None


class SkillPlugins:
    def __init__(
        self,
        builtins: tuple[BuiltinSkill, ...],
        choices: Callable[[], dict[str, bool]],
        save_choice: Callable[[str, bool, DisableMode | None], None],
        pending_modes: Callable[[], dict[str, DisableMode]] = dict,
    ) -> None:
        self.builtins = {skill.id: skill for skill in builtins}
        if len(self.builtins) != len(builtins):
            raise ValueError("Duplicate built-in skill id")
        self._choices = choices
        self._save_choice = save_choice
        self._pending_modes = pending_modes
        self._pausing: set[str] = set()
        self._active: dict[str, SkillPlugin] = {}
        self._disabling: dict[str, asyncio.Task] = {}
        self._lock = asyncio.Lock()

    def status(self, skill_id: str) -> dict:
        item = self.builtins[skill_id]
        return {
            "id": item.id, "title": item.title, "experimental": item.experimental,
            "enabled": skill_id in self._active, "disabling": skill_id in self._disabling or skill_id in self._pausing,
        }

    def catalog(self) -> dict[str, dict]:
        return {skill_id: self.status(skill_id) for skill_id in self.builtins}

    def active(self, skill_id: str, *, during_disable: bool = False) -> SkillPlugin | None:
        if not during_disable and (skill_id in self._disabling or skill_id in self._pausing):
            return None
        return self._active.get(skill_id)

    def chat_skills(self) -> tuple[ChatSkill, ...]:
        return tuple(plugin.chat for skill_id, plugin in self._active.items()
                     if self.active(skill_id) is plugin and plugin.chat is not None)

    def tools(self) -> tuple[Skill, ...]:
        return tuple(
            replace(tool, available=lambda tool=tool, skill_id=skill_id, plugin=plugin:
                    self.active(skill_id) is plugin and tool.available())
            for skill_id, plugin in self._active.items()
            if self.active(skill_id) is plugin
            for tool in plugin.tools
        )

    def disabled_reply(self, text: str) -> str | None:
        for skill_id, item in self.builtins.items():
            if self.active(skill_id) is None and item.disabled_notice is not None:
                if reply := item.disabled_notice(text):
                    return reply
        return None

    async def startup(self) -> None:
        for skill_id in self.builtins:
            if self._choices().get(skill_id) is True:
                mode = self._pending_modes().get(skill_id)
                try:
                    await self._activate(skill_id, persist=False, mode=mode)
                except SkillUnavailable:
                    logger.warning("Built-in skill is unavailable: %s", skill_id)
                    continue
                except Exception:
                    logger.exception("Could not start built-in skill %s", skill_id)
                    continue
                if mode is not None:
                    self._schedule_disable(skill_id, self._active[skill_id], mode)

    async def _activate(self, skill_id: str, *, persist: bool, mode: DisableMode | None = None) -> None:
        plugin = self.builtins[skill_id].factory()
        try:
            if mode is not None:
                await plugin.begin_disable(mode)
            await plugin.start()
            if persist:
                await asyncio.to_thread(self._save_choice, skill_id, True, None)
        except BaseException:
            await plugin.close()
            raise
        self._active[skill_id] = plugin

    async def set_enabled(self, skill_id: str, enabled: bool, mode: DisableMode | None) -> dict:
        async with self._lock:
            if skill_id not in self.builtins:
                raise KeyError(skill_id)
            if skill_id in self._disabling:
                if enabled:
                    raise SkillBusy("Skill is already disabling")
                return self.status(skill_id)
            plugin = self._active.get(skill_id)
            if enabled and plugin is None:
                await self._activate(skill_id, persist=True)
            elif not enabled and plugin is not None:
                self._pausing.add(skill_id)
                try:
                    await plugin.begin_disable(mode)
                    if mode is None:
                        await self._finish_disable(skill_id, plugin, mode)
                    else:
                        try:
                            await asyncio.to_thread(self._save_choice, skill_id, True, mode)
                        except BaseException:
                            plugin.resume()
                            raise
                        self._schedule_disable(skill_id, plugin, mode)
                finally:
                    self._pausing.discard(skill_id)
            return self.status(skill_id)

    def _schedule_disable(self, skill_id: str, plugin: SkillPlugin, mode: DisableMode) -> None:
        self._disabling[skill_id] = asyncio.create_task(
            self._finish_disable(skill_id, plugin, mode), name=f"skill:{skill_id}:disable",
        )

    async def _finish_disable(self, skill_id: str, plugin: SkillPlugin, mode: DisableMode | None) -> None:
        try:
            await plugin.finish_disable(mode)
            await asyncio.to_thread(self._save_choice, skill_id, False, None)
            self._active.pop(skill_id)
            await plugin.close()
        except Exception:
            if skill_id in self._active:
                plugin.resume()
            if mode is None:
                raise
            logger.exception("Could not disable built-in skill %s", skill_id)
        finally:
            self._disabling.pop(skill_id, None)

    async def close(self) -> None:
        transitions = tuple(self._disabling.values())
        for task in transitions:
            task.cancel()
        await asyncio.gather(*transitions, return_exceptions=True)
        for plugin in self._active.values():
            await plugin.close()
        self._active.clear()
