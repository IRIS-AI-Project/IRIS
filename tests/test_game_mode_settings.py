from __future__ import annotations

import asyncio
import json
from pathlib import Path
from types import SimpleNamespace

import pytest
from pydantic import ValidationError

from apps.backend.app.api.routes import settings as settings_route
from apps.backend.app.runtime.settings import RuntimeSettings, RuntimeSettingsStore
from apps.backend.app.schemas.settings import GameModeSettings, RuntimeSettingsPatch


def test_game_mode_preferences_default_and_persist(tmp_path: Path) -> None:
    store = RuntimeSettingsStore(tmp_path / "settings.json")
    defaults = RuntimeSettings()

    assert defaults.game_mode == {"enabled": False, "profile": "voice", "always": [], "exceptions": []}

    store.save(defaults)
    loaded = store.load(RuntimeSettings())
    assert loaded.game_mode == defaults.game_mode


def test_persisted_game_mode_rules_are_normalized_and_exceptions_win(tmp_path: Path) -> None:
    path = tmp_path / "settings.json"
    path.write_text(json.dumps({
        "schema_version": 1,
        "settings": {
            "game_mode": {
                "enabled": True,
                "profile": "invalid",
                "always": [r"C:\\Games\\Play.exe", "Cool.exe", "COOL.EXE", "Tool.exe", "broken.txt", 12],
                "exceptions": ["play.EXE", "tool.exe", "Other.exe", "OTHER.exe"],
            },
        },
    }), encoding="utf-8")

    loaded = RuntimeSettingsStore(path).load(RuntimeSettings())

    assert loaded.game_mode == {
        "enabled": True,
        "profile": "voice",
        "always": ["cool.exe"],
        "exceptions": ["play.exe", "tool.exe", "other.exe"],
    }
    persisted = json.loads(path.read_text(encoding="utf-8"))["settings"]["game_mode"]
    assert persisted == loaded.game_mode


def test_game_mode_api_schema_deduplicates_names_and_gives_exceptions_precedence() -> None:
    preferences = GameModeSettings(
        enabled=True,
        profile="all",
        always=["Game.exe", "GAME.EXE", "Tool.exe"],
        exceptions=["tool.EXE"],
    )

    assert preferences.model_dump() == {
        "enabled": True,
        "profile": "all",
        "always": ["game.exe"],
        "exceptions": ["tool.exe"],
    }


@pytest.mark.parametrize("patch", [
    {"game_mode": {"profile": "extreme"}},
    {"game_mode": {"always": [r"C:\\Games\\Play.exe"]}},
    {"game_mode": {"exceptions": ["not-an-executable"]}},
    {"game_mode": {"enabled": True, "unexpected": "value"}},
])
def test_invalid_game_mode_patch_is_rejected(patch: dict[str, object]) -> None:
    with pytest.raises(ValidationError):
        RuntimeSettingsPatch(**patch)


def test_game_mode_patch_returns_and_persists_nested_preferences(monkeypatch, tmp_path: Path) -> None:
    runtime = RuntimeSettings()
    store = RuntimeSettingsStore(tmp_path / "settings.json")
    state = SimpleNamespace(
        runtime_settings=runtime,
        runtime_settings_store=store,
        settings=SimpleNamespace(deepseek_model="deepseek-test", coding_allowed_project_paths=()),
        event_bus=SimpleNamespace(publish=lambda *_args: None),
    )
    request = SimpleNamespace(app=SimpleNamespace(state=state))
    monkeypatch.setattr(settings_route, "get_public_settings", lambda _request: {"game_mode": runtime.game_mode})

    result = asyncio.run(settings_route.patch_runtime_settings(RuntimeSettingsPatch(game_mode=GameModeSettings(
        enabled=True,
        profile="all",
        always=["Game.exe"],
        exceptions=["game.EXE", "Editor.exe"],
    )), request))

    expected = {"enabled": True, "profile": "all", "always": [], "exceptions": ["game.exe", "editor.exe"]}
    assert result["game_mode"] == expected
    assert runtime.game_mode == expected
    assert store.load(RuntimeSettings()).game_mode == expected
