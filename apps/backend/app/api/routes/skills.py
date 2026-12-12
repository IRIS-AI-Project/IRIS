import asyncio
from uuid import UUID

from fastapi import APIRouter, HTTPException, Request
from fastapi.responses import JSONResponse
from pydantic import BaseModel, ConfigDict, Field, StrictBool

from apps.backend.app.api.routes.settings import _commit_runtime_settings_patch
from apps.backend.app.runtime.settings import ExternalSearchProvider, QuickTextAction
from apps.backend.app.skills.connection import REMINDERS_TITLE, SkillInactive, finish_operation, finish_thread_call
from apps.backend.app.skills.plugins import DisableMode, SkillBusy, SkillUnavailable
from apps.backend.app.skills.text_editor import EditRequest, TextEditor

router = APIRouter(prefix="/skills")


def _editor(request: Request) -> TextEditor:
    return request.app.state.text_editor


def _external_search_status(request: Request):
    state = request.app.state
    return {
        "provider": state.runtime_settings.external_search_provider,
        "tavily_configured": bool(getattr(getattr(state, "settings", None), "tavily_api_key", None)),
    }


@router.get("")
def catalog(request: Request):
    state = request.app.state
    editor = _editor(request)
    return {
        "plugins": state.skill_plugins.catalog(),
        "web_search": bool(state.runtime_settings.web_search_enabled and state.situational_coordinator.search_service),
        "external_web_search": _external_search_status(request),
        "reminders": bool(state.reminder_service is not None and state.reminder_service.connection.enabled),
        "reminders_installed": state.reminder_service is not None,
        "text_editor": {
            "enabled": editor.enabled, "revision": editor.revision,
            "model_available": editor.provider_factory is not None,
            "quick_actions": editor.runtime.text_editor_quick_actions,
        },
    }


class TogglePlugin(BaseModel):
    enabled: StrictBool
    when_active: DisableMode | None = None


@router.patch("/plugins/{skill_id}")
async def toggle_plugin(skill_id: str, payload: TogglePlugin, request: Request):
    plugins = request.app.state.skill_plugins
    if skill_id not in plugins.builtins:
        raise HTTPException(404, "Skill not found")
    try:
        return await plugins.set_enabled(skill_id, payload.enabled, payload.when_active)
    except SkillBusy as error:
        raise HTTPException(409, {"code": "skill_busy", "message": str(error)}) from error
    except SkillUnavailable as error:
        raise HTTPException(409, {"code": "skill_unavailable", "message": str(error)}) from error


class ConfigureExternalSearch(BaseModel):
    model_config = ConfigDict(extra="forbid")
    provider: ExternalSearchProvider


@router.patch("/external-web-search")
async def configure_external_search(payload: ConfigureExternalSearch, request: Request):
    state = request.app.state
    await finish_thread_call(
        _commit_runtime_settings_patch, state.runtime_settings_store,
        state.runtime_settings, {"external_search_provider": payload.provider},
    )
    return _external_search_status(request)


class ToggleEditor(BaseModel):
    enabled: StrictBool | None = None
    quick_actions: list[QuickTextAction] | None = Field(default=None, min_length=1, max_length=5)


@router.patch("/text-editor")
async def toggle(payload: ToggleEditor, request: Request):
    return await finish_operation(_save_editor(payload, request))


async def _save_editor(payload: ToggleEditor, request: Request):
    editor = _editor(request)
    async with request.app.state.text_editor_settings_lock:
        changes: dict[str, object] = {}
        toggle_changed = payload.enabled is not None and editor.enabled != payload.enabled
        if toggle_changed:
            changes.update(text_editor_enabled=payload.enabled, text_editor_revision=editor.revision + 1)
        if payload.quick_actions is not None:
            changes["text_editor_quick_actions"] = list(dict.fromkeys(payload.quick_actions))
        if changes:
            await asyncio.to_thread(
                _commit_runtime_settings_patch, request.app.state.runtime_settings_store,
                editor.runtime, changes,
            )
        if toggle_changed:
            await editor.connection.set_enabled(payload.enabled)
            event_bus = getattr(request.app.state, "event_bus", None)
            if event_bus is not None:
                event_bus.publish("skills.text_editor_changed", "info", "Редактор текста", catalog(request)["text_editor"])
        return catalog(request)["text_editor"]


class ToggleReminders(BaseModel):
    enabled: StrictBool


@router.patch("/reminders")
async def toggle_reminders(payload: ToggleReminders, request: Request):
    return await finish_operation(_save_reminders(payload, request))


async def _save_reminders(payload: ToggleReminders, request: Request):
    state = request.app.state
    service = state.reminder_service
    if service is None:
        raise HTTPException(503, "Напоминания недоступны в текущем режиме хранения")
    async with state.reminders_settings_lock:
        if service.connection.enabled != payload.enabled:
            await asyncio.to_thread(
                _commit_runtime_settings_patch, state.runtime_settings_store,
                state.runtime_settings, {"reminders_enabled": payload.enabled},
            )
            await service.connection.set_enabled(payload.enabled)
            stop_voice = getattr(state, "stop_reminder_voice", None)
            if not payload.enabled and stop_voice is not None:
                await stop_voice()
            state.event_bus.publish("skills.reminders_changed", "info", REMINDERS_TITLE, {"enabled": payload.enabled})
    return {"enabled": service.connection.enabled}


def _check_revision(editor: TextEditor, revision: int) -> None:
    if not editor.connection.matches(revision):
        raise HTTPException(409, "Сессия редактора закрыта.")


class Presence(BaseModel):
    revision: int
    has_draft: StrictBool
    pending_source: StrictBool


@router.put("/text-editor/presence/{editor_id}")
async def presence(editor_id: UUID, payload: Presence, request: Request):
    editor = _editor(request)
    _check_revision(editor, payload.revision)
    editor.set_presence(str(editor_id), payload.has_draft, payload.pending_source)
    return {}


@router.delete("/text-editor/presence/{editor_id}")
async def clear_presence(editor_id: UUID, request: Request):
    editor = _editor(request)
    if editor.enabled:
        editor.clear_presence(str(editor_id))
    return {}


@router.post("/text-editor/edit")
async def edit(request: Request):
    # FastAPI's default validation response echoes invalid input values.
    try:
        payload = EditRequest.model_validate(await request.json())
    except ValueError:
        raise HTTPException(422, "Проверьте текст, указание и согласие на отправку.") from None
    if not payload.text.strip() or not payload.instruction.strip():
        raise HTTPException(422, "Укажите текст и желаемые изменения.")
    editor = _editor(request)
    _check_revision(editor, payload.revision)
    if editor.provider_factory is None:
        raise HTTPException(503, "Добавьте API-ключ DeepSeek в настройках Iris.")
    task = asyncio.create_task(editor.edit(payload))
    disconnect = asyncio.create_task(request.receive())
    try:
        await asyncio.wait({task, disconnect}, return_when=asyncio.FIRST_COMPLETED)
        _check_revision(editor, payload.revision)
        if not task.done() or task.cancelled():
            raise HTTPException(409, "Правка отменена.")
        try:
            result = task.result()
        except SkillInactive:
            raise HTTPException(409, "Сессия редактора закрыта.") from None
        if result is None:
            raise HTTPException(403, "Указание запрещает отправку текста в интернет.")
        if result.status != "ok":
            raise HTTPException(502, "Модель не завершила правку. Попробуйте ещё раз.")
        return JSONResponse({"text": result.value}, headers={"Cache-Control": "no-store"})
    finally:
        disconnect.cancel()
        task.cancel()
        await asyncio.gather(task, disconnect, return_exceptions=True)
