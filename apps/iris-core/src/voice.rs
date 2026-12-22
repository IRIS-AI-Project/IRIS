//! Device-independent 16 kHz mono input and 44.1 kHz PCM16 output.
use crate::{
    core::{Chat, Core},
    models::{Kind, Models},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{OwnedSemaphorePermit, broadcast};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct Audio {
    pub session: String,
    pub utterance: String,
    pub index: usize,
    pub pcm: Arc<[u8]>,
    pub cancelled: CancellationToken,
    pub epoch: CancellationToken,
}
struct Gate {
    silero: (f64, f64, usize),
    energy: (f64, f64, usize),
    pre: usize,
    post: usize,
    end: usize,
    fallback: usize,
}
impl Gate {
    fn configured() -> Self {
        let threshold = |name: &str, default: f64| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or(default)
        };
        let samples = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(default)
                .min(10000)
                * 16
        };
        Self {
            silero: (
                threshold(
                    "VOICE_SILERO_VAD_START_THRESHOLD",
                    threshold("VOICE_VAD_THRESHOLD", 0.55),
                ),
                threshold("VOICE_SILERO_VAD_END_THRESHOLD", 0.35),
                samples("VOICE_SILERO_VAD_MIN_SPEECH_MS", 64),
            ),
            energy: (
                threshold("VOICE_ENERGY_VAD_START_RMS", 0.018),
                threshold("VOICE_ENERGY_VAD_END_RMS", 0.012),
                samples("VOICE_ENERGY_VAD_MIN_SPEECH_MS", 120),
            ),
            pre: samples("VOICE_VAD_PRE_ROLL_MS", 900) * 2,
            post: samples("VOICE_VAD_POST_ROLL_MS", 180),
            end: samples("VOICE_VAD_LIVE_END_SILENCE_MS", 750),
            fallback: samples("VOICE_VAD_LIVE_FALLBACK_END_SILENCE_MS", 1100),
        }
    }
}
pub struct VoiceInput {
    gate: Gate,
    models: Arc<Models>,
    _lease: OwnedSemaphorePermit,
    epoch: CancellationToken,
    pending: VecDeque<u8>,
    audio: Vec<u8>,
    speech: bool,
    onset: usize,
    silence: usize,
    checked: bool,
    energy: bool,
    first: bool,
    next_prefix: usize,
    prefix: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for VoiceInput {
    fn drop(&mut self) {
        if let Some(t) = self.prefix.take() {
            t.abort()
        }
    }
}
impl Models {
    pub fn input(self: &Arc<Self>) -> Result<VoiceInput> {
        let epoch = self.epoch(Kind::Vad)?;
        Ok(VoiceInput {
            gate: Gate::configured(),
            models: self.clone(),
            _lease: self.input_lock.clone().try_acquire_owned()?,
            epoch,
            pending: VecDeque::new(),
            audio: Vec::new(),
            speech: false,
            onset: 0,
            silence: 0,
            checked: false,
            energy: std::env::var("VOICE_VAD_PROVIDER").as_deref() == Ok("energy"),
            first: true,
            next_prefix: 28 * 32000,
            prefix: None,
        })
    }
}
impl VoiceInput {
    fn valid(&self) -> Result<()> {
        ensure!(!self.epoch.is_cancelled(), "expired voice input");
        Ok(())
    }
    pub fn energy_fallback(&self) -> bool {
        self.energy
    }
    pub fn speaking(&self) -> bool {
        self.speech
    }
    pub async fn feed(&mut self, data: &[u8]) -> Result<Vec<String>> {
        self.valid()?;
        ensure!(data.len() % 2 == 0 && data.len() <= 45 * 32000);
        self.pending.extend(data);
        let mut results = vec![];
        while self.pending.len() >= 1024 {
            let frame: Vec<_> = self.pending.drain(..1024).collect();
            let mut score = None;
            if !self.energy {
                if let Ok((m, _)) = self
                    .models
                    .request(Kind::Vad, json!({"reset":self.first}), &frame)
                    .await
                {
                    score = m["scores"][0].as_f64();
                }
                self.valid()?;
                self.energy = score.is_none();
                self.first = false;
            }
            let (value, (start, end, required)) = if let Some(p) = score {
                (p, self.gate.silero)
            } else {
                let rms = (frame
                    .chunks_exact(2)
                    .map(|p| (i16::from_le_bytes([p[0], p[1]]) as f64 / 32768.).powi(2))
                    .sum::<f64>()
                    / 512.)
                    .sqrt();
                (rms, self.gate.energy)
            };
            if !self.speech {
                self.onset = if value >= start { self.onset + 512 } else { 0 };
                if self.audio.len() > self.gate.pre {
                    self.audio.drain(..self.audio.len() - self.gate.pre);
                }
                self.speech = self.onset >= required.max(1);
            }
            self.audio.extend_from_slice(&frame);
            if !self.speech {
                continue;
            }
            if value < end {
                self.silence += 512;
            } else {
                self.silence = 0;
                self.checked = false;
            }
            let size = self.audio.len();
            if size >= self.next_prefix && self.prefix.as_ref().is_none_or(|t| t.is_finished()) {
                let models = self.models.clone();
                let a = self.audio.clone();
                let token = self.epoch.clone();
                self.next_prefix += 16 * 32000;
                self.prefix = Some(tokio::spawn(async move {
                    tokio::select! {biased;_=token.cancelled()=>{},_=models.request(Kind::Stt,json!({"op":"prefix"}),&a)=>{}}
                }));
            }
            let tail = size.saturating_sub(self.silence.saturating_sub(self.gate.post) * 2);
            let mut finish = size >= 45 * 32000 || self.silence >= 40000;
            if !finish
                && !self.checked
                && self.silence
                    >= if self.energy {
                        self.gate.fallback
                    } else {
                        self.gate.end
                    }
            {
                self.checked = true;
                finish = self
                    .models
                    .request(Kind::Turn, json!({}), &self.audio[..tail])
                    .await
                    .is_ok_and(|(m, _)| m["complete"] == true);
                self.valid()?;
            }
            if finish {
                if let Some(t) = self.prefix.take() {
                    let _ = t.await;
                }
                self.valid()?;
                let (m, _) = self
                    .models
                    .request(Kind::Stt, json!({}), &self.audio[..tail])
                    .await?;
                self.valid()?;
                if let Some(text) = m["text"].as_str().filter(|s| !s.is_empty()) {
                    results.push(text.to_string())
                }
                self.audio.clear();
                self.speech = false;
                self.onset = 0;
                self.silence = 0;
                self.checked = false;
                self.next_prefix = 28 * 32000;
            }
        }
        Ok(results)
    }
    pub async fn submit(
        &mut self,
        core: &Arc<Core>,
        session: &str,
        data: &[u8],
    ) -> Result<Vec<Value>> {
        ensure!(Arc::ptr_eq(&self.models, &core.models));
        let mut replies = vec![];
        for message in self.feed(data).await? {
            self.valid()?;
            replies.push(
                core.chat(
                    Chat {
                        session_id: session.into(),
                        message,
                        client_message_id: None,
                    },
                    true,
                )
                .await?,
            );
        }
        Ok(replies)
    }
}
fn segments(text: &str) -> Vec<String> {
    fn merge(v: &mut Vec<String>) {
        let n = v.len();
        if n >= 2 && v[n - 1].split_whitespace().count() <= 3 {
            let combined = format!("{} {}", v[n - 2], v[n - 1]);
            if combined.chars().count() <= 112 && combined.split_whitespace().count() <= 18 {
                v.truncate(n - 2);
                v.push(combined);
            }
        }
    }
    let mut out = Vec::new();
    let mut sentence = Vec::new();
    let render = |words: &[&str], out: &mut Vec<String>| {
        let fits = words.len() <= 18 && words.join(" ").chars().count() <= 90;
        let split = if fits {
            ""
        } else if words.iter().any(|w| w.ends_with([';', ':'])) {
            ";:"
        } else {
            ","
        };
        let mut current = vec![];
        let mut parts = vec![];
        for &word in words {
            if !current.is_empty()
                && (current.len() == 18
                    || current.join(" ").chars().count() + 1 + word.chars().count() > 90)
            {
                parts.push(current.join(" "));
                current.clear();
            }
            current.push(word);
            if word.ends_with(|c| split.contains(c)) {
                parts.push(current.join(" "));
                current.clear();
            }
        }
        if !current.is_empty() {
            parts.push(current.join(" "));
        }
        merge(&mut parts);
        out.extend(parts)
    };
    for word in text.split_whitespace() {
        sentence.push(word);
        if word.ends_with(['.', '!', '?', '…', '。', '！', '？']) {
            render(&sentence, &mut out);
            sentence.clear();
        }
    }
    if !sentence.is_empty() {
        render(&sentence, &mut out);
    }
    merge(&mut out);
    out
}
impl Core {
    pub fn subscribe_audio(&self) -> broadcast::Receiver<Audio> {
        self.audio.subscribe()
    }
    pub(crate) async fn speak(
        &self,
        session: &str,
        utterance: &str,
        text: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if self.audio.receiver_count() == 0 {
            return Ok(());
        }
        let settings = self.settings().await?;
        if settings["voice_tts_enabled"] != true {
            return Ok(());
        }
        let epoch = self.models.epoch(Kind::Tts)?;
        let path = std::env::var_os("VOICE_TTS_PRONUNCIATION_DICTIONARY_PATH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| self.config.profile.join("tts-pronunciations.json"));
        let pron = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        let mut lexicon = json!({"NeuroAsist":"Нейро Асист","OpenAI":"Оупен Эй Ай","GitHub":"Гитхаб","YouTube":"Ютуб","Discord":"Дискорд","как-то":"к+ак-то","всё-таки":"вс+ё-т+аки","кто-нибудь":"кт+о-ниб+удь","по-прежнему":"по-пр+ежнему"});
        if let Some(entries) = pron.get("pronunciations").unwrap_or(&pron).as_object() {
            for (key, value) in entries {
                if !key.trim().is_empty() && value.as_str().is_some_and(|s| !s.trim().is_empty()) {
                    lexicon
                        .as_object_mut()
                        .unwrap()
                        .retain(|k, _| k.to_lowercase() != key.trim().to_lowercase());
                    lexicon[key.trim()] = value.clone();
                }
            }
        }
        let mut index = 0;
        let mut emit = |pcm: Vec<u8>| -> Result<()> {
            ensure!(!cancel.is_cancelled() && !epoch.is_cancelled());
            self.audio
                .send(Audio {
                    session: session.into(),
                    utterance: utterance.into(),
                    index,
                    pcm: pcm.into(),
                    cancelled: cancel.clone(),
                    epoch: epoch.clone(),
                })
                .ok()
                .context("audio receiver closed")?;
            index += 1;
            Ok(())
        };
        for segment in segments(text) {
            let run = async {
                let (m, _) = self
                    .models
                    .request(
                        Kind::Accent,
                        json!({"text":segment,"pronunciations":lexicon}),
                        &[],
                    )
                    .await?;
                let options = json!({
                "delivery":true,"model_text":m["model_text"],
                "voice":settings["voice_tts_voice"],"style":settings["voice_tts_style"],
                "expression":settings["voice_tts_expression_level"],"tempo":settings["voice_playback_rate"]
                });
                let (_, pcm) = self.models.request(Kind::Tts, options, &[]).await?;
                emit(pcm)
            };
            tokio::select! {biased;_=cancel.cancelled()=>return Ok(()),_=epoch.cancelled()=>return Ok(()),r=run=>r?};
        }
        Ok(())
    }
}
#[test]
fn segment_unicode() {
    let s = "Привет, мир! ".repeat(50);
    let parts = segments(&s);
    assert!(
        parts
            .iter()
            .all(|v| v.chars().count() <= 112 && v.split_whitespace().count() <= 18)
    );
    assert_eq!(parts.join(" "), s.trim())
}
#[tokio::test]
#[ignore = "requires local model pack and ORT"]
async fn offline_pipeline() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let models = Models::new(temporary.path());
    let mut input = models.input()?;
    assert!(models.input().is_err());
    models.warm(Kind::Turn).await?;
    for name in [
        "complete_question_ru",
        "quiet_ending_ru",
        "short_pause_continuation_ru",
    ] {
        let wav = std::fs::read(format!("../../tests/fixtures/live_audio/{name}.wav"))?;
        let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut results = vec![];
        for chunk in wav[start..].chunks(1500) {
            results.extend(input.feed(chunk).await?);
        }
        results.extend(input.feed(&vec![0; 96000]).await?);
        println!("{name}: {results:?}");
        assert_eq!(results.len(), 1);
        assert!(!input.energy_fallback());
    }
    models.game(Some("voice")).await;
    assert!(input.feed(&[0; 1024]).await.is_err());
    models.game(None).await;
    drop(input);
    let active = models.clone();
    let pending = tokio::spawn(async move { active.warm(Kind::Accent).await });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    models.stop(Kind::Accent, true).await;
    assert!(pending.await?.is_err());
    assert!(models.warm(Kind::Accent).await.is_err());
    models.restore(Kind::Accent);
    let (m, _) = models
        .request(
            Kind::Accent,
            json!({"text":"<ru>Привет!</ru> <en>42 projects.</en>"}),
            &[],
        )
        .await?;
    assert!(m["model_text"].as_str().unwrap().contains("forty-two"));
    let mut partial = 0;
    let (_, tail) = models
        .exchange(
            Kind::Tts,
            json!({"model_text":m["model_text"],"stream":true,"chunk_frames":4}),
            &[],
            |data| {
                partial += data.len();
                Ok(())
            },
        )
        .await?;
    assert!(partial > 0 && !tail.is_empty());
    models.close().await;
    Ok(())
}
