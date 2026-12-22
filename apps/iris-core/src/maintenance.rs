//! Profile maintenance runs on the sole SQLite writer while chat admission is paused.
use crate::core::{Error, Result};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub(crate) enum Action {
    History,
    Episode(String),
    Range {
        before: Option<String>,
        after: Option<String>,
    },
    Memory,
    Reset,
}

pub(crate) fn preview(db: &Connection) -> Result<Value> {
    let count = |sql: &str| -> rusqlite::Result<i64> { db.query_row(sql, [], |r| r.get(0)) };
    Ok(json!({
        "messages": count("SELECT COUNT(*) FROM conversation_messages WHERE timeline_id='primary-timeline'")?,
        "episodes": count("SELECT COUNT(*) FROM conversation_episodes WHERE timeline_id='primary-timeline'")?,
        "memories": count("SELECT COUNT(*) FROM memory_items WHERE relationship_id='primary' AND status NOT IN ('deleted','rejected','superseded')")?,
        "archived_memories": count("SELECT COUNT(*) FROM memory_items WHERE relationship_id='primary' AND status IN ('deleted','rejected','superseded')")?,
        "plans": count("SELECT COUNT(*) FROM memory_commitments")?,
    }))
}

pub(crate) fn apply(db: &mut Connection, action: Action) -> Result<Value> {
    let tx = db.transaction()?;
    if matches!(action, Action::Memory) {
        let keys = tx
            .prepare(
                "SELECT id FROM memory_items WHERE relationship_id='primary' AND status!='deleted'",
            )?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for key in &keys {
            crate::memory::change_in(&tx, key, "deleted", Value::Null)?;
        }
        tx.commit()?;
        return Ok(json!({"deleted":keys.len()}));
    }
    if let Action::Range { before, after } = action {
        if before.is_none() && after.is_none() {
            return Err(Error::invalid("Provide before and/or after timestamp"));
        }
        let mut ids = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id FROM conversation_messages WHERE timeline_id='primary-timeline'
                 AND (?1 IS NULL OR created_at<=?1) AND (?2 IS NULL OR created_at>=?2)",
            )?;
            for row in stmt.query_map(params![before, after], |r| r.get::<_, String>(0))? {
                ids.push(row?);
            }
        }
        for mid in &ids {
            let _ = tx.execute("DELETE FROM timeline_message_fts WHERE message_id=?1", [mid]);
            let _ = tx.execute("DELETE FROM conversation_observations WHERE message_id=?1", [mid]);
            let _ = tx.execute("DELETE FROM conversation_turn_state WHERE active_user_message_id=?1", [mid]);
            let _ = tx.execute("DELETE FROM conversation_messages WHERE id=?1", [mid]);
        }
        tx.execute(
            "UPDATE conversation_episodes SET message_count=(SELECT COUNT(*) FROM conversation_messages m WHERE m.episode_id=conversation_episodes.id) WHERE timeline_id='primary-timeline'",
            [],
        )?;
        tx.execute(
            "DELETE FROM conversation_episodes WHERE timeline_id='primary-timeline' AND message_count=0",
            [],
        )?;
        tx.execute(
            "UPDATE conversation_timelines SET latest_message_id=(SELECT id FROM conversation_messages WHERE timeline_id='primary-timeline' ORDER BY sequence_no DESC LIMIT 1), updated_at=?1 WHERE id='primary-timeline'",
            [crate::now()],
        )?;
        tx.commit()?;
        return Ok(json!({"deleted": ids.len()}));
    }
    let reset = matches!(action, Action::Reset);
    // v22 indexes and job queues include unscoped tables. Never clear another relationship.
    if reset
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM companion_relationships WHERE id!='primary')
         OR EXISTS(SELECT 1 FROM conversation_timelines WHERE id!='primary-timeline')
         OR EXISTS(SELECT 1 FROM memory_items WHERE relationship_id!='primary')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(Error::conflict(
            "Multiple relationships require separate maintenance",
        ));
    }
    let episode = if let Action::Episode(id) = action {
        Some(id)
    } else {
        None
    };
    tx.execute_batch(
        "CREATE TEMP TABLE iris_drop_episodes(id TEXT PRIMARY KEY);
 CREATE TEMP TABLE iris_drop_messages(id TEXT PRIMARY KEY, legacy INTEGER);",
    )?;
    let episodes=tx.execute("INSERT INTO iris_drop_episodes SELECT id FROM conversation_episodes WHERE timeline_id='primary-timeline' AND (?1 IS NULL OR id=?1)",[&episode])?;
    if episode.is_some() && episodes != 1 {
        return Err(Error::invalid("Unknown episode"));
    }
    let messages=tx.execute("INSERT INTO iris_drop_messages SELECT id,legacy_source_id FROM conversation_messages WHERE timeline_id='primary-timeline' AND (?1 IS NULL OR episode_id=?1)",[&episode])?;
    let table_exists = |name: &str| {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    if table_exists("messages")? {
        tx.execute(
            "DELETE FROM messages WHERE id IN (SELECT legacy FROM iris_drop_messages)",
            [],
        )?;
    }
    tx.execute_batch("DELETE FROM timeline_message_fts WHERE message_id IN (SELECT id FROM iris_drop_messages);
 DELETE FROM conversation_observations WHERE message_id IN (SELECT id FROM iris_drop_messages);
 DELETE FROM conversation_turn_state WHERE active_user_message_id IN (SELECT id FROM iris_drop_messages);
 DELETE FROM episode_summary_fts WHERE summary_id IN (SELECT id FROM episode_summaries WHERE episode_id IN iris_drop_episodes);
 DELETE FROM semantic_vectors WHERE namespace='episode_summary' AND item_id IN (SELECT id FROM episode_summaries WHERE episode_id IN iris_drop_episodes);
 DELETE FROM episode_summaries WHERE episode_id IN iris_drop_episodes;
 DELETE FROM episode_checkpoints WHERE episode_id IN iris_drop_episodes;
 DELETE FROM background_jobs WHERE json_extract(payload_json,'$.episode_id') IN iris_drop_episodes;
 DELETE FROM conversation_messages WHERE id IN (SELECT id FROM iris_drop_messages);
 DELETE FROM conversation_episodes WHERE id IN iris_drop_episodes;")?;
    if episode.is_none() {
        tx.execute(
            "DELETE FROM conversation_turn_state WHERE timeline_id='primary-timeline'",
            [],
        )?;
    }
    tx.execute("UPDATE conversation_timelines SET current_episode_id=CASE WHEN ?1 IS NULL OR current_episode_id=?1 THEN NULL ELSE current_episode_id END,latest_message_id=(SELECT id FROM conversation_messages WHERE timeline_id='primary-timeline' ORDER BY sequence_no DESC LIMIT 1), updated_at=?2 WHERE id='primary-timeline'",params![episode,crate::now()])?;
    tx.execute_batch("DROP TABLE iris_drop_messages; DROP TABLE iris_drop_episodes;")?;
    let result = if reset {
        let memories=tx.query_row("SELECT count(*) FROM memory_items WHERE relationship_id='primary' AND status!='deleted'",[],|r|r.get::<_,i64>(0))?;
        for table in [
            "character_emotion_causes",
            "character_reflections",
            "character_relationship_daily_budgets",
            "character_state_events",
            "character_participant_states",
            "character_state_snapshots",
            "memory_usage",
            "memory_evidence",
            "memory_topic_links",
            "memory_topic_versions",
            "memory_topic_fts",
            "memory_topics",
            "memory_commitment_fts",
            "memory_commitments",
            "memory_conflicts",
            "memory_retrieval_runs",
            "memory_operations",
            "graph_edge_evidence",
            "memory_contradictions",
            "graph_nodes_fts",
            "graph_edges",
            "graph_nodes",
            "memory_fts",
            "episode_summary_fts",
            "timeline_message_fts",
            "memory_audit",
            "memory_suppressions",
            "memory_clarifications",
            "memory_repair_runs",
            "consolidation_runs",
            "semantic_vectors",
            "semantic_index_state",
            "background_jobs",
            "memory_items",
        ] {
            if table_exists(table)? {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
            }
        }
        tx.execute(
            "UPDATE conversation_timelines SET active_session_id=NULL WHERE id='primary-timeline'",
            [],
        )?;
        tx.execute("UPDATE companion_relationships SET total_interactions=0,first_interaction_at=NULL,last_interaction_at=NULL WHERE id='primary'",[])?;
        json!({"episodes":episodes,"messages":messages,"memories":memories})
    } else if episode.is_some() {
        json!({"deleted_messages":messages})
    } else {
        json!({"deleted":messages})
    };
    tx.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_history_preserves_facts_and_rolls_back_on_failure() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema_v22.sql")).unwrap();
        db.execute_batch("INSERT INTO conversation_episodes(id,timeline_id,status,started_at,last_activity_at) VALUES('e','primary-timeline','closed','a','b');
 INSERT INTO conversation_messages(id,timeline_id,episode_id,role,content,status,input_mode,created_at,legacy_source_id) VALUES('m','primary-timeline','e','user','sample','completed','text','a',44);
 INSERT INTO memory_items(id,relationship_id,scope,kind,subject,predicate,value_text,canonical_text,extractor_version,created_at,updated_at) VALUES('fact','primary','user','fact','me','likes','tea','likes tea','1','a','a');
 CREATE TABLE messages(id INTEGER PRIMARY KEY); INSERT INTO messages VALUES(44),(55);
 INSERT INTO timeline_message_fts VALUES('m','sample');
 CREATE TRIGGER prevent BEFORE DELETE ON conversation_messages BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert!(apply(&mut db, Action::History).is_err());
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM timeline_message_fts", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        db.execute_batch("DROP TRIGGER prevent").unwrap();
        assert!(apply(&mut db, Action::Episode("other".into())).is_err());
        assert_eq!(
            apply(&mut db, Action::Episode("e".into())).unwrap()["deleted_messages"],
            1
        );
        assert_eq!(
            db.query_row("SELECT sum(id) FROM messages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            55
        );
        assert_eq!(apply(&mut db, Action::Memory).unwrap()["deleted"], 1);
        assert_eq!(apply(&mut db, Action::Reset).unwrap()["messages"], 0);
    }
}
