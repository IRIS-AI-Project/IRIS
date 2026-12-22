use crate::{
    core::{Error, Result},
    id, now, recall,
    storage::{Profile, Turn},
};
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

pub fn object(r: &Row<'_>) -> rusqlite::Result<Value> {
    let mut out = json!({});
    for (i, key) in r.as_ref().column_names().iter().copied().enumerate() {
        let v = match r.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) if matches!(key, "user_locked" | "cancellation_requested") => {
                json!(n != 0)
            }
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(n) => json!(n),
            ValueRef::Text(s) if key.ends_with("_json") => {
                serde_json::from_slice(s).unwrap_or_default()
            }
            ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
            ValueRef::Blob(_) => continue,
        };
        out[key.trim_end_matches("_json")] = v;
    }
    Ok(out)
}

pub fn journal(db: &Connection, overview: bool) -> Result<Value> {
    let tail = if overview {
        "AND message_count>0 ORDER BY last_activity_at DESC,started_at DESC,id DESC LIMIT 1"
    } else {
        "ORDER BY started_at DESC,id DESC"
    };
    let mut st=db.prepare(&format!("SELECT id,status,started_at,last_activity_at,ended_at,boundary_reason,title,message_count,token_estimate,summary_status,summary_version,substr(started_at,1,10) day FROM conversation_episodes WHERE timeline_id='primary-timeline' {tail}"))?;
    let mut items = st
        .query_map([], object)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !overview {
        return Ok(json!({"items":items}));
    }
    let latest = items.pop().unwrap_or_default();
    let count:i64=db.query_row("SELECT count(*) FROM conversation_episodes WHERE timeline_id='primary-timeline' AND message_count>0",[],|r|r.get(0))?;
    let preview:Option<String>=db.query_row("SELECT (SELECT content FROM (SELECT role,COALESCE(NULLIF(corrected_content,''),content) content FROM conversation_messages WHERE timeline_id='primary-timeline' AND episode_id=? ORDER BY sequence_no DESC LIMIT 4) WHERE role IN ('user','assistant') AND trim(content)<>'' LIMIT 1)",[latest["id"].as_str()],|r|r.get(0))?;
    Ok(json!({"latest":latest,"count":count,"preview":preview}))
}
pub fn list(
    db: &Connection,
    status: Option<String>,
    query: String,
    limit: u32,
    offset: u32,
) -> Result<Value> {
    let q = recall::fts(&query);
    let (join, filter, rank) = if q.is_empty() {
        ("", "AND ?2 IS NOT NULL", "")
    } else {
        (
            "JOIN memory_fts f ON m.id=f.memory_id",
            "AND memory_fts MATCH ?2",
            "bm25(memory_fts),",
        )
    };
    let mut st=db.prepare(&format!("SELECT m.* FROM memory_items m {join} WHERE m.relationship_id='primary' AND m.status!='candidate' AND (?1 IS NULL OR m.status=?1 OR (?1='archive' AND m.status!='active')) {filter} ORDER BY {rank} m.importance DESC,m.updated_at DESC,m.id DESC LIMIT ?3 OFFSET ?4"))?;
    let mut items = st
        .query_map(params![status, q, limit + 1, offset], object)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = (items.len() > limit as usize).then_some(offset.saturating_add(limit));
    items.truncate(limit as usize);
    Ok(json!({"items":items,"next_offset":next}))
}
fn get(db: &Connection, key: &str) -> Result<Value> {
    db.query_row(
        "SELECT * FROM memory_items WHERE id=? AND relationship_id='primary'",
        [key],
        object,
    )
    .map_err(Into::into)
}
fn audit(
    db: &Connection,
    key: &str,
    action: &str,
    actor: &str,
    before: Option<Value>,
) -> Result<Value> {
    let after = get(db, key)?;
    db.execute("INSERT INTO memory_audit(id,memory_id,action,actor,before_json,after_json,source_message_ids_json,created_at) VALUES(?,?,?,?,?,?,?,?)",params![id(),key,action,actor,before.map(|v|v.to_string()),after.to_string(),after["source_message_ids"].to_string(),now()])?;
    db.execute("DELETE FROM memory_fts WHERE memory_id=?", [key])?;
    db.execute("INSERT INTO memory_fts SELECT id,coalesce(nullif(search_text,''),canonical_text) FROM memory_items WHERE id=? AND status='active'",[key])?;
    Ok(json!({"memory":after}))
}
pub fn change(db: &mut Connection, key: &str, action: &str, patch: Value) -> Result<Value> {
    let tx = db.transaction()?;
    let result = change_in(&tx, key, action, patch)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn change_in(tx: &Connection, key: &str, action: &str, patch: Value) -> Result<Value> {
    let before = get(tx, key)?;
    tx.execute(
        "DELETE FROM semantic_vectors WHERE namespace='memory' AND item_id=?",
        [key],
    )?;
    match action {
        "deleted" | "purged" => {
            for source in before["source_message_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let value = before["value_text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .replace('ё', "е");
                let normalized = value
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let digest = |s: &str| format!("{:x}", Sha256::digest(format!("{source}\0{s}")));
                let hash = digest(&normalized);
                let terms = normalized
                    .split_whitespace()
                    .filter(|s| s.chars().count() >= 3)
                    .map(|s| digest(&s.chars().take(6).collect::<String>()))
                    .collect::<Vec<_>>();
                tx.execute("INSERT OR IGNORE INTO memory_suppressions(source_message_id,slot_key,value_digest,fingerprint_json,created_at) VALUES(?,?,?,?,?)",params![source,before["slot_key"].as_str().unwrap_or_default(),hash,json!({"value":hash,"units":[],"terms":terms}).to_string(),now()])?;
            }
            if action == "purged" {
                for sql in [
                    "DELETE FROM memory_fts WHERE memory_id=?1",
                    "DELETE FROM semantic_vectors WHERE namespace='memory' AND item_id=?1",
                    "DELETE FROM memory_evidence WHERE entity_type='fact' AND entity_id=?1",
                    "DELETE FROM memory_audit WHERE memory_id=?1",
                    "DELETE FROM memory_conflicts WHERE existing_entity_id=?1 OR proposed_entity_id=?1",
                    "DELETE FROM memory_topic_links WHERE entity_type='fact' AND entity_id=?1",
                    "UPDATE memory_items SET supersedes_id=NULL WHERE supersedes_id=?1",
                    "UPDATE memory_items SET superseded_by_id=NULL WHERE superseded_by_id=?1",
                    "DELETE FROM memory_items WHERE id=?1",
                ] {
                    tx.execute(sql, [key])?;
                }
                return Ok(json!({"memory":{"id":key,"purged":true}}));
            }
            tx.execute(
                "UPDATE memory_items SET status='deleted',updated_at=? WHERE id=?",
                params![now(), key],
            )?;
        }
        "restored" => {
            if before["status"] != "deleted" {
                return Err(Error::conflict("Only deleted memories can be restored"));
            }
            tx.execute(
                "UPDATE memory_items SET status='active',user_locked=1,updated_at=? WHERE id=?",
                params![now(), key],
            )?;
        }
        "edited" => {
            let locked = patch["user_locked"].as_bool().unwrap_or(true);
            if let Some(value) = patch.get("value_text") {
                let value = value
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.chars().count() <= 1000)
                    .ok_or_else(|| Error::invalid("Invalid memory value"))?;
                tx.execute("UPDATE memory_items SET value_text=?1,canonical_text=subject||' '||predicate||' '||?1, search_text=subject||' '||predicate||' '||?1,object_key=NULL,claim_fingerprint=NULL WHERE id=?2",params![value,key])?;
            }
            tx.execute(
                "UPDATE memory_items SET user_locked=?,updated_at=? WHERE id=?",
                params![locked, now(), key],
            )?;
        }
        _ => return Err(Error::invalid("Invalid memory operation")),
    }
    let result = audit(tx, key, action, "user", Some(before))?;
    Ok(result)
}

impl Profile {
    pub fn enabled(&self) -> bool {
        let s = self.settings.public();
        s["memory_enabled"] == true && s["memory_incognito"] == false && s["memory_mode"] != "off"
    }
    pub fn recall(&self, query: &str, cancel: &CancellationToken) -> Result<Vec<Value>> {
        Ok(self.recall_details(query, cancel)?.0)
    }
    pub fn recall_details(
        &self,
        query: &str,
        cancel: &CancellationToken,
    ) -> Result<(Vec<Value>, String, Option<&'static str>)> {
        use crate::recall::EmbeddingProvider;
        if !self.enabled() {
            return Ok((vec![], recall::Hash.model().into(), None));
        }
        let tx = self.db.unchecked_transaction()?;
        let semantic = self.settings.semantic();
        let mut model = if semantic {
            recall::provider(&self.e5)
        } else {
            &recall::Hash
        };
        let mut degraded = (semantic && self.e5.is_some() && model.model() == recall::Hash.model())
            .then_some("e5_suspended");
        let ranked = match recall::ranked(&tx, query, semantic, model, cancel) {
            Err(e)
                if model.model() != recall::Hash.model()
                    && matches!(e.kind, crate::core::ErrorKind::Unavailable) =>
            {
                model = &recall::Hash;
                degraded = Some("e5_unavailable");
                recall::ranked(&tx, query, semantic, model, cancel)?
            }
            result => result?,
        };
        let mut items = Vec::new();
        for (key, _) in ranked {
            items.push(get(&tx, &key)?)
        }
        tx.commit()?;
        Ok((items, model.model().to_owned(), degraded))
    }
    pub fn remember(&self, turn: &Turn, candidates: &Value) -> Result<()> {
        if !self.enabled() {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        consolidate(&tx, &turn.user, candidates)?;
        tx.commit()?;
        Ok(())
    }
}
pub fn consolidate(
    tx: &Connection,
    user: &crate::storage::Message,
    candidates: &Value,
) -> Result<()> {
    let source = user.content.to_lowercase();
    if [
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
    .any(|w| source.contains(w))
    {
        return Ok(());
    }

    for v in candidates.as_array().into_iter().flatten().take(3) {
        let text = v["value_text"].as_str().unwrap_or_default().trim();
        let pred = v["predicate"].as_str().unwrap_or_default().trim();
        let kind = v["kind"].as_str().unwrap_or_default();
        let confidence = v["confidence"].as_f64().unwrap_or_default();
        let importance = v["importance"].as_f64().unwrap_or_default();
        if !matches!(kind, "identity" | "goal" | "preference" | "skill")
            || v["subject"] != "user"
            || v["sensitivity"] != "normal"
            || !(0.85..=1.).contains(&confidence)
            || !(0.6..=1.).contains(&importance)
            || !(2..=400).contains(&text.chars().count())
            || !source.contains(&text.to_lowercase())
            || pred.is_empty()
            || pred.len() > 120
            || text.chars().filter(char::is_ascii_digit).count() > 5
        {
            continue;
        }
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_suppressions WHERE source_message_id=?)",
            [&user.id],
            |r| r.get::<_, bool>(0),
        )? {
            continue;
        }
        let prior=tx.query_row("SELECT id,value_text FROM memory_items WHERE relationship_id='primary' AND subject='user' AND predicate=?1 AND (value_text=?2 OR cardinality='single') AND status='active' ORDER BY value_text=?2 DESC,updated_at DESC LIMIT 1",params![pred,text],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
        let mut supersedes = None;
        if let Some((existing, value)) = prior {
            if value == text {
                let added=tx.execute("INSERT OR IGNORE INTO memory_evidence(id,entity_type,entity_id,message_id,episode_id,created_at) SELECT ?1,'fact',?2,?3,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM memory_evidence WHERE entity_type='fact' AND entity_id=?2 AND message_id=?3)",params![id(),existing,user.id,user.episode_id,now()])?;
                if added > 0 {
                    tx.execute("UPDATE memory_items SET source_message_ids_json=json_insert(source_message_ids_json,'$[#]',?1) WHERE id=?2 AND NOT EXISTS(SELECT 1 FROM json_each(source_message_ids_json) WHERE value=?1)",params![user.id,existing])?;
                }
            } else if v["supersedes_id"].as_str()==Some(existing.as_str()) && ["теперь","больше не","исправ","вместо","переехал","actually","instead"].iter().any(|w|source.contains(w)) && tx.execute("UPDATE memory_items SET status='superseded',valid_to=?1,updated_at=?1 WHERE id=?2 AND user_locked=0 AND cardinality='single' AND sensitivity='normal'",params![now(),existing])?==1{
 tx.execute("DELETE FROM memory_fts WHERE memory_id=?",[&existing])?;
 tx.execute("DELETE FROM semantic_vectors WHERE namespace='memory' AND item_id=?",[&existing])?;
 supersedes=Some(existing);
            } else {
                tx.execute("INSERT INTO memory_conflicts(id,relationship_id,existing_entity_type,existing_entity_id,proposed_entity_type,proposed_entity_id,reason,status,created_at) SELECT ?1,'primary','fact',?2,'message',?3,'single_slot_conflict','open',?4 WHERE NOT EXISTS(SELECT 1 FROM memory_conflicts WHERE existing_entity_id=?2 AND proposed_entity_id=?3)",params![id(),existing,user.id,now()])?;
            }
            if supersedes.is_none() {
                continue;
            }
        }
        let key = id();
        let at = now();
        let canonical = format!("user {pred} {text}");
        tx.execute("INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,value_text,canonical_text,search_text,importance,confidence,source_episode_id,source_message_ids_json,extractor_version,created_at,updated_at) VALUES(?1,'primary','user_profile',?2,'user',?3,?4,?5,?5,?6,?7,?8,?9,'character-v3',?10,?10)",params![key,kind,pred,text,canonical,importance,confidence,user.episode_id,json!([user.id]).to_string(),at])?;
        tx.execute("INSERT INTO memory_evidence(id,entity_type,entity_id,message_id,episode_id,created_at) VALUES(?,'fact',?,?,?,?)",params![id(),key,user.id,user.episode_id,at])?;
        if let Some(previous) = supersedes {
            tx.execute(
                "UPDATE memory_items SET superseded_by_id=? WHERE id=?",
                params![key, previous],
            )?;
            tx.execute("UPDATE memory_items SET supersedes_id=?1,cardinality='single',slot_key=(SELECT slot_key FROM memory_items WHERE id=?1) WHERE id=?2",params![previous,key])?;
            tx.execute("UPDATE memory_conflicts SET status='resolved',resolution='superseded',resolved_at=? WHERE existing_entity_id=? AND status='open'",params![at,previous])?;
        } else if v["cardinality"] == "single" {
            tx.execute(
                "UPDATE memory_items SET cardinality='single' WHERE id=?",
                [&key],
            )?;
        }
        audit(tx, &key, "autonomous_accepted", "assistant", None)?;
    }

    Ok(())
}

pub fn related(
    db: &Connection,
    topic: bool,
    status: Option<&str>,
    q: &str,
    limit: u32,
) -> Result<Vec<Value>> {
    let kind = if topic { "topic" } else { "commitment" };
    let fts = recall::fts(q);
    let (join, rank) = if fts.is_empty() {
        ("WHERE ?2 IS NOT NULL".to_owned(), String::new())
    } else {
        (
            format!(
                "JOIN memory_{kind}_fts f ON f.{kind}_id=t.id WHERE memory_{kind}_fts MATCH ?2"
            ),
            format!("bm25(memory_{kind}_fts),"),
        )
    };
    let order = if topic { "" } else { "t.importance DESC," };
    let mut stmt=db.prepare(&format!("SELECT t.* FROM memory_{kind}s t {join} AND t.relationship_id='primary' AND (?1 IS NULL OR t.status=?1) ORDER BY {rank}{order}t.updated_at DESC LIMIT ?3"))?;
    let mut list = stmt
        .query_map(params![status, fts, limit], object)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut evidence = db.prepare(
        "SELECT * FROM memory_evidence WHERE entity_type=? AND entity_id=? ORDER BY created_at,id",
    )?;
    for item in &mut list {
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        item["evidence"] = Value::Array(
            evidence
                .query_map([kind, &id], object)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        if topic {
            for (key, sql) in [
                (
                    "links",
                    "SELECT entity_type,entity_id FROM memory_topic_links WHERE topic_id=?",
                ),
                (
                    "versions",
                    "SELECT id,version,title,summary_text,reason,created_at FROM memory_topic_versions WHERE topic_id=? ORDER BY version DESC",
                ),
            ] {
                item[key] = Value::Array(
                    db.prepare_cached(sql)?
                        .query_map([&id], object)?
                        .collect::<rusqlite::Result<Vec<_>>>()?,
                );
            }
        }
    }
    Ok(list)
}
