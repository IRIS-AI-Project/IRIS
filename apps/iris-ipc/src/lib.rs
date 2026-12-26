//! Shared local IPC protocol for Iris Core, desktop shell, and IrisTiny / Bloom.
//!
//! Intentionally free of Tauri, Tokio, ONNX Runtime, SQLite, and rendering dependencies.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod pipe;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 256 * 1024;
pub const MAX_TEXT_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrisBloomPhase {
    #[default]
    Idle,
    Listening,
    Processing,
    Speaking,
    Interrupted,
    Sleeping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BloomEmotion {
    pub id: u64,
    pub name: String,
    pub intensity: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IrisBloomState {
    pub phase: IrisBloomPhase,
    pub iris_speaking: bool,
    pub voice_active: bool,
    #[serde(default)]
    pub native_voice_active: bool,
    pub muted: bool,
    #[serde(default)]
    pub sound_muted: bool,
    pub speech_energy: f32,
    #[serde(default)]
    pub user_speaking: bool,
    #[serde(default)]
    pub emotion: Option<BloomEmotion>,
    pub generation: u64,
    #[serde(default)]
    pub speech_text: Option<String>,
    #[serde(default)]
    pub speech_duration_ms: u32,
    #[serde(default)]
    pub speech_segment_id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcRequest {
    Hello {
        protocol_version: u32,
        client: String,
        pid: u32,
    },
    Snapshot,
    SubscribeState,
    QuickAction {
        request_id: String,
        action: String,
        text: String,
        #[serde(default)]
        instruction: Option<String>,
    },
    QuickAsk {
        request_id: String,
        prompt: String,
        #[serde(default)]
        context: Option<String>,
    },
    CancelAction {
        request_id: String,
    },
    OpenMainUi,
    /// Navigation only. No package or execution parameters cross this boundary.
    OpenPrograms,
    ToggleVoice {
        #[serde(default)]
        active: Option<bool>,
    },
    SetSoundMuted { muted: bool },
    ToggleMute {
        #[serde(default)]
        muted: Option<bool>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    HelloAck {
        protocol_version: u32,
        core_generation: String,
    },
    Ack {
        request_id: String,
        accepted: bool,
        deduplicated: bool,
    },
    Result {
        request_id: String,
        ok: bool,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    Snapshot {
        protocol_version: u32,
        core_generation: String,
        text_ready: bool,
        voice_active: bool,
        muted: bool,
        iris_state: IrisBloomState,
        #[serde(default)]
        active_turn: Option<Value>,
    },
    StateEvent {
        phase: IrisBloomPhase,
        iris_speaking: bool,
        voice_active: bool,
        #[serde(default)]
        native_voice_active: bool,
        muted: bool,
        #[serde(default)]
        sound_muted: bool,
        speech_energy: f32,
        #[serde(default)]
        user_speaking: bool,
        #[serde(default)]
        emotion: Option<BloomEmotion>,
        generation: u64,
        #[serde(default)]
        speech_text: Option<String>,
        #[serde(default)]
        speech_duration_ms: u32,
        #[serde(default)]
        speech_segment_id: u64,
    },
    Error {
        code: String,
        message: String,
    },
}

impl From<&IrisBloomState> for IpcMessage {
    fn from(state: &IrisBloomState) -> Self {
        Self::StateEvent {
            phase: state.phase,
            iris_speaking: state.iris_speaking,
            voice_active: state.voice_active,
            native_voice_active: state.native_voice_active,
            muted: state.muted,
            sound_muted: state.sound_muted,
            speech_energy: state.speech_energy,
            user_speaking: state.user_speaking,
            emotion: state.emotion.clone(),
            generation: state.generation,
            speech_text: state.speech_text.clone(),
            speech_duration_ms: state.speech_duration_ms,
            speech_segment_id: state.speech_segment_id,
        }
    }
}

pub fn validate_request_id(request_id: &str) -> Result<(), &'static str> {
    let trimmed = request_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("invalid request_id length");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err("invalid request_id characters");
    }
    Ok(())
}

pub fn validate_protocol_version(version: u32) -> Result<(), &'static str> {
    if version != PROTOCOL_VERSION {
        return Err("unsupported IPC protocol version");
    }
    Ok(())
}

pub fn validate_action_name(action: &str) -> Result<(), &'static str> {
    const ALLOWED: &[&str] = &[
        "fix",
        "simplify",
        "translate",
        "translate_ru",
        "translate_en",
        "natural",
        "formal",
        "friendly",
        "casual",
        "shorten",
        "bullets",
        "summary",
        "explain",
        "detail",
        "example",
        "ideas",
        "review",
        "spelling",
        "grammar",
        "one_line",
        "tasks",
        "important",
        "steps",
        "reply",
        "brief",
        "polite",
        "decline",
        "ask",
        "language",
        "reply_friendly",
        "rewrite",
    ];
    if ALLOWED.contains(&action) {
        Ok(())
    } else {
        Err("action is not allowlisted")
    }
}

pub fn encode_frame<T: Serialize>(value: &T) -> std::io::Result<Vec<u8>> {
    let json = serde_json::to_vec(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if json.len() > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "IPC frame exceeds maximum size",
        ));
    }
    let mut frame = Vec::with_capacity(4 + json.len());
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(&json);
    Ok(frame)
}

pub fn write_frame<W: std::io::Write, T: Serialize>(writer: &mut W, value: &T) -> std::io::Result<()> {
    let frame = encode_frame(value)?;
    writer.write_all(&frame)?;
    writer.flush()
}

pub fn read_frame<R: std::io::Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> std::io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "IPC frame length out of bounds",
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    serde_json::from_slice(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Deterministic Windows Named Pipe name scoped to the current user (and optional profile).
/// Can be overridden via `IRIS_IPC_PIPE_NAME` for isolated test profiles.
pub fn default_pipe_name() -> String {
    if let Ok(explicit) = std::env::var("IRIS_IPC_PIPE_NAME") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    // The shell passes its resolved profile to Core. An independently
    // started Tiny must resolve the same default even without an override.
    let profile = std::env::var_os("NEUROASIST_APP_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA")
            .map(|dir| std::path::PathBuf::from(dir).join("NeuroAsist")))
        .unwrap_or_default();
    profile_pipe_name(&std::env::var("USERNAME").unwrap_or_default(), &profile.to_string_lossy())
}

fn profile_pipe_name(user: &str, profile: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(user.to_ascii_lowercase().as_bytes());
    hasher.update(b"|");
    let normalized = profile.trim().trim_end_matches(['/', '\\']).replace('/', "\\").to_ascii_lowercase();
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!(r"\\.\pipe\IrisCore.v{PROTOCOL_VERSION}.{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn profile_channel_matches_shell_and_standalone_paths() {
        let name = profile_pipe_name("user", r"C:\Test\NeuroAsist");
        assert_eq!(name, profile_pipe_name("USER", "c:/test/neuroasist/"));
        assert_ne!(name, profile_pipe_name("user", "c:/test/other"));
        assert_ne!(name, profile_pipe_name("other", "c:/test/neuroasist"));
    }

    #[test]
    fn frame_roundtrip_and_bounds() {
        let req = IpcRequest::QuickAction {
            request_id: "req-1_abc".into(),
            action: "translate".into(),
            text: "Привет, мир!".into(),
            instruction: None,
        };
        let encoded = encode_frame(&req).unwrap();
        let decoded: IpcRequest = read_frame(&mut Cursor::new(encoded)).unwrap();
        match decoded {
            IpcRequest::QuickAction { request_id, action, text, .. } => {
                assert_eq!(request_id, "req-1_abc");
                assert_eq!(action, "translate");
                assert_eq!(text, "Привет, мир!");
            }
            _ => panic!("unexpected variant"),
        }
        assert!(read_frame::<_, IpcRequest>(&mut Cursor::new([0u8; 4])).is_err());
        let huge = (MAX_FRAME_BYTES as u32 + 1).to_le_bytes();
        assert!(read_frame::<_, IpcRequest>(&mut Cursor::new(huge)).is_err());
    }

    #[test]
    fn validates_version_and_allowlist() {
        assert!(validate_protocol_version(PROTOCOL_VERSION).is_ok());
        assert!(validate_protocol_version(PROTOCOL_VERSION + 1).is_err());
        assert!(validate_action_name("translate").is_ok());
        assert!(validate_action_name("exec_shell").is_err());
        assert!(validate_request_id("abc-123:ok").is_ok());
        assert!(validate_request_id("bad id with spaces").is_err());
    }

    #[test]
    fn state_event_speech_fields_roundtrip_and_default() {
        let state = IrisBloomState {
            phase: IrisBloomPhase::Speaking,
            iris_speaking: true,
            voice_active: true,
            native_voice_active: true,
            muted: false,
            sound_muted: true,
            speech_energy: 0.42,
            user_speaking: false,
            emotion: Some(BloomEmotion { id: 5, name: "joy".into(), intensity: 0.75 }),
            generation: 7,
            speech_text: Some("Привет!".into()),
            speech_duration_ms: 1400,
            speech_segment_id: 3,
        };
        let encoded = encode_frame(&IpcMessage::from(&state)).unwrap();
        let decoded: IpcMessage = read_frame(&mut Cursor::new(encoded)).unwrap();
        match decoded {
            IpcMessage::StateEvent {
                native_voice_active,
                emotion,
                speech_text,
                speech_duration_ms,
                speech_segment_id,
                ..
            } => {
                assert!(native_voice_active);
                assert_eq!(speech_text.as_deref(), Some("Привет!"));
                assert_eq!(speech_duration_ms, 1400);
                assert_eq!(speech_segment_id, 3);
                assert_eq!(emotion.unwrap().name, "joy");
            }
            other => panic!("unexpected message: {other:?}"),
        }

        let legacy = r#"{"type":"state_event","phase":"idle","iris_speaking":false,"voice_active":false,"muted":false,"speech_energy":0.0,"generation":1}"#;
        let parsed: IpcMessage = serde_json::from_str(legacy).unwrap();
        match parsed {
            IpcMessage::StateEvent {
                native_voice_active,
                user_speaking,
                emotion,
                speech_text,
                speech_duration_ms,
                speech_segment_id,
                ..
            } => {
                assert!(!native_voice_active);
                assert!(speech_text.is_none());
                assert!(!user_speaking && emotion.is_none());
                assert_eq!(speech_duration_ms, 0);
                assert_eq!(speech_segment_id, 0);
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }
}
