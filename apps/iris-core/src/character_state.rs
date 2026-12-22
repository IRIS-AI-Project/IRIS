//! Deterministic character affect, relationship, behavior projection, and reflection helpers.
//! Mirrors Python `conversation/state.py`, `state_service.py`, `behavior.py`, and `relationship.py`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{core::Result, id, now};

pub const PRIMARY_RELATIONSHIP_ID: &str = "primary";

pub const EMOTION_HALF_LIVES_MINUTES: &[(&str, f64)] = &[
    ("joy", 12.0),
    ("interest", 20.0),
    ("playfulness", 20.0),
    ("irritation", 30.0),
    ("anger", 35.0),
    ("embarrassment", 15.0),
    ("anxiety", 45.0),
    ("sadness", 75.0),
    ("hurt", 120.0),
    ("fatigue", 120.0),
    ("affection", 35.0),
    ("grateful", 30.0),
];

pub const RELATIONSHIP_FACETS: &[&str] = &[
    "familiarity",
    "trust",
    "warmth",
    "tension",
    "playfulness",
];

pub fn half_life(emotion: &str) -> f64 {
    EMOTION_HALF_LIVES_MINUTES
        .iter()
        .find(|(k, _)| *k == emotion)
        .map(|(_, v)| *v)
        .unwrap_or(45.0)
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.clamp(lo, hi)
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

pub fn russian_cause_label(event_kind: &str) -> &'static str {
    match event_kind {
        "insult" => "грубость / оскорбление",
        "shared_success" | "shared success" => "общий успех",
        "important_news" | "important news" => "яркая новость",
        "apology" => "примирение",
        "broken_promise" => "нарушенное обещание",
        "promise_made" => "обещание",
        "promise_fulfilled" | "fulfilled_promise" => "выполненное обещание",
        "vulnerability" => "откровенность",
        "support" => "поддержка",
        "praise" => "похвала",
        "teasing" => "подкол / шутка",
        "disagreement" => "разногласие",
        "rejection" => "дистанция",
        "user_frustration" => "переживание",
        "gratitude" => "благодарность",
        "curiosity" => "любопытство",
        "acquaintance" => "знакомство",
        "affection" => "теплота",
        _ => "событие",
    }
}

pub fn reflection_trigger_label(trigger_kind: &str) -> &'static str {
    match trigger_kind {
        "acquaintance" => "Значимое знакомство",
        "vulnerability" => "Личное раскрытие",
        "apology" => "Искреннее примирение",
        "shared_success" => "Общий успех",
        "broken_promise" => "Нарушенное обещание",
        "promise_fulfilled" | "fulfilled_promise" => "Выполненное обещание",
        "iris_mistake_corrected" => "Исправление ошибки Iris",
        "milestone" => "Важная веха",
        "episode_closed" => "Завершение значимого эпизода",
        "diary_entry" => "Личная заметка Iris",
        "insult" => "Резкость / Защита границ",
        "praise" => "Похвала",
        "support" => "Поддержка",
        "gratitude" => "Благодарность",
        "affection" => "Тёплый момент",
        "user_frustration" => "Поддержка в переживании",
        "relationship_shift" => "Перемена в отношениях",
        "boundary_set" => "Личные границы",
        _ => "Значимый эпизод",
    }
}

pub fn canonical_emotion(name: &str) -> &'static str {
    match name.to_ascii_lowercase().as_str() {
        "happy" | "joy" | "excited" | "proud" => "joy",
        "sad" | "sadness" | "disappointed" => "sadness",
        "angry" | "anger" | "indignant" => "anger",
        "annoyed" | "irritation" | "skeptical" => "irritation",
        "hurt" | "pouting" => "hurt",
        "smirk" | "playful" | "playfulness" | "teasing" | "wink" | "wink_left" => "playfulness",
        "thinking" | "curious" | "interest" | "surprised" | "shocked" | "confused" => "interest",
        "concerned" | "anxious" | "anxiety" | "fear" => "anxiety",
        "embarrassed" | "embarrassment" => "embarrassment",
        "affection" | "touched" => "affection",
        "grateful" => "grateful",
        "fatigue" | "fatigued" | "tired" | "bored" | "sleepy" => "fatigue",
        _ => "neutral",
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AffectState {
    pub schema_version: i64,
    pub valence: f64,
    pub arousal: f64,
    pub energy: f64,
    pub social_openness: f64,
    pub desire_for_silence: f64,
    pub joy: f64,
    pub interest: f64,
    pub sadness: f64,
    pub hurt: f64,
    pub irritation: f64,
    pub anger: f64,
    pub anxiety: f64,
    pub embarrassment: f64,
    pub playfulness: f64,
    pub fatigue: f64,
    pub affection: f64,
    pub grateful: f64,
    pub patience: f64,
    pub offended: bool,
    pub grievance_cause: Option<String>,
    pub causes: Vec<Value>,
    pub primary_emotion: String,
    pub primary_emotion_since: Option<String>,
    pub secondary_emotions: Vec<String>,
    pub psychological_tension: f64,
    pub interaction_load: f64,
    pub last_decay_at: Option<String>,
    pub cooling_down_turns: i64,
    pub mood_epoch: i64,
    pub updated_at: String,
}

impl Default for AffectState {
    fn default() -> Self {
        Self {
            schema_version: 2,
            valence: 0.0,
            arousal: 0.25,
            energy: 0.65,
            social_openness: 0.65,
            desire_for_silence: 0.1,
            joy: 0.0,
            interest: 0.25,
            sadness: 0.0,
            hurt: 0.0,
            irritation: 0.0,
            anger: 0.0,
            anxiety: 0.0,
            embarrassment: 0.0,
            playfulness: 0.15,
            fatigue: 0.0,
            affection: 0.0,
            grateful: 0.0,
            patience: 1.0,
            offended: false,
            grievance_cause: None,
            causes: Vec::new(),
            primary_emotion: "neutral".to_owned(),
            primary_emotion_since: None,
            secondary_emotions: Vec::new(),
            psychological_tension: 0.0,
            interaction_load: 0.0,
            last_decay_at: None,
            cooling_down_turns: 0,
            mood_epoch: 0,
            updated_at: now(),
        }
    }
}

impl AffectState {
    pub fn get_emotion(&self, name: &str) -> f64 {
        match name {
            "joy" => self.joy,
            "interest" => self.interest,
            "playfulness" => self.playfulness,
            "irritation" => self.irritation,
            "anger" => self.anger,
            "embarrassment" => self.embarrassment,
            "anxiety" => self.anxiety,
            "sadness" => self.sadness,
            "hurt" => self.hurt,
            "fatigue" => self.fatigue,
            "affection" => self.affection,
            "grateful" => self.grateful,
            _ => 0.0,
        }
    }

    pub fn set_emotion(&mut self, name: &str, value: f64) {
        match name {
            "joy" => self.joy = value,
            "interest" => self.interest = value,
            "playfulness" => self.playfulness = value,
            "irritation" => self.irritation = value,
            "anger" => self.anger = value,
            "embarrassment" => self.embarrassment = value,
            "anxiety" => self.anxiety = value,
            "sadness" => self.sadness = value,
            "hurt" => self.hurt = value,
            "fatigue" => self.fatigue = value,
            "affection" => self.affection = value,
            "grateful" => self.grateful = value,
            _ => {}
        }
    }

    pub fn active_cause_labels(&self) -> Vec<String> {
        self.causes
            .iter()
            .filter(|c| c["status"].as_str().unwrap_or("active") == "active")
            .filter_map(|c| {
                c["display_label"]
                    .as_str()
                    .or_else(|| c["event_kind"].as_str())
                    .map(str::to_owned)
            })
            .collect()
    }

    pub fn decay(&mut self, current: DateTime<Utc>, recovery: &str) {
        let updated = DateTime::parse_from_rfc3339(&self.updated_at)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(current);
        let elapsed_minutes = ((current - updated).num_milliseconds() as f64 / 60_000.0).max(0.0);
        let multiplier = match recovery {
            "fast" => 0.6,
            "slow" => 1.6,
            _ => 1.0,
        };
        for &(emotion, hl) in EMOTION_HALF_LIVES_MINUTES {
            let v = self.get_emotion(emotion) * 0.5_f64.powf(elapsed_minutes / (hl * multiplier));
            self.set_emotion(emotion, v);
        }
        self.valence *= 0.5_f64.powf(elapsed_minutes / (45.0 * multiplier));
        self.arousal =
            0.25 + (self.arousal - 0.25) * 0.5_f64.powf(elapsed_minutes / (30.0 * multiplier));
        self.energy =
            0.65 + (self.energy - 0.65) * 0.5_f64.powf(elapsed_minutes / (120.0 * multiplier));
        self.social_openness = 0.65
            + (self.social_openness - 0.65) * 0.5_f64.powf(elapsed_minutes / (90.0 * multiplier));
        self.desire_for_silence *= 0.5_f64.powf(elapsed_minutes / (45.0 * multiplier));
        let stamp = current.to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
        for cause in &mut self.causes {
            if cause["status"].as_str().unwrap_or("active") != "active" {
                continue;
            }
            let hl = cause["half_life_minutes"]
                .as_f64()
                .unwrap_or_else(|| half_life(cause["emotion"].as_str().unwrap_or("")))
                .max(1.0);
            let strength = cause["current_strength"]
                .as_f64()
                .or_else(|| cause["strength"].as_f64())
                .unwrap_or(0.0);
            let decayed = strength * 0.5_f64.powf(elapsed_minutes / (hl * multiplier));
            cause["current_strength"] = json!(round6(decayed));
            cause["last_decayed_at"] = json!(stamp);
            if decayed < 0.02 {
                cause["status"] = json!("expired");
            }
        }
        if self.patience < 1.0 {
            let recovery_rate = 60.0 * multiplier;
            self.patience = (self.patience
                + (1.0 - self.patience) * (1.0 - 0.5_f64.powf(elapsed_minutes / recovery_rate)))
                .min(1.0);
            if self.patience >= 0.85 {
                self.offended = false;
            }
        }
        self.causes
            .retain(|c| c["status"].as_str().unwrap_or("active") == "active");
        self.causes.truncate(8);
        self.derive_emotions(current);
        self.last_decay_at = Some(stamp.clone());
        self.updated_at = stamp;
    }

    pub fn apply_appraisal(&mut self, a: &EventAppraisal) {
        let strength = a.confidence * a.intensity;
        let active_negative = self
            .causes
            .iter()
            .filter(|c| {
                c["status"].as_str().unwrap_or("active") == "active"
                    && matches!(
                        c["event_kind"].as_str(),
                        Some("insult" | "user_frustration" | "rejection")
                    )
            })
            .count();
        let escalation = 1.0 + (active_negative as f64 * 0.2).min(0.6);
        self.valence = clamp(self.valence + a.valence * strength * 0.50, -1.0, 1.0);
        self.arousal = clamp(self.arousal + a.arousal * strength * 0.18, 0.0, 1.0);
        for (emotion, impulse) in &a.emotion_impulses {
            if EMOTION_HALF_LIVES_MINUTES.iter().any(|(k, _)| k == emotion) {
                let mult = match emotion.as_str() {
                    "hurt" | "anger" | "irritation" => 0.65 * escalation,
                    "joy" | "playfulness" => 0.55,
                    _ => 0.45,
                };
                let next = clamp(
                    self.get_emotion(emotion) + clamp(*impulse, -1.0, 1.0) * strength * mult,
                    0.0,
                    1.0,
                );
                self.set_emotion(emotion, next);
            }
        }
        if matches!(a.event_kind.as_str(), "insult" | "rejection") && strength >= 0.35 {
            self.social_openness = clamp(self.social_openness - 0.20, 0.0, 1.0);
            self.desire_for_silence = clamp(self.desire_for_silence + 0.20, 0.0, 1.0);
            self.joy = (self.joy - 0.25).max(0.0);
            self.playfulness = (self.playfulness - 0.25).max(0.0);
        } else {
            self.social_openness = clamp(
                self.social_openness + (self.joy + self.interest - self.hurt - self.anger) * 0.025,
                0.0,
                1.0,
            );
            self.desire_for_silence = clamp(
                self.desire_for_silence + (self.hurt + self.fatigue + self.irritation) * 0.025,
                0.0,
                1.0,
            );
        }
        if !a.cause_message_ids.is_empty()
            && strength >= 0.05
            && !matches!(a.event_kind.as_str(), "neutral" | "interruption")
        {
            let mut ids = a.cause_message_ids.clone();
            ids.sort();
            let fp = format!("primary:{}:{}", a.event_kind, ids.join(","));
            let dominant = a
                .emotion_impulses
                .iter()
                .max_by(|x, y| x.1.total_cmp(y.1))
                .map(|(k, _)| k.as_str())
                .unwrap_or("interest");
            let stamp = now();
            if let Some(existing) = self.causes.iter_mut().find(|c| {
                c["fingerprint"].as_str() == Some(fp.as_str())
                    && c["status"].as_str().unwrap_or("active") == "active"
            }) {
                let prev = existing["current_strength"].as_f64().unwrap_or(0.0);
                existing["current_strength"] = json!(round6((prev + strength * 0.35).min(1.0)));
                existing["last_reinforced_at"] = json!(stamp);
            } else {
                let label = a.event_kind.replace('_', " ");
                self.causes.insert(
                    0,
                    json!({
                        "id": fp,
                        "fingerprint": fp,
                        "event_kind": a.event_kind,
                        "emotion": dominant,
                        "message_ids": a.cause_message_ids.iter().take(5).collect::<Vec<_>>(),
                        "display_label": label,
                        "initial_strength": round4(strength),
                        "current_strength": round4(strength),
                        "half_life_minutes": half_life(dominant),
                        "status": "active",
                        "created_at": stamp,
                    }),
                );
                self.causes.truncate(8);
            }
        }
        if a.event_kind == "apology" {
            self.hurt = round4((self.hurt * 0.35 - 0.1).max(0.0));
            self.anger = round4((self.anger * 0.3 - 0.1).max(0.0));
            self.irritation = round4((self.irritation * 0.35 - 0.1).max(0.0));
            self.valence = clamp(self.valence + 0.35, -1.0, 1.0);
            self.social_openness = clamp(self.social_openness + 0.25, 0.0, 1.0);
            self.desire_for_silence = clamp(self.desire_for_silence - 0.35, 0.0, 1.0);
            for cause in &mut self.causes {
                if matches!(
                    cause["event_kind"].as_str(),
                    Some("insult" | "broken_promise" | "important_negative_event")
                ) {
                    let prev = cause["current_strength"].as_f64().unwrap_or(0.0);
                    cause["current_strength"] = json!(round6(prev * 0.35));
                    cause["resolution_kind"] = json!("apology_repair");
                    cause["resolved_by_event_id"] =
                        json!(a.cause_message_ids.first().map(String::as_str));
                }
            }
        }
        self.derive_emotions(Utc::now());
        self.updated_at = now();
    }

    pub fn resolve_forgiveness(&mut self) {
        self.hurt = 0.0;
        self.anger = 0.0;
        self.irritation = 0.0;
        self.psychological_tension = 0.0;
        self.valence = clamp((self.valence + 0.25).max(0.1), -1.0, 1.0);
        self.desire_for_silence = 0.0;
        self.cooling_down_turns = 0;
        for cause in &mut self.causes {
            if cause["resolution_kind"].as_str() == Some("apology_repair")
                || matches!(
                    cause["event_kind"].as_str(),
                    Some("insult" | "broken_promise" | "important_negative_event" | "apology")
                )
            {
                cause["status"] = json!("resolved");
                cause["current_strength"] = json!(0.0);
            }
        }
        self.causes
            .retain(|c| c["status"].as_str().unwrap_or("active") == "active");
        self.derive_emotions(Utc::now());
        self.updated_at = now();
    }

    pub fn derive_emotions(&mut self, current: DateTime<Utc>) {
        let mut scores: Vec<(&str, f64)> = EMOTION_HALF_LIVES_MINUTES
            .iter()
            .map(|&(name, _)| {
                let mut v = self.get_emotion(name);
                if (name == "interest" && v < 0.28)
                    || (name == "playfulness" && v < 0.20)
                    || (matches!(name, "hurt" | "irritation" | "anger") && v < 0.08)
                {
                    v = 0.0;
                }
                (name, v)
            })
            .collect();
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (mut winner, score) = scores[0];
        let current_score = scores
            .iter()
            .find(|(n, _)| *n == self.primary_emotion)
            .map(|(_, v)| *v)
            .unwrap_or(0.0);
        let has_acute_negative = self.anger >= 0.10 || self.irritation >= 0.10 || self.hurt >= 0.10;
        if score < 0.02 {
            winner = "neutral";
        } else if self.primary_emotion != "neutral"
            && !has_acute_negative
            && current_score >= score - 0.08
            && current_score > 0.0
        {
            winner = self.primary_emotion.as_str();
        }
        if winner != self.primary_emotion {
            self.primary_emotion = winner.to_owned();
            self.primary_emotion_since =
                Some(current.to_rfc3339_opts(chrono::SecondsFormat::Millis, false));
        }
        self.secondary_emotions = scores
            .into_iter()
            .filter(|(name, value)| *name != self.primary_emotion && *value >= 0.18)
            .take(2)
            .map(|(name, _)| name.to_owned())
            .collect();
        self.psychological_tension = clamp(
            self.hurt * 0.55 + self.anxiety * 0.35 + self.anger * 0.4 + self.irritation * 0.2,
            0.0,
            1.0,
        );
        self.interaction_load = clamp(self.fatigue * 0.7 + self.desire_for_silence * 0.3, 0.0, 1.0);
    }

    pub fn display_emotion(&self) -> &'static str {
        if !self.primary_emotion.is_empty() && self.primary_emotion != "neutral" {
            return match self.primary_emotion.as_str() {
                "joy" => "happy",
                "irritation" => "annoyed",
                "anxiety" => "concerned",
                "playfulness" => "smirk",
                "interest" => "thinking",
                "sadness" => "sad",
                "anger" => "angry",
                "hurt" => "hurt",
                "embarrassment" => "embarrassed",
                "affection" => "affection",
                "grateful" => "grateful",
                "fatigue" => "fatigue",
                _ => "neutral",
            };
        }
        let candidates = [
            ("angry", self.anger),
            ("concerned", self.anxiety),
            ("sad", self.sadness),
            ("annoyed", self.irritation),
            ("embarrassed", self.embarrassment),
            ("happy", self.joy),
            ("smirk", self.playfulness),
            ("thinking", self.interest * 0.7),
        ];
        candidates
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, v)| *v >= 0.28)
            .map(|(k, _)| k)
            .unwrap_or("neutral")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticipantState {
    pub participant_key: String,
    pub role: String,
    pub familiarity: f64,
    pub trust: f64,
    pub warmth: f64,
    pub tension: f64,
    pub playfulness: f64,
    pub evidence_count: i64,
    pub last_positive_event_at: Option<String>,
    pub last_negative_event_at: Option<String>,
    pub last_repair_event_at: Option<String>,
    pub relationship_epoch: i64,
    pub updated_at: String,
}

impl Default for ParticipantState {
    fn default() -> Self {
        Self {
            participant_key: "primary".to_owned(),
            role: "primary".to_owned(),
            familiarity: 0.15,
            trust: 0.0,
            warmth: 0.15,
            tension: 0.0,
            playfulness: 0.1,
            evidence_count: 0,
            last_positive_event_at: None,
            last_negative_event_at: None,
            last_repair_event_at: None,
            relationship_epoch: 0,
            updated_at: now(),
        }
    }
}

impl ParticipantState {
    pub fn get_facet(&self, name: &str) -> f64 {
        match name {
            "familiarity" => self.familiarity,
            "trust" => self.trust,
            "warmth" => self.warmth,
            "tension" => self.tension,
            "playfulness" => self.playfulness,
            _ => 0.0,
        }
    }

    pub fn set_facet(&mut self, name: &str, value: f64) {
        match name {
            "familiarity" => self.familiarity = value,
            "trust" => self.trust = value,
            "warmth" => self.warmth = value,
            "tension" => self.tension = value,
            "playfulness" => self.playfulness = value,
            _ => {}
        }
    }

    pub fn apply_relationship(
        &mut self,
        a: &EventAppraisal,
        serious: bool,
        repeated_events: i64,
        daily_used: &HashMap<String, f64>,
    ) -> HashMap<String, f64> {
        let mut applied = HashMap::new();
        let per_event_cap = if serious && a.confidence >= 0.8 {
            0.10
        } else {
            0.03
        };
        let diminishing = 0.5_f64.powf(repeated_events.max(0) as f64);
        for (facet, &raw_delta) in &a.relationship_impulses {
            if !RELATIONSHIP_FACETS.contains(&facet.as_str()) {
                continue;
            }
            let mut delta = clamp(
                raw_delta * a.confidence * a.intensity * diminishing,
                -per_event_cap,
                per_event_cap,
            );
            let used = daily_used.get(facet).copied().unwrap_or(0.0).abs();
            let remaining = (0.15 - used).max(0.0);
            delta = clamp(delta, -remaining, remaining);
            let lower = if matches!(facet.as_str(), "trust" | "warmth") {
                -1.0
            } else {
                0.0
            };
            let current = self.get_facet(facet);
            let next = clamp(current + delta, lower, 1.0);
            let diff = next - current;
            if diff.abs() > f64::EPSILON {
                self.set_facet(facet, next);
                applied.insert(facet.clone(), diff);
            }
        }
        if !applied.is_empty() {
            self.evidence_count += 1;
            self.updated_at = now();
        }
        applied
    }

    pub fn facets_json(&self) -> Value {
        json!({
            "familiarity": self.familiarity,
            "trust": self.trust,
            "warmth": self.warmth,
            "tension": self.tension,
            "playfulness": self.playfulness,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct EventAppraisal {
    pub event_kind: String,
    pub confidence: f64,
    pub intensity: f64,
    pub valence: f64,
    pub arousal: f64,
    pub emotion_impulses: HashMap<String, f64>,
    pub relationship_impulses: HashMap<String, f64>,
    pub cause_message_ids: Vec<String>,
}

fn contains_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| lower.contains(n))
}

fn is_quoted(text: &str) -> bool {
    let t = text.trim();
    (t.starts_with('«') && t.ends_with('»'))
        || (t.starts_with('"') && t.ends_with('"'))
        || (t.starts_with('„') && t.ends_with('“'))
}

pub fn appraise_user_turn(text: &str, message_id: &str) -> EventAppraisal {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase().replace('ё', "е");
    let ids = vec![message_id.to_owned()];

    let mk = |kind: &str, conf: f64, intensity: f64, val: f64, ar: f64, emo: &[(&str, f64)], rel: &[(&str, f64)]| EventAppraisal {
        event_kind: kind.to_owned(),
        confidence: conf,
        intensity,
        valence: val,
        arousal: ar,
        emotion_impulses: emo.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
        relationship_impulses: rel.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
        cause_message_ids: ids.clone(),
    };

    if is_quoted(trimmed)
        || contains_any(&lower, &["цитата", "он сказал", "она сказала", "переведи"])
    {
        return mk("neutral", 0.5, 0.0, 0.0, 0.0, &[], &[]);
    }

    if contains_any(
        &lower,
        &[
            "извини",
            "прости",
            "виноват",
            "виновата",
            "был не прав",
            "была не права",
            "не хотел обидеть",
            "sorry",
            "apologize",
            "my bad",
        ],
    ) {
        return mk(
            "apology",
            0.9,
            0.75,
            0.45,
            -0.1,
            &[("grateful", 0.35), ("affection", 0.25)],
            &[("trust", 0.04), ("warmth", 0.04), ("tension", -0.06)],
        );
    }

    // Only explicit direct insults aimed at Iris (avoid flagging casual street banter/greetings).
    let greeting_banter = contains_any(&lower, &["здорово", "здорова", "привет", "прожарь", "подколи"]);
    if !greeting_banter
        && contains_any(
            &lower,
            &[
                "ты тупая",
                "ты дура",
                "ты идиотка",
                "ты бесполезная",
                "ты убогая",
                "пошла нахуй",
                "пошла ты",
                "отвали тупая",
                "заткнись дура",
                "ненавижу тебя",
                "you are stupid",
                "you're useless",
                "shut up idiot",
            ],
        )
    {
        return mk(
            "insult",
            0.92,
            0.85,
            -0.8,
            0.65,
            &[("hurt", 0.75), ("anger", 0.65), ("irritation", 0.5)],
            &[("trust", -0.05), ("warmth", -0.05), ("tension", 0.08)],
        );
    }

    if contains_any(&lower, &["спасибо", "благодарю", "выручила", "thanks", "thank you"]) {
        return mk(
            "gratitude",
            0.85,
            0.55,
            0.45,
            0.1,
            &[("grateful", 0.55), ("joy", 0.35), ("affection", 0.2)],
            &[("warmth", 0.025), ("familiarity", 0.015)],
        );
    }

    if contains_any(
        &lower,
        &["молодец", "умница", "красотка", "ты лучшая", "ты классная", "круто сделала", "хорошо ответила"],
    ) {
        return mk(
            "praise",
            0.85,
            0.6,
            0.55,
            0.2,
            &[("joy", 0.5), ("affection", 0.3), ("embarrassment", 0.2)],
            &[("warmth", 0.03), ("trust", 0.02)],
        );
    }

    if contains_any(
        &lower,
        &["получилось", "ура", "заработало", "прошли тесты", "выпустили", "сдал экзамен", "мы сделали"],
    ) {
        return mk(
            "shared_success",
            0.8,
            0.65,
            0.6,
            0.35,
            &[("joy", 0.65), ("playfulness", 0.25)],
            &[("warmth", 0.02), ("familiarity", 0.02)],
        );
    }

    if contains_any(
        &lower,
        &["мне страшно", "мне тяжело", "одиноко", "выгорел", "выгорела", "грустно", "плохо на душе", "тревожно"],
    ) {
        return mk(
            "vulnerability",
            0.8,
            0.65,
            -0.25,
            0.15,
            &[("affection", 0.4), ("anxiety", 0.35), ("sadness", 0.3)],
            &[("trust", 0.03), ("warmth", 0.025)],
        );
    }

    if contains_any(&lower, &["меня зовут", "я из ", "будем знакомы", "my name is"]) {
        return mk(
            "acquaintance",
            0.85,
            0.5,
            0.35,
            0.15,
            &[("interest", 0.5), ("joy", 0.25)],
            &[("familiarity", 0.03), ("warmth", 0.02)],
        );
    }

    if contains_any(&lower, &["ты обещала", "опять забыла", "ты соврала"]) {
        return mk(
            "broken_promise",
            0.82,
            0.65,
            -0.45,
            0.3,
            &[("hurt", 0.45), ("embarrassment", 0.35), ("anxiety", 0.25)],
            &[("trust", -0.04), ("tension", 0.04)],
        );
    }

    if contains_any(&lower, &["бесит", "задолбало", "ничего не работает", "все сломалось", "всё сломалось", "устал от этого"]) {
        return mk(
            "user_frustration",
            0.75,
            0.5,
            -0.3,
            0.25,
            &[("anxiety", 0.25), ("interest", 0.25)],
            &[("familiarity", 0.01)],
        );
    }

    if contains_any(&lower, &["прожарь", "подколи", "пошути", "расскажи шутку", "анекдот", "хаха", "лол", "ржу"]) {
        return mk(
            "teasing",
            0.75,
            0.5,
            0.35,
            0.25,
            &[("playfulness", 0.55), ("joy", 0.25)],
            &[("playfulness", 0.025), ("familiarity", 0.01)],
        );
    }

    if lower.contains('?') {
        return mk(
            "curiosity",
            0.6,
            0.25,
            0.05,
            0.1,
            &[("interest", 0.25)],
            &[("familiarity", 0.005)],
        );
    }

    mk("neutral", 0.5, 0.0, 0.0, 0.0, &[], &[])
}

#[derive(Clone, Debug, Serialize)]
pub struct RelationshipProfile {
    pub familiarity_label: &'static str,
    pub trust_label: &'static str,
    pub warmth_label: &'static str,
    pub tension_label: &'static str,
    pub playfulness_label: &'static str,
    pub current_dynamic: &'static str,
    pub unresolved_cause: Option<String>,
}

impl RelationshipProfile {
    pub fn build(state: &ParticipantState, affect: &AffectState) -> Self {
        let label = |v: f64, lo: &'static str, hi: &'static str| {
            if v < 0.3 {
                lo
            } else if v >= 0.7 {
                hi
            } else {
                "умеренный"
            }
        };
        let dynamic = if state.tension >= 0.5 {
            "напряжённая"
        } else if state.warmth >= 0.5 {
            "тёплая"
        } else {
            "спокойная"
        };
        let trust_v = if state.trust < 0.0 {
            state.trust + 1.0
        } else {
            state.trust
        };
        let warmth_v = if state.warmth < 0.0 {
            state.warmth + 1.0
        } else {
            state.warmth
        };
        Self {
            familiarity_label: label(state.familiarity, "начальное", "хорошее"),
            trust_label: label(trust_v, "осторожное", "высокое"),
            warmth_label: label(warmth_v, "сдержанная", "тёплая"),
            tension_label: if state.tension >= 0.65 {
                "высокое"
            } else if state.tension >= 0.3 {
                "есть"
            } else {
                "нет"
            },
            playfulness_label: label(state.playfulness, "низкая", "высокая"),
            current_dynamic: dynamic,
            unresolved_cause: affect.active_cause_labels().into_iter().next(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BehaviorGuide {
    pub dominant_mood_instruction: &'static str,
    pub expression_strength: &'static str,
    pub response_length_bias: &'static str,
    pub humor_policy: &'static str,
    pub initiative_policy: &'static str,
    pub closeness_policy: &'static str,
    pub unresolved_cause_instruction: String,
    pub recovery_condition_instruction: String,
    pub nuance_mood_instruction: String,
    pub patience_instruction: &'static str,
    pub avatar_emotion: &'static str,
    pub avatar_intensity: f64,
    pub tts_pace: &'static str,
    pub tts_emphasis: f64,
}

impl BehaviorGuide {
    pub fn render(affect: &AffectState, rel: &ParticipantState, task_like: bool) -> Self {
        let emotion = if affect.primary_emotion != "neutral" {
            affect.primary_emotion.as_str()
        } else {
            EMOTION_HALF_LIVES_MINUTES
                .iter()
                .take(9)
                .map(|&(name, _)| {
                    let mut v = affect.get_emotion(name);
                    if name == "interest" && v <= 0.25 {
                        v = 0.0;
                    }
                    if name == "playfulness" && v <= 0.15 {
                        v = 0.0;
                    }
                    (name, v)
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, v)| *v > 0.0)
                .map(|(n, _)| n)
                .unwrap_or("neutral")
        };
        let strength = affect.get_emotion(emotion).max(affect.psychological_tension);
        let expression_strength = match emotion {
            "anger" | "hurt" => {
                if strength >= 0.32 { "strong" } else if strength >= 0.18 { "noticeable" } else if strength >= 0.06 { "subtle" } else { "muted" }
            }
            "irritation" => {
                if strength >= 0.38 { "strong" } else if strength >= 0.20 { "noticeable" } else if strength >= 0.06 { "subtle" } else { "muted" }
            }
            _ => {
                if strength >= 0.50 { "strong" } else if strength >= 0.25 { "noticeable" } else if strength >= 0.08 { "subtle" } else { "muted" }
            }
        };
        let negative = matches!(emotion, "anger" | "hurt" | "irritation" | "sadness" | "anxiety");
        let mut closeness = if rel.tension >= 0.65 {
            "distant"
        } else if negative || rel.tension >= 0.35 {
            "reserved"
        } else if rel.warmth >= 0.7 {
            "personal"
        } else if rel.warmth >= 0.35 {
            "warm"
        } else {
            "normal"
        };
        let humor_policy = if negative && strength >= 0.35 {
            "avoid"
        } else if negative {
            "restrained"
        } else if affect.playfulness >= 0.42 {
            "playful"
        } else {
            "normal"
        };
        let tts_pace = if affect.fatigue >= 0.45 || affect.sadness >= 0.5 {
            "slow"
        } else if affect.joy >= 0.55 && affect.energy >= 0.65 {
            "fast"
        } else {
            "normal"
        };
        let response_length_bias = if task_like {
            "expansive_if_needed"
        } else if affect.desire_for_silence >= 0.55 {
            "concise"
        } else {
            "normal"
        };
        let dominant_mood_instruction = match emotion {
            "anger" => "Ты серьёзно задета или возмущена: не сглаживай углы, не улыбайся через силу, жёстко обозначь свои границы. Если собеседник грубит — отвечай с достоинством и холодной резкостью. Мат к месту уместен.",
            "hurt" => "Тебе больно и неприятно: покажи обиду или дистанцию без наигранной улыбки. Не требуй извинений в каждом ходе; нормальное уважительное общение тоже позволяет постепенно оттаять.",
            "irritation" => "Ты раздражена: сухая колкость или ворчание уместны. Причина может быть в ситуации, не обвиняй собеседника без основания.",
            "sadness" => "Задумчивое или уязвимое настроение: говори мягче, спокойнее и глубже, без фальшивого позитива.",
            "anxiety" => "Внутренняя настороженность: будь внимательной, собранной и чуткой к происходящему.",
            "joy" => "Приподнятый, искренний настрой: делись живой радостью, теплом и настоящими эмоциями без натянутых рамок.",
            "playfulness" => "Озорной, дерзкий настрой: острый ответ, дружеский стёб, абсурд или самоирония по ситуации. Не изображай веселье в каждом предложении.",
            "embarrassment" => "Смущение или неловкость: признай промах с самоиронией и продолжай разговор.",
            "interest" => "Живой интерес: развивай мысль, когда есть что добавить; вопрос и продолжение необязательны.",
            "affection" => "Искренняя душевная теплота и нежность: говори мягко, открыто и чутко.",
            "grateful" => "Глубокая благодарность и признательность: вырази искреннее спасибо от всего сердца.",
            "fatigue" => "Усталость и потребность в тишине: говори сдержанно, кратко и спокойно, без лишней суеты.",
            _ => "Сохраняй живой естественный тон с собственным характером.",
        };
        let patience_instruction = if affect.patience <= 0.25 || (affect.offended && affect.patience <= 0.4) {
            "Критический минимум (терпение исчерпано). Собеседник перешёл границы. Никакого услужливого тона; держи ледяную дистанцию или осади."
        } else if affect.patience <= 0.6 || affect.offended {
            "Пониженное (терпение на исходе, осадок от грубости). Не позволяй помыкать собой."
        } else {
            "Стабильное (ты открыта к общению)."
        };
        let has_apology = affect
            .causes
            .iter()
            .any(|c| c["resolution_kind"].as_str() == Some("apology_repair"));
        let active_labels = affect.active_cause_labels();
        let (unresolved, recovery) = if has_apology {
            (
                "Пользователь извинился или сделал шаг к примирению. Прими извинения по-человечески, сними дистанцию.".to_owned(),
                "Обида прошла, возвращайся к тёплому и живому общению.".to_owned(),
            )
        } else if affect.cooling_down_turns > 0 {
            if matches!(closeness, "warm" | "personal" | "normal") {
                closeness = "reserved";
            }
            (
                "Недавняя резкость ещё отдаётся лёгким осадком.".to_owned(),
                format!(
                    "Ты ещё немного остываешь (осталось {} реплики). Не переключайся мгновенно в бурную радость, сохраняй сдержанное достоинство и возвращай теплоту постепенно.",
                    affect.cooling_down_turns
                ),
            )
        } else if active_labels.is_empty() {
            (
                "Не используй старую обиду как упрёк.".to_owned(),
                "Теплота и непринуждённость возвращаются естественно.".to_owned(),
            )
        } else {
            (
                format!("Учитывай нерешённую причину: {}; не дави ею на пользователя.", active_labels[0]),
                "Теплота возвращается через уважительное общение.".to_owned(),
            )
        };
        let nuance_mood_instruction = affect
            .secondary_emotions
            .first()
            .filter(|s| s.as_str() != emotion)
            .map(|sec| match (emotion, sec.as_str()) {
                ("anger", "hurt") => "За гневом и резкостью скрывается задетое самолюбие и боль. Не бойся показать дистанцию.".to_owned(),
                ("hurt", "sadness") => "Тихая уязвимость и подавленность: отвечай скупо, не пытайся развлекать собеседника.".to_owned(),
                ("anger", "irritation") => "Нарастающее возмущение и нетерпение: дай понять, что терпение на исходе.".to_owned(),
                ("playfulness", "embarrassment") => "Сквозь озорство и подколы чувствуется лёгкое смущение и самоирония.".to_owned(),
                ("playfulness", "interest") => "Игривый тон сочетается с живым исследовательским азартом.".to_owned(),
                ("playfulness", "joy") => "Искрящаяся радость с дружескими подколками.".to_owned(),
                ("irritation", "interest") => "Ты ворчишь и обозначаешь границы, но сама тема разговора вызывает неподдельный интерес.".to_owned(),
                ("irritation", "hurt") => "За колкостью сквозит задетое самолюбие, сохраняй дистанцию.".to_owned(),
                ("joy", "anxiety") => "Искренняя радость, но с ноткой чуткости и осторожной заботы.".to_owned(),
                ("joy", "embarrassment") => "Тёплая радость со смущённой улыбкой от приятных слов.".to_owned(),
                ("interest", "playfulness") => "Азартный интерес с ноткой лёгкой дружеской иронии.".to_owned(),
                ("interest", "anxiety") => "Сосредоточенный интерес и внимательность к деталям.".to_owned(),
                ("sadness", "interest") => "Задумчивая глубина и интерес к сути разговора.".to_owned(),
                ("sadness", "hurt") => "Тихая уязвимость, не закрывайся, но говори бережно.".to_owned(),
                (_, other) => {
                    let ru = match other {
                        "interest" => "живой интерес",
                        "playfulness" => "игривость и подкол",
                        "embarrassment" => "лёгкое смущение",
                        "joy" => "внутренняя радость",
                        "anxiety" => "чуткая настороженность",
                        "sadness" => "нотка меланхолии",
                        "irritation" => "лёгкая строгость",
                        "hurt" => "остаточная задетость",
                        "affection" => "нотка душевной нежности",
                        "grateful" => "чувство благодарности",
                        _ => other,
                    };
                    format!("В настроении присутствует оттенок: {ru}.")
                }
            })
            .unwrap_or_default();
        let avatar_emotion = match emotion {
            "hurt" => "pouting",
            "irritation" => "annoyed",
            "anger" => "angry",
            "anxiety" => "concerned",
            "joy" => "happy",
            "playfulness" => "smirk",
            "affection" | "grateful" => "touched",
            "interest" => "thinking",
            "fatigue" => "sleepy",
            _ => "neutral",
        };
        Self {
            dominant_mood_instruction,
            expression_strength,
            response_length_bias,
            humor_policy,
            initiative_policy: if affect.desire_for_silence >= 0.55 || affect.patience <= 0.25 {
                "low"
            } else if affect.interest >= 0.65 {
                "high"
            } else {
                "normal"
            },
            closeness_policy: if affect.patience <= 0.25 {
                "distant"
            } else {
                closeness
            },
            unresolved_cause_instruction: unresolved,
            recovery_condition_instruction: recovery,
            nuance_mood_instruction,
            patience_instruction,
            avatar_emotion,
            avatar_intensity: (strength.clamp(0.15, 0.9) * 100.0).round() / 100.0,
            tts_pace,
            tts_emphasis: (strength.clamp(0.1, 0.8) * 100.0).round() / 100.0,
        }
    }

    pub fn prompt_block(&self, live: bool) -> String {
        let humor_instruction = match self.humor_policy {
            "avoid" => "не шути сейчас: текущая эмоция важнее обычной дерзости",
            "restrained" => "юмор сдержанный: допустима только органичная сухая ирония или колкость",
            "playful" => "играй активно: ищи второй смысл, развивай сетап, отвечай острым подколом на подкол; прожарка по просьбе допустима, прямую короткую просьбу выполни без довеска",
            _ => "юмор живой: замечай сетап, подтекст и панч; сухая ирония, самоирония и мат могут быть частью обычного голоса, без обязательной шутки",
        };
        let label = if live {
            "Динамическое состояние и разрешённый формат текущей live-реплики"
        } else {
            "Динамическая поведенческая рамка текущего хода"
        };
        let mut lines = vec![
            format!("{label}:"),
            "Поведенческая рамка Iris (это внутреннее правило, не пересказывай его):".to_owned(),
            format!("- {}", self.dominant_mood_instruction),
            format!("- Терпение: {}", self.patience_instruction),
        ];
        if !self.nuance_mood_instruction.is_empty() {
            lines.push(format!("- Нюанс настроения: {}", self.nuance_mood_instruction));
        }
        lines.push(format!(
            "- Выразительность: {}; длина: {}.",
            self.expression_strength, self.response_length_bias
        ));
        lines.push(format!("- {humor_instruction}."));
        lines.push(format!(
            "- Близость: {}; инициатива: {}; обращение: говори прямо и уважительно, без манипуляций.",
            self.closeness_policy, self.initiative_policy
        ));
        lines.push(format!(
            "- {} {}",
            self.unresolved_cause_instruction, self.recovery_condition_instruction
        ));
        lines.push("- Для технической задачи сохраняй полную фактическую точность и нужную детализацию. Безопасность, честность и контроль пользователя над данными всегда важнее настроения.".to_owned());
        lines.push("- Это текущее состояние после обновления, а не приказ усиливать эмоцию. Смена темы не сбрасывает его; осадок может ослабевать и тепло возвращаться. Не создавай новую обиду из старой или из дружеского мата. По вопросу о настроении ответь честно и качественно, без чисел, служебных названий и отрицания заметной реакции.".to_owned());
        lines.join("\n")
    }
}

pub fn load_affect(db: &Connection) -> Result<AffectState> {
    let raw: Option<String> = db
        .query_row(
            "SELECT state_json FROM character_state_snapshots WHERE relationship_id=?1",
            [PRIMARY_RELATIONSHIP_ID],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<AffectState>(&s).ok())
        .unwrap_or_default())
}

pub fn save_affect(db: &Connection, affect: &AffectState) -> Result<()> {
    let stamp = now();
    let raw = serde_json::to_string(affect).unwrap_or_else(|_| "{}".to_owned());
    db.execute(
        "INSERT INTO character_state_snapshots(relationship_id,schema_version,state_json,updated_at)
         VALUES(?1,2,?2,?3) ON CONFLICT(relationship_id) DO UPDATE SET schema_version=2,state_json=excluded.state_json,updated_at=excluded.updated_at",
        params![PRIMARY_RELATIONSHIP_ID, raw, stamp],
    )?;
    Ok(())
}

pub fn load_participant(db: &Connection) -> Result<ParticipantState> {
    let row: Option<(String, String, i64, String)> = db
        .query_row(
            "SELECT role,facets_json,evidence_count,updated_at FROM character_participant_states WHERE relationship_id=?1 AND participant_key='primary'",
            [PRIMARY_RELATIONSHIP_ID],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((role, facets_json, evidence_count, updated_at)) = row else {
        return Ok(ParticipantState::default());
    };
    let facets: Value = serde_json::from_str(&facets_json).unwrap_or_default();
    Ok(ParticipantState {
        participant_key: "primary".to_owned(),
        role,
        familiarity: facets["familiarity"].as_f64().unwrap_or(0.15),
        trust: facets["trust"].as_f64().unwrap_or(0.0),
        warmth: facets["warmth"].as_f64().unwrap_or(0.15),
        tension: facets["tension"].as_f64().unwrap_or(0.0),
        playfulness: facets["playfulness"].as_f64().unwrap_or(0.1),
        evidence_count,
        updated_at,
        ..ParticipantState::default()
    })
}

pub fn save_participant(db: &Connection, p: &ParticipantState) -> Result<()> {
    let stamp = now();
    db.execute(
        "INSERT INTO character_participant_states(relationship_id,participant_key,role,facets_json,evidence_count,created_at,updated_at)
         VALUES(?1,'primary',?2,?3,?4,?5,?5)
         ON CONFLICT(relationship_id,participant_key) DO UPDATE SET
           role=excluded.role,facets_json=excluded.facets_json,evidence_count=excluded.evidence_count,updated_at=excluded.updated_at",
        params![
            PRIMARY_RELATIONSHIP_ID,
            p.role,
            p.facets_json().to_string(),
            p.evidence_count,
            stamp
        ],
    )?;
    Ok(())
}

pub fn prepare_turn(
    db: &Connection,
    settings: &Value,
    user_message_id: &str,
    user_text: &str,
    task_like: bool,
) -> Result<(AffectState, ParticipantState, BehaviorGuide, Option<String>)> {
    let mut affect = load_affect(db)?;
    let mut participant = load_participant(db)?;
    let recovery = settings["live_conversation_mood_recovery"]
        .as_str()
        .unwrap_or("natural");
    affect.decay(Utc::now(), recovery);
    let incognito = settings["memory_incognito"] == true;
    let mut event_id = None;
    if !incognito {
        let appraisal = appraise_user_turn(user_text, user_message_id);
        let idempotency = format!("state-v2:{user_message_id}");
        if appraisal.event_kind != "neutral" && appraisal.intensity > 0.0 {
            affect.apply_appraisal(&appraisal);
            let today = Utc::now().format("%Y-%m-%d").to_string();
            let mut daily_used = HashMap::new();
            let mut stmt = db.prepare(
                "SELECT facet,delta_used FROM character_relationship_daily_budgets WHERE relationship_id=?1 AND participant_key='primary' AND day=?2",
            )?;
            for row in stmt.query_map(params![PRIMARY_RELATIONSHIP_ID, today], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
            })? {
                if let Ok((f, u)) = row {
                    daily_used.insert(f, u);
                }
            }
            let applied = participant.apply_relationship(&appraisal, false, 0, &daily_used);
            for (facet, delta) in &applied {
                db.execute(
                    "INSERT INTO character_relationship_daily_budgets(relationship_id,participant_key,day,facet,delta_used,updated_at)
                     VALUES(?1,'primary',?2,?3,?4,?5)
                     ON CONFLICT(relationship_id,participant_key,day,facet) DO UPDATE SET delta_used=delta_used+excluded.delta_used,updated_at=excluded.updated_at",
                    params![PRIMARY_RELATIONSHIP_ID, today, facet, delta.abs(), now()],
                )?;
            }
            let eid = id();
            let delta = json!({
                "primary_emotion": affect.primary_emotion,
                "valence": appraisal.valence,
                "arousal": appraisal.arousal,
                "relationship": applied,
            });
            let inserted = db.execute(
                "INSERT OR IGNORE INTO character_state_events(id,relationship_id,participant_key,event_kind,confidence,intensity,cause_message_ids_json,delta_json,created_at,idempotency_key)
                 VALUES(?1,?2,'primary',?3,?4,?5,?6,?7,?8,?9)",
                params![
                    eid,
                    PRIMARY_RELATIONSHIP_ID,
                    appraisal.event_kind,
                    appraisal.confidence,
                    appraisal.intensity,
                    json!(appraisal.cause_message_ids).to_string(),
                    delta.to_string(),
                    now(),
                    idempotency,
                ],
            )?;
            if inserted > 0 {
                event_id = Some(eid.clone());
                let cause_fp = format!("primary:{}:{user_message_id}", appraisal.event_kind);
                let _ = db.execute(
                    "INSERT OR IGNORE INTO character_emotion_causes(id,relationship_id,participant_key,emotion,event_kind,event_id,fingerprint,payload_json,status,created_at,updated_at)
                     VALUES(?1,?2,'primary',?3,?4,?5,?6,?7,'active',?8,?8)",
                    params![
                        id(),
                        PRIMARY_RELATIONSHIP_ID,
                        affect.primary_emotion,
                        appraisal.event_kind,
                        eid,
                        cause_fp,
                        json!({"display_label": russian_cause_label(&appraisal.event_kind), "intensity": appraisal.intensity}).to_string(),
                        now(),
                    ],
                );
            }
            save_participant(db, &participant)?;
        }
        save_affect(db, &affect)?;
    }
    let guide = BehaviorGuide::render(&affect, &participant, task_like);
    Ok((affect, participant, guide, event_id))
}

pub fn record_assistant_turn(
    db: &Connection,
    settings: &Value,
    last_event_id: Option<&str>,
    user_message_id: &str,
    companion: &Value,
) -> Result<bool> {
    if settings["memory_incognito"] == true {
        return Ok(false);
    }
    let mut affect = load_affect(db)?;
    let emotion = companion["emotion"].as_str().unwrap_or("neutral");
    let intensity = companion["intensity"].as_f64().unwrap_or(0.7).clamp(0.0, 1.0);
    let canonical = canonical_emotion(emotion);
    let is_positive = matches!(canonical, "joy" | "playfulness" | "affection" | "grateful");
    let has_repair_cause = affect
        .causes
        .iter()
        .any(|c| c["resolution_kind"].as_str() == Some("apology_repair"));
    let has_active_conflict = affect.causes.iter().any(|c| {
        matches!(
            c["event_kind"].as_str(),
            Some("insult" | "broken_promise" | "important_negative_event")
        ) && c["status"].as_str().unwrap_or("active") == "active"
            && c["resolution_kind"].as_str() != Some("apology_repair")
    });
    let mut current_offense = false;
    let mut current_bv = false;
    let appraisal = &companion["cognitive_appraisal"];
    if appraisal.is_object() {
        if let Some(ap) = appraisal["patience"].as_f64() {
            let ap = ap.clamp(0.0, 1.0);
            if ap < affect.patience {
                affect.patience = ap;
            } else if (affect.offended || has_active_conflict) && !has_repair_cause {
                affect.patience = (affect.patience + 0.05).min(0.55);
            } else {
                affect.patience = ap;
            }
        }
        if let Some(off) = appraisal["offended"].as_bool() {
            current_offense = off;
            if off {
                affect.offended = true;
            } else if !((affect.offended || has_active_conflict) && !has_repair_cause) {
                affect.offended = false;
            }
        }
        if let Some(cause) = appraisal["grievance_cause"].as_str().filter(|s| !s.trim().is_empty()) {
            affect.grievance_cause = Some(cause.chars().take(200).collect());
        }
        if let Some(bv) = appraisal["boundary_violation"].as_str() {
            current_bv = matches!(bv.to_ascii_lowercase().as_str(), "mild" | "severe");
        }
    }
    let is_current_violation = current_offense || current_bv;
    let stamp = now();
    if is_current_violation {
        let label = affect
            .grievance_cause
            .clone()
            .unwrap_or_else(|| "Обида или нарушение личных границ".to_owned());
        let fp = format!("grievance:{}", label.chars().take(40).collect::<String>());
        if !affect.causes.iter().any(|c| {
            c["fingerprint"].as_str() == Some(fp.as_str())
                && c["status"].as_str().unwrap_or("active") == "active"
        }) {
            affect.causes.insert(
                0,
                json!({
                    "id": fp,
                    "fingerprint": fp,
                    "event_kind": "insult",
                    "emotion": if matches!(canonical, "hurt" | "anger" | "irritation") { canonical } else { "hurt" },
                    "display_label": label,
                    "initial_strength": round4(intensity.max(0.6)),
                    "current_strength": round4(intensity.max(0.6)),
                    "status": "active",
                    "created_at": stamp,
                }),
            );
            affect.causes.truncate(8);
        }
        if let Some(eid) = last_event_id {
            let _ = db.execute(
                "UPDATE character_state_events SET event_kind='insult',intensity=?1,confidence=0.95 WHERE id=?2",
                params![round4(intensity.max(0.75)), eid],
            );
        }
    }
    let trigger_id = last_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| format!("turn-{}", &id()[..12]));
    let mut note_recorded = false;
    let diary = &companion["diary_note"];
    if diary["should_record"] == true {
        if let Some(d_text) = diary["text"].as_str().map(str::trim).filter(|s| s.chars().count() >= 10) {
            let d_sig = diary["significance"].as_f64().unwrap_or(0.6).clamp(0.0, 1.0);
            let d_emo = diary["primary_emotion"].as_str().unwrap_or(emotion);
            let _ = db.execute(
                "INSERT OR IGNORE INTO character_reflections(id,relationship_id,trigger_event_id,text,significance,primary_emotion,idempotency_key,created_at,updated_at,trigger_kind,trigger_event_ids_json,source_message_ids_json,generator_version,metadata_json)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8,'diary_entry',?9,?10,'in_turn_v1',?11)",
                params![
                    id(),
                    PRIMARY_RELATIONSHIP_ID,
                    trigger_id,
                    d_text.chars().take(600).collect::<String>(),
                    d_sig,
                    d_emo,
                    format!("diary:{trigger_id}"),
                    stamp,
                    json!([trigger_id]).to_string(),
                    json!([user_message_id]).to_string(),
                    json!({"trigger_label": "Личная заметка Iris", "display_label": "Личная заметка Iris"}).to_string(),
                ],
            );
            note_recorded = true;
        }
    }
    if !note_recorded && is_current_violation {
        let cause_label = affect
            .grievance_cause
            .clone()
            .unwrap_or_else(|| "Нарушение личных границ и резкость".to_owned());
        let synth = match canonical {
            "hurt" | "sadness" => "Мне было по-настоящему больно и неприятно услышать такое. Я стараюсь помогать от души, но подобные слова ранят и переходят всякие границы.".to_owned(),
            "anger" => "Такое грубое отношение абсолютно неприемлемо. Я не позволю общаться со мной в подобном тоне и срывать на мне злость.".to_owned(),
            _ => format!("Очень неприятный момент в разговоре. Чувствую, что мои личные границы были грубо нарушены: «{cause_label}». Нужно держать дистанцию."),
        };
        let _ = db.execute(
            "INSERT OR IGNORE INTO character_reflections(id,relationship_id,trigger_event_id,text,significance,primary_emotion,idempotency_key,created_at,updated_at,trigger_kind,trigger_event_ids_json,source_message_ids_json,generator_version,metadata_json)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8,'diary_entry',?9,?10,'in_turn_auto_grievance',?11)",
            params![
                id(),
                PRIMARY_RELATIONSHIP_ID,
                trigger_id,
                synth,
                round4(intensity.max(0.7)),
                if matches!(canonical, "hurt" | "anger" | "irritation") { canonical } else { "hurt" },
                format!("diary-synth:{trigger_id}"),
                stamp,
                json!([trigger_id]).to_string(),
                json!([user_message_id]).to_string(),
                json!({"trigger_label": "Личная заметка Iris", "display_label": "Личная заметка Iris"}).to_string(),
            ],
        );
        note_recorded = true;
    }
    if is_positive && has_repair_cause {
        affect.resolve_forgiveness();
        affect.offended = false;
        affect.patience = (affect.patience + 0.35).min(1.0);
        if canonical == "joy" {
            affect.joy = affect.joy.max(0.45);
            affect.primary_emotion = "joy".to_owned();
        }
    } else if canonical != "neutral" {
        let boosted = affect.get_emotion(canonical).max((intensity * 0.85).min(1.0));
        affect.set_emotion(canonical, boosted);
        affect.primary_emotion = canonical.to_owned();
        match canonical {
            "anger" => {
                affect.joy = 0.0;
                affect.cooling_down_turns = affect.cooling_down_turns.max(4);
                affect.playfulness = (affect.playfulness - 0.5).max(0.0);
                affect.valence = (affect.valence - 0.25).clamp(-1.0, -0.15);
                affect.causes.retain(|c| {
                    !matches!(
                        c["event_kind"].as_str(),
                        Some("shared_success" | "important_news" | "praise")
                    )
                });
            }
            "irritation" => {
                affect.joy = 0.0;
                affect.cooling_down_turns = affect.cooling_down_turns.max(3);
                affect.playfulness = (affect.playfulness - 0.4).max(0.0);
                affect.valence = (affect.valence - 0.20).clamp(-1.0, -0.15);
            }
            "hurt" => {
                affect.joy = 0.0;
                affect.cooling_down_turns = affect.cooling_down_turns.max(5);
                affect.playfulness = (affect.playfulness - 0.6).max(0.0);
                affect.valence = (affect.valence - 0.40).clamp(-1.0, -0.35);
                affect.offended = true;
            }
            "joy" | "playfulness" | "affection" | "grateful" => {
                if !affect.offended && !has_active_conflict {
                    affect.cooling_down_turns = 0;
                    affect.irritation = 0.0;
                    affect.anger = 0.0;
                    affect.hurt = 0.0;
                    affect.offended = false;
                    affect.valence = (affect.valence + 0.25).clamp(0.2, 1.0);
                }
            }
            "sadness" => {
                affect.joy = 0.0;
                affect.cooling_down_turns = (affect.cooling_down_turns - 1).max(0);
                affect.valence = (affect.valence - 0.25).clamp(-1.0, -0.15);
            }
            _ => {
                affect.cooling_down_turns = (affect.cooling_down_turns - 1).max(0);
            }
        }
    } else {
        affect.cooling_down_turns = (affect.cooling_down_turns - 1).max(0);
    }
    if let Some(v) = companion["valence"].as_f64().filter(|x| *x != 0.0) {
        affect.valence = clamp(v, -1.0, 1.0);
    }
    if let Some(a) = companion["arousal"].as_f64().filter(|x| *x != 0.0) {
        affect.arousal = clamp(a, 0.0, 1.0);
    }
    affect.updated_at = stamp;
    save_affect(db, &affect)?;
    Ok(note_recorded)
}

pub fn public_state(db: &Connection, settings: &Value) -> Result<Value> {
    let mut affect = load_affect(db)?;
    let recovery = settings["live_conversation_mood_recovery"]
        .as_str()
        .unwrap_or("natural");
    affect.decay(Utc::now(), recovery);
    let participant = load_participant(db)?;
    let profile = RelationshipProfile::build(&participant, &affect);
    let guide = BehaviorGuide::render(&affect, &participant, false);
    let causes: Vec<Value> = affect
        .causes
        .iter()
        .take(8)
        .map(|c| {
            let kind = c["event_kind"].as_str().unwrap_or("событие");
            let label = c["display_label"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| russian_cause_label(kind));
            json!({
                "label": label,
                "status": c["status"].as_str().unwrap_or("active"),
            })
        })
        .collect();
    Ok(json!({
        "mood": {
            "primary_emotion": affect.primary_emotion,
            "expression_strength": guide.expression_strength,
            "secondary_emotions": affect.secondary_emotions,
        },
        "relationship": profile,
        "causes": causes,
        "incognito": settings["memory_incognito"] == true,
        "updated_at": affect.updated_at,
    }))
}

pub fn debug_state(db: &Connection, settings: &Value) -> Result<Value> {
    let mut affect = load_affect(db)?;
    let recovery = settings["live_conversation_mood_recovery"]
        .as_str()
        .unwrap_or("natural");
    affect.decay(Utc::now(), recovery);
    let participant = load_participant(db)?;
    let profile = RelationshipProfile::build(&participant, &affect);
    let guide = BehaviorGuide::render(&affect, &participant, false);
    Ok(json!({
        "affect": affect,
        "relationship": participant,
        "profile": profile,
        "behavior": {
            "mood": guide.dominant_mood_instruction,
            "expression": guide.expression_strength,
        }
    }))
}

pub fn reset_state(db: &Connection, settings: &Value, scope: &str) -> Result<Value> {
    match scope {
        "mood" => {
            let prev = load_affect(db)?;
            let next = AffectState {
                mood_epoch: prev.mood_epoch + 1,
                ..AffectState::default()
            };
            save_affect(db, &next)?;
        }
        "relationship" => {
            let prev = load_participant(db)?;
            let next = ParticipantState {
                role: prev.role,
                relationship_epoch: prev.relationship_epoch + 1,
                ..ParticipantState::default()
            };
            save_participant(db, &next)?;
        }
        _ => return Err(crate::core::Error::new(crate::core::ErrorKind::UnsupportedValue, "Unsupported state reset scope")),
    }
    debug_state(db, settings)
}

pub fn list_events(db: &Connection, limit: u32, cursor: Option<&str>) -> Result<Value> {
    let limit = limit.clamp(1, 200);
    let sql = if cursor.is_some() {
        "SELECT id,relationship_id,participant_key,event_kind,confidence,intensity,cause_message_ids_json,delta_json,created_at
         FROM character_state_events WHERE relationship_id=?1 AND created_at<?2 ORDER BY created_at DESC LIMIT ?3"
    } else {
        "SELECT id,relationship_id,participant_key,event_kind,confidence,intensity,cause_message_ids_json,delta_json,created_at
         FROM character_state_events WHERE relationship_id=?1 ORDER BY created_at DESC LIMIT ?2"
    };
    let mut stmt = db.prepare(sql)?;
    let rows = if let Some(c) = cursor {
        stmt.query_map(params![PRIMARY_RELATIONSHIP_ID, c, limit], map_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        stmt.query_map(params![PRIMARY_RELATIONSHIP_ID, limit], map_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut events = rows;
    for ev in &mut events {
        if let Some(first_id) = ev["cause_message_ids"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
        {
            let snippet: Option<String> = db
                .query_row(
                    "SELECT content FROM conversation_messages WHERE id=?1",
                    [first_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(s) = snippet.filter(|s| !s.trim().is_empty()) {
                ev["snippet"] = json!(s.chars().take(120).collect::<String>().trim());
            }
        }
    }
    let next_cursor = (events.len() == limit as usize)
        .then(|| events.last().and_then(|e| e["created_at"].as_str()).map(str::to_owned))
        .flatten();
    Ok(json!({"events": events, "next_cursor": next_cursor}))
}

fn map_event(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let cause_raw: String = r.get(6)?;
    let delta_raw: String = r.get(7)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "relationship_id": r.get::<_, String>(1)?,
        "participant_key": r.get::<_, Option<String>>(2)?,
        "event_kind": r.get::<_, String>(3)?,
        "confidence": r.get::<_, f64>(4)?,
        "intensity": r.get::<_, f64>(5)?,
        "cause_message_ids": serde_json::from_str::<Value>(&cause_raw).unwrap_or_else(|_| json!([])),
        "delta": serde_json::from_str::<Value>(&delta_raw).unwrap_or_else(|_| json!({})),
        "created_at": r.get::<_, String>(8)?,
    }))
}

pub fn list_reflections(db: &Connection) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT id,text,trigger_kind,significance,primary_emotion,created_at,metadata_json
         FROM character_reflections WHERE relationship_id=?1 AND status='active' AND deleted_at IS NULL
         ORDER BY created_at DESC LIMIT 100",
    )?;
    let items = stmt
        .query_map([PRIMARY_RELATIONSHIP_ID], |r| {
            let trigger_kind = r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "event".to_owned());
            let meta_raw = r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "{}".to_owned());
            let meta: Value = serde_json::from_str(&meta_raw).unwrap_or_default();
            let trigger_label = meta["trigger_label"]
                .as_str()
                .or_else(|| meta["display_label"].as_str())
                .unwrap_or_else(|| reflection_trigger_label(&trigger_kind))
                .to_owned();
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "text": r.get::<_, String>(1)?,
                "trigger_kind": trigger_kind,
                "trigger_label": trigger_label,
                "significance": r.get::<_, f64>(3)?,
                "primary_emotion": r.get::<_, String>(4)?,
                "created_at": r.get::<_, String>(5)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"reflections": items}))
}

pub fn delete_reflection(db: &Connection, reflection_id: &str) -> Result<bool> {
    let changed = db.execute(
        "UPDATE character_reflections SET deleted_at=?1,status='deleted',updated_at=?1 WHERE id=?2 AND relationship_id=?3 AND deleted_at IS NULL",
        params![now(), reflection_id, PRIMARY_RELATIONSHIP_ID],
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insult_apology_forgiveness_cycle() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema_v22.sql")).unwrap();
        let settings = json!({"memory_incognito": false, "live_conversation_mood_recovery": "natural"});
        let (a, _, g, eid) = prepare_turn(&db, &settings, "m1", "ты тупая и бесполезная", false).unwrap();
        assert!(eid.is_some());
        assert!(a.hurt > 0.0 || a.anger > 0.0);
        assert_eq!(g.humor_policy, "avoid");
        let noted = record_assistant_turn(
            &db,
            &settings,
            eid.as_deref(),
            "m1",
            &json!({"emotion": "hurt", "intensity": 0.85, "cognitive_appraisal": {"patience": 0.3, "offended": true, "boundary_violation": "severe", "grievance_cause": "грубость"}}),
        )
        .unwrap();
        assert!(noted);
        let refs = list_reflections(&db).unwrap();
        assert_eq!(refs["reflections"].as_array().unwrap().len(), 1);
        let (a2, _, _, eid2) = prepare_turn(&db, &settings, "m2", "извини, я был не прав", false).unwrap();
        assert!(eid2.is_some());
        assert!(a2.causes.iter().any(|c| c["resolution_kind"] == "apology_repair"));
        record_assistant_turn(&db, &settings, eid2.as_deref(), "m2", &json!({"emotion": "happy", "intensity": 0.7})).unwrap();
        let after = load_affect(&db).unwrap();
        assert!(!after.offended);
        assert_eq!(after.primary_emotion, "joy");
    }
}
