from fastapi import APIRouter, BackgroundTasks, HTTPException, Request
from pydantic import BaseModel, ConfigDict, Field
from typing import Literal
from apps.backend.app.reminders import ReminderArguments
from apps.backend.app.skills.connection import REMINDERS_TITLE, SkillInactive, finish_thread_call, unavailable_reply

router = APIRouter(prefix="/reminders", tags=["reminders"])

def service(request: Request):
    result = getattr(request.app.state, "reminder_service", None)
    if result is None:
        raise HTTPException(503, "Напоминания недоступны в текущем режиме хранения")
    return result

class ReminderPatch(BaseModel):
    model_config = ConfigDict(extra="forbid")
    title: str | None = Field(default=None, min_length=1, max_length=500)
    status: Literal["open", "completed", "cancelled"] | None = None
    due_at: str | None = Field(default=None, max_length=50)
    delivery_token: str | None = Field(default=None, min_length=1, max_length=100)

class Acknowledgement(BaseModel):
    model_config = ConfigDict(extra="forbid")
    delivery_token: str = Field(min_length=1, max_length=100)

@router.get("")
async def list_reminders(request: Request, due_only: bool = False):
    reminders = service(request)
    if not due_only:
        return {"items": await finish_thread_call(reminders.list)}
    try:
        return {"items": await active_operation(reminders, reminders.list, due_only=True)}
    except HTTPException as exc:
        if exc.status_code != 409:
            raise
        return {"items": []}


async def active_operation(reminders, function, /, *args, **kwargs):
    try:
        return await reminders.connection.run(
            reminders.connection.revision, lambda: finish_thread_call(function, *args, **kwargs),
        )
    except SkillInactive:
        raise HTTPException(409, unavailable_reply(REMINDERS_TITLE)) from None

@router.post("")
async def create_reminder(payload: ReminderArguments, request: Request):
    try:
        reminders = service(request)
        return await active_operation(reminders, reminders.create, **payload.model_dump())
    except ValueError as exc:
        raise HTTPException(422, str(exc)) from exc

@router.patch("/{identifier}")
async def update_reminder(identifier: str, payload: ReminderPatch, request: Request):
    try:
        reminders = service(request)
        return await active_operation(reminders, reminders.update, identifier, **payload.model_dump(exclude_none=True))
    except KeyError as exc:
        raise HTTPException(404, "Напоминание не найдено") from exc
    except ValueError as exc:
        raise HTTPException(422, str(exc)) from exc

@router.post("/{identifier}/ack")
async def acknowledge_reminder(identifier: str, payload: Acknowledgement, request: Request, background_tasks: BackgroundTasks):
    reminders = service(request)
    revision = reminders.connection.revision
    acknowledged = await active_operation(reminders, reminders.acknowledge, identifier, payload.delivery_token)
    speak = getattr(request.app.state, "speak_due_reminder", None)
    if acknowledged and speak is not None:
        async def announce():
            try:
                await reminders.connection.run(revision, lambda: speak(identifier, payload.delivery_token))
            except SkillInactive:
                pass

        background_tasks.add_task(announce)
    return {"acknowledged": acknowledged}
