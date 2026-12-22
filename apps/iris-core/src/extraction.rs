//! Asynchronous background memory consolidation and character reflection worker.
//! Fixes per-fact suppression handling, adds assistant turns + timestamps + TOPICS + LOOPS,
//! topic versioning, commitment lifecycle transitions, consolidation_runs diagnostics,
//! and expanded 28-kind reflection event selection.

use crate::{
    core::{Core, Error, Result},
    id, now,
    storage::{Profile, Turn, get_message},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

pub fn enqueue(db: &Connection, t: &Turn, at: &str) -> Result<()> {
    let lower = t.user.content.to_lowercase();
    if lower.contains("не запоминай") || lower.contains("не сохраняй") {
        return Ok(());
    }
    let due = if lower.contains("запомни") || lower.contains("remember") {
        at.to_owned()
    } else {
        (chrono::Utc::now() + chrono::Duration::seconds(75)).to_rfc3339()
    };
    let key = format!("consolidation:primary:{}:v12", t.user.id);
    let payload = json!({
        "episode_id": t.user.episode_id,
        "relationship_id": "primary",
        "end_message_id": t.user.id,
        "user_message_id": t.user.id,
        "pipeline_version": "v12",
        "first_message_id": t.user.id,
        "debounced_turns": 1
    });
    let changed = db.execute(
        "UPDATE background_jobs SET payload_json=json_set(?1,'$.first_message_id',json_extract(payload_json,'$.first_message_id'),'$.debounced_turns',coalesce(json_extract(payload_json,'$.debounced_turns'),0)+1),available_at=?2,updated_at=?3,idempotency_key=?4,attempts=0
         WHERE id=(SELECT id FROM background_jobs WHERE type='memory_consolidation' AND status='pending' AND json_extract(payload_json,'$.episode_id')=?5 AND available_at>?3 AND attempts=0 ORDER BY created_at DESC LIMIT 1)",
        params![payload.to_string(), due, at, key, t.user.episode_id],
    )?;
    if changed == 0 {
        db.execute(
            "INSERT OR IGNORE INTO background_jobs(id,type,status,payload_json,idempotency_key,available_at,created_at,updated_at) VALUES(?1,'memory_consolidation','pending',?2,?3,?4,?5,?5)",
            params![id(), payload.to_string(), key, due, at],
        )?;
    }
    Ok(())
}

struct Work {
    key: String,
    raw: String,
    reflect: bool,
    rows: Vec<(String, String)>,
    dialogue: Vec<Value>,
    delay: f64,
    known: Value,
    topics: Value,
    loops: Value,
}

fn next(p: &mut Profile) -> Result<Option<Work>> {
    if !p.enabled() {
        return Ok(None);
    }
    let _ = crate::memory_policy::expire_due_memories(&p.db);
    let s = p.settings.public();
    if s["reflections_enabled"] == true {
        let threshold = s["reflection_min_significance"].as_f64().unwrap_or(0.55);
        p.db.execute(
            "INSERT OR IGNORE INTO background_jobs(id,type,status,payload_json,idempotency_key,available_at,created_at,updated_at)
             SELECT lower(hex(randomblob(16))),'character_reflection','pending',
               json_object('event_id',e.id,'event_kind',e.event_kind,'emotion',coalesce(json_extract(e.delta_json,'$.primary_emotion'),'interest'),'intensity',e.intensity,'episode_id',m.episode_id,'source_message_ids',json(e.cause_message_ids_json)),
               'reflection-v2:'||e.event_kind||':'||coalesce(m.episode_id,e.id),?1,?1,?1
             FROM character_state_events e
             JOIN conversation_messages m ON m.id=json_extract(e.cause_message_ids_json,'$[0]')
             WHERE e.relationship_id='primary' AND e.intensity>=?2
               AND e.event_kind IN (
                 'acquaintance','vulnerability','apology','shared_success','broken_promise',
                 'promise_fulfilled','fulfilled_promise','milestone','episode_closed','insult',
                 'rejection','user_frustration','praise','support','offense','gratitude',
                 'curiosity','in_turn_diary','important_negative_event','important_news',
                 'iris_mistake_corrected','relationship_shift','affection','teasing',
                 'boundary_set','emotional_moment','disagreement','general_observation'
               )
               AND coalesce(json_extract(m.metadata_json,'$.memory_excluded'),0)=0
               AND julianday(e.created_at)>julianday('now','-1 day')
               AND NOT EXISTS(SELECT 1 FROM character_reflections WHERE trigger_event_id=e.id)
             ORDER BY e.created_at DESC LIMIT 8",
            params![now(), threshold],
        )?;
    }
    let row = p
        .db
        .query_row(
            "SELECT id,payload_json,type,max(0,(julianday(available_at)-julianday('now'))*86400)
             FROM background_jobs WHERE status='pending' AND (type='memory_consolidation' OR (type='character_reflection' AND ?))
             ORDER BY available_at,id LIMIT 1",
            [s["reflections_enabled"] == true],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?)),
        )
        .optional()?;
    let Some((key, raw, kind, delay)) = row else {
        return Ok(None);
    };
    let reflect = kind == "character_reflection";
    let data: Value = serde_json::from_str(&raw).unwrap_or_default();
    let mut rows = Vec::new();
    let mut dialogue = Vec::new();
    let mut known = json!([]);
    let mut topics = json!([]);
    let mut loops = json!([]);
    if delay <= 0.0 {
        let end = data["user_message_id"]
            .as_str()
            .or(data["end_message_id"].as_str())
            .unwrap_or_default();
        let ids: Vec<String> = if reflect {
            data["source_message_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(8)
                .map(String::from)
                .collect()
        } else {
            // Include both user and assistant turns so yes/no answers to Iris's questions stay grounded.
            let mut st = p.db.prepare(
                "SELECT id FROM conversation_messages
                 WHERE episode_id IS ? AND role IN ('user','assistant') AND status='completed'
                   AND sequence_no BETWEEN coalesce((SELECT sequence_no FROM conversation_messages WHERE id=?),0)
                   AND (SELECT sequence_no FROM conversation_messages WHERE id=?)
                 ORDER BY sequence_no DESC LIMIT 40",
            )?;
            let mut list = st
                .query_map(
                    params![data["episode_id"].as_str(), data["first_message_id"].as_str(), end],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            list.reverse();
            list
        };
        let mut chars = 0usize;
        for source in ids {
            let item: Option<(String, String, String)> = p
                .db
                .query_row(
                    "SELECT role,coalesce(nullif(corrected_content,''),content),created_at
                     FROM conversation_messages
                     WHERE id=?1 AND status='completed'
                       AND coalesce(json_extract(metadata_json,'$.memory_excluded'),0)=0",
                    [&source],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((role, text, created_at)) = item {
                let (redacted, _) = crate::memory_policy::redact_secrets(&text);
                let clipped: String = if role == "assistant" {
                    redacted.chars().take(240).collect()
                } else {
                    redacted
                };
                if chars + clipped.len() < 48_000 {
                    chars += clipped.len();
                    dialogue.push(json!({"id": source, "role": if role == "user" { "U" } else { "I" }, "time": created_at, "text": clipped}));
                    if role == "user" {
                        rows.push((source, clipped));
                    }
                }
            }
        }
        if !reflect {
            let mut st = p.db.prepare(
                "SELECT id,predicate,substr(value_text,1,400) value_text FROM memory_items
                 WHERE relationship_id='primary' AND status='active' AND sensitivity='normal'
                   AND (expires_at IS NULL OR julianday(expires_at)>julianday('now'))
                 ORDER BY updated_at DESC LIMIT 24",
            )?;
            known = Value::Array(st.query_map([], crate::memory::object)?.collect::<rusqlite::Result<_>>()?);
            let mut tst = p.db.prepare(
                "SELECT id,title,substr(summary_text,1,240) summary_text FROM memory_topics
                 WHERE relationship_id='primary' AND status='active' ORDER BY updated_at DESC LIMIT 10",
            )?;
            topics = Value::Array(tst.query_map([], crate::memory::object)?.collect::<rusqlite::Result<_>>()?);
            let mut lst = p.db.prepare(
                "SELECT id,kind,title,status,updated_at v FROM memory_commitments
                 WHERE relationship_id='primary' AND status='open' ORDER BY updated_at DESC LIMIT 10",
            )?;
            loops = Value::Array(lst.query_map([], crate::memory::object)?.collect::<rusqlite::Result<_>>()?);
        }
    }
    Ok(Some(Work {
        key,
        raw,
        reflect,
        rows,
        dialogue,
        delay,
        known,
        topics,
        loops,
    }))
}

fn finish(p: &mut Profile, w: Work, answer: Value) -> Result<Value> {
    if !p.enabled() || (w.reflect && p.settings.public()["reflections_enabled"] != true) {
        return Ok(json!({"outcome": "no_candidates", "proposed": 0, "saved": 0, "discarded": 0}));
    }
    let tx = p.db.transaction()?;
    let data: Value = serde_json::from_str(&w.raw).unwrap_or_default();
    let stamp = now();
    let mut proposed = 0usize;
    let mut saved = 0usize;

    if w.reflect && !w.rows.is_empty() {
        let text = answer["text"].as_str().unwrap_or_default().trim();
        let lower = text.to_lowercase();
        let words: Vec<&str> = lower.split(|c: char| !c.is_alphabetic()).collect();
        if !(20..=600).contains(&text.chars().count())
            || !words.iter().any(|s| matches!(*s, "я" | "мне" | "меня" | "мой" | "моя" | "моё" | "мои"))
            || words.iter().any(|s| matches!(*s, "ты" | "тебе" | "тебя" | "твой" | "твоя" | "твои"))
            || text.contains(['#', '*', '`'])
            || text.matches(['.', '!', '?']).count() > 5
        {
            return Err(Error::invalid("Invalid reflection"));
        }
        let event = data["event_id"].as_str().unwrap_or_default();
        let n = tx.execute(
            "INSERT OR IGNORE INTO character_reflections(id,relationship_id,trigger_event_id,text,significance,primary_emotion,idempotency_key,created_at,updated_at,trigger_kind,trigger_event_ids_json,source_message_ids_json,source_episode_id,generator_version)
             SELECT ?1,'primary',?2,?3,?4,?5,idempotency_key,?6,?6,?7,?8,?9,?10,'reflection-v2' FROM background_jobs WHERE id=?11",
            params![
                id(),
                event,
                text,
                data["intensity"].as_f64().unwrap_or(0.5),
                data["emotion"].as_str().unwrap_or("interest"),
                stamp,
                data["event_kind"].as_str(),
                json!([event]).to_string(),
                data["source_message_ids"].to_string(),
                data["episode_id"].as_str(),
                w.key
            ],
        )?;
        saved = n;
        proposed = 1;
    } else if !w.reflect {
        for (source, text) in &w.rows {
            let user = match get_message(&tx, source) {
                Ok(u) => u,
                Err(_) => continue,
            };
            if user.metadata["memory_excluded"] == true {
                continue;
            }
            // High-precision resilient local facts (e.g. user name).
            let local = crate::memory_policy::resilient_local_facts(text);
            if !local.is_empty() {
                saved += crate::memory::consolidate(&tx, &user, &json!(local))?;
            }
            for section in ["facts", "topics", "commitments"] {
                for item in answer[section].as_array().into_iter().flatten().take(30) {
                    if !item["source_message_ids"]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|v| v == source))
                        || matches!(item["memory_scope"].as_str(), Some("turn" | "session"))
                    {
                        continue;
                    }
                    proposed += 1;
                    if section == "facts" {
                        let mut fact = item.clone();
                        for (name, default) in [("subject", "user"), ("sensitivity", "normal")] {
                            if fact[name].is_null() {
                                fact[name] = json!(default);
                            }
                        }
                        saved += crate::memory::consolidate(&tx, &user, &json!([fact]))?;
                        continue;
                    }
                    if item["sensitivity"] == "sensitive" {
                        continue;
                    }
                    let title = item["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty() || title.chars().count() > 400 {
                        continue;
                    }
                    let at = now();
                    if section == "topics" {
                        let summary = item["summary_text"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(text.as_str());
                        if crate::memory_policy::is_suppressed(&tx, source, "", title, text, false, true)? {
                            continue;
                        }
                        let existing_id: Option<(String, i64)> = if let Some(tid) = item["topic_id"].as_str() {
                            tx.query_row(
                                "SELECT id,user_locked FROM memory_topics WHERE id=?1 AND relationship_id='primary'",
                                [tid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?
                        } else {
                            tx.query_row(
                                "SELECT id,user_locked FROM memory_topics WHERE relationship_id='primary' AND lower(title)=lower(?1)",
                                [title],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?
                        };
                        let topic_id = if let Some((tid, locked)) = existing_id {
                            if locked != 0 {
                                continue;
                            }
                            let ver: i64 = tx.query_row(
                                "SELECT coalesce(max(version),0)+1 FROM memory_topic_versions WHERE topic_id=?1",
                                [&tid],
                                |r| r.get(0),
                            )?;
                            tx.execute(
                                "UPDATE memory_topics SET summary_text=?1,updated_at=?2 WHERE id=?3",
                                params![summary, at, tid],
                            )?;
                            tx.execute(
                                "INSERT INTO memory_topic_versions(id,topic_id,version,title,summary_text,reason,created_at) VALUES(?1,?2,?3,?4,?5,'consolidation_update',?6)",
                                params![id(), tid, ver, title, summary, at],
                            )?;
                            let _ = tx.execute("DELETE FROM memory_topic_fts WHERE topic_id=?1", [&tid]);
                            tx.execute("INSERT INTO memory_topic_fts(topic_id,text) VALUES(?1,?2)", params![tid, format!("{title} {summary}")])?;
                            tid
                        } else {
                            let tid = id();
                            tx.execute(
                                "INSERT INTO memory_topics(id,relationship_id,title,summary_text,status,user_locked,extractor_version,created_at,updated_at,topic_key)
                                 VALUES(?1,'primary',?2,?3,'active',0,'v12',?4,?4,?5)",
                                params![tid, title, summary, at, title.to_lowercase()],
                            )?;
                            tx.execute(
                                "INSERT INTO memory_topic_versions(id,topic_id,version,title,summary_text,reason,created_at) VALUES(?1,?2,1,?3,?4,'created',?5)",
                                params![id(), tid, title, summary, at],
                            )?;
                            tx.execute("INSERT INTO memory_topic_fts(topic_id,text) VALUES(?1,?2)", params![tid, format!("{title} {summary}")])?;
                            tid
                        };
                        let _ = tx.execute(
                            "INSERT OR IGNORE INTO memory_topic_links(topic_id,entity_type,entity_id,created_at) VALUES(?1,'message',?2,?3)",
                            params![topic_id, source, at],
                        );
                        tx.execute(
                            "INSERT OR IGNORE INTO memory_evidence(id,entity_type,entity_id,message_id,episode_id,created_at) VALUES(?1,'topic',?2,?3,?4,?5)",
                            params![id(), topic_id, source, user.episode_id, at],
                        )?;
                        saved += 1;
                    } else {
                        let kind = item["kind"].as_str().unwrap_or("open_loop");
                        if !matches!(kind, "open_loop" | "decision" | "milestone" | "promise") {
                            continue;
                        }
                        let status = item["status"].as_str().unwrap_or("open");
                        if !matches!(status, "open" | "completed" | "cancelled") {
                            continue;
                        }
                        let details = item["details"].as_str().unwrap_or("").trim();
                        let imp = item["importance"].as_f64().unwrap_or(0.6).clamp(0.0, 1.0);
                        let conf = item["confidence"].as_f64().unwrap_or(0.7).clamp(0.0, 1.0);
                        let existing: Option<(String, i64, String)> = if let Some(cid) = item["commitment_id"].as_str() {
                            tx.query_row(
                                "SELECT id,user_locked,updated_at FROM memory_commitments WHERE id=?1 AND relationship_id='primary'",
                                [cid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?
                        } else {
                            tx.query_row(
                                "SELECT id,user_locked,updated_at FROM memory_commitments WHERE relationship_id='primary' AND lower(title)=lower(?1)",
                                [title],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?
                        };
                        let cid = if let Some((cid, locked, upd)) = existing {
                            if locked != 0 {
                                continue;
                            }
                            if let Some(exp) = item["expected_updated_at"].as_str() {
                                if exp != upd {
                                    continue;
                                }
                            }
                            tx.execute(
                                "UPDATE memory_commitments SET status=?1,details=CASE WHEN ?2<>'' THEN ?2 ELSE details END,completed_at=CASE WHEN ?1='open' THEN NULL ELSE ?3 END,updated_at=?3 WHERE id=?4",
                                params![status, details, at, cid],
                            )?;
                            cid
                        } else {
                            let cid = id();
                            tx.execute(
                                "INSERT INTO memory_commitments(id,relationship_id,kind,title,details,status,importance,confidence,source_episode_id,extractor_version,created_at,updated_at,completed_at)
                                 VALUES(?1,'primary',?2,?3,?4,?5,?6,?7,?8,'v12',?9,?9,CASE WHEN ?5='open' THEN NULL ELSE ?9 END)",
                                params![cid, kind, title, details, status, imp, conf, user.episode_id, at],
                            )?;
                            tx.execute(
                                "INSERT INTO memory_commitment_fts(commitment_id,text) VALUES(?1,?2)",
                                params![cid, format!("{title} {details}")],
                            )?;
                            cid
                        };
                        tx.execute(
                            "INSERT OR IGNORE INTO memory_evidence(id,entity_type,entity_id,message_id,episode_id,created_at) VALUES(?1,'commitment',?2,?3,?4,?5)",
                            params![id(), cid, source, user.episode_id, at],
                        )?;
                        saved += 1;
                    }
                }
            }
        }
    }

    let outcome = if proposed == 0 && saved == 0 {
        "no_candidates"
    } else if saved < proposed {
        "partial"
    } else {
        "applied"
    };
    let result_json = json!({
        "outcome": outcome,
        "proposed": proposed,
        "saved": saved,
        "discarded": proposed.saturating_sub(saved),
    });
    let diag_json = json!({
        "pipeline_version": "v12",
        "source_message_count": w.dialogue.len(),
    });
    tx.execute(
        "UPDATE background_jobs SET status='completed',attempts=attempts+1,completed_at=?1,updated_at=?1,error_text=NULL,result_json=?2,diagnostics_json=?3 WHERE id=?4 AND payload_json=?5 AND status='pending'",
        params![stamp, result_json.to_string(), diag_json.to_string(), w.key, w.raw],
    )?;
    if !w.reflect {
        let end_id = data["user_message_id"]
            .as_str()
            .or(data["end_message_id"].as_str())
            .unwrap_or_default();
        let src_ids: Vec<&String> = w.rows.iter().map(|(id, _)| id).collect();
        let _ = tx.execute(
            "INSERT OR REPLACE INTO consolidation_runs(idempotency_key,relationship_id,episode_id,end_message_id,pipeline_version,source_message_ids_json,status,result_json,section_errors_json,created_at,applied_at)
             VALUES(?1,'primary',?2,?3,'v12',?4,?5,?6,'[]',?7,?7)",
            params![w.key, data["episode_id"].as_str(), end_id, json!(src_ids).to_string(), outcome, result_json.to_string(), stamp],
        );
    }
    tx.commit()?;
    Ok(result_json)
}

pub async fn run(core: Arc<Core>) {
    let stop = core.shutdown_token();
    while !stop.is_cancelled() {
        let delay = match core.store.call(next).await {
            Ok(Some(w)) if w.delay <= 0.0 => {
                let key = w.key.clone();
                let raw = w.raw.clone();
                let reflect = w.reflect;
                let data: Value = serde_json::from_str(&raw).unwrap_or_default();
                let (prompt, body) = if w.reflect {
                    (
                        include_str!("reflection.txt"),
                        json!({"TRIGGER": data["event_kind"], "CAUSAL_WINDOW": w.dialogue}),
                    )
                } else {
                    (
                        include_str!("extraction.txt"),
                        json!({"DIALOGUE": w.dialogue, "KNOWN": w.known, "TOPICS": w.topics, "LOOPS": w.loops}),
                    )
                };
                let result = if w.rows.is_empty() {
                    Ok(json!({}))
                } else {
                    let first = tokio::select! {
                        _ = stop.cancelled() => break,
                        r = core.structured_text(vec![json!({"role":"system","content":prompt}), json!({"role":"user","content":body.to_string()})], 1600) => r
                    };
                    match first {
                        Ok((raw_text, _)) => match crate::provider::extract_json(&raw_text) {
                            Some(v) => Ok(v),
                            None => {
                                // Bounded 1-shot repair call matching Python MEMORY_REPAIR_PROMPT.
                                let repair_prompt = "Исправь JSON без пояснений. Разрешены только корневые массивы facts,topics,commitments,conflicts,decisions.";
                                let repaired = tokio::select! {
                                    _ = stop.cancelled() => break,
                                    r = core.structured(vec![json!({"role":"system","content":repair_prompt}), json!({"role":"user","content":raw_text.chars().take(3000).collect::<String>()})], 1600) => r
                                };
                                repaired
                            }
                        },
                        Err(e) => Err(e),
                    }
                };
                let saved = match result {
                    Ok(answer) => core.store.call(move |p| finish(p, w, answer)).await,
                    Err(e) => Err(e),
                };
                match saved {
                    Ok(res) => {
                        let ev_type = if reflect {
                            "character.reflection.completed"
                        } else if res["outcome"] == "partial" {
                            "memory.consolidation_partial"
                        } else if res["outcome"] == "no_candidates" {
                            "memory.no_candidates"
                        } else {
                            "memory.consolidation_completed"
                        };
                        core.events.publish(ev_type, "info", "Background memory job finished", res);
                    }
                    Err(_) => {
                        let _ = core
                            .store
                            .call(move |p| {
                                p.db.execute(
                                    "UPDATE background_jobs SET attempts=attempts+1,status=CASE WHEN attempts>=2 THEN 'failed' ELSE 'pending' END,available_at=?,error_text='Memory generation failed',updated_at=? WHERE id=? AND payload_json=? AND status='pending'",
                                    params![(chrono::Utc::now() + chrono::Duration::seconds(60)).to_rfc3339(), now(), key, raw],
                                )?;
                                Ok(())
                            })
                            .await;
                        core.events.publish(
                            if reflect { "character.reflection.failed" } else { "memory.error" },
                            "warning",
                            "Background memory generation failed",
                            json!({}),
                        );
                    }
                }
                continue;
            }
            Ok(Some(w)) => Some(Duration::from_secs_f64(w.delay)),
            Ok(None) => None,
            Err(_) => Some(Duration::from_secs(30)),
        };
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = core.extraction_wake.notified() => {},
            _ = async {
                match delay {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
    }
}
