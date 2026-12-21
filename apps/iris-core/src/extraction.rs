use crate::{
    core::{Core, Error, Result},
    id, now,
    storage::{Profile, Turn, get_message},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

fn private(text: &str) -> bool {
    let s = text.to_lowercase();
    [
        "пароль",
        "секрет",
        "токен",
        "ключ api",
        "password",
        "secret",
        "api key",
        "sk-",
        "не запоминай",
        "не сохраняй",
        "@",
    ]
    .iter()
    .any(|w| s.contains(w))
}
pub fn enqueue(db: &Connection, t: &Turn, at: &str) -> Result<()> {
    if private(&t.user.content) {
        return Ok(());
    }
    let due = if t.user.content.to_lowercase().contains("запомни") {
        at.to_owned()
    } else {
        (chrono::Utc::now() + chrono::Duration::seconds(75)).to_rfc3339()
    };
    let key = format!("consolidation:primary:{}:v12", t.user.id);
    let payload = json!({"episode_id":t.user.episode_id,"relationship_id":"primary","end_message_id":t.user.id,"user_message_id":t.user.id,"pipeline_version":"v12","first_message_id":t.user.id,"debounced_turns":1});
    let changed=db.execute("UPDATE background_jobs SET payload_json=json_set(?1,'$.first_message_id',json_extract(payload_json,'$.first_message_id'),'$.debounced_turns',coalesce(json_extract(payload_json,'$.debounced_turns'),0)+1),available_at=?2,updated_at=?3,idempotency_key=?4,attempts=0 WHERE id=(SELECT id FROM background_jobs WHERE type='memory_consolidation' AND status='pending' AND json_extract(payload_json,'$.episode_id')=?5 AND available_at>?3 AND attempts=0 ORDER BY created_at DESC LIMIT 1)",params![payload.to_string(),due,at,key,t.user.episode_id])?;
    if changed == 0 {
        db.execute("INSERT OR IGNORE INTO background_jobs(id,type,status,payload_json,idempotency_key,available_at,created_at,updated_at) VALUES(?1,'memory_consolidation','pending',?2,?3,?4,?5,?5)",params![id(),payload.to_string(),key,due,at])?;
    }
    Ok(())
}
struct Work {
    key: String,
    raw: String,
    reflect: bool,
    rows: Vec<(String, String)>,
    delay: f64,
    known: Value,
}
fn next(p: &mut Profile) -> Result<Option<Work>> {
    if !p.enabled() {
        return Ok(None);
    }
    let s = p.settings.public();
    if s["reflections_enabled"] == true {
        let threshold = s["reflection_min_significance"].as_f64().unwrap_or(0.25);
        p.db.execute("INSERT OR IGNORE INTO background_jobs(id,type,status,payload_json,idempotency_key,available_at,created_at,updated_at)
 SELECT lower(hex(randomblob(16))),'character_reflection','pending',json_object('event_id',e.id,'event_kind',e.event_kind,'emotion',coalesce(json_extract(e.delta_json,'$.primary_emotion'),'interest'),'intensity',e.intensity,'episode_id',m.episode_id,'source_message_ids',json(e.cause_message_ids_json)), 'reflection-v2:'||e.event_kind||':'||coalesce(m.episode_id,e.id),?1,?1,?1 FROM character_state_events e JOIN conversation_messages m ON m.id=json_extract(e.cause_message_ids_json,'$[0]') WHERE e.relationship_id='primary' AND e.intensity>=?2 AND e.event_kind IN ('acquaintance','vulnerability','apology','shared_success','broken_promise','milestone','episode_closed','insult','rejection','user_frustration','praise','support','offense','gratitude','curiosity','in_turn_diary') AND coalesce(json_extract(m.metadata_json,'$.memory_excluded'),0)=0 AND m.role='user' AND julianday(e.created_at)>julianday('now','-1 day') AND NOT EXISTS(SELECT 1 FROM character_reflections WHERE trigger_event_id=e.id) ORDER BY e.created_at DESC LIMIT 8",params![now(),threshold])?;
    }
    let row=p.db.query_row("SELECT id,payload_json,type,max(0,(julianday(available_at)-julianday('now'))*86400) FROM background_jobs WHERE status='pending' AND (type='memory_consolidation' OR (type='character_reflection' AND ?)) ORDER BY available_at,id LIMIT 1",[s["reflections_enabled"]==true],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,f64>(3)?))).optional()?;
    let Some((key, raw, kind, delay)) = row else {
        return Ok(None);
    };
    let reflect = kind == "character_reflection";
    let data: Value = serde_json::from_str(&raw).unwrap_or_default();
    let mut rows = Vec::new();
    let mut known = json!([]);
    if delay <= 0. {
        let ids = if reflect {
            data["source_message_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(8)
                .map(String::from)
                .collect()
        } else {
            let end = data["user_message_id"]
                .as_str()
                .or(data["end_message_id"].as_str())
                .unwrap_or_default();
            let mut st=p.db.prepare("SELECT id FROM conversation_messages WHERE episode_id IS ? AND role='user' AND sequence_no BETWEEN coalesce((SELECT sequence_no FROM conversation_messages WHERE id=?),0) AND (SELECT sequence_no FROM conversation_messages WHERE id=?) ORDER BY sequence_no DESC LIMIT 40")?;
            let mut ids = st
                .query_map(
                    params![
                        data["episode_id"].as_str(),
                        data["first_message_id"].as_str(),
                        end
                    ],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ids.reverse();
            ids
        };
        let mut chars = 0;
        for source in ids {
            let text=p.db.query_row("SELECT coalesce(nullif(corrected_content,''),content) FROM conversation_messages WHERE id=?1 AND role='user' AND status='completed' AND coalesce(json_extract(metadata_json,'$.memory_excluded'),0)=0 AND NOT EXISTS(SELECT 1 FROM memory_suppressions WHERE source_message_id=?1)",[&source],|r|r.get::<_,String>(0)).optional()?;
            if let Some(text) = text
                && !private(&text)
                && chars + text.len() < 48000
            {
                chars += text.len();
                rows.push((source, text))
            }
        }
        if !reflect {
            let mut st=p.db.prepare("SELECT id,predicate,substr(value_text,1,400) value_text FROM memory_items WHERE relationship_id='primary' AND status='active' AND sensitivity='normal' AND (expires_at IS NULL OR julianday(expires_at)>julianday('now')) ORDER BY updated_at DESC LIMIT 24")?;
            known = Value::Array(
                st.query_map([], crate::memory::object)?
                    .collect::<rusqlite::Result<_>>()?,
            );
        }
    }
    Ok(Some(Work {
        key,
        raw,
        reflect,
        rows,
        delay,
        known,
    }))
}
fn finish(p: &mut Profile, w: Work, answer: Value) -> Result<()> {
    if !p.enabled() || w.reflect && p.settings.public()["reflections_enabled"] != true {
        return Ok(());
    }
    let tx = p.db.transaction()?;
    if tx.execute("UPDATE background_jobs SET status='completed',attempts=attempts+1,completed_at=?1,updated_at=?1,error_text=NULL WHERE id=?2 AND payload_json=?3 AND status='pending'",params![now(),w.key,w.raw])?==0{return Ok(())}
    let data: Value = serde_json::from_str(&w.raw).unwrap_or_default();
    for (key, text) in &w.rows {
        let user = get_message(&tx, key)?;
        if user.metadata["memory_excluded"] == true
            || user.corrected_content.as_ref().unwrap_or(&user.content) != text
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM memory_suppressions WHERE source_message_id=?)",
                [key],
                |r| r.get::<_, bool>(0),
            )?
        {
            return tx.commit().map_err(Into::into);
        }
    }
    if w.reflect && !w.rows.is_empty() {
        let text = answer["text"].as_str().unwrap_or_default().trim();
        let words = text.to_lowercase();
        let words = words
            .split(|c: char| !c.is_alphabetic())
            .collect::<Vec<_>>();
        if !(20..=600).contains(&text.chars().count())
            || !words
                .iter()
                .any(|s| matches!(*s, "я" | "мне" | "меня" | "мой" | "моя" | "моё" | "мои"))
            || words
                .iter()
                .any(|s| matches!(*s, "ты" | "тебе" | "тебя" | "твой" | "твоя" | "твои"))
            || text.contains(['#', '*', '`'])
            || text.matches(['.', '!', '?']).count() > 5
            || private(text)
        {
            return Err(Error::invalid("Invalid reflection"));
        }
        let event = data["event_id"].as_str().unwrap_or_default();
        tx.execute("INSERT OR IGNORE INTO character_reflections(id,relationship_id,trigger_event_id,text,significance,primary_emotion,idempotency_key,created_at,updated_at,trigger_kind,trigger_event_ids_json,source_message_ids_json,source_episode_id,generator_version) SELECT ?1,'primary',?2,?3,?4,?5,idempotency_key,?6,?6,?7,?8,?9,?10,'reflection-v2' FROM background_jobs WHERE id=?11",params![id(),event,text,data["intensity"].as_f64().unwrap_or(0.5),data["emotion"].as_str().unwrap_or("interest"),now(),data["event_kind"].as_str(),json!([event]).to_string(),data["source_message_ids"].to_string(),data["episode_id"].as_str(),w.key])?;
    } else if !w.reflect {
        for (source, text) in &w.rows {
            let user = get_message(&tx, source)?;
            for section in ["facts", "topics", "commitments"] {
                for item in answer[section].as_array().into_iter().flatten().take(30) {
                    if !item["source_message_ids"]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|v| v == source))
                        || item["sensitivity"] == "sensitive"
                        || matches!(item["memory_scope"].as_str(), Some("turn" | "session"))
                    {
                        continue;
                    }
                    if section == "facts" {
                        let mut fact = item.clone();
                        for (name, default) in [("subject", "user"), ("sensitivity", "normal")] {
                            if fact[name].is_null() {
                                fact[name] = json!(default)
                            }
                        }
                        crate::memory::consolidate(&tx, &user, &json!([fact]))?;
                        continue;
                    }
                    let title = item["title"].as_str().unwrap_or_default().trim();
                    if title.is_empty()
                        || title.len() > 400
                        || !text.to_lowercase().contains(&title.to_lowercase())
                        || private(title)
                    {
                        continue;
                    }
                    let key = id();
                    let at = now();
                    let entity = if section == "topics" {
                        if tx.execute("INSERT OR IGNORE INTO memory_topics(id,relationship_id,title,summary_text,status,user_locked,extractor_version,created_at,updated_at,topic_key) SELECT ?1,'primary',?2,?3,'active',0,'v12',?4,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM memory_topics WHERE title=?2)",params![key,title,text,at,title.to_lowercase()])?==0{continue}
                        tx.execute(
                            "INSERT INTO memory_topic_fts(topic_id,text) VALUES(?,?)",
                            params![key, text],
                        )?;
                        "topic"
                    } else {
                        let kind = item["kind"].as_str().unwrap_or("open_loop");
                        if !matches!(kind, "open_loop" | "decision" | "milestone" | "promise")
                            || item["status"].as_str().unwrap_or("open") != "open"
                        {
                            continue;
                        }
                        if tx.execute("INSERT INTO memory_commitments(id,relationship_id,kind,title,details,status,extractor_version,created_at,updated_at) SELECT ?1,'primary',?2,?3,'','open','v12',?4,?4 WHERE NOT EXISTS(SELECT 1 FROM memory_commitments WHERE title=?3)",params![key,kind,title,at])?==0{continue}
                        tx.execute(
                            "INSERT INTO memory_commitment_fts(commitment_id,text) VALUES(?,?)",
                            params![key, title],
                        )?;
                        "commitment"
                    };
                    tx.execute("INSERT INTO memory_evidence(id,entity_type,entity_id,message_id,episode_id,created_at) VALUES(?,?,?,?,?,?)",params![id(),entity,key,source,user.episode_id,at])?;
                }
            }
        }
    }
    tx.commit()?;
    Ok(())
}
pub async fn run(core: Arc<Core>) {
    let stop = core.shutdown_token();
    while !stop.is_cancelled() {
        let delay = match core.store.call(next).await {
            Ok(Some(w)) if w.delay <= 0. => {
                let key = w.key.clone();
                let raw = w.raw.clone();
                let data: Value = serde_json::from_str(&raw).unwrap_or_default();
                let (prompt, body) = if w.reflect {
                    (
                        include_str!("reflection.txt"),
                        json!({"TRIGGER":data["event_kind"],"CAUSAL_WINDOW":w.rows}),
                    )
                } else {
                    (
                        include_str!("extraction.txt"),
                        json!({"DIALOGUE":w.rows,"KNOWN":w.known}),
                    )
                };
                let result = if w.rows.is_empty() {
                    Ok(json!({}))
                } else {
                    tokio::select! {_=stop.cancelled()=>break,r=core.structured(vec![json!({"role":"system","content":prompt}),json!({"role":"user","content":body.to_string()})],1600)=>r}
                };
                let saved = match result {
                    Ok(answer) => core.store.call(move |p| finish(p, w, answer)).await,
                    Err(e) => Err(e),
                };
                if saved.is_err() {
                    let _=core.store.call(move|p|{p.db.execute("UPDATE background_jobs SET attempts=attempts+1,status=CASE WHEN attempts>=2 THEN 'failed' ELSE 'pending' END,available_at=?,error_text='Memory generation failed',updated_at=? WHERE id=? AND payload_json=? AND status='pending'",params![(chrono::Utc::now()+chrono::Duration::seconds(60)).to_rfc3339(),now(),key,raw])?;Ok(())}).await;
                    core.events.publish(
                        "memory.error",
                        "warning",
                        "Background memory generation failed",
                        json!({}),
                    );
                }
                continue;
            }
            Ok(Some(w)) => Some(Duration::from_secs_f64(w.delay)),
            Ok(None) => None,
            Err(_) => Some(Duration::from_secs(30)),
        };
        tokio::select! {_=stop.cancelled()=>break,_=core.extraction_wake.notified()=>{},_=async{match delay{Some(d)=>tokio::time::sleep(d).await,None=>std::future::pending().await}}=>{}}
    }
}
