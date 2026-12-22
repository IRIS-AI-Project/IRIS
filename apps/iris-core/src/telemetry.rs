//! Active conversation usage tracking (`conversation_usage` table) and
//! persistent LLM token/cost telemetry (`data/llmdebug.db`).
//! Mirrors Python `conversation/usage.py`, `llm/telemetry.py`, and `llm/pricing.py`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    sync::Mutex,
    time::Instant,
};

use chrono::{DateTime, Datelike, Timelike, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::{core::Result, now};

const IDLE_SECONDS: f64 = 300.0;
const MAX_RECORDS: usize = 10_000;

pub struct UsageTracker {
    seconds: f64,
    started_at: String,
    last_tick: Instant,
    deadline: Option<Instant>,
    paused: bool,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
}

impl UsageTracker {
    pub fn load(db: &Connection, paused: bool) -> Self {
        let row: Option<(f64, String)> = db
            .query_row(
                "SELECT active_seconds,tracking_started_at FROM conversation_usage WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (seconds, started_at) = row.unwrap_or_else(|| {
            let stamp = now();
            let _ = db.execute(
                "INSERT OR IGNORE INTO conversation_usage(id,active_seconds,tracking_started_at) VALUES(1,0,?1)",
                [&stamp],
            );
            (0.0, stamp)
        });
        Self {
            seconds: seconds.max(0.0),
            started_at,
            last_tick: Instant::now(),
            deadline: None,
            paused,
            seen: HashSet::new(),
            seen_order: VecDeque::new(),
        }
    }

    fn advance(&mut self) -> Instant {
        let current = Instant::now();
        if let Some(deadline) = self.deadline {
            if !self.paused {
                let end = current.min(deadline);
                if end > self.last_tick {
                    self.seconds += (end - self.last_tick).as_secs_f64();
                }
            }
        }
        self.last_tick = current;
        current
    }

    pub fn record_activity(&mut self, event_id: &str) {
        if self.paused || self.seen.contains(event_id) {
            return;
        }
        let current = self.advance();
        self.seen.insert(event_id.to_owned());
        self.seen_order.push_back(event_id.to_owned());
        if self.seen_order.len() > 4096 {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }
        self.deadline = Some(current + std::time::Duration::from_secs_f64(IDLE_SECONDS));
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.advance();
        self.paused = paused;
        self.deadline = None;
    }

    pub fn snapshot(&mut self) -> Value {
        self.advance();
        json!({
            "active_seconds": self.seconds as i64,
            "tracking_started_at": self.started_at,
        })
    }

    pub fn persist(&mut self, db: &Connection) {
        self.advance();
        let _ = db.execute(
            "INSERT INTO conversation_usage(id,active_seconds,tracking_started_at) VALUES(1,?1,?2)
             ON CONFLICT(id) DO UPDATE SET active_seconds=excluded.active_seconds",
            params![self.seconds, self.started_at],
        );
    }
}

pub fn is_deepseek_peak(ts_secs: f64) -> bool {
    let Some(dt) = DateTime::from_timestamp(ts_secs as i64, 0) else {
        return false;
    };
    if dt.weekday().num_days_from_monday() >= 5 {
        return false;
    }
    let h = dt.hour();
    (1..4).contains(&h) || (6..10).contains(&h)
}

pub fn estimate_cost_usd(
    model: &str,
    ts_secs: f64,
    cache_hit: i64,
    cache_miss: i64,
    completion: i64,
) -> f64 {
    let peak = is_deepseek_peak(ts_secs);
    let pro = model.contains("pro");
    let (r_hit, r_miss, r_out) = match (pro, peak) {
        (true, true) => (0.044, 1.32, 3.96),
        (true, false) => (0.022, 0.66, 1.98),
        (false, true) => (0.006, 0.30, 1.20),
        (false, false) => (0.003, 0.15, 0.60),
    };
    ((cache_hit.max(0) as f64 * r_hit)
        + (cache_miss.max(0) as f64 * r_miss)
        + (completion.max(0) as f64 * r_out))
        / 1_000_000.0
}

#[derive(Clone, Debug)]
pub struct LlmRecord {
    pub timestamp: f64,
    pub request_id: String,
    pub purpose: String,
    pub model: String,
    pub streaming: bool,
    pub thinking: bool,
    pub max_tokens: Option<i64>,
    pub message_count: i64,
    pub input_chars: i64,
    pub usage_available: bool,
    pub prompt: i64,
    pub completion: i64,
    pub total: i64,
    pub reasoning: i64,
    pub cache_hit: i64,
    pub cache_miss: i64,
    pub latency: f64,
    pub finish_reason: Option<String>,
    pub status: String,
    pub error_type: Option<String>,
    pub logical_attempt: i64,
}

impl LlmRecord {
    pub fn to_json(&self) -> Value {
        json!({
            "timestamp": self.timestamp,
            "request_id": self.request_id,
            "purpose": self.purpose,
            "model": self.model,
            "streaming": self.streaming,
            "thinking": self.thinking,
            "max_tokens": self.max_tokens,
            "message_count": self.message_count,
            "input_chars": self.input_chars,
            "usage_available": self.usage_available,
            "prompt": self.prompt,
            "completion": self.completion,
            "total": self.total,
            "reasoning": self.reasoning,
            "cache_hit": self.cache_hit,
            "cache_miss": self.cache_miss,
            "latency": self.latency,
            "latency_ms": (self.latency * 1000.0 * 100.0).round() / 100.0,
            "finish_reason": self.finish_reason,
            "status": self.status,
            "error_type": self.error_type,
            "logical_attempt": self.logical_attempt,
        })
    }
}

pub struct LlmTelemetry {
    db_path: std::path::PathBuf,
    records: Mutex<VecDeque<LlmRecord>>,
}

impl LlmTelemetry {
    pub fn open(profile: &Path) -> Self {
        let db_path = profile.join("data/llmdebug.db");
        let this = Self {
            db_path,
            records: Mutex::new(VecDeque::new()),
        };
        let _ = this.init_and_load();
        this
    }

    fn connect(&self) -> Result<Connection> {
        if let Some(parent) = self.db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let db = Connection::open(&self.db_path)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        Ok(db)
    }

    fn init_and_load(&self) -> Result<()> {
        let db = self.connect()?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS llm_telemetry_records (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp REAL NOT NULL, request_id TEXT NOT NULL, purpose TEXT NOT NULL,
                model TEXT NOT NULL, streaming INTEGER NOT NULL, thinking INTEGER NOT NULL,
                max_tokens INTEGER, message_count INTEGER NOT NULL, input_chars INTEGER NOT NULL,
                usage_available INTEGER NOT NULL, prompt INTEGER NOT NULL, completion INTEGER NOT NULL,
                total INTEGER NOT NULL, reasoning INTEGER NOT NULL, cache_hit INTEGER NOT NULL,
                cache_miss INTEGER NOT NULL, latency REAL NOT NULL, finish_reason TEXT,
                status TEXT NOT NULL, error_type TEXT, logical_attempt INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_llm_telemetry_timestamp ON llm_telemetry_records(timestamp);
            CREATE INDEX IF NOT EXISTS idx_llm_telemetry_purpose ON llm_telemetry_records(purpose);",
        )?;
        let mut stmt = db.prepare(
            "SELECT timestamp,request_id,purpose,model,streaming,thinking,max_tokens,
                    message_count,input_chars,usage_available,prompt,completion,total,
                    reasoning,cache_hit,cache_miss,latency,finish_reason,status,error_type,logical_attempt
             FROM llm_telemetry_records ORDER BY timestamp DESC, id DESC LIMIT ?1",
        )?;
        let mut loaded: Vec<LlmRecord> = stmt
            .query_map([MAX_RECORDS as i64], |r| {
                Ok(LlmRecord {
                    timestamp: r.get(0)?,
                    request_id: r.get(1)?,
                    purpose: r.get(2)?,
                    model: r.get(3)?,
                    streaming: r.get::<_, i64>(4)? != 0,
                    thinking: r.get::<_, i64>(5)? != 0,
                    max_tokens: r.get(6)?,
                    message_count: r.get(7)?,
                    input_chars: r.get(8)?,
                    usage_available: r.get::<_, i64>(9)? != 0,
                    prompt: r.get(10)?,
                    completion: r.get(11)?,
                    total: r.get(12)?,
                    reasoning: r.get(13)?,
                    cache_hit: r.get(14)?,
                    cache_miss: r.get(15)?,
                    latency: r.get(16)?,
                    finish_reason: r.get(17)?,
                    status: r.get(18)?,
                    error_type: r.get(19)?,
                    logical_attempt: r.get(20)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        loaded.reverse();
        *self.records.lock().unwrap() = loaded.into_iter().collect();
        Ok(())
    }

    pub fn record(&self, rec: LlmRecord) {
        {
            let mut guard = self.records.lock().unwrap();
            if guard.len() >= MAX_RECORDS {
                guard.pop_front();
            }
            guard.push_back(rec.clone());
        }
        if let Ok(db) = self.connect() {
            let _ = db.execute(
                "INSERT INTO llm_telemetry_records(
                    timestamp,request_id,purpose,model,streaming,thinking,max_tokens,
                    message_count,input_chars,usage_available,prompt,completion,total,
                    reasoning,cache_hit,cache_miss,latency,finish_reason,status,error_type,logical_attempt
                ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
                params![
                    rec.timestamp, rec.request_id, rec.purpose, rec.model,
                    i64::from(rec.streaming), i64::from(rec.thinking), rec.max_tokens,
                    rec.message_count, rec.input_chars, i64::from(rec.usage_available),
                    rec.prompt, rec.completion, rec.total, rec.reasoning,
                    rec.cache_hit, rec.cache_miss, rec.latency, rec.finish_reason,
                    rec.status, rec.error_type, rec.logical_attempt
                ],
            );
        }
    }

    pub fn record_usage(&self, purpose: &str, model: &str, streaming: bool, max_tokens: i64, message_count: usize, input_chars: usize, latency_secs: f64, usage: Option<&Value>, ok: bool, finish_reason: Option<&str>) {
        let prompt = usage.and_then(|u| u["prompt_tokens"].as_i64()).unwrap_or(0);
        let completion = usage.and_then(|u| u["completion_tokens"].as_i64()).unwrap_or(0);
        let total = usage.and_then(|u| u["total_tokens"].as_i64()).unwrap_or(prompt + completion);
        let reasoning = usage.and_then(|u| u["completion_tokens_details"]["reasoning_tokens"].as_i64()).unwrap_or(0);
        let cache_hit = usage.and_then(|u| u["prompt_cache_hit_tokens"].as_i64()).unwrap_or(0);
        let cache_miss = usage.and_then(|u| u["prompt_cache_miss_tokens"].as_i64()).unwrap_or((prompt - cache_hit).max(0));
        self.record(LlmRecord {
            timestamp: Utc::now().timestamp_millis() as f64 / 1000.0,
            request_id: crate::id(),
            purpose: purpose.to_owned(),
            model: model.to_owned(),
            streaming,
            thinking: false,
            max_tokens: Some(max_tokens),
            message_count: message_count as i64,
            input_chars: input_chars as i64,
            usage_available: usage.is_some(),
            prompt,
            completion,
            total,
            reasoning,
            cache_hit,
            cache_miss,
            latency: latency_secs,
            finish_reason: finish_reason.map(str::to_owned),
            status: if ok { "success" } else { "error" }.to_owned(),
            error_type: if ok { None } else { Some("provider_error".to_owned()) },
            logical_attempt: 1,
        });
    }

    pub fn total_tokens(&self) -> i64 {
        self.records.lock().unwrap().iter().map(|r| r.total).sum()
    }

    pub fn reset(&self) -> usize {
        let cleared = {
            let mut guard = self.records.lock().unwrap();
            let n = guard.len();
            guard.clear();
            n
        };
        if let Ok(db) = self.connect() {
            let _ = db.execute("DELETE FROM llm_telemetry_records", []);
        }
        cleared
    }

    pub fn records_page(&self, limit: usize, offset: usize, purpose: Option<&str>) -> Value {
        let guard = self.records.lock().unwrap();
        let filtered: Vec<&LlmRecord> = guard
            .iter()
            .rev()
            .filter(|r| purpose.is_none_or(|p| p.is_empty() || r.purpose == p))
            .collect();
        let total = filtered.len();
        let items: Vec<Value> = filtered
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(LlmRecord::to_json)
            .collect();
        json!({"items": items, "total": total, "limit": limit, "offset": offset})
    }

    fn aggregate(window: &str, purpose: Option<&str>, recs: &[&LlmRecord]) -> Value {
        let mut prompt = 0i64;
        let mut completion = 0i64;
        let mut total = 0i64;
        let mut reasoning = 0i64;
        let mut cache_hit = 0i64;
        let mut cache_miss = 0i64;
        let mut success = 0usize;
        let mut errors = 0usize;
        let mut streaming = 0usize;
        let mut input_chars = 0i64;
        let mut usage_avail = 0usize;
        let mut latencies: Vec<f64> = Vec::with_capacity(recs.len());
        let mut status_counts: HashMap<&str, usize> = HashMap::new();
        let mut model_counts: HashMap<&str, usize> = HashMap::new();
        for r in recs {
            prompt += r.prompt;
            completion += r.completion;
            total += r.total;
            reasoning += r.reasoning;
            cache_hit += r.cache_hit;
            cache_miss += r.cache_miss;
            input_chars += r.input_chars;
            if r.status == "success" { success += 1 } else { errors += 1 }
            if r.streaming { streaming += 1 }
            if r.usage_available { usage_avail += 1 }
            latencies.push(r.latency);
            *status_counts.entry(&r.status).or_default() += 1;
            *model_counts.entry(&r.model).or_default() += 1;
        }
        latencies.sort_by(|a, b| a.total_cmp(b));
        let lat_total: f64 = latencies.iter().sum();
        let lat_avg = if latencies.is_empty() { 0.0 } else { lat_total / latencies.len() as f64 };
        let lat_max = latencies.last().copied().unwrap_or(0.0);
        let lat_p95 = if latencies.is_empty() {
            0.0
        } else {
            let idx = ((latencies.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(latencies.len() - 1);
            latencies[idx]
        };
        json!({
            "window": window,
            "purpose": purpose,
            "request_count": recs.len(),
            "success_count": success,
            "error_count": errors,
            "streaming_count": streaming,
            "thinking_count": 0,
            "logical_attempts": recs.len(),
            "input_chars": input_chars,
            "usage_available_count": usage_avail,
            "usage_unavailable_count": recs.len() - usage_avail,
            "prompt": prompt,
            "completion": completion,
            "total": total,
            "reasoning": reasoning,
            "cache_hit": cache_hit,
            "cache_miss": cache_miss,
            "latency_total": lat_total,
            "latency_average": lat_avg,
            "latency_max": lat_max,
            "latency_p95": lat_p95,
            "status_counts": status_counts,
            "model_counts": model_counts,
            "finish_reason_counts": {},
            "error_type_counts": {},
        })
    }

    pub fn usage_windows(&self) -> Value {
        let now_ts = Utc::now().timestamp_millis() as f64 / 1000.0;
        let guard = self.records.lock().unwrap();
        let mut out = serde_json::Map::new();
        for (name, secs) in [("5m", 300.0), ("30m", 1800.0), ("24h", 86400.0)] {
            let boundary = now_ts - secs;
            let recs: Vec<&LlmRecord> = guard.iter().filter(|r| r.timestamp >= boundary).collect();
            let mut per_purpose: HashMap<&str, Vec<&LlmRecord>> = HashMap::new();
            for r in &recs {
                per_purpose.entry(&r.purpose).or_default().push(r);
            }
            let mut pp_map = serde_json::Map::new();
            for (p, list) in per_purpose {
                pp_map.insert(p.to_owned(), Self::aggregate(name, Some(p), &list));
            }
            out.insert(
                name.to_owned(),
                json!({
                    "overall": Self::aggregate(name, None, &recs),
                    "per_purpose": pp_map,
                }),
            );
        }
        Value::Object(out)
    }

    pub fn stats(&self, timeframe: &str) -> Value {
        let now_ts = Utc::now().timestamp_millis() as f64 / 1000.0;
        let boundary = match timeframe {
            "24h" => now_ts - 86_400.0,
            "7d" => now_ts - 7.0 * 86_400.0,
            "30d" => now_ts - 30.0 * 86_400.0,
            _ => 0.0,
        };
        let guard = self.records.lock().unwrap();
        let recs: Vec<&LlmRecord> = guard.iter().filter(|r| r.timestamp >= boundary).collect();
        let mut total_tokens = 0i64;
        let mut prompt_tokens = 0i64;
        let mut completion_tokens = 0i64;
        let mut reasoning_tokens = 0i64;
        let mut cache_hit_tokens = 0i64;
        let mut cache_miss_tokens = 0i64;
        let mut success = 0usize;
        let mut errors = 0usize;
        let mut cost = 0.0f64;
        let mut latencies = Vec::with_capacity(recs.len());
        let mut by_purpose: HashMap<String, (usize, i64, i64, i64, i64)> = HashMap::new();
        let mut by_model: HashMap<String, (usize, i64, i64, i64)> = HashMap::new();
        let bucket_secs = if timeframe == "24h" { 3600.0 } else { 86_400.0 };
        let mut buckets: std::collections::BTreeMap<i64, (i64, i64, i64, i64, usize)> = std::collections::BTreeMap::new();

        for r in &recs {
            total_tokens += r.total;
            prompt_tokens += r.prompt;
            completion_tokens += r.completion;
            reasoning_tokens += r.reasoning;
            cache_hit_tokens += r.cache_hit;
            cache_miss_tokens += r.cache_miss;
            if r.status == "success" { success += 1 } else { errors += 1 }
            cost += estimate_cost_usd(&r.model, r.timestamp, r.cache_hit, r.cache_miss, r.completion);
            latencies.push(r.latency * 1000.0);
            let p = by_purpose.entry(r.purpose.clone()).or_default();
            p.0 += 1; p.1 += r.prompt; p.2 += r.completion; p.3 += r.total; p.4 += r.cache_hit;
            let m = by_model.entry(r.model.clone()).or_default();
            m.0 += 1; m.1 += r.prompt; m.2 += r.completion; m.3 += r.total;
            let b = ((r.timestamp / bucket_secs).floor() * bucket_secs) as i64;
            let e = buckets.entry(b).or_default();
            e.0 += r.total; e.1 += r.prompt; e.2 += r.completion; e.3 += r.cache_hit; e.4 += 1;
        }
        latencies.sort_by(|a, b| a.total_cmp(b));
        let avg_ms = if latencies.is_empty() { 0.0 } else { latencies.iter().sum::<f64>() / latencies.len() as f64 };
        let p95_ms = if latencies.is_empty() {
            0.0
        } else {
            let idx = ((latencies.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(latencies.len() - 1);
            latencies[idx]
        };
        let cache_total = cache_hit_tokens + cache_miss_tokens;
        let cache_hit_rate = if cache_total > 0 { cache_hit_tokens as f64 / cache_total as f64 } else { 0.0 };
        let timeseries: Vec<Value> = buckets
            .into_iter()
            .map(|(ts, (tot, pr, co, ch, cnt))| {
                let label = DateTime::from_timestamp(ts, 0)
                    .map(|d| {
                        if timeframe == "24h" {
                            d.format("%H:00").to_string()
                        } else {
                            d.format("%Y-%m-%d").to_string()
                        }
                    })
                    .unwrap_or_default();
                json!({"timestamp": ts, "label": label, "total": tot, "prompt": pr, "completion": co, "cache_hit": ch, "request_count": cnt})
            })
            .collect();
        let bp: serde_json::Map<String, Value> = by_purpose
            .into_iter()
            .map(|(k, v)| (k, json!({"request_count": v.0, "prompt": v.1, "completion": v.2, "total": v.3, "cache_hit": v.4})))
            .collect();
        let bm: serde_json::Map<String, Value> = by_model
            .into_iter()
            .map(|(k, v)| (k, json!({"request_count": v.0, "prompt": v.1, "completion": v.2, "total": v.3})))
            .collect();
        json!({
            "timeframe": timeframe,
            "total_tokens": total_tokens,
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "reasoning_tokens": reasoning_tokens,
            "cache_hit_tokens": cache_hit_tokens,
            "cache_miss_tokens": cache_miss_tokens,
            "cache_hit_rate": (cache_hit_rate * 10_000.0).round() / 10_000.0,
            "request_count": recs.len(),
            "success_count": success,
            "error_count": errors,
            "latency_avg_ms": (avg_ms * 100.0).round() / 100.0,
            "latency_p95_ms": (p95_ms * 100.0).round() / 100.0,
            "estimated_cost_usd": (cost * 1_000_000.0).round() / 1_000_000.0,
            "by_purpose": bp,
            "by_model": bm,
            "timeseries": timeseries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pricing_and_telemetry_stats() {
        let dir = tempfile::tempdir().unwrap();
        let tel = LlmTelemetry::open(dir.path());
        tel.record_usage("chat", "deepseek-flash", false, 900, 3, 200, 0.25, Some(&json!({"prompt_tokens": 100, "completion_tokens": 50, "total_tokens": 150, "prompt_cache_hit_tokens": 40, "prompt_cache_miss_tokens": 60})), true, Some("stop"));
        assert_eq!(tel.total_tokens(), 150);
        let stats = tel.stats("all");
        assert_eq!(stats["request_count"], 1);
        assert!(stats["estimated_cost_usd"].as_f64().unwrap() > 0.0);
        assert_eq!(tel.reset(), 1);
        assert_eq!(tel.total_tokens(), 0);
    }
}
