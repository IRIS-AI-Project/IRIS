from typing import Literal
from pydantic import BaseModel, ConfigDict, Field, field_validator, model_validator
from apps.backend.app.avatar.schemas import AvatarQuality
from apps.backend.app.runtime.settings import ReminderSnoozeMinutes
from apps.backend.app.voice.preparation import VoicePreparationMode


class GameModeSettings(BaseModel):
    model_config = ConfigDict(extra="forbid")

    enabled: bool = False
    profile: Literal["voice", "all"] = "voice"
    always: list[str] = Field(default_factory=list, max_length=128)
    exceptions: list[str] = Field(default_factory=list, max_length=128)

    @field_validator("always", "exceptions")
    @classmethod
    def normalize_executable_names(cls, values: list[str]) -> list[str]:
        normalized: list[str] = []
        seen: set[str] = set()
        for value in values:
            name = value.strip()
            if (
                not name.lower().endswith(".exe")
                or len(name) > 260
                or "/" in name
                or "\\" in name
                or any(character in '<>:"|?*' or ord(character) < 32 for character in name)
            ):
                raise ValueError("Application entries must be executable basenames")
            key = name.lower()
            if key not in seen:
                normalized.append(key)
                seen.add(key)
        return normalized

    @model_validator(mode="after")
    def exceptions_take_precedence(self) -> "GameModeSettings":
        excluded = set(self.exceptions)
        self.always = [name for name in self.always if name not in excluded]
        return self


class PublicSettingsResponse(BaseModel):
    fast_startup_enabled: bool = True
    voice_preparation_mode: VoicePreparationMode = "background"
    game_mode: GameModeSettings = Field(default_factory=GameModeSettings)
    provider: str
    model: str
    personality: str
    interface_locale: str
    background_conversation_notifications_enabled: bool = True
    reminders_enabled: bool = True
    reminder_voice_enabled: bool = True
    reminder_system_notifications_enabled: bool = True
    reminder_snooze_minutes: ReminderSnoozeMinutes = 15
    developer_mode_enabled: bool = False
    voice_language: str
    voice_microphone_profile: str
    voice_input_device_id: str
    voice_output_device_id: str
    voice_vad: dict[str, object]
    voice_input_diagnostic_audio_enabled: bool
    voice_stt_model: str
    voice_tts_enabled: bool
    voice_tts_provider: str
    voice_tts_model: str | None = None
    voice_tts_device: str | None = None
    avatar_enabled: bool
    avatar_placement: str
    avatar_in_app_visible: bool
    avatar_in_app_quality: AvatarQuality = "high"
    avatar_desktop_quality: AvatarQuality = "medium"
    voice_tts_voice: str
    voice_tts_style: str
    voice_tts_expression_level: str
    voice_playback_rate: float
    voice_live_playback_prebuffer_segments: int
    voice_live_playback_prebuffer_ms: int
    voice_live_playback_start_lead_ms: int
    chat_history_limit: int
    episodes_enabled: bool
    episode_soft_inactivity_minutes: int
    episode_hard_inactivity_minutes: int
    episode_maximum_messages: int
    episode_maximum_estimated_tokens: int
    memory_enabled: bool
    memory_mode: str
    memory_incognito: bool
    reflections_enabled: bool
    reflection_min_significance: float
    conversation_diagnostics_enabled: bool
    live_conversation_enabled: bool
    live_conversation_participant_mode: str
    live_conversation_engagement: str
    live_conversation_initiative: str
    live_conversation_address_strictness: str
    live_conversation_interruption_sensitivity: str
    live_conversation_pause_tolerance: str
    live_conversation_emotion_expression: str
    live_conversation_mood_recovery: str
    live_conversation_recent_event_weight: str
    live_conversation_echo_mode: str
    log_level: str
    api_key_configured: bool
    coding_api_key_configured: bool
    coding_model: str
    coding_project_root: str
    coding_workspace_name: str
    coding_auto_delegate: bool
    coding_available_models: list[str]
    coding_allowed_project_roots: list[str]
    available_personalities: list[str]
    available_voice_languages: list[str]
    available_tts_voices: list[str]
    location_mode: str = "auto"
    location_city: str = ""
    weather_enabled: bool = True
    news_enabled: bool = True
    news_category: str = "all"
    web_search_enabled: bool = True
    web_search_notifications_enabled: bool = False
    web_search_provider: str = "deepseek"
    web_search_free_only: bool = False
    search_api_keys_configured: dict[str, bool] = Field(default_factory=dict)


class RuntimeSettingsPatch(BaseModel):
    fast_startup_enabled: bool | None = None
    voice_preparation_mode: VoicePreparationMode | None = None
    game_mode: GameModeSettings | None = None
    model_config = ConfigDict(extra="forbid")

    personality: str | None = None
    interface_locale: str | None = None
    background_conversation_notifications_enabled: bool | None = None
    reminder_voice_enabled: bool | None = None
    reminder_system_notifications_enabled: bool | None = None
    reminder_snooze_minutes: ReminderSnoozeMinutes | None = None
    developer_mode_enabled: bool | None = None
    voice_language: str | None = None
    voice_microphone_profile: str | None = None
    voice_input_device_id: str | None = Field(default=None, max_length=2048)
    voice_output_device_id: str | None = Field(default=None, max_length=2048)
    voice_tts_voice: str | None = None
    voice_tts_style: str | None = None
    voice_tts_expression_level: str | None = None
    voice_playback_rate: float | None = None
    voice_live_playback_prebuffer_segments: int | None = None
    voice_live_playback_prebuffer_ms: int | None = None
    memory_mode: str | None = None
    memory_incognito: bool | None = None
    reflections_enabled: bool | None = None
    reflection_min_significance: float | None = None
    live_conversation_enabled: bool | None = None
    live_conversation_participant_mode: str | None = None
    live_conversation_engagement: str | None = None
    live_conversation_initiative: str | None = None
    live_conversation_address_strictness: str | None = None
    live_conversation_interruption_sensitivity: str | None = None
    live_conversation_pause_tolerance: str | None = None
    live_conversation_emotion_expression: str | None = None
    live_conversation_mood_recovery: str | None = None
    live_conversation_recent_event_weight: str | None = None
    live_conversation_echo_mode: str | None = None
    avatar_placement: str | None = None
    avatar_in_app_visible: bool | None = None
    avatar_in_app_quality: AvatarQuality | None = None
    avatar_desktop_quality: AvatarQuality | None = None
    coding_model: str | None = None
    coding_project_root: str | None = Field(default=None, max_length=4096)
    coding_workspace_name: str | None = Field(default=None, max_length=80)
    coding_auto_delegate: bool | None = None
    location_mode: str | None = None
    location_city: str | None = Field(default=None, max_length=100)
    weather_enabled: bool | None = None
    news_enabled: bool | None = None
    news_category: str | None = None
    web_search_enabled: bool | None = None
    web_search_notifications_enabled: bool | None = None
    web_search_provider: str | None = None


class VoiceStylePatch(BaseModel):
    model_config = ConfigDict(extra="forbid")

    voice_tts_style: str


class VoiceExpressionPatch(BaseModel):
    model_config = ConfigDict(extra="forbid")

    voice_tts_expression_level: str


class PronunciationsPatch(BaseModel):
    model_config = ConfigDict(extra="forbid")

    pronunciations: dict[str, str]


class SttTermsPatch(BaseModel):
    model_config = ConfigDict(extra="forbid")

    terms: dict[str, list[str]]
