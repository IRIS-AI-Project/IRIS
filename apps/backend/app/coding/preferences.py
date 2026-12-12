"""Persisted Coding Agent options used by the existing desktop settings API."""

import re
from pathlib import Path

from apps.backend.app.llm.models import SUPPORTED_DEEPSEEK_MODELS

WORKSPACE_NAME_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9._-]{0,79}$")


def _resolved_coding_project_root(settings, runtime_settings) -> str:
    """Return a server-approved project root; never trust a stale preference."""
    allowed_roots = settings.coding_allowed_project_paths
    selected = runtime_settings.coding_project_root
    if selected:
        try:
            resolved = Path(selected).resolve()
        except OSError:
            resolved = None
        if resolved in allowed_roots:
            return str(resolved)
    return str(allowed_roots[0]) if allowed_roots else ""


def coding_preferences(settings, runtime, *, include_options: bool = False) -> dict[str, object]:
    result: dict[str, object] = {
        "coding_model": runtime.coding_model,
        "coding_project_root": _resolved_coding_project_root(settings, runtime),
        "coding_workspace_name": runtime.coding_workspace_name,
        "coding_auto_delegate": runtime.coding_auto_delegate,
    }
    if include_options:
        result.update(
            coding_api_key_configured=bool(settings.coding_llm_api_key),
            coding_available_models=sorted(SUPPORTED_DEEPSEEK_MODELS),
            coding_allowed_project_roots=[str(path) for path in settings.coding_allowed_project_paths],
        )
    return result


def coding_preferences_patch(settings, payload) -> dict[str, object]:
    changes: dict[str, object] = {}
    if payload.coding_model is not None:
        if payload.coding_model not in SUPPORTED_DEEPSEEK_MODELS:
            raise ValueError("Unsupported coding model")
        changes["coding_model"] = payload.coding_model

    if payload.coding_project_root is not None:
        try:
            project_root = Path(payload.coding_project_root).resolve()
        except OSError as error:
            raise ValueError("Invalid coding project root") from error
        if project_root not in settings.coding_allowed_project_paths:
            raise ValueError("Unsupported coding project root")
        changes["coding_project_root"] = str(project_root)

    if payload.coding_workspace_name is not None:
        if not WORKSPACE_NAME_RE.fullmatch(payload.coding_workspace_name):
            raise ValueError("Invalid coding workspace name")
        changes["coding_workspace_name"] = payload.coding_workspace_name

    if payload.coding_auto_delegate is not None:
        changes["coding_auto_delegate"] = payload.coding_auto_delegate
    return changes
