from __future__ import annotations

import asyncio

from fastapi import APIRouter, Depends, HTTPException, Request, status
from pydantic import BaseModel, Field

from apps.backend.app.api.routes.conversation import require_active_session
from apps.backend.app.coding.plugin import SKILL_ID
from apps.backend.app.coding.schemas import (
    CodingInstructionCreate,
    CodingStatusResponse,
    CodingTaskClearResponse,
    CodingTaskCreate,
    CodingTaskResponse,
)

def _plugin(request: Request, *, during_disable: bool = True):
    plugin = request.app.state.skill_plugins.active(SKILL_ID, during_disable=during_disable)
    if plugin is None:
        raise HTTPException(409, "Coding Agent is unavailable. Manage it in Skills.")
    return plugin


def _enabled(request: Request):
    _plugin(request)


router = APIRouter(prefix="/coding", tags=["coding"], dependencies=[Depends(_enabled)])


class ProjectRegistration(BaseModel):
    path: str = Field(min_length=1, max_length=4096)


@router.post("/projects")
def register_coding_project(payload: ProjectRegistration, request: Request):
    plugin = _plugin(request, during_disable=False)
    from apps.backend.app.coding.setup import register_project
    try:
        return {"allowed_project_roots": register_project(plugin.service.settings, payload.path)}
    except (ValueError, OSError) as error:
        raise HTTPException(status_code=400, detail=str(error)) from error


@router.get("/image")
def image_state(request: Request):
    return dict(_plugin(request).image.state)


@router.post("/image/prepare")
async def prepare_image(request: Request):
    return _plugin(request, during_disable=False).image.start()


@router.post("/image/cancel")
async def cancel_image(request: Request):
    image = _plugin(request).image
    await image.close()
    return dict(image.state)


def _service(request: Request):
    return _plugin(request).service


def _task_or_404(request: Request, task_id: str) -> dict[str, object]:
    store = _service(request).store
    task = store.get_coding_task(task_id) if store is not None else None
    if task is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Coding task not found")
    return task


@router.get("/status", response_model=CodingStatusResponse)
async def get_status(request: Request, refresh: bool = False) -> CodingStatusResponse:
    return CodingStatusResponse(**await _service(request).status(refresh=refresh))


@router.get("/tasks", response_model=list[CodingTaskResponse])
def list_tasks(request: Request, limit: int = 100) -> list[CodingTaskResponse]:
    store = _service(request).store
    if store is None:
        return []
    return [CodingTaskResponse(**task) for task in store.list_coding_tasks(limit=limit)]


@router.delete("/tasks", response_model=CodingTaskClearResponse)
def clear_tasks(request: Request) -> CodingTaskClearResponse:
    try:
        removed = _service(request).clear_completed_tasks()
    except (ValueError, PermissionError) as error:
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(error)) from error
    return CodingTaskClearResponse(removed_tasks=removed)


@router.post("/tasks", response_model=CodingTaskResponse, status_code=status.HTTP_201_CREATED)
def create_task(payload: CodingTaskCreate, request: Request) -> CodingTaskResponse:
    try:
        if payload.session_id:
            require_active_session(request, payload.session_id)
        task = _service(request).create_task(
            payload.objective,
            session_id=payload.session_id,
            context_files=payload.context_files,
            project_root=payload.project_root,
        )
    except PermissionError as error:
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(error)) from error
    except ValueError as error:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail=str(error)) from error
    return CodingTaskResponse(**task)


@router.get("/tasks/{task_id}", response_model=CodingTaskResponse)
def get_task(task_id: str, request: Request) -> CodingTaskResponse:
    return CodingTaskResponse(**_task_or_404(request, task_id))


@router.post("/tasks/{task_id}/instructions", response_model=CodingTaskResponse)
def add_instruction(task_id: str, payload: CodingInstructionCreate, request: Request) -> CodingTaskResponse:
    _task_or_404(request, task_id)
    try:
        task = _service(request).add_instruction(task_id, payload.text)
    except PermissionError as error:
        raise HTTPException(409, str(error)) from error
    if task is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Coding task not found")
    return CodingTaskResponse(**task)


@router.post("/tasks/{task_id}/cancel", response_model=CodingTaskResponse)
async def cancel_task(task_id: str, request: Request) -> CodingTaskResponse:
    await asyncio.to_thread(_task_or_404, request, task_id)
    task = await _service(request).cancel(task_id)
    if task is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Coding task not found")
    return CodingTaskResponse(**task)


@router.post("/tasks/{task_id}/retry", response_model=CodingTaskResponse)
def retry_task(task_id: str, request: Request) -> CodingTaskResponse:
    _task_or_404(request, task_id)
    try:
        task = _service(request).retry(task_id)
    except PermissionError as error:
        raise HTTPException(409, str(error)) from error
    if task is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Coding task not found")
    return CodingTaskResponse(**task)


@router.post("/tasks/{task_id}/apply", response_model=CodingTaskResponse)
def apply_task(task_id: str, request: Request) -> CodingTaskResponse:
    try:
        task = _plugin(request, during_disable=False).service.apply(task_id)
    except KeyError as error:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Coding task not found") from error
    except (ValueError, PermissionError) as error:
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(error)) from error
    except RuntimeError as error:
        # The original source changed after snapshot creation.  The patch is
        # still available for review; it must not overwrite newer user edits.
        store = _service(request).store
        if store is not None:
            store.update_coding_task(task_id, status="conflicted", error=str(error))
            store.append_coding_event(task_id, "task.conflicted", "warning", "Apply blocked by source conflict")
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(error)) from error
    return CodingTaskResponse(**task)
