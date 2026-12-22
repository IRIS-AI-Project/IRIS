//! Canonical long-term memory policy: slot registry, evidence fingerprinting,
//! suppression matching, lifecycle/freshness, style scoping, clarifications,
//! and resilient local extraction.
//! Mirrors Python `memory/{slots,evidence,signals,lifecycle,temporal}.py`.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{core::Result, id, now};

pub struct SlotPolicy {
    pub slot: &'static str,
    pub cardinality: &'static str,
    pub temporal: &'static str,
    pub ttl_days: Option<i64>,
    pub review_days: Option<f64>,
    pub aliases: &'static str,
}

pub const SLOTS: &[SlotPolicy] = &[
    SlotPolicy { slot: "user.name", cardinality: "single", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "имя пользователя user name кто я" },
    SlotPolicy { slot: "assistant.developer", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "разработчик создатель developer creator Iris" },
    SlotPolicy { slot: "assistant.developer_count", cardinality: "single", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "число количество разработчиков developer count" },
    SlotPolicy { slot: "user.likes_category", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "любимый жанр шутеры game genre likes" },
    SlotPolicy { slot: "user.likes_game", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "любимая игра играет game plays likes" },
    SlotPolicy { slot: "user.preference", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: Some(180.0), aliases: "предпочтение любит нравится preference likes" },
    SlotPolicy { slot: "user.dislike", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "не любит ненавидит избегает dislike hates avoids" },
    SlotPolicy { slot: "user.interest", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "интерес увлечение хобби interest hobby" },
    SlotPolicy { slot: "user.habit", cardinality: "multi", temporal: "period", ttl_days: None, review_days: Some(120.0), aliases: "привычка распорядок routine habit usually" },
    SlotPolicy { slot: "user.note", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "явно запомнить заметка remember note" },
    SlotPolicy { slot: "user.relationship.friend", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "друг друзья friend relationship" },
    SlotPolicy { slot: "user.pet", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "питомец кот кошка собака pet cat dog" },
    SlotPolicy { slot: "user.game_detail", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "детали игры особенности улучшения game features upgrades" },
    SlotPolicy { slot: "user.current_mood", cardinality: "single", temporal: "current", ttl_days: Some(1), review_days: Some(1.0), aliases: "настроение mood сейчас" },
    SlotPolicy { slot: "user.current_activity", cardinality: "single", temporal: "current", ttl_days: Some(1), review_days: Some(1.0), aliases: "занятие activity doing сейчас" },
    SlotPolicy { slot: "user.current_goal", cardinality: "multi", temporal: "current", ttl_days: None, review_days: Some(45.0), aliases: "цель план goal objective сейчас" },
    SlotPolicy { slot: "user.occupation", cardinality: "single", temporal: "current", ttl_days: None, review_days: Some(180.0), aliases: "работа профессия occupation job works as" },
    SlotPolicy { slot: "user.skill", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "навык умеет технология skill knows uses" },
    SlotPolicy { slot: "user.learning", cardinality: "multi", temporal: "current", ttl_days: None, review_days: Some(90.0), aliases: "учится изучает осваивает learning studying" },
    SlotPolicy { slot: "user.project", cardinality: "multi", temporal: "current", ttl_days: None, review_days: Some(60.0), aliases: "проект разрабатывает работает над project working on" },
    SlotPolicy { slot: "user.location", cardinality: "single", temporal: "current", ttl_days: None, review_days: Some(180.0), aliases: "город живет находится location lives city" },
    SlotPolicy { slot: "user.prefers_response_length", cardinality: "single", temporal: "atemporal", ttl_days: None, review_days: Some(120.0), aliases: "длина ответов короткие длинные response length" },
    SlotPolicy { slot: "user.health_constraint", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "здоровье аллергия диагноз ограничение health allergy" },
    SlotPolicy { slot: "user.constraint", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "ограничение constraint restriction" },
    SlotPolicy { slot: "user.family", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "семья мама папа брат сестра жена муж family partner relatives" },
    SlotPolicy { slot: "user.birthday", cardinality: "single", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "день рождения birthday born date" },
    SlotPolicy { slot: "user.age", cardinality: "single", temporal: "current", ttl_days: None, review_days: Some(180.0), aliases: "возраст сколько лет age years old" },
    SlotPolicy { slot: "user.important_date", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "важная дата годовщина anniversary date" },
    SlotPolicy { slot: "user.device", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: Some(365.0), aliases: "устройство компьютер телефон оборудование device hardware phone computer" },
    SlotPolicy { slot: "user.schedule", cardinality: "multi", temporal: "period", ttl_days: None, review_days: Some(60.0), aliases: "расписание график по дням schedule routine" },
    SlotPolicy { slot: "user.personal_fact", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "личный факт повседневная информация personal fact" },
    SlotPolicy { slot: "user.life_event", cardinality: "multi", temporal: "atemporal", ttl_days: None, review_days: None, aliases: "важное событие жизни life event milestone" },
];

pub fn lookup_slot(slot_key: &str) -> Option<&'static SlotPolicy> {
    SLOTS.iter().find(|s| s.slot == slot_key)
}

pub fn canonical_slot(subject: &str, predicate: &str) -> Option<&'static SlotPolicy> {
    let p = predicate.trim().to_lowercase();
    let s = subject.trim().to_lowercase();
    let key = match p.as_str() {
        "assistant.developer" | "developer" if s == "assistant" => "assistant.developer",
        "assistant.developer_count" | "developer_count" if s == "assistant" => "assistant.developer_count",
        "name" | "user_name" | "имя" => "user.name",
        "age" | "возраст" => "user.age",
        "birthday" | "birth_date" | "день_рождения" => "user.birthday",
        "location" | "city" | "lives_in" | "город" => "user.location",
        "occupation" | "job" | "works_as" | "профессия" | "работа" => "user.occupation",
        "skill" | "knows" | "навык" => "user.skill",
        "learning" | "studying" | "изучает" => "user.learning",
        "project" | "working_on" | "проект" => "user.project",
        "pet" | "питомец" => "user.pet",
        "likes_category" | "game_genre" => "user.likes_category",
        "likes_game" | "game" => "user.likes_game",
        "preference" | "likes" | "prefers" => "user.preference",
        "dislike" | "dislikes" | "hates" | "avoids" => "user.dislike",
        "interest" | "hobby" => "user.interest",
        "habit" | "routine" => "user.habit",
        "note" => "user.note",
        "relationship.friend" | "friend" => "user.relationship.friend",
        "family" | "relative" => "user.family",
        "important_date" | "anniversary" => "user.important_date",
        "device" | "hardware" => "user.device",
        "schedule" => "user.schedule",
        "life_event" => "user.life_event",
        "health_constraint" | "health" | "allergy" | "diagnosis" | "medical" => "user.health_constraint",
        "constraint" | "restriction" => "user.constraint",
        "current_goal" | "goal" => "user.current_goal",
        "current_mood" | "mood" => "user.current_mood",
        "current_activity" | "activity" => "user.current_activity",
        "prefers_response_length" | "response_length" => "user.prefers_response_length",
        "personal_fact" | "fact" => "user.personal_fact",
        _ => return None,
    };
    lookup_slot(key)
}

pub fn allowed_kind(kind: &str) -> bool {
    matches!(
        kind,
        "identity"
            | "preference"
            | "relationship"
            | "goal"
            | "constraint"
            | "skill"
            | "interest"
            | "episode"
            | "decision"
            | "correction"
            | "open_loop"
            | "shared_milestone"
            | "fact"
    )
}

const STOP: &[&str] = &[
    "это", "для", "меня", "мне", "мой", "моя", "мои", "есть", "без", "что", "как",
    "очень", "только", "уже", "теперь", "больше", "также", "еще", "the", "and",
    "with", "user", "пользователь", "пользователя",
];
const STOP_PREFIXES: &[&str] = &["любл", "люблю", "предпочит", "нрав", "запомн", "сохран", "пользоват"];

pub fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn evidence_terms(text: &str) -> HashSet<String> {
    normalize(text)
        .split_whitespace()
        .filter(|w| {
            w.chars().count() >= 3
                && !STOP.contains(w)
                && !STOP_PREFIXES.iter().any(|p| w.starts_with(p))
        })
        .map(|w| w.chars().take(6).collect())
        .collect()
}

pub fn digest(source_id: &str, value: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("{source_id}\0{value}").as_bytes());
    format!("{:x}", h.finalize())
}

pub fn units(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut buf = String::new();
    for ch in text.chars() {
        if matches!(ch, '.' | '!' | '?' | ';' | '\n') {
            let trimmed = buf.trim().to_owned();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
            buf.clear();
        } else {
            buf.push(ch);
        }
    }
    let tail = buf.trim().to_owned();
    if !tail.is_empty() {
        parts.push(tail);
    }
    let mut split_more = Vec::new();
    for part in parts {
        let _lower = part.to_lowercase().replace('ё', "е");
        let mut cursor = 0usize;
        let markers = [", а еще ", " а еще ", ", и еще ", " и еще ", ", а также ", " а также ", ", а ", ", но "];
        let mut found_any = false;
        // Split cleanly using char-aligned positions on original lowercase copy.
        let mut remaining = part.as_str();
        while !remaining.is_empty() {
            let rem_low = remaining.to_lowercase().replace('ё', "е");
            let mut best: Option<(usize, usize)> = None;
            for m in markers {
                if let Some(pos) = rem_low.find(m) {
                    if best.is_none_or(|(bp, _)| pos < bp) {
                        best = Some((pos, m.len()));
                    }
                }
            }
            let Some((byte_pos, m_len)) = best else {
                break;
            };
            // Convert char count from rem_low to remaining to stay UTF-8 safe.
            let char_pos = rem_low[..byte_pos].chars().count();
            let char_len = rem_low[byte_pos..byte_pos + m_len].chars().count();
            let left_end = remaining.char_indices().nth(char_pos).map(|(i, _)| i).unwrap_or(remaining.len());
            let right_start = remaining.char_indices().nth(char_pos + char_len).map(|(i, _)| i).unwrap_or(remaining.len());
            let left = remaining[..left_end].trim();
            if !left.is_empty() {
                split_more.push(left.to_owned());
            }
            remaining = &remaining[right_start..];
            found_any = true;
            cursor += 1;
            if cursor > 32 {
                break;
            }
        }
        let rem = remaining.trim();
        if !rem.is_empty() {
            split_more.push(rem.to_owned());
        } else if !found_any && !part.is_empty() {
            split_more.push(part);
        }
    }
    split_more
}

pub fn matching_units(source_text: &str, value: &str) -> Vec<String> {
    let wanted = evidence_terms(value);
    if wanted.is_empty() {
        return Vec::new();
    }
    let scored: Vec<(usize, String)> = units(source_text)
        .into_iter()
        .map(|u| {
            let score = wanted.intersection(&evidence_terms(&u)).count();
            (score, u)
        })
        .collect();
    let best = scored.iter().map(|(s, _)| *s).max().unwrap_or(0);
    if best == 0 {
        return Vec::new();
    }
    scored
        .into_iter()
        .filter(|(s, _)| *s == best)
        .map(|(_, u)| u)
        .collect()
}

pub fn fingerprint(source_id: &str, value: &str, source_text: &str) -> Value {
    let val_digest = digest(source_id, &normalize(value));
    let unit_digests: Vec<String> = matching_units(source_text, value)
        .into_iter()
        .map(|u| digest(source_id, &normalize(&u)))
        .collect();
    let mut term_digests: Vec<String> = evidence_terms(value)
        .into_iter()
        .map(|t| digest(source_id, &t))
        .collect();
    term_digests.sort();
    json!({
        "value": val_digest,
        "units": unit_digests,
        "terms": term_digests,
    })
}

pub fn matches_fingerprint(
    source_id: &str,
    value: &str,
    source_text: &str,
    saved: &Value,
    single: bool,
    derived: bool,
) -> bool {
    if single {
        return true;
    }
    let cand = fingerprint(source_id, value, source_text);
    if cand["value"] == saved["value"] {
        return true;
    }
    let cand_units: HashSet<&str> = cand["units"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let saved_units: HashSet<&str> = saved["units"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let shared_unit = !cand_units.is_disjoint(&saved_units);
    let a: HashSet<&str> = saved["terms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let b: HashSet<&str> = cand["terms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let overlap = a.intersection(&b).count() as f64;
    let similar = if derived {
        overlap / a.len() as f64 >= 0.8
    } else {
        overlap / a.union(&b).count() as f64 >= 0.5
    };
    shared_unit && similar
}

pub fn is_suppressed(
    db: &Connection,
    source_id: &str,
    slot_key: &str,
    value: &str,
    source_text: &str,
    single: bool,
    derived: bool,
) -> Result<bool> {
    let mut stmt = db.prepare(
        "SELECT slot_key,value_digest,fingerprint_json FROM memory_suppressions WHERE source_message_id=?1",
    )?;
    let rows = stmt.query_map([source_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let val_hash = digest(source_id, &normalize(value));
    for row in rows {
        let (s_slot, s_digest, fp_raw) = row?;
        if !slot_key.is_empty() && !s_slot.is_empty() && s_slot != slot_key && !derived {
            continue;
        }
        if s_digest == val_hash {
            return Ok(true);
        }
        let fp: Value = serde_json::from_str(&fp_raw).unwrap_or_default();
        if matches_fingerprint(source_id, value, source_text, &fp, single && s_slot == slot_key, derived) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn redact_secrets(text: &str) -> (String, usize) {
    let mut count = 0usize;
    let mut out_parts = Vec::new();
    for segment in text.split('\n') {
        let lower = segment.to_lowercase();
        let has_secret = ["парол", "password", "код подтверждения", "код из смс", "cvv", "api key", "токен", "sk-"]
            .iter()
            .any(|w| lower.contains(w));
        if has_secret {
            count += 1;
            out_parts.push("[секрет удалён]".to_owned());
        } else {
            out_parts.push(segment.to_owned());
        }
    }
    (out_parts.join("\n"), count)
}

pub fn is_sensitive_text(text: &str) -> bool {
    let l = text.to_lowercase();
    [
        "здоров", "болез", "диагноз", "аллерг", "лекар", "симптом", "врач",
        "диабет", "астм", "адрес", "паспорт", "карта", "банков", "полит",
    ]
    .iter()
    .any(|w| l.contains(w))
}

pub fn is_grounded(source_text: &str, value_text: &str, evidence_text: Option<&str>) -> bool {
    let src_norm = normalize(source_text);
    let val_norm = normalize(value_text);
    if !val_norm.is_empty() && src_norm.contains(&val_norm) {
        return true;
    }
    if let Some(ev) = evidence_text.map(str::trim).filter(|s| !s.is_empty()) {
        let ev_norm = normalize(ev);
        if !ev_norm.is_empty() && src_norm.contains(&ev_norm) {
            return true;
        }
    }
    let val_terms = evidence_terms(value_text);
    let src_terms = evidence_terms(source_text);
    if val_terms.is_empty() {
        return false;
    }
    let overlap = val_terms.intersection(&src_terms).count();
    overlap > 0 && overlap * 2 >= val_terms.len()
}

pub fn freshness(item: &Value) -> Value {
    let confirmed = item["metadata"]["lifecycle"]["last_confirmed_at"]
        .as_str()
        .or_else(|| item["created_at"].as_str());
    let slot = item["slot_key"].as_str().unwrap_or("");
    let Some(horizon) = lookup_slot(slot).and_then(|s| s.review_days) else {
        return json!({"state": "stable", "weight": 1.0, "last_confirmed_at": confirmed});
    };
    let Some(observed_str) = confirmed else {
        return json!({"state": "unverified", "weight": 0.5, "last_confirmed_at": Value::Null});
    };
    let Ok(observed) = DateTime::parse_from_rfc3339(observed_str).map(|d| d.with_timezone(&Utc)) else {
        return json!({"state": "unverified", "weight": 0.5, "last_confirmed_at": Value::Null});
    };
    let age_days = ((Utc::now() - observed).num_seconds() as f64 / 86_400.0).max(0.0);
    let confirmations = item["metadata"]["lifecycle"]["confirmation_sessions"]
        .as_i64()
        .unwrap_or(1)
        .clamp(1, 4);
    let adj_horizon = horizon * (1.0 + 0.2 * (confirmations - 1) as f64);
    let weight = (1.0 / (1.0 + age_days / adj_horizon)).max(0.2);
    let state = if age_days > adj_horizon { "aging" } else { "recent" };
    json!({
        "state": state,
        "weight": (weight * 1000.0).round() / 1000.0,
        "last_confirmed_at": confirmed,
    })
}

pub fn expire_due_memories(db: &Connection) -> Result<usize> {
    let stamp = now();
    let changed = db.execute(
        "UPDATE memory_items SET status='expired',updated_at=?1
         WHERE relationship_id='primary' AND status='active' AND user_locked=0
           AND slot_key IN ('user.current_mood','user.current_activity')
           AND expires_at IS NOT NULL AND julianday(expires_at)<=julianday('now')",
        [&stamp],
    )?;
    Ok(changed)
}

pub fn queue_clarification(
    db: &Connection,
    slot_key: &str,
    reason: &str,
    question: &str,
    candidate: &Value,
    source_ids: &[String],
) -> Result<()> {
    let existing: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM memory_clarifications WHERE relationship_id='primary' AND slot_key=?1 AND status IN ('pending','asked'))",
        [slot_key],
        |r| r.get(0),
    )?;
    if existing {
        return Ok(());
    }
    let stamp = now();
    let expires = (Utc::now() + Duration::days(2)).to_rfc3339();
    db.execute(
        "INSERT OR IGNORE INTO memory_clarifications(id,relationship_id,slot_key,reason,question,candidate_json,source_message_ids_json,status,created_at,updated_at,expires_at)
         VALUES(?1,'primary',?2,?3,?4,?5,?6,'pending',?7,?7,?8)",
        params![
            id(),
            slot_key,
            reason,
            question,
            candidate.to_string(),
            json!(source_ids).to_string(),
            stamp,
            expires
        ],
    )?;
    Ok(())
}

pub fn next_clarification_prompt(db: &Connection, current_message_id: &str) -> Result<Option<String>> {
    let stamp = now();
    let _ = db.execute(
        "UPDATE memory_clarifications SET status='expired',updated_at=?1 WHERE status IN ('pending','asked') AND julianday(expires_at)<=julianday('now')",
        [&stamp],
    );
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT id,question FROM memory_clarifications WHERE relationship_id='primary' AND status='pending' ORDER BY created_at LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((cid, question)) = row else {
        return Ok(None);
    };
    db.execute(
        "UPDATE memory_clarifications SET status='asked',asked_on_message_id=?1,updated_at=?2 WHERE id=?3",
        params![current_message_id, stamp, cid],
    )?;
    Ok(Some(format!(
        "Если уместно в ответе, коротко уточни у пользователя для памяти: {question}"
    )))
}

pub(crate) fn resolve_clarification(
    db: &Connection,
    user_msg: &crate::storage::Message,
) -> Result<Option<String>> {
    let lower = user_msg.content.trim().to_lowercase();
    let confirm = ["да", "ага", "верно", "точно", "правильно", "подтверждаю", "запомни", "yes", "correct"]
        .iter()
        .any(|p| lower == *p || lower.starts_with(&format!("{p} ")) || lower.starts_with(&format!("{p},")));
    let reject = ["нет", "неверно", "неправильно", "не надо", "не запоминай", "no"]
        .iter()
        .any(|p| lower == *p || lower.starts_with(&format!("{p} ")) || lower.starts_with(&format!("{p},")));
    if !confirm && !reject {
        return Ok(None);
    }
    let row: Option<(String, String, String, String)> = db
        .query_row(
            "SELECT id,slot_key,candidate_json,source_message_ids_json FROM memory_clarifications
             WHERE relationship_id='primary' AND status='asked' ORDER BY updated_at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((cid, slot_key, cand_raw, _src_raw)) = row else {
        return Ok(None);
    };
    let stamp = now();
    if confirm {
        let cand: Value = serde_json::from_str(&cand_raw).unwrap_or_default();
        let val = cand["value_text"].as_str().unwrap_or("").trim();
        let pred = cand["predicate"].as_str().unwrap_or("personal_fact");
        let kind = cand["kind"].as_str().unwrap_or("identity");
        let sens = cand["sensitivity"].as_str().unwrap_or("normal");
        if !val.is_empty() {
            let mid = id();
            let canonical = format!("user {pred} {val}");
            let search = canonical.clone();
            db.execute(
                "INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,value_text,canonical_text,search_text,importance,confidence,sensitivity,status,user_locked,source_episode_id,source_message_ids_json,extractor_version,slot_key,created_at,updated_at)
                 VALUES(?1,'primary','user_profile',?2,'user',?3,?4,?5,?6,0.8,0.95,?7,'active',1,?8,?9,'clarification-v1',?10,?11,?11)",
                params![mid, kind, pred, val, canonical, search, sens, user_msg.episode_id, json!([user_msg.id]).to_string(), slot_key, stamp],
            )?;
            let _ = db.execute("INSERT INTO memory_fts(memory_id,text) VALUES(?1,?2)", params![mid, search]);
        }
        db.execute(
            "UPDATE memory_clarifications SET status='accepted',resolution_message_id=?1,updated_at=?2 WHERE id=?3",
            params![user_msg.id, stamp, cid],
        )?;
        Ok(Some("accepted".to_owned()))
    } else {
        db.execute(
            "UPDATE memory_clarifications SET status='rejected',resolution_message_id=?1,updated_at=?2 WHERE id=?3",
            params![user_msg.id, stamp, cid],
        )?;
        Ok(Some("rejected".to_owned()))
    }
}

pub(crate) fn prepare_sensitive_clarification(db: &Connection, user_msg: &crate::storage::Message) -> Result<bool> {
    let text = user_msg.content.trim();
    let lower = text.to_lowercase();
    if !(lower.contains("у меня") || lower.contains("мой ") || lower.contains("моя ") || lower.contains("я болею")) {
        return Ok(false);
    }
    if !is_sensitive_text(&lower) || lower.contains("не запоминай") || lower.contains("?") {
        return Ok(false);
    }
    let cand = json!({
        "kind": "constraint",
        "subject": "user",
        "predicate": "health_constraint",
        "value_text": text.chars().take(240).collect::<String>(),
        "sensitivity": "sensitive",
        "confidence": 0.9,
        "importance": 0.75,
    });
    queue_clarification(
        db,
        "user.health_constraint",
        "sensitive_consent",
        "Это личное сведение о здоровье/ограничении — сохранить его в памяти?",
        &cand,
        &[user_msg.id.clone()],
    )?;
    Ok(true)
}

pub fn resilient_local_facts(text: &str) -> Vec<Value> {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    let mut out = Vec::new();
    for prefix in ["меня зовут ", "моё имя ", "мое имя ", "my name is ", "call me "] {
        if let Some(pos) = lower.find(prefix) {
            let char_pos = lower[..pos + prefix.len()].chars().count();
            let rest: String = trimmed.chars().skip(char_pos).collect();
            let name = rest
                .split(|c: char| !c.is_alphabetic() && c != '-')
                .next()
                .unwrap_or("")
                .trim();
            if name.chars().count() >= 2 && name.chars().count() <= 40 {
                let nl = name.to_lowercase();
                if !matches!(nl.as_str(), "и" | "а" | "но" | "я" | "это" | "как" | "что" | "кто") {
                    out.push(json!({
                        "kind": "identity",
                        "subject": "user",
                        "predicate": "name",
                        "value_text": name,
                        "importance": 0.85,
                        "confidence": 0.96,
                        "sensitivity": "normal",
                        "cardinality": "single",
                    }));
                    break;
                }
            }
        }
    }
    out
}

pub fn is_temporal_query(text: &str) -> bool {
    let l = text.to_lowercase();
    ["сегодня", "вчера", "позавчера", "прошлый раз", "в прошлый раз", "недавно"]
        .iter()
        .any(|w| l.contains(w))
}

pub fn temporal_excerpts(db: &Connection, query: &str, before_seq: i64) -> Result<Vec<Value>> {
    if !is_temporal_query(query) {
        return Ok(Vec::new());
    }
    let l = query.to_lowercase();
    let days_ago = if l.contains("позавчера") {
        2
    } else if l.contains("вчера") {
        1
    } else {
        0
    };
    let mut stmt = if l.contains("прошлый раз") || l.contains("недавно") {
        db.prepare(
            "SELECT id,role,substr(coalesce(nullif(corrected_content,''),content),1,300),created_at,episode_id
             FROM conversation_messages WHERE timeline_id='primary-timeline' AND sequence_no<?1
               AND status='completed' AND coalesce(json_extract(metadata_json,'$.memory_excluded'),0)=0
             ORDER BY sequence_no DESC LIMIT 8",
        )?
    } else {
        let day = (Utc::now() - Duration::days(days_ago)).format("%Y-%m-%d").to_string();
        let mut st = db.prepare(
            "SELECT id,role,substr(coalesce(nullif(corrected_content,''),content),1,300),created_at,episode_id
             FROM conversation_messages WHERE timeline_id='primary-timeline' AND sequence_no<?1
               AND status='completed' AND substr(created_at,1,10)=?2
               AND coalesce(json_extract(metadata_json,'$.memory_excluded'),0)=0
             ORDER BY sequence_no DESC LIMIT 8",
        )?;
        let rows = st
            .query_map(params![before_seq, day], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "role": r.get::<_, String>(1)?,
                    "text": r.get::<_, String>(2)?,
                    "created_at": r.get::<_, String>(3)?,
                    "episode_id": r.get::<_, Option<String>>(4)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        return Ok(rows);
    };
    let rows = stmt
        .query_map([before_seq], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "role": r.get::<_, String>(1)?,
                "text": r.get::<_, String>(2)?,
                "created_at": r.get::<_, String>(3)?,
                "episode_id": r.get::<_, Option<String>>(4)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_is_per_fact_not_whole_message() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema_v22.sql")).unwrap();
        let source = "Я люблю кофе, а ещё я работаю программистом.";
        let fp = fingerprint("m1", "кофе", source);
        db.execute(
            "INSERT INTO memory_suppressions(source_message_id,slot_key,value_digest,fingerprint_json,created_at) VALUES('m1','user.preference',?1,?2,?3)",
            params![digest("m1", &normalize("кофе")), fp.to_string(), now()],
        )
        .unwrap();
        assert!(is_suppressed(&db, "m1", "user.preference", "кофе", source, false, false).unwrap());
        assert!(!is_suppressed(&db, "m1", "user.occupation", "программистом", source, true, false).unwrap());
    }

    #[test]
    fn redaction_and_grounding() {
        let (redacted, count) = redact_secrets("Меня зовут Саша\nмой пароль 12345");
        assert_eq!(count, 1);
        assert!(redacted.contains("Саша"));
        assert!(!redacted.contains("12345"));
        assert!(is_grounded("Я переехал вчера в Казань", "2026-12-21 Казань", Some("переехал вчера в Казань")));
    }
}
