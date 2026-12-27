use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;

use crate::core::ErrorKind;

#[derive(Clone)]
pub struct Config {
    pub profile: PathBuf,
    pub port: u16,
    token: String,
    pub app_name: String,
    pub model: String,
    pub provider_url: String,
    pub(crate) provider_limits: ProviderLimits,
    pub history_limit: u32,
    pub history_chars: usize,
    pub episodes: EpisodePolicy,
}

#[derive(Clone, Copy)]
pub struct EpisodePolicy {
    pub enabled: bool,
    pub soft_minutes: i64,
    pub hard_minutes: i64,
    pub max_messages: i64,
    pub max_tokens: i64,
}

#[derive(Clone, Copy)]
pub(crate) struct ProviderLimits {
    pub batch_tokens: u32,
    pub stream_tokens: u32,
    pub timeout_seconds: u64,
}

#[derive(Default, Deserialize)]
pub struct Credentials {
    pub deepseek_api_key: Option<String>,
    pub(crate) coding_api_key: Option<String>,
    brave_api_key: Option<String>,
    pub(crate) tavily_api_key: Option<String>,
    serper_api_key: Option<String>,
}

impl Credentials {
    pub fn from_pipe() -> Result<Self> {
        if env::var("NEUROASIST_CREDENTIALS_STDIN").as_deref() != Ok("1") {
            return Ok(Self::default());
        }
        let mut line = Vec::new();
        io::stdin()
            .lock()
            .take(65_537)
            .read_until(b'\n', &mut line)?;
        ensure!(
            !line.is_empty() && line.len() <= 65_536,
            "Invalid desktop credential payload size"
        );
        let decoded = serde_json::from_slice(&line);
        line.fill(0);
        let mut credentials: Self =
            decoded.map_err(|_| anyhow::anyhow!("Invalid desktop credential payload"))?;
        for key in [
            &mut credentials.deepseek_api_key,
            &mut credentials.coding_api_key,
            &mut credentials.brave_api_key,
            &mut credentials.tavily_api_key,
            &mut credentials.serper_api_key,
        ] {
            *key = key
                .take()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
        }
        Ok(credentials)
    }

    pub(crate) fn availability(&self) -> Value {
        json!({
            "api_key_configured": self.deepseek_api_key.is_some(),
            "coding_api_key_configured": self.coding_api_key.is_some(),
            "search_api_keys_configured": {
                "brave": self.brave_api_key.is_some(),
                "tavily": self.tavily_api_key.is_some(),
                "serper": self.serper_api_key.is_some()
            }
        })
    }
}

impl Config {
    pub fn from_env() -> Result<(Self, Credentials)> {
        let profile = env::var_os("NEUROASIST_APP_DATA_DIR").context(
            "Set NEUROASIST_APP_DATA_DIR to an initialized test copy of the Iris profile",
        )?;
        let profile = PathBuf::from(profile)
            .canonicalize()
            .context("Cannot open selected profile")?;
        ensure!(profile.is_dir(), "Profile must be a directory");
        // Recovery and first-time initialization must not race another Core
        // or a maintenance process.
        let _writer = writer_lock(&profile)?;
        crate::backup::recover(&profile)?;
        let token = env::var("NEUROASIST_DESKTOP_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .context("NEUROASIST_DESKTOP_TOKEN is required")?;
        let port = env_value("NEUROASIST_PORT", 8000)?;
        let db_path = profile.join("data/neuroasist.sqlite3");
        if !db_path.exists() {
            if let Some(parent) = db_path.parent() {
                fs::create_dir_all(parent).context("Cannot create profile data directory")?;
            }
            let draft = tempfile::NamedTempFile::new_in(db_path.parent().unwrap())?;
            let conn = rusqlite::Connection::open(draft.path())
                .context("Cannot initialize new SQLite v22 profile database")?;
            conn.execute_batch(include_str!("schema_v22.sql"))
                .context("Cannot apply SQLite v22 schema")?;
            let now = crate::now();
            conn.execute(
                "INSERT OR IGNORE INTO companion_relationships (id, character_id, user_id, created_at, updated_at, total_interactions, metadata_json) VALUES ('primary', 'iris', 'default', ?1, ?1, 0, '{}')",
                [&now],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO conversation_timelines (id, relationship_id, created_at, updated_at, metadata_json) VALUES ('primary-timeline', 'primary', ?1, ?1, '{}')",
                [&now],
            )?;
            drop(conn);
            draft.as_file().sync_all()?;
            draft.persist_noclobber(&db_path)?;
        }
        let db = db_path
            .canonicalize()
            .context("Cannot resolve profile database")?;
        ensure!(db.starts_with(&profile), "Database is outside the profile");
        if let Some(override_path) = env::var_os("SQLITE_PATH") {
            let path = PathBuf::from(override_path);
            let configured = if path.is_absolute() {
                path
            } else {
                profile.join(path)
            };
            ensure!(
                configured.canonicalize()? == db,
                "Use the profile's standard SQLite path"
            );
        }
        ensure!(
            env_bool("TIMELINE_V2_ENABLED", true)?,
            "Timeline v2 is required"
        );
        let config = Self {
            profile,
            port,
            token,
            app_name: env::var("APP_NAME").unwrap_or_else(|_| "Iris".to_owned()),
            model: canonical_model(
                &env::var("DEEPSEEK_MODEL")
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            )
            .to_owned(),
            provider_url: env::var("DEEPSEEK_BASE_URL")
                .unwrap_or_else(|_| "https://api.deepseek.com".to_owned()),
            provider_limits: ProviderLimits {
                batch_tokens: env_value::<u32>("LLM_CHAT_JSON_MAX_TOKENS", 900)?.clamp(64, 16_384),
                stream_tokens: env_value::<u32>("LLM_CHAT_LIVE_MAX_TOKENS", 500)?.clamp(64, 16_384),
                timeout_seconds: env_value::<u64>("VOICE_LLM_TIMEOUT_SECONDS", 45)?.clamp(1, 180),
            },
            history_limit: env_value::<u32>("CHAT_HISTORY_LIMIT", 20)?.min(200),
            history_chars: env_value::<usize>("CONTEXT_MAX_TOKENS", 3000)?.clamp(64, 32_000) * 4,
            episodes: EpisodePolicy {
                enabled: env_bool("EPISODES_ENABLED", true)?,
                soft_minutes: env_value::<i64>("EPISODE_SOFT_INACTIVITY_MINUTES", 20)?.max(0),
                hard_minutes: env_value::<i64>("EPISODE_HARD_INACTIVITY_MINUTES", 60)?.max(1),
                max_messages: env_value::<i64>("EPISODE_MAXIMUM_MESSAGES", 120)?.max(1),
                max_tokens: env_value::<i64>("EPISODE_MAXIMUM_ESTIMATED_TOKENS", 16_000)?.max(1),
            },
        };
        Ok((config, Credentials::from_pipe()?))
    }

    pub fn authorized(&self, supplied: Option<&str>) -> bool {
        supplied
            .is_some_and(|candidate| bool::from(self.token.as_bytes().ct_eq(candidate.as_bytes())))
    }
}

fn env_value<T: std::str::FromStr>(key: &str, default: T) -> Result<T> {
    match env::var(key) {
        Ok(value) => value.parse().map_err(|_| anyhow::anyhow!("Invalid {key}")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}

fn env_bool(key: &str, default: bool) -> Result<bool> {
    match env::var(key)
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Ok("true" | "1" | "yes" | "on") => Ok(true),
        Ok("false" | "0" | "no" | "off") => Ok(false),
        Err(env::VarError::NotPresent) => Ok(default),
        _ => bail!("Invalid {key}"),
    }
}

fn canonical_model(value: &str) -> &str {
    match value.trim() {
        ""
        | "deepseek-chat"
        | "deepseek-reasoner"
        | "deepseek-v4.1-flash"
        | "deepseek-v4-flash"
        | "deepseek-v4-flash-vision-exp" => "deepseek-flash",
        "deepseek-v4.1-pro" => "deepseek-v4-pro",
        other => other,
    }
}

pub(crate) struct Settings {
    path: PathBuf,
    document: Value,
    defaults: Map<String, Value>,
    semantic: bool,
    revision: u64,
}

const PATCHABLE: &[&str] = &[
    "interface_locale",
    "personality",
    "developer_mode_enabled",
    "background_conversation_notifications_enabled",
    "memory_mode",
    "memory_incognito",
    "reflections_enabled",
    "reflection_min_significance",
    "fast_startup_enabled",
    "voice_preparation_mode",
    "voice_tts_enabled",
    "voice_stt_device",
    "voice_tts_device",
    "voice_tts_voice",
    "voice_tts_style",
    "voice_tts_expression_level",
    "voice_language",
    "voice_microphone_profile",
    "voice_playback_rate",
    "voice_live_playback_prebuffer_segments",
    "voice_live_playback_prebuffer_ms",
    "voice_input_device_id",
    "voice_output_device_id",
    "voice_volume",
    "voice_muted",
    "live_conversation_enabled",
    "live_conversation_interruption_sensitivity",
    "live_conversation_pause_tolerance",
    "live_conversation_echo_mode",
    "game_mode",
    "reminder_voice_enabled",
    "reminder_system_notifications_enabled",
    "reminder_snooze_minutes",
    "avatar_engine",
    "avatar_placement",
    "avatar_in_app_visible",
    "avatar_in_app_quality",
    "avatar_desktop_quality",
    "avatar_overlay_visible",
    "avatar_overlay_always_on_top",
    "avatar_overlay_locked",
    "avatar_overlay_desktop_mode",
    "avatar_overlay_layouts",
    "avatar_overlay_subtitles_enabled",
    "avatar_overlay_subtitle_position",
    "avatar_overlay_scale",
    "avatar_overlay_monitor",
    "avatar_overlay_x",
    "avatar_overlay_y",
    "avatar_overlay_width",
    "avatar_overlay_height",
    "location_mode",
    "location_city",
    "weather_enabled",
    "news_enabled",
    "web_search_enabled",
    "web_search_notifications_enabled",
    "web_search_provider",
    "coding_model",
    "coding_project_root",
    "coding_workspace_name",
    "coding_auto_delegate",
    "news_category",
    "live_conversation_participant_mode",
    "live_conversation_engagement",
    "live_conversation_initiative",
    "live_conversation_address_strictness",
    "live_conversation_emotion_expression",
    "live_conversation_mood_recovery",
    "live_conversation_recent_event_weight",
    "speech_discouraged_words",
];

impl Settings {
    pub fn load(config: &Config, credentials: &Credentials) -> Result<Self> {
        let path = config.profile.join("settings.json");
        let document = match fs::read(&path) {
            Ok(raw) => {
                serde_json::from_slice(&raw).context("Invalid settings.json; preserved as-is")?
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                json!({"schema_version": 1, "settings": {}})
            }
            Err(err) => return Err(err.into()),
        };
        ensure!(
            document["schema_version"] == 1 && document["settings"].is_object(),
            "Unsupported settings format; preserved as-is"
        );
        let mut defaults: Map<String, Value> =
            serde_json::from_str(include_str!("settings-defaults.json"))?;
        defaults.insert(
            "voice_tts_enabled".into(),
            json!(env_bool("VOICE_TTS_ENABLED", true)?),
        );
        if let Ok(voice) = std::env::var("VOICE_TERATTS_VOICE")
            && validate("voice_tts_voice", &json!(voice)).is_ok()
        {
            defaults.insert("voice_tts_voice".into(), json!(voice));
        }
        let environment = credentials.availability();
        defaults.extend(environment.as_object().unwrap().clone());
        defaults.extend(
            json!({
                "model": config.model, "chat_history_limit": config.history_limit,
                "episodes_enabled": config.episodes.enabled,
                "episode_soft_inactivity_minutes": config.episodes.soft_minutes,
                "episode_hard_inactivity_minutes": config.episodes.hard_minutes,
                "episode_maximum_messages": config.episodes.max_messages,
                "episode_maximum_estimated_tokens": config.episodes.max_tokens
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        defaults.insert(
            "memory_enabled".into(),
            json!(
                env_bool("MEMORY_ENABLED", true)?
                    && document["settings"]["memory_enabled"] != false
            ),
        );
        Ok(Self {
            semantic: env_bool("SEMANTIC_RETRIEVAL_ENABLED", true)?
                && env_bool("SEMANTIC_RETRIEVAL_EVAL_PASSED", true)?,
            path,
            document,
            defaults,
            revision: 1,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    // Admission runs on every utterance. Do not construct the public settings
    // document (including its on-disk project list) just to route the editor.
    pub fn editor_revision(&self) -> Option<u64> {
        let s = &self.document["settings"];
        (s["text_editor_enabled"] == true).then(|| s["text_editor_revision"].as_u64().unwrap_or(0))
    }

    pub fn coding_enabled(&self) -> bool {
        if !env_bool("CODING_AGENT_ENABLED", true).unwrap_or(false) {
            return false;
        }
        let disabling = &self.document["settings"]["skill_plugin_disabling"]["coding-agent"];
        if disabling == true || disabling.as_str() == Some("stop") {
            return false;
        }
        let s = &self.document["settings"];
        s["skill_plugins"]["coding-agent"]
            .as_bool()
            .or_else(|| s["coding_agent_enabled"].as_bool())
            .unwrap_or(false)
    }

    pub fn coding_disabling_mode(&self) -> Option<String> {
        let v = &self.document["settings"]["skill_plugin_disabling"]["coding-agent"];
        v.as_str().map(str::to_owned).or_else(|| (v == true).then(|| "wait".to_owned()))
    }

    pub fn set_coding_with_mode(&mut self, enabled: bool, disabling_mode: Option<&str>) -> Result<Value, (ErrorKind, &'static str)> {
        if enabled && !env_bool("CODING_AGENT_ENABLED", true).unwrap_or(false) {
            return Err((
                ErrorKind::Conflict,
                "Coding Agent disabled by configuration",
            ));
        }
        let mut staged = self.document.clone();
        let s = &mut staged["settings"];
        if !s["skill_plugins"].is_object() {
            s["skill_plugins"] = json!({});
        }
        s["skill_plugins"]["coding-agent"] = json!(enabled);
        if let Some(mode) = disabling_mode {
            if !s["skill_plugin_disabling"].is_object() {
                s["skill_plugin_disabling"] = json!({});
            }
            s["skill_plugin_disabling"]["coding-agent"] = json!(mode);
        } else if let Some(obj) = s["skill_plugin_disabling"].as_object_mut() {
            obj.remove("coding-agent");
        }
        self.persist(staged)
    }
    pub fn semantic(&self) -> bool {
        self.semantic && self.document["settings"]["semantic_retrieval_enabled"] != false
    }
    pub fn public(&self) -> Value {
        let mut output = self.defaults.clone();
        let stored = self.document["settings"].as_object().unwrap();
        for (name, value) in stored {
            if is_public_preference(name)
                && output
                    .get(name)
                    .is_some_and(|default| same_type(default, value))
            {
                output.insert(name.clone(), value.clone());
            }
        }
        for name in PATCHABLE {
            if let Some(value) = output.get_mut(*name) {
                if let Ok(normalized) = validate(name, value) {
                    *value = normalized;
                } else {
                    *value = self.defaults[*name].clone();
                }
            }
        }
        if let Some(model) = output.get_mut("coding_model") {
            let canonical = canonical_model(model.as_str().unwrap_or_default());
            *model = json!(if canonical == "deepseek-v4-pro" {
                canonical
            } else {
                "deepseek-flash"
            });
        }
        if let Some(provider) = output.get("web_search_provider").and_then(Value::as_str) {
            output.insert("web_search_free_only".into(), json!(provider != "deepseek"));
        }
        if let Some(profile_dir) = self.path.parent() {
            let mut roots: Vec<String> = fs::read(profile_dir.join("coding-projects.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            roots.extend(
                env::var("CODING_ALLOWED_PROJECT_ROOTS")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            );
            let mut clean_roots = Vec::new();
            for r in roots {
                let normalized = r.strip_prefix(r"\\?\").unwrap_or(&r).to_owned();
                if !clean_roots.contains(&normalized) {
                    clean_roots.push(normalized);
                }
            }
            output.insert("coding_allowed_project_roots".into(), json!(clean_roots));
        }
        Value::Object(output)
    }

    pub fn patch(&mut self, patch: Map<String, Value>) -> Result<Value, (ErrorKind, &'static str)> {
        let mut staged = self.document.clone();
        let stored = staged["settings"].as_object_mut().unwrap();
        for (name, value) in patch {
            if !PATCHABLE.contains(&name.as_str())
                && !matches!(
                    name.as_str(),
                    "external_search_provider"
                        | "reminders_enabled"
                        | "text_editor_enabled"
                        | "text_editor_revision"
                        | "text_editor_quick_actions"
                )
            {
                return Err((
                    ErrorKind::Invalid,
                    "Setting is unavailable in Rust text mode",
                ));
            }
            if value.is_null() {
                continue;
            }
            if !same_type(&self.defaults[&name], &value) {
                return Err((ErrorKind::Invalid, "Invalid setting type"));
            }
            stored.insert(name.clone(), validate(&name, &value)?);
        }
        self.persist(staged)
    }
    pub fn set_coding(&mut self, enabled: bool) -> Result<Value, (ErrorKind, &'static str)> {
        if enabled && !env_bool("CODING_AGENT_ENABLED", true).unwrap_or(false) {
            return Err((
                ErrorKind::Conflict,
                "Coding Agent disabled by configuration",
            ));
        }
        let mut staged = self.document.clone();
        let s = &mut staged["settings"];
        if !s["skill_plugins"].is_object() {
            s["skill_plugins"] = json!({});
        }
        s["skill_plugins"]["coding-agent"] = json!(enabled);
        if let Some(obj) = s["skill_plugin_disabling"].as_object_mut() {
            obj.remove("coding-agent");
        }
        self.persist(staged)
    }
    fn persist(&mut self, staged: Value) -> Result<Value, (ErrorKind, &'static str)> {
        if staged != self.document {
            // Save a complete candidate before making it visible to dialogue tasks.
            let write = || -> Result<()> {
                let mut file = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
                serde_json::to_writer_pretty(&mut file, &staged)?;
                writeln!(file)?;
                file.as_file().sync_all()?;
                file.persist(&self.path)?;
                Ok(())
            };
            write().map_err(|_| (ErrorKind::Unavailable, "Could not persist settings"))?;
            self.document = staged;
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(self.public())
    }

    pub fn backup_document(&self) -> Value {
        // Preserve the v1 backup allowlist and exclude arbitrary keys from archive export.
        let mut prefs = self.document["settings"].as_object().unwrap().clone();
        prefs.retain(|name, _| {
            is_public_preference(name) || EXTRA_BACKUP_SETTINGS.contains(&name.as_str())
        });
        json!({"schema_version": 1, "settings": prefs})
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }
}

const EXTRA_BACKUP_SETTINGS: &[&str] = &[
    "live_conversation_enabled",
    "speech_discouraged_words",
    "avatar_overlay_visible",
    "avatar_overlay_always_on_top",
    "avatar_overlay_locked",
    "avatar_overlay_desktop_mode",
    "avatar_overlay_layouts",
    "avatar_overlay_subtitles_enabled",
    "avatar_overlay_subtitle_position",
    "avatar_overlay_scale",
    "avatar_overlay_monitor",
    "avatar_overlay_x",
    "avatar_overlay_y",
    "avatar_overlay_width",
    "avatar_overlay_height",
    "skill_plugins",
    "skill_plugin_disabling",
    "web_search_deepseek_migrated",
    "web_search_free_only",
    "external_search_provider",
    "text_editor_enabled",
    "text_editor_revision",
    "text_editor_quick_actions",
    "coding_agent_enabled",
];

fn is_public_preference(name: &str) -> bool {
    PATCHABLE.contains(&name)
        || matches!(
            name,
            "game_mode"
                | "text_editor_enabled"
                | "text_editor_revision"
                | "text_editor_quick_actions"
                | "external_search_provider"
                | "reminders_enabled"
                | "web_search_free_only"
                | "voice_language"
                | "voice_microphone_profile"
                | "voice_tts_voice"
                | "voice_tts_style"
                | "voice_tts_expression_level"
                | "voice_playback_rate"
                | "voice_live_playback_prebuffer_segments"
                | "voice_live_playback_prebuffer_ms"
                | "coding_model"
                | "coding_project_root"
                | "coding_workspace_name"
                | "coding_auto_delegate"
                | "news_category"
        )
        || name.starts_with("live_conversation_") && name != "live_conversation_enabled"
}

fn same_type(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

fn validate(name: &str, value: &Value) -> Result<Value, (ErrorKind, &'static str)> {
    let candidate = value.as_str().unwrap_or_default();
    let allowed = |choices: &[&str], message| {
        if choices.contains(&candidate) {
            Ok(value.clone())
        } else {
            Err((ErrorKind::UnsupportedValue, message))
        }
    };
    match name {
        "interface_locale" => allowed(&["ru", "en"], "Unsupported interface locale"),
        "personality" => allowed(&["default"], "Unsupported personality"),
        "memory_mode" if candidate == "ask" => Ok(json!("balanced")),
        "memory_mode" => allowed(&["off", "balanced", "automatic"], "Unsupported memory mode"),
        "voice_tts_voice" => allowed(
            &[
                "ru_f1",
                "ru_f2",
                "ru_m1",
                "ru_m5",
                "eng_f3",
                "eng_f4_whisper",
                "eng_f5",
                "eng_m2_whisper",
                "eng_m3",
                "eng_m4",
            ],
            "Unsupported Tera voice",
        ),
        "voice_tts_style" => allowed(
            &[
                "auto",
                "normal",
                "calm",
                "thoughtful",
                "energetic",
                "assertive",
            ],
            "Unsupported Tera style",
        ),
        "voice_tts_expression_level" => allowed(
            &["minimal", "natural", "noticeable"],
            "Unsupported expression",
        ),
        "voice_language" => allowed(&["auto", "ru", "en"], "Unsupported voice language"),
        "voice_stt_device" | "voice_tts_device" => allowed(
            &["auto", "cpu", "directml", "cuda"],
            "Unsupported compute device",
        ),
        "voice_microphone_profile" => allowed(
            &["headset", "balanced", "speakers"],
            "Unsupported microphone profile",
        ),
        "voice_playback_rate" => {
            rounded_range(value, 0.70, 1.30, "Unsupported voice playback rate")
        }
        "voice_volume" => rounded_range(value, 0.0, 1.5, "Unsupported voice volume"),
        "voice_live_playback_prebuffer_segments" => {
            integer_range(value, 1, 4, "Unsupported live playback prebuffer segments")
        }
        "voice_live_playback_prebuffer_ms" => {
            integer_range(value, 0, 1500, "Unsupported live playback prebuffer ms")
        }
        "voice_preparation_mode" => allowed(
            &["background", "startup", "ask", "dialog"],
            "Unsupported voice preparation mode",
        ),
        "avatar_engine" => allowed(&["2d", "bloom", "none"], "Unsupported avatar engine"),
        "avatar_placement" => allowed(
            &["desktop_overlay", "in_app"],
            "Unsupported avatar placement",
        ),
        "avatar_in_app_quality" | "avatar_desktop_quality" => {
            allowed(&["low", "medium", "high"], "Unsupported avatar quality")
        }
        "location_mode" => allowed(&["auto", "manual"], "Unsupported location mode"),
        "location_city" if candidate.chars().count() <= 100 => Ok(json!(candidate.trim())),
        "location_city" => Err((ErrorKind::Invalid, "Location city is too long")),
        "voice_input_device_id" | "voice_output_device_id" if candidate.chars().count() > 2048 => {
            Err((ErrorKind::Invalid, "Device identifier is too long"))
        }
        "web_search_provider" => allowed(&["deepseek", "free", "brave", "tavily", "serper"], "Unsupported search provider"),
        "coding_model" => allowed(&["deepseek-flash", "deepseek-v4-pro"], "Unsupported coding model"),
        "news_category" => allowed(&["all", "general", "tech", "science", "games"], "Unsupported news category"),
        "live_conversation_participant_mode" => allowed(&["one_to_one", "group"], "Unsupported participant mode"),
        "live_conversation_engagement" => allowed(&["low", "balanced", "high"], "Unsupported engagement"),
        "live_conversation_initiative" => allowed(&["off", "rare", "balanced"], "Unsupported initiative"),
        "live_conversation_address_strictness" => allowed(&["relaxed", "balanced", "strict"], "Unsupported address strictness"),
        "live_conversation_emotion_expression" => allowed(&["subtle", "natural", "strong"], "Unsupported emotion expression"),
        "live_conversation_mood_recovery" => allowed(&["slow", "natural", "fast"], "Unsupported mood recovery"),
        "live_conversation_recent_event_weight" => allowed(&["light", "balanced", "strong"], "Unsupported event weight"),
        "speech_discouraged_words" => {
            let arr = value.as_array().ok_or((ErrorKind::Invalid, "Invalid discouraged words"))?;
            let list: Vec<String> = arr.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            Ok(json!(crate::dialogue::normalize_speech_words(&list)))
        }
        "reminder_snooze_minutes" if !matches!(value.as_u64(), Some(5 | 10 | 15 | 30 | 60)) => {
            Err((ErrorKind::Invalid, "Unsupported reminder snooze minutes"))
        }
        "reflection_min_significance" => {
            rounded_range(value, 0.3, 1.0, "Unsupported reflection significance")
        }
        _ => Ok(value.clone()),
    }
}

fn integer_range(
    value: &Value,
    min: u64,
    max: u64,
    error: &'static str,
) -> Result<Value, (ErrorKind, &'static str)> {
    value
        .as_u64()
        .filter(|v| (min..=max).contains(v))
        .map(|v| json!(v))
        .ok_or((ErrorKind::UnsupportedValue, error))
}

#[test]
fn fresh_v22_schema_initializes_without_python() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("schema_v22.sql")).unwrap();
    let version: i64 = conn
        .query_row("SELECT COALESCE(MAX(version), 0) FROM schema_migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 22);
    let now = crate::now();
    conn.execute(
        "INSERT OR IGNORE INTO companion_relationships (id, character_id, user_id, created_at, updated_at, total_interactions, metadata_json) VALUES ('primary', 'iris', 'default', ?1, ?1, 0, '{}')",
        [&now],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO conversation_timelines (id, relationship_id, created_at, updated_at, metadata_json) VALUES ('primary-timeline', 'primary', ?1, ?1, '{}')",
        [&now],
    )
    .unwrap();
}

#[test]
fn avatar_engine_allows_active_modes_and_normalizes_legacy_3d() {
    assert_eq!(validate("avatar_engine", &json!("2d")).unwrap(), json!("2d"));
    assert_eq!(validate("avatar_engine", &json!("bloom")).unwrap(), json!("bloom"));
    assert_eq!(validate("avatar_engine", &json!("none")).unwrap(), json!("none"));
    assert!(validate("avatar_engine", &json!("3d")).is_err());

    let tmp = std::env::temp_dir().join(format!("iris-cfg-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(
        tmp.join("settings.json"),
        serde_json::to_string(&json!({ "schema_version": 1, "settings": { "avatar_engine": "3d" } })).unwrap(),
    )
    .unwrap();
    let cfg = Config {
        profile: tmp.clone(),
        port: 0,
        token: "test-token".into(),
        app_name: "Iris".into(),
        model: "deepseek-flash".into(),
        provider_url: "http://127.0.0.1".into(),
        provider_limits: ProviderLimits {
            batch_tokens: 1024,
            stream_tokens: 1024,
            timeout_seconds: 10,
        },
        history_limit: 20,
        history_chars: 8000,
        episodes: EpisodePolicy {
            enabled: true,
            soft_minutes: 20,
            hard_minutes: 60,
            max_messages: 120,
            max_tokens: 16000,
        },
    };
    let settings = Settings::load(&cfg, &Credentials::default()).unwrap();
    assert_eq!(settings.public()["avatar_engine"], json!("2d"));
    let _ = std::fs::remove_dir_all(&tmp);
}

fn rounded_range(
    value: &Value,
    min: f64,
    max: f64,
    error: &'static str,
) -> Result<Value, (ErrorKind, &'static str)> {
    value
        .as_f64()
        .filter(|v| (min..=max).contains(v))
        .map(|v| json!((v * 100.0).round() / 100.0))
        .ok_or((ErrorKind::UnsupportedValue, error))
}

pub(crate) fn writer_lock(profile: &Path) -> Result<rusqlite::Connection> {
    let lock = rusqlite::Connection::open(profile.join(".core-writer.sqlite3"))?;
    lock.busy_timeout(std::time::Duration::ZERO)?;
    lock.execute_batch("BEGIN IMMEDIATE")
        .context("Profile is already in use by another Core or maintenance process")?;
    Ok(lock)
}
