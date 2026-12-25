use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params, types::ValueRef};
use serde_json::{Map, Value, json};
use uuid::Uuid;

pub fn ensure_schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS memory_commitments (
          id TEXT PRIMARY KEY, relationship_id TEXT NOT NULL, kind TEXT NOT NULL,
          title TEXT NOT NULL, details TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'open',
          importance REAL NOT NULL DEFAULT 0.6, confidence REAL NOT NULL DEFAULT 0.7,
          user_locked INTEGER NOT NULL DEFAULT 0, due_at TEXT, source_episode_id TEXT,
          extractor_version TEXT NOT NULL DEFAULT 'memory-v11', created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL, completed_at TEXT, target_slot TEXT
        );
        CREATE TABLE IF NOT EXISTS scheduled_reminders (
          commitment_id TEXT PRIMARY KEY REFERENCES memory_commitments(id) ON DELETE CASCADE,
          source_key TEXT NOT NULL UNIQUE, timezone_label TEXT NOT NULL,
          revision TEXT NOT NULL, delivered_at TEXT, created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS reminder_reschedules (
          source_key TEXT PRIMARY KEY,
          commitment_id TEXT NOT NULL REFERENCES scheduled_reminders(commitment_id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_scheduled_reminders_delivery ON scheduled_reminders(delivered_at);
        CREATE INDEX IF NOT EXISTS idx_commitments_due ON memory_commitments(status, due_at);
        CREATE INDEX IF NOT EXISTS idx_commitments_due_julian ON memory_commitments(status, julianday(due_at));
    ")?;
    Ok(())
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::AutoSi, false)
}
fn parse_due(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .context("Укажите время с часовым поясом.")
}
fn valid_due(s: &str, now: DateTime<Utc>) -> Result<String> {
    let due = parse_due(s)?;
    if due <= now || due > now + Duration::days(366 * 5) {
        bail!("Выберите будущую дату в пределах пяти лет.");
    }
    Ok(stamp(due))
}
fn valid_title(s: &str) -> Result<&str> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > 500 {
        bail!("Укажите короткий текст напоминания.");
    }
    Ok(s)
}
fn row_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut obj = Map::new();
    for (i, col) in row.as_ref().column_names().iter().enumerate() {
        let v = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(n) => json!(n),
            ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
            ValueRef::Blob(_) => Value::Null,
        };
        obj.insert((*col).to_owned(), v);
    }
    Ok(Value::Object(obj))
}
const SELECT: &str = "SELECT c.*, r.timezone_label, r.revision AS delivery_token, r.delivered_at FROM memory_commitments c JOIN scheduled_reminders r ON c.id=r.commitment_id";
pub fn list(db: &Connection, due_only: bool) -> Result<Value> {
    list_at(db, due_only, &stamp(Utc::now()))
}
fn list_at(db: &Connection, due_only: bool, at: &str) -> Result<Value> {
    let sql = if due_only {
        format!("{SELECT} WHERE c.status='open' AND r.delivered_at IS NULL AND julianday(c.due_at)<=julianday(?1) ORDER BY julianday(c.due_at), c.created_at")
    } else {
        format!("{SELECT} ORDER BY julianday(c.due_at), c.created_at")
    };
    let mut stmt = db.prepare(&sql)?;
    let rows = if due_only {
        stmt.query_map([at], row_json)?
    } else {
        stmt.query_map([], row_json)?
    };
    let items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!(items))
}
pub fn get(db: &Connection, id: &str) -> Result<Value> {
    db.query_row(&format!("{SELECT} WHERE c.id=?1"), [id], row_json)
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("Напоминание не найдено"))
}
pub fn create(
    db: &Connection,
    title: &str,
    due_at: &str,
    timezone_label: &str,
    source_key: Option<&str>,
) -> Result<Value> {
    if let Some(key) = source_key {
        if let Some(id) = db
            .query_row(
                "SELECT commitment_id FROM scheduled_reminders WHERE source_key=?1",
                [key],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return get(db, &id);
        }
    }
    let now = Utc::now();
    let due = valid_due(due_at, now)?;
    let title = valid_title(title)?;
    let key = source_key
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    let id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("iris:reminder:{key}").as_bytes(),
    )
    .simple()
    .to_string();
    let revision = Uuid::new_v4().simple().to_string();
    let tz = if timezone_label.is_empty() {
        due_at
            .strip_suffix('Z')
            .map(|_| "+00:00")
            .unwrap_or_else(|| {
                if due_at.len() >= 6 {
                    &due_at[due_at.len() - 6..]
                } else {
                    ""
                }
            })
    } else {
        timezone_label
    };
    if tz.chars().count() > 80 {
        bail!("Укажите короткое название часового пояса.");
    }
    db.execute_batch("SAVEPOINT reminder_create")?;
    let result = (|| -> Result<()> {
        db.execute("INSERT INTO memory_commitments(id,relationship_id,kind,title,details,status,importance,confidence,user_locked,due_at,extractor_version,created_at,updated_at) VALUES(?1,'primary','open_loop',?2,'','open',0.6,1,1,?3,'reminder-v1',?4,?4)", params![id,title,due,stamp(now)])?;
        db.execute("INSERT INTO scheduled_reminders(commitment_id,source_key,timezone_label,revision,created_at) VALUES(?1,?2,?3,?4,?5)", params![id,key,tz,revision,stamp(now)])?;
        refresh_fts(db, &id)?;
        Ok(())
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO reminder_create")?;
    }
    db.execute_batch("RELEASE reminder_create")?;
    result?;
    get(db, &id)
}

fn refresh_fts(db: &Connection, id: &str) -> Result<()> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='memory_commitment_fts')",
        [],
        |r| r.get(0),
    )?;
    if exists {
        db.execute(
            "DELETE FROM memory_commitment_fts WHERE commitment_id=?1",
            [id],
        )?;
        db.execute("INSERT INTO memory_commitment_fts(commitment_id,text) SELECT id,title || ' ' || details FROM memory_commitments WHERE id=?1", [id])?;
    }
    Ok(())
}

pub fn update(db: &Connection, id: &str, patch: &Value) -> Result<Value> {
    let obj = patch.as_object().context("Ожидается объект напоминания.")?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "title" | "status" | "due_at" | "delivery_token"
        ) {
            bail!("Неизвестное поле напоминания.");
        }
    }
    let current = get(db, id)?;
    let str_field = |key: &str| -> Result<Option<&str>> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => Ok(Some(v.as_str().context("Ожидается строка.")?)),
        }
    };
    let title = str_field("title")?.map(valid_title).transpose()?;
    let status = str_field("status")?;
    if status.is_some_and(|s| !matches!(s, "open" | "completed" | "cancelled")) {
        bail!("Неизвестное состояние напоминания.");
    }
    let due = str_field("due_at")?
        .filter(|s| !s.is_empty())
        .map(|s| valid_due(s, Utc::now()))
        .transpose()?;
    if let Some(token) = str_field("delivery_token")? {
        if current["delivery_token"].as_str() != Some(token) {
            bail!("Срок или состояние напоминания уже изменились.");
        }
    }
    let title = title.filter(|s| current["title"].as_str() != Some(*s));
    if title.is_none() && status.is_none() && due.is_none() {
        return Ok(current);
    }
    let now = stamp(Utc::now());
    db.execute_batch("SAVEPOINT reminder_update")?;
    let result = (|| -> Result<()> {
        db.execute("UPDATE memory_commitments SET title=COALESCE(?2,title), status=COALESCE(?3,status), due_at=COALESCE(?4,due_at), updated_at=?5, completed_at=CASE WHEN ?3 IS NULL THEN completed_at WHEN ?3='completed' THEN ?5 ELSE NULL END WHERE id=?1", params![id,title,status,due,now])?;
        if status.is_some() || due.is_some() {
            db.execute("UPDATE scheduled_reminders SET revision=?2, delivered_at=NULL WHERE commitment_id=?1", params![id,Uuid::new_v4().simple().to_string()])?;
        } else if current["delivered_at"].is_null() {
            db.execute(
                "UPDATE scheduled_reminders SET revision=?2 WHERE commitment_id=?1",
                params![id, Uuid::new_v4().simple().to_string()],
            )?;
        }
        if title.is_some() {
            refresh_fts(db, id)?;
        }
        Ok(())
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO reminder_update")?;
    }
    db.execute_batch("RELEASE reminder_update")?;
    result?;
    get(db, id)
}

pub fn acknowledge(db: &Connection, id: &str, token: &str) -> Result<bool> {
    let now = stamp(Utc::now());
    Ok(db.execute("UPDATE scheduled_reminders SET delivered_at=?3 WHERE commitment_id=?1 AND revision=?2 AND delivered_at IS NULL AND EXISTS (SELECT 1 FROM memory_commitments c WHERE c.id=scheduled_reminders.commitment_id AND c.status='open' AND julianday(c.due_at)<=julianday(?3))", params![id,token,now])? == 1)
}

fn next_due(db: &Connection, at: &str) -> Result<Option<DateTime<Utc>>> {
    let due: Option<String> = db.query_row("SELECT c.due_at FROM memory_commitments c JOIN scheduled_reminders r ON r.commitment_id=c.id WHERE c.status='open' AND r.delivered_at IS NULL AND julianday(c.due_at)>julianday(?1) ORDER BY julianday(c.due_at) LIMIT 1", [at], |r| r.get(0)).optional()?;
    due.map(|s| parse_due(&s)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_profile_schema_and_due_query_are_idempotent() -> Result<()> {
        let db = Connection::open_in_memory()?;
        ensure_schema(&db)?;
        ensure_schema(&db)?;
        let due = Utc::now() + Duration::hours(1);
        create(&db, "Проверка", &stamp(due), "UTC", None)?;
        assert_eq!(list_at(&db, true, &stamp(due - Duration::minutes(1)))?.as_array().unwrap().len(), 0);
        assert_eq!(list_at(&db, true, &stamp(due + Duration::minutes(1)))?.as_array().unwrap().len(), 1);
        let index: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='idx_commitments_due_julian'",
            [], |r| r.get(0),
        )?;
        assert_eq!(index, 1);
        Ok(())
    }

    #[test]
    fn lifecycle_and_idempotency() -> Result<()> {
        let db = Connection::open_in_memory()?;
        ensure_schema(&db)?;
        let due = stamp(Utc::now() + Duration::hours(1));
        let item = create(&db, "Позвонить", &due, "UTC", Some("turn:1"))?;
        let id = item["id"].as_str().unwrap();
        let token = item["delivery_token"].as_str().unwrap();
        assert_eq!(
            create(&db, "Другое", &due, "UTC", Some("turn:1"))?["id"],
            item["id"]
        );
        assert!(!acknowledge(&db, id, token)?);
        assert!(next_due(&db, &stamp(Utc::now()))?.is_some());
        let edited = update(
            &db,
            id,
            &json!({"title":"Позвонить домой","delivery_token":token}),
        )?;
        assert_ne!(edited["delivery_token"], item["delivery_token"]);
        assert!(
            update(
                &db,
                id,
                &json!({"status":"cancelled","delivery_token":token})
            )
            .is_err()
        );
        update(&db, id, &json!({"status":"cancelled"}))?;
        assert!(next_due(&db, &stamp(Utc::now()))?.is_none());
        Ok(())
    }
}

/// Reschedule the most recent reminder requested in the same conversation session.
/// A repeated turn reuses its recorded result.
pub fn reschedule(db: &Connection, source_id: &str, due: DateTime<Utc>) -> Result<Option<Value>> {
    let key = format!("turn:{source_id}");
    if let Some(id) = db
        .query_row(
            "SELECT commitment_id FROM reminder_reschedules WHERE source_key=?1",
            [&key],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return get(db, &id).map(Some);
    }
    let id: Option<String> = db
        .query_row(
            "
        SELECT r.commitment_id FROM scheduled_reminders r
        JOIN conversation_messages origin ON r.source_key = 'turn:' || origin.id
        JOIN conversation_messages request ON request.id = ?1
        WHERE origin.session_id IS request.session_id AND origin.timeline_id = request.timeline_id
          AND origin.sequence_no < request.sequence_no
        ORDER BY origin.sequence_no DESC LIMIT 1
    ",
            [source_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else {
        return Ok(None);
    };
    let current = get(db, &id)?;
    if current["status"] != "open" {
        return Ok(Some(current));
    }
    if due <= Utc::now() {
        return Ok(Some(json!({"status":"time_passed"})));
    }
    db.execute_batch("SAVEPOINT reminder_reschedule")?;
    let result = (|| -> Result<Value> {
        let item = update(db, &id, &json!({"due_at": stamp(due)}))?;
        db.execute(
            "INSERT INTO reminder_reschedules(source_key,commitment_id) VALUES(?1,?2)",
            params![key, id],
        )?;
        Ok(item)
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO reminder_reschedule")?;
    }
    db.execute_batch("RELEASE reminder_reschedule")?;
    result.map(Some)
}

pub async fn schedule(core: std::sync::Arc<crate::core::Core>) {
    let stop = core.shutdown_token();
    let mut sent = std::collections::HashSet::new();
    loop {
        let snapshot = core
            .store
            .call(|p| {
                if p.settings.public()["reminders_enabled"] == false {
                    return Ok((json!([]), None));
                }
                let at = stamp(Utc::now());
                let err = |_| crate::core::Error::unavailable("Reminder storage unavailable");
                Ok((
                    list_at(&p.db, true, &at).map_err(err)?,
                    next_due(&p.db, &at).map_err(err)?,
                ))
            })
            .await;
        let delay = match snapshot {
            Ok((items, next)) => {
                let mut pending = std::collections::HashSet::new();
                for row in items.as_array().into_iter().flatten() {
                    let key = (row["id"].to_string(), row["delivery_token"].to_string());
                    if !sent.contains(&key) {
                        core.events
                            .publish("reminder.due", "info", "Reminder due", row.clone());
                    }
                    pending.insert(key);
                }
                sent = pending;
                next.map(|t| (t - Utc::now()).to_std().unwrap_or_default())
            }
            Err(_) => {
                core.events.publish(
                    "reminder.error",
                    "error",
                    "Reminder storage unavailable",
                    json!({}),
                );
                Some(std::time::Duration::from_secs(30))
            }
        };
        tokio::select! {_=stop.cancelled()=>break,_=core.reminder_wake.notified()=>{},_=async{match delay{Some(d)=>tokio::time::sleep(d).await,None=>std::future::pending().await}}=>{}}
    }
}
