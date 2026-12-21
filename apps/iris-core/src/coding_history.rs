//! Existing task history remains accessible without starting a Docker daemon.
use crate::{
    core::{Error, Result},
    memory::object,
    now,
    storage::Profile,
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub fn tasks(
    p: &mut Profile,
    key: Option<String>,
    limit: u32,
    cancel: bool,
) -> Result<Option<Value>> {
    if !p.settings.coding_enabled() {
        return Err(Error::conflict(
            "Coding Agent is unavailable. Manage it in Skills.",
        ));
    }
    let tx = p.db.transaction()?;
    let Some(key) = key else {
        let mut stmt = tx.prepare("SELECT * FROM coding_tasks ORDER BY created_at DESC LIMIT ?")?;
        let mut list = stmt
            .query_map([limit.clamp(1, 300)], object)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for item in &mut list {
            item["events"] = json!([]);
            item["instructions"] = json!([]);
        }
        return Ok(Some(Value::Array(list)));
    };
    if cancel {
        let at = now();
        let changed=tx.execute("UPDATE coding_tasks SET cancellation_requested=1,status=CASE WHEN status IN ('pending','waiting_for_input') THEN 'cancelled' ELSE status END,completed_at=CASE WHEN status IN ('pending','waiting_for_input') THEN ?1 ELSE completed_at END,updated_at=?1 WHERE id=?2 AND cancellation_requested=0 AND status NOT IN ('cancelled','applied','failed','review_ready','conflicted')",params![at,key])?;
        if changed > 0 {
            tx.execute("INSERT INTO coding_task_events(task_id,type,level,message,payload_json,created_at) VALUES(?,'task.cancel_requested','warning','Cancellation requested','{}',?)",params![key,at])?;
        }
    }
    let Some(mut item) = tx
        .query_row("SELECT * FROM coding_tasks WHERE id=?", [&key], object)
        .optional()?
    else {
        return Ok(None);
    };
    for field in ["events", "instructions"] {
        let mut stmt = tx.prepare(&format!(
            "SELECT * FROM coding_task_{field} WHERE task_id=? ORDER BY id"
        ))?;
        item[field] = Value::Array(
            stmt.query_map([&key], object)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        );
    }
    tx.commit()?;
    Ok(Some(item))
}
