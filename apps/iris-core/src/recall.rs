use crate::core::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub trait EmbeddingProvider {
    fn model(&self) -> &str;
    fn embed(&self, text: &str) -> Result<Vec<f32>>;
    fn query(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(text)
    }
}
pub struct Hash;
impl EmbeddingProvider for Hash {
    fn model(&self) -> &str {
        "hash-multilingual-v1"
    }
    fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let mut v = vec![0f32; 256];
        let mut add = |feature: &str| {
            let digest = blake2b_simd::Params::new()
                .hash_length(8)
                .hash(feature.as_bytes());
            let b = digest.as_bytes();
            v[b[3] as usize] += if b[4] & 1 == 1 { 1. } else { -1. };
        };
        for token in text
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| !s.is_empty())
        {
            add(token);
            let chars: Vec<_> = token.chars().collect();
            if chars.len() < 3 {
                add(token)
            } else {
                for tri in chars.windows(3) {
                    add(&tri.iter().collect::<String>())
                }
            }
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0. {
            for x in &mut v {
                *x /= norm
            }
        }
        Ok(v)
    }
}

pub struct E5 {
    pub runtime: tokio::runtime::Handle,
    pub models: std::sync::Arc<crate::models::Models>,
}
impl E5 {
    fn encode(&self, op: &str, text: &str) -> Result<Vec<f32>> {
        // Storage owns a separate blocking thread, never a Tokio executor thread.
        let (_, bytes) = self
            .runtime
            .block_on(self.models.request(
                crate::models::Kind::E5,
                json!({"op":op,"text":text}),
                &[],
            ))
            .map_err(|_| crate::core::Error::unavailable("E5 offline"))?;
        if bytes.len() != 384 * 4 {
            return Err(crate::core::Error::unavailable("Invalid E5 dimension"));
        }
        Ok(bytes
            .chunks_exact(4)
            .map(|p| f32::from_le_bytes(p.try_into().unwrap()))
            .collect())
    }
}
impl EmbeddingProvider for E5 {
    fn model(&self) -> &str {
        "intfloat/multilingual-e5-small@614241f622f53c4eeff9890bdc4f31cfecc418b3"
    }
    fn embed(&self, text: &str) -> Result<Vec<f32>> {
        self.encode("passage", text)
    }
    fn query(&self, text: &str) -> Result<Vec<f32>> {
        self.encode("query", text)
    }
}
pub fn provider(e5: &Option<E5>) -> &dyn EmbeddingProvider {
    match e5 {
        Some(m) if m.models.status(crate::models::Kind::E5)["status"] != "suspended" => m,
        _ => &Hash,
    }
}

pub fn fts(q: &str) -> String {
    q.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 2)
        .take(64)
        .map(|s| format!("\"{s}\"*"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

// The cache has no source text. A Python write invalidates the corresponding vector as well.
fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS iris_recall(id TEXT PRIMARY KEY,model TEXT NOT NULL,vector BLOB NOT NULL);
 CREATE TRIGGER IF NOT EXISTS iris_recall_change AFTER UPDATE OF canonical_text,search_text,status,sensitivity,value_text ON memory_items BEGIN DELETE FROM iris_recall WHERE id=old.id; END;
 CREATE TRIGGER IF NOT EXISTS iris_recall_delete AFTER DELETE ON memory_items BEGIN DELETE FROM iris_recall WHERE id=old.id; END;")?;
    Ok(())
}
const ELIGIBLE: &str = "m.relationship_id='primary' AND m.status='active' AND m.sensitivity='normal' AND (m.expires_at IS NULL OR julianday(m.expires_at)>julianday('now')) AND (m.valid_to IS NULL OR julianday(m.valid_to)>julianday('now')) AND (m.valid_from IS NULL OR julianday(m.valid_from)<=julianday('now'))";
fn sync(
    db: &Connection,
    model: &dyn EmbeddingProvider,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<()> {
    prepare(db)?;
    let mut stmt=db.prepare(&format!("SELECT m.id,substr(coalesce(nullif(m.search_text,''),m.canonical_text),1,8192) FROM memory_items m WHERE {ELIGIBLE} AND NOT EXISTS(SELECT 1 FROM iris_recall r WHERE r.id=m.id AND r.model=?1)"))?;
    let mut rows = stmt.query([model.model()])?;
    let mut insert = db.prepare("INSERT OR REPLACE INTO iris_recall VALUES(?,?,?)")?;
    while let Some(row) = rows.next()? {
        if cancel.is_cancelled() {
            break;
        }
        let data: Vec<u8> = model
            .embed(&row.get::<_, String>(1)?)?
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        insert.execute(params![row.get::<_, String>(0)?, model.model(), data])?;
    }
    Ok(())
}
pub fn rebuild(db: &mut Connection, model: &dyn EmbeddingProvider) -> Result<Value> {
    let tx = db.transaction()?;
    prepare(&tx)?;
    tx.execute_batch("DELETE FROM iris_recall;DELETE FROM memory_fts;INSERT INTO memory_fts(memory_id,text) SELECT id,coalesce(nullif(search_text,''),canonical_text) FROM memory_items WHERE status='active';")?;
    sync(&tx, model, &Default::default())?;
    let n: i64 = tx.query_row("SELECT count(*) FROM iris_recall", [], |r| r.get(0))?;
    tx.commit()?;
    Ok(json!({"indexed":n}))
}
pub fn ranked(
    db: &Connection,
    q: &str,
    semantic: bool,
    model: &dyn EmbeddingProvider,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<(String, f32)>> {
    let mut best = Vec::with_capacity(9);
    let query = fts(q);
    let mut lexical = Vec::new();
    if !query.is_empty() {
        let mut stmt=db.prepare(&format!("SELECT m.id FROM memory_fts JOIN memory_items m ON m.id=memory_fts.memory_id WHERE {ELIGIBLE} AND memory_fts MATCH ? ORDER BY bm25(memory_fts),m.importance DESC,m.id LIMIT 16"))?;
        for id in stmt.query_map([query], |r| r.get::<_, String>(0))? {
            lexical.push(id?)
        }
    }
    if !semantic {
        return Ok(lexical.into_iter().take(8).map(|id| (id, 1.)).collect());
    }
    sync(db, model, cancel)?;
    if cancel.is_cancelled() {
        return Ok(vec![]);
    }
    let vector = model.query(q)?;
    let mut stmt=db.prepare(&format!("SELECT r.id,r.vector FROM iris_recall r JOIN memory_items m ON m.id=r.id WHERE {ELIGIBLE} AND r.model=?"))?;
    let mut rows = stmt.query([model.model()])?;
    while let Some(row) = rows.next()? {
        if cancel.is_cancelled() {
            break;
        }
        let id: String = row.get(0)?;
        let data: Vec<u8> = row.get(1)?;
        if data.len() != vector.len() * 4 {
            continue;
        }
        let cos = vector
            .iter()
            .zip(data.chunks_exact(4))
            .map(|(x, b)| x * f32::from_le_bytes(b.try_into().unwrap()))
            .sum::<f32>();
        let bonus = lexical
            .iter()
            .position(|k| k == &id)
            .map_or(0., |i| 0.25 / (1. + i as f32));
        if bonus > 0. || cos >= 0.25 {
            best.push((id, cos + bonus));
            best.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            best.truncate(8);
        }
    }
    Ok(best)
}

pub fn related(
    db: &Connection,
    q: &str,
    model: &dyn EmbeddingProvider,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<Value>> {
    if cancel.is_cancelled() {
        return Ok(vec![]);
    }
    let query = model.query(q)?;
    let mut result = Vec::new();
    for (namespace, sql) in [
        (
            "episode_summary",
            "SELECT substr(s.summary_text,1,1000) FROM episode_summaries s JOIN conversation_episodes e ON e.id=s.episode_id WHERE s.superseded_at IS NULL AND e.timeline_id='primary-timeline' AND e.status='closed' ORDER BY s.created_at DESC LIMIT -1 OFFSET 2",
        ),
        (
            "topic_memory",
            "SELECT substr(title||' '||summary_text,1,1000) FROM memory_topics WHERE relationship_id='primary' AND status='active'",
        ),
        (
            "commitment_memory",
            "SELECT substr(title||' '||details,1,1000) FROM memory_commitments WHERE relationship_id='primary' AND status='open'",
        ),
    ] {
        let mut best = Vec::new();
        let mut st = db.prepare(sql)?;
        for row in st.query_map([], |r| r.get::<_, String>(0))? {
            if cancel.is_cancelled() {
                return Ok(vec![]);
            }
            let text = row?;
            let score = query
                .iter()
                .zip(model.embed(&text)?)
                .map(|(x, y)| x * y)
                .sum::<f32>();
            if score >= 0.3 {
                best.push((score, text));
                best.sort_by(|a, b| b.0.total_cmp(&a.0));
                best.truncate(2);
            }
        }
        for (_, text) in best {
            result.push(json!({(namespace):text}));
        }
    }
    Ok(result)
}
