from __future__ import annotations

import json
import os
import re
import tempfile
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field
from pathlib import Path
from threading import Lock, RLock
from typing import Iterator, Literal, get_args

from apps.backend.app.llm.models import (
    DEEPSEEK_FLASH_MODEL,
    SUPPORTED_DEEPSEEK_MODELS,
    canonical_deepseek_model,
)
from apps.backend.app.voice.preparation import VoicePreparationMode


_STORE_LOCKS_GUARD = Lock()
_STORE_LOCKS: dict[str, RLock] = {}
QuickTextAction = Literal["fix", "simplify", "translate", "shorten", "format"]
QUICK_TEXT_ACTIONS = get_args(QuickTextAction)
DEFAULT_QUICK_TEXT_ACTIONS: tuple[QuickTextAction, ...] = ("fix", "simplify", "translate")
ReminderSnoozeMinutes = Literal[5, 10, 15, 30, 60]
ExternalSearchProvider = Literal["off", "free", "tavily"]
GameModeProfile = Literal["voice", "all"]


def normalize_game_mode_settings(value: object, defaults: dict[str, object] | None = None) -> dict[str, object]:
    fallback = defaults or {"enabled": False, "profile": "voice", "always": [], "exceptions": []}
    candidate = value if isinstance(value, dict) else {}

    def applications(field_name: str) -> list[str]:
        raw = candidate.get(field_name, fallback[field_name])
        if not isinstance(raw, list):
            return list(fallback[field_name])
        normalized: list[str] = []
        seen: set[str] = set()
        for item in raw:
            if not isinstance(item, str):
                continue
            basename = item.strip().replace("\\", "/").rsplit("/", 1)[-1].strip()
            if not basename.lower().endswith(".exe") or len(basename) > 260:
                continue
            if any(character in '<>:"|?*' or ord(character) < 32 for character in basename):
                continue
            key = basename.lower()
            if key not in seen:
                normalized.append(key)
                seen.add(key)
        return normalized

    enabled = candidate.get("enabled", fallback["enabled"])
    profile = candidate.get("profile", fallback["profile"])
    if type(enabled) is not bool:
        enabled = fallback["enabled"]
    if profile not in ("voice", "all"):
        profile = fallback["profile"]
    exceptions = applications("exceptions")
    excluded = set(exceptions)
    always = [name for name in applications("always") if name not in excluded]
    return {"enabled": enabled, "profile": profile, "always": always, "exceptions": exceptions}


def _shared_store_lock(path: Path) -> RLock:
    """Return one process-wide lock for every normalized destination path."""
    key = os.path.normcase(os.path.abspath(os.fspath(path)))
    with _STORE_LOCKS_GUARD:
        return _STORE_LOCKS.setdefault(key, RLock())


def normalize_speech_words(value: object) -> list[str]:
    """Only individual words may enter the hidden speech preference prompt."""
    if not isinstance(value, list):
        return []
    words = []
    for item in value:
        if not isinstance(item, str):
            continue
        word = item.strip().casefold().replace("ё", "е")
        if word in {"бля", "блядь"}:
            word = "блять"
        if re.fullmatch(r"[^\W\d_]{1,32}", word) and word not in words:
            words.append(word)
    return words[:8]


@dataclass
class RuntimeSettings:
    # This controls only the application chrome and visible UI copy.  It must
    # stay independent from ``voice_language`` so changing the interface does
    # not alter Iris, STT, TTS, or the user's conversation data.
    interface_locale: str = "ru"
    background_conversation_notifications_enabled: bool = True
    reminders_enabled: bool = True
    reminder_voice_enabled: bool = True
    reminder_system_notifications_enabled: bool = True
    reminder_snooze_minutes: ReminderSnoozeMinutes = 15
    developer_mode_enabled: bool = False
    personality: str = "default"
    speech_discouraged_words: list[str] = field(default_factory=list)
    voice_language: str = "ru"
    voice_microphone_profile: str = "balanced"
    # Browser/Windows device IDs are opaque, machine-local identifiers. An
    # empty value deliberately means "follow the operating-system default".
    voice_input_device_id: str = ""
    voice_output_device_id: str = ""
    voice_tts_voice: str | None = None
    voice_tts_style: str = "auto"
    voice_tts_expression_level: str = "natural"
    voice_playback_rate: float = 1.0
    voice_live_playback_prebuffer_segments: int = 1
    voice_live_playback_prebuffer_ms: int = 0
    memory_mode: str = "balanced"
    memory_incognito: bool = False
    reflections_enabled: bool = True
    reflection_min_significance: float = 0.55
    live_conversation_enabled: bool = True
    live_conversation_participant_mode: str = "one_to_one"
    live_conversation_engagement: str = "balanced"
    live_conversation_initiative: str = "rare"
    live_conversation_address_strictness: str = "balanced"
    live_conversation_interruption_sensitivity: str = "balanced"
    live_conversation_pause_tolerance: str = "natural"
    live_conversation_emotion_expression: str = "natural"
    live_conversation_mood_recovery: str = "natural"
    live_conversation_recent_event_weight: str = "balanced"
    live_conversation_echo_mode: str = "auto"
    # The desktop shell consumes this preference before it starts the avatar
    # host. It intentionally lives next to the overlay preferences so a backup
    # restores the avatar exactly as the person left it.
    avatar_placement: str = "desktop_overlay"
    # This controls the chat-hosted avatar only.  It must not reuse the
    # desktop-overlay flag: a hidden desktop popup must not make the avatar
    # disappear after switching it into Iris.
    avatar_in_app_visible: bool = True
    avatar_in_app_quality: str = "high"
    avatar_desktop_quality: str = "medium"
    avatar_overlay_visible: bool = True
    avatar_overlay_always_on_top: bool = True
    avatar_overlay_locked: bool = False
    avatar_overlay_desktop_mode: str = "full_body"
    avatar_overlay_layouts: dict = field(default_factory=dict)
    avatar_overlay_subtitles_enabled: bool = True
    avatar_overlay_subtitle_position: str = "above"
    avatar_overlay_scale: float = 1.0
    avatar_overlay_monitor: str = "primary"
    avatar_overlay_x: float = 80.0
    avatar_overlay_y: float = 80.0
    avatar_overlay_width: float = 640.0
    avatar_overlay_height: float = 720.0
    skill_plugins: dict[str, bool] = field(default_factory=dict)
    skill_plugin_disabling: dict[str, Literal["wait", "stop"]] = field(default_factory=dict)
    # The desktop keyring supplies the Coding Agent key outside the profile.
    coding_model: str = DEEPSEEK_FLASH_MODEL
    # Empty means the first server-configured allowed project root.
    coding_project_root: str = ""
    coding_workspace_name: str = "default"
    coding_auto_delegate: bool = True
    # Situational context preferences
    location_mode: str = "auto"
    location_city: str = ""
    weather_enabled: bool = True
    news_enabled: bool = True
    news_category: str = "all"
    web_search_enabled: bool = True
    web_search_notifications_enabled: bool = False
    web_search_provider: str = "deepseek"
    web_search_deepseek_migrated: bool = True
    web_search_free_only: bool = False
    external_search_provider: ExternalSearchProvider = "off"
    text_editor_enabled: bool = False
    text_editor_revision: int = 0
    text_editor_quick_actions: list[QuickTextAction] = field(default_factory=lambda: list(DEFAULT_QUICK_TEXT_ACTIONS))
    fast_startup_enabled: bool = True
    voice_preparation_mode: VoicePreparationMode = "background"
    game_mode: dict[str, object] = field(default_factory=lambda: {
        "enabled": False,
        "profile": "voice",
        "always": [],
        "exceptions": [],
    })


class RuntimeSettingsStore:
    """Versioned, atomic storage for non-secret desktop preferences."""

    schema_version = 1

    def __init__(self, path: Path) -> None:
        self.path = path
        self._lock = _shared_store_lock(path)

    @contextmanager
    def transaction(self) -> Iterator[None]:
        """Serialize a read/validate/save/publish transaction for this store."""
        with self._lock:
            yield

    def load(self, defaults: RuntimeSettings) -> RuntimeSettings:
        with self._lock:
            try:
                payload = json.loads(self.path.read_text(encoding="utf-8"))
            except (FileNotFoundError, json.JSONDecodeError, OSError):
                return defaults
            if not isinstance(payload, dict) or payload.get("schema_version") != self.schema_version:
                return defaults
            if not isinstance(payload.get("settings"), dict):
                return defaults
            defaults_dict = asdict(defaults)
            values = {
                key: value
                for key, value in payload["settings"].items()
                if key in defaults_dict
                and (defaults_dict[key] is None or isinstance(value, type(defaults_dict[key])))
            }
            choices = {
                name: enabled for name, enabled in values.get("skill_plugins", {}).items()
                if type(enabled) is bool
            }
            legacy_choice = payload["settings"].get("coding_agent_enabled")
            if "coding-agent" not in choices and type(legacy_choice) is bool:
                choices["coding-agent"] = legacy_choice
            values["skill_plugins"] = choices
            values["skill_plugin_disabling"] = {
                name: mode for name, mode in values.get("skill_plugin_disabling", {}).items()
                if mode in ("wait", "stop") and choices.get(name) is True
            }
            values["speech_discouraged_words"] = normalize_speech_words(
                values.get("speech_discouraged_words", defaults.speech_discouraged_words)
            )
            if "text_editor_quick_actions" in values:
                actions = list(dict.fromkeys(
                    action for action in values["text_editor_quick_actions"] if action in QUICK_TEXT_ACTIONS
                ))
                values["text_editor_quick_actions"] = actions or list(DEFAULT_QUICK_TEXT_ACTIONS)
            # V0.5 originally defaulted to ``ask`` but never surfaced a useful
            # confirmation prompt in the conversation.  Treat persisted values as
            # the new guided policy so existing local users receive the intended
            # behaviour after upgrading.
            persisted_game_mode = payload["settings"].get("game_mode", defaults_dict["game_mode"])
            values["game_mode"] = normalize_game_mode_settings(persisted_game_mode, defaults_dict["game_mode"])
            if values.get("memory_mode") == "ask":
                values["memory_mode"] = "balanced"
            # Voice is live-only since protocol v3. Keep the field readable for
            # old settings files, but never allow a persisted flag to disable it.
            values["live_conversation_enabled"] = True
            values["web_search_provider"] = "deepseek"
            values["web_search_deepseek_migrated"] = True
            values["web_search_free_only"] = False
            if values.get("external_search_provider") not in get_args(ExternalSearchProvider):
                values["external_search_provider"] = defaults.external_search_provider
            from apps.backend.app.voice.style import coerce_voice_style, coerce_voice_expression_level
            values["voice_tts_style"] = coerce_voice_style(values.get("voice_tts_style", defaults.voice_tts_style)).value
            values["voice_tts_expression_level"] = coerce_voice_expression_level(values.get("voice_tts_expression_level", defaults.voice_tts_expression_level)).value
            if values.get("interface_locale") not in {None, "ru", "en"}:
                values["interface_locale"] = defaults.interface_locale
            if values.get("voice_preparation_mode") not in (None, *get_args(VoicePreparationMode)):
                values["voice_preparation_mode"] = defaults.voice_preparation_mode
            if values.get("reminder_snooze_minutes") not in (None, *get_args(ReminderSnoozeMinutes)):
                values["reminder_snooze_minutes"] = defaults.reminder_snooze_minutes
            if values.get("web_search_provider") not in {None, "deepseek", "free", "brave", "tavily", "serper"}:
                values["web_search_provider"] = defaults.web_search_provider
            if values.get("avatar_placement") not in {None, "desktop_overlay", "in_app"}:
                values["avatar_placement"] = defaults.avatar_placement
            for quality_key in ("avatar_in_app_quality", "avatar_desktop_quality"):
                if quality_key in values and values[quality_key] not in ("low", "medium", "high"):
                    values[quality_key] = getattr(defaults, quality_key)
            # Validate nested placement data before it reaches either native host.
            from apps.backend.app.avatar.schemas import OverlayPayload
            from pydantic import ValidationError
            for key in ("desktop_mode", "layouts", "subtitle_position"):
                setting = f"avatar_overlay_{key}"
                if setting in values:
                    try:
                        validated = OverlayPayload(**{key: values[setting]})
                        values[setting] = validated.model_dump(mode="json")[key]
                    except (ValidationError, TypeError):
                        values[setting] = defaults_dict[setting]
            persisted_coding_model = values.get("coding_model")
            if persisted_coding_model is not None:
                values["coding_model"] = canonical_deepseek_model(values["coding_model"])
            if values.get("coding_model") not in {None, *SUPPORTED_DEEPSEEK_MODELS}:
                values["coding_model"] = defaults.coding_model
            workspace_name = values.get("coding_workspace_name")
            if workspace_name is not None and not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,79}", workspace_name):
                values["coding_workspace_name"] = defaults.coding_workspace_name
            try:
                loaded = RuntimeSettings(**{**defaults_dict, **values})
            except TypeError:
                return defaults
            if (
                not payload["settings"].get("web_search_deepseek_migrated", False)
                or payload["settings"].get("memory_mode") == "ask"
                or (
                    persisted_coding_model is not None
                    and loaded.coding_model != persisted_coding_model
                )
                or persisted_game_mode != loaded.game_mode
            ):
                try:
                    self.save(loaded)
                except OSError:
                    # A read-only settings file must not prevent the app starting.
                    pass
            return loaded

    def save(self, settings: RuntimeSettings) -> None:
        serialized = json.dumps(
            {"schema_version": self.schema_version, "settings": asdict(settings)},
            ensure_ascii=False,
            indent=2,
            sort_keys=True,
        )
        with self._lock:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            temporary_path: Path | None = None
            try:
                with tempfile.NamedTemporaryFile(
                    mode="w",
                    encoding="utf-8",
                    dir=self.path.parent,
                    prefix=f".{self.path.name}.",
                    suffix=".tmp",
                    delete=False,
                ) as temporary:
                    temporary_path = Path(temporary.name)
                    temporary.write(serialized)
                    temporary.flush()
                    os.fsync(temporary.fileno())
                os.replace(temporary_path, self.path)
                temporary_path = None
            finally:
                if temporary_path is not None:
                    try:
                        temporary_path.unlink(missing_ok=True)
                    except OSError:
                        pass
