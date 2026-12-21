//! One job per transaction on the profile writer. No lease can outlive a rollback.
use crate::{
    core::{Core, Result},
    id, now,
    storage::Profile,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::{sync::Arc, time::Duration};

fn shorten(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        s.chars().take(n - 1).chain(['…']).collect()
    }
}
fn summarize(db: &Connection, episode: &str) -> rusqlite::Result<()> {
    let ready:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM conversation_episodes WHERE timeline_id='primary-timeline' AND id=? AND status='closed' AND summary_status!='summarized')",[episode],|r|r.get(0))?;
    if !ready {
        return Ok(());
    }
    let mut st=db.prepare("SELECT id,substr(COALESCE(NULLIF(corrected_content,''),content),1,1000) FROM conversation_messages WHERE episode_id=? AND role='user' AND status='completed' AND coalesce(json_extract(metadata_json,'$.memory_excluded'),0)=0 AND coalesce(json_extract(metadata_json,'$.response_failed'),0)=0 ORDER BY sequence_no")?;
    let mut ids = Vec::new();
    let mut texts = Vec::new();
    let mut topics = Vec::new();
    let mut decisions = Vec::new();
    let mut questions = std::collections::VecDeque::new();
    let mut rows = st.query([episode])?;
    while let Some(row) = rows.next()? {
        let text: String = row.get(1)?;
        let lower = text.to_lowercase();
        ids.push(row.get::<_, String>(0)?);
        for word in lower.split_whitespace() {
            if topics.len() >= 8 {
                break;
            }
            let word = word.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
            if word.chars().count() >= 5 && !topics.contains(&word) {
                topics.push(word)
            }
        }
        let decision = [
            "решил",
            "нужно",
            "не делать",
            "будем",
            "договорились",
            "план",
        ]
        .iter()
        .any(|w| lower.contains(w));
        if decision && decisions.len() < 6 {
            decisions.push(text.clone())
        }
        if text.contains('?') {
            questions.push_back(text.clone());
            if questions.len() > 4 {
                questions.pop_front();
            }
        }
        let priority = if [
            "у меня",
            "мой ",
            "моя ",
            "я изучаю",
            "я работаю",
            "я люблю",
            "я живу",
        ]
        .iter()
        .any(|w| lower.contains(w))
        {
            2
        } else if decision
            || ["сделай", "почему", "как", "проблема", "ошибка", "важно"]
                .iter()
                .any(|w| lower.contains(w))
        {
            1
        } else {
            0
        };
        texts.push((priority, ids.len(), text));
        // Keep the first, the most significant middle turns, and the latest turn.
        if texts.len() > 6 {
            let remove = (1..texts.len() - 1)
                .min_by_key(|&i| (texts[i].0, texts[i].1))
                .unwrap();
            texts.remove(remove);
        }
    }
    if texts.is_empty() {
        return Ok(());
    }
    let n = texts.len();
    let body = texts
        .iter()
        .map(|(_, _, s)| shorten(s, 700 / n))
        .collect::<Vec<_>>()
        .join(if n > 3 { " ... " } else { " | " });
    let mut summary = format!("Диалог: {body}");
    if !decisions.is_empty() {
        summary.push_str(&format!(
            " — Решения: {}",
            decisions
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        ))
    }
    if !questions.is_empty() {
        summary.push_str(&format!(
            " — Вопросы: {}",
            questions
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        ))
    }
    let mut affect=db.prepare("SELECT DISTINCT event_kind FROM character_state_events WHERE relationship_id='primary' AND created_at BETWEEN (SELECT started_at FROM conversation_episodes WHERE id=?1) AND (SELECT last_activity_at FROM conversation_episodes WHERE id=?1) ORDER BY created_at")?;
    let mut labels = Vec::new();
    for kind in affect.query_map([episode], |r| r.get::<_, String>(0))? {
        labels.push(match kind?.as_str() {
            "insult" => "обида / резкость в общении",
            "apology" => "примирение и искренние извинения",
            "praise" => "похвала и взаимное тепло",
            "shared_success" => "общий успех и радость",
            "broken_promise" => "нарушенное обещание и осадок",
            "promise_made" => "зафиксированное обещание",
            "vulnerability" => "личное раскрытие и доверие",
            "user_frustration" => "переживание и поддержка",
            _ => continue,
        });
    }
    let suffix = if labels.is_empty() {
        String::new()
    } else {
        format!(" — Эмоциональный фон: {}", labels.join(", "))
    };
    let summary = shorten(&summary, 1000 - suffix.chars().count()) + &suffix;
    let version: i64 = db.query_row(
        "SELECT coalesce(max(version),0)+1 FROM episode_summaries WHERE episode_id=?",
        [episode],
        |r| r.get(0),
    )?;
    let key = id();
    let at = now();
    db.execute(
        "UPDATE episode_summaries SET superseded_at=? WHERE episode_id=? AND superseded_at IS NULL",
        params![at, episode],
    )?;
    db.execute("INSERT INTO episode_summaries(id,episode_id,version,summary_text,topics_json,decisions_json,open_loops_json,source_message_ids_json,prompt_version,created_at) VALUES(?,?,?,?,?,?,?,?,'rust-extractive-v1',?)",params![key,episode,version,summary,json!(topics).to_string(),json!(decisions).to_string(),json!(questions).to_string(),json!(ids).to_string(),at])?;
    db.execute(
        "INSERT INTO episode_summary_fts(summary_id,text) VALUES(?,?)",
        params![key, summary],
    )?;
    db.execute(
        "UPDATE conversation_episodes SET summary_status='summarized',summary_version=? WHERE id=?",
        params![version, episode],
    )?;
    Ok(())
}
fn step(p: &mut Profile) -> Result<Option<Duration>> {
    let tx = p.db.transaction()?;
    let job=tx.query_row("SELECT id,json_extract(payload_json,'$.episode_id'),max(0,(julianday(available_at)-julianday('now'))*86400.0),attempts FROM background_jobs WHERE type='episode_summary' AND status='pending' ORDER BY available_at,id LIMIT 1",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,f64>(2)?,r.get::<_,i64>(3)?))).optional()?;
    let Some((key, episode, delay, attempts)) = job else {
        return Ok(None);
    };
    if delay > 0. {
        return Ok(Some(Duration::from_secs_f64(delay)));
    }
    tx.execute_batch("SAVEPOINT summary_job")?;
    let result = episode
        .ok_or(rusqlite::Error::InvalidQuery)
        .and_then(|episode| summarize(&tx, &episode));
    if result.is_err() {
        tx.execute_batch("ROLLBACK TO summary_job; RELEASE summary_job")?;
        let retry = (chrono::Utc::now() + chrono::Duration::seconds(30)).to_rfc3339();
        tx.execute("UPDATE background_jobs SET attempts=attempts+1,status=?,updated_at=?,available_at=?,error_text='Episode summary failed' WHERE id=?",params![if attempts>=2{"failed"}else{"pending"},now(),retry,key])?;
    } else {
        tx.execute_batch("RELEASE summary_job")?;
        tx.execute("UPDATE background_jobs SET status='completed',attempts=attempts+1,updated_at=?1,completed_at=?1,error_text=NULL WHERE id=?2",params![now(),key])?;
    }
    tx.commit()?;
    Ok(Some(Duration::ZERO))
}
pub async fn run(core: Arc<Core>) {
    let stop = core.shutdown_token();
    while !stop.is_cancelled() {
        let delay = match core.store.call(step).await {
            Ok(Some(Duration::ZERO)) => continue,
            Ok(delay) => delay,
            Err(_) => {
                core.events.publish(
                    "episode.error",
                    "error",
                    "Summary queue unavailable",
                    json!({}),
                );
                Some(Duration::from_secs(30))
            }
        };
        tokio::select! {_=stop.cancelled()=>break,_=core.summary_wake.notified()=>{},_=async{match delay{Some(d)=>tokio::time::sleep(d).await,None=>std::future::pending().await}}=>{}}
    }
}
