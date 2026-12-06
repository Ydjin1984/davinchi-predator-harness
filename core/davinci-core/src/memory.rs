//! Durable memory with three retrieval signals: FTS5, optional embeddings and
//! recency/trust. Records follow candidate -> validated -> trusted and can never
//! store credentials: secrets are redacted before persistence.

use crate::error::{HarnessError, Result};
use crate::llm::ProviderRegistry;
use crate::model::{new_id, now, MemoryRecord, TrustLevel};
use crate::store::Store;
use async_trait::async_trait;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[async_trait]
pub trait Embedder: Send + Sync {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
    fn name(&self) -> &str;
}

pub struct ProviderEmbedder {
    registry: Arc<ProviderRegistry>,
    provider_id: String,
}

impl ProviderEmbedder {
    pub fn new(registry: Arc<ProviderRegistry>, provider_id: impl Into<String>) -> Self {
        Self { registry, provider_id: provider_id.into() }
    }
}

#[async_trait]
impl Embedder for ProviderEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.registry.embed(&self.provider_id, texts).await
    }
    fn name(&self) -> &str {
        "provider"
    }
}

#[derive(Clone)]
pub struct MemoryManager {
    store: Store,
    embedder: Arc<RwLock<Option<Arc<dyn Embedder>>>>,
}

impl MemoryManager {
    pub fn new(store: Store) -> Self {
        Self { store, embedder: Arc::new(RwLock::new(None)) }
    }

    pub fn set_embedder(&self, e: Arc<dyn Embedder>) {
        *self.embedder.write() = Some(e);
    }

    pub fn has_embedder(&self) -> bool {
        self.embedder.read().is_some()
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn save(&self, kind: &str, text: &str, source: &str, trust: TrustLevel) -> Result<MemoryRecord> {
        let clean = redact_secrets(text);
        if clean.trim().len() < 3 {
            return Err(HarnessError::InvalidInput("memory text is empty after redaction".into()));
        }
        if is_mostly_secret(text) {
            return Err(HarnessError::PermissionDenied(
                "запись похожа на секрет и не сохранена в память".into(),
            ));
        }
        let normalized = normalize(&clean);
        for existing in self.store.list_memory(500)? {
            if normalize(&existing.text) == normalized {
                let mut rec = existing;
                rec.text = clean;
                rec.updated_at = now();
                rec.uses += 1;
                self.store.upsert_memory(&rec)?;
                self.embed_async(rec.id.clone());
                return Ok(rec);
            }
        }
        let rec = MemoryRecord {
            id: new_id(),
            kind: kind.to_string(),
            text: clean,
            source: source.to_string(),
            trust,
            created_at: now(),
            updated_at: now(),
            uses: 0,
            score: None,
        };
        self.store.upsert_memory(&rec)?;
        self.embed_async(rec.id.clone());
        Ok(rec)
    }

    fn embed_async(&self, id: String) {
        let embedder = { self.embedder.read().clone() };
        let Some(embedder) = embedder else {
            return;
        };
        let store = self.store.clone();
        tokio::spawn(async move {
            if let Ok(Some(rec)) = store.get_memory(&id) {
                if let Ok(vectors) = embedder.embed(&[rec.text.clone()]).await {
                    if let Some(v) = vectors.first() {
                        let _ = store.set_memory_embedding(&id, v);
                    }
                }
            }
        });
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<MemoryRecord>> {
        let limit = limit.clamp(1, 50);
        let fts = self.store.search_memory_fts(query, limit * 3)?;
        let mut merged: HashMap<String, (MemoryRecord, f64)> = HashMap::new();
        for (rank, mut rec) in fts.into_iter().enumerate() {
            rec.score = Some(1.0 / (60.0 + rank as f64));
            merged.insert(rec.id.clone(), (rec, 1.0 / (60.0 + rank as f64)));
        }

        let embedder = { self.embedder.read().clone() };
        if let Some(embedder) = embedder {
            if let Ok(qv) = embedder.embed(&[query.to_string()]).await {
                if let Some(q) = qv.first() {
                    let all = self.store.memory_with_embeddings(2000)?;
                    let mut scored: Vec<(f64, MemoryRecord)> = all
                        .into_iter()
                        .filter_map(|(rec, v)| {
                            if v.len() != q.len() || v.is_empty() {
                                None
                            } else {
                                Some((cosine(q, &v), rec))
                            }
                        })
                        .collect();
                    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                    for (rank, (score, mut rec)) in scored.into_iter().take(limit * 3).enumerate() {
                        if score < 0.15 {
                            continue;
                        }
                        let rrf = 1.0 / (60.0 + rank as f64);
                        if let Some((existing, s)) = merged.get_mut(&rec.id) {
                            *s += rrf;
                            existing.score = Some(*s);
                        } else {
                            rec.score = Some(rrf);
                            merged.insert(rec.id.clone(), (rec, rrf));
                        }
                    }
                }
            }
        }

        let mut out: Vec<(MemoryRecord, f64)> = merged.into_values().collect();
        out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut result: Vec<MemoryRecord> = out.into_iter().take(limit).map(|(mut r, s)| {
            r.score = Some(s);
            r
        }).collect();
        for r in &mut result {
            r.uses = r.uses.saturating_add(1);
        }
        Ok(result)
    }

    pub async fn backfill_embeddings(&self, limit: usize) -> Result<usize> {
        let embedder = { self.embedder.read().clone() };
        let Some(embedder) = embedder else {
            return Ok(0);
        };
        let all = self.store.memory_with_embeddings(10_000)?;
        let have: std::collections::HashSet<String> = all.into_iter().map(|(r, _)| r.id).collect();
        let mut done = 0;
        for rec in self.store.list_memory(limit.max(100))? {
            if have.contains(&rec.id) || done >= limit {
                continue;
            }
            if let Ok(vecs) = embedder.embed(&[rec.text.clone()]).await {
                if let Some(v) = vecs.first() {
                    self.store.set_memory_embedding(&rec.id, v)?;
                    done += 1;
                }
            }
        }
        Ok(done)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<MemoryRecord>> {
        self.store.list_memory(limit)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        self.store.delete_memory(id)
    }

    pub fn set_trust(&self, id: &str, trust: TrustLevel) -> Result<()> {
        self.store.update_memory_trust(id, trust)
    }

    /// Merge duplicates by keeping the oldest record and folding the others in.
    pub fn merge_duplicates(&self) -> Result<usize> {
        let all = self.store.list_memory(5000)?;
        let mut seen: HashMap<String, MemoryRecord> = HashMap::new();
        let mut removed = 0;
        for rec in all {
            let key = normalize(&rec.text);
            if let Some(existing) = seen.get(&key) {
                if rec.created_at < existing.created_at {
                    self.store.delete_memory(&existing.id)?;
                    self.store.upsert_memory(&rec)?;
                    seen.insert(key, rec);
                } else {
                    self.store.delete_memory(&rec.id)?;
                }
                removed += 1;
            } else {
                seen.insert(key, rec);
            }
        }
        Ok(removed)
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += *x as f64 * *y as f64;
        na += (*x as f64).powi(2);
        nb += (*y as f64).powi(2);
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect()
}

/// Redact common credential shapes. This is a safety net, not a substitute for
/// the rule that agents must never ask for secrets.
pub fn redact_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for token in text.split_inclusive(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let t = token.trim();
        let lower = t.to_lowercase();
        let looks_secret = (t.starts_with("sk-") && t.len() > 20)
            || (lower.starts_with("bearer ") && t.len() > 24)
            || lower.contains("password=")
            || lower.contains("api_key=")
            || lower.contains("apikey=")
            || lower.contains("secret=")
            || (t.len() >= 40 && t.chars().filter(|c| c.is_ascii_hexdigit()).count() == t.len());
        if looks_secret {
            out.push_str("[REDACTED]");
        } else {
            out.push_str(token);
        }
    }
    out
}

pub fn is_mostly_secret(text: &str) -> bool {
    let redacted = redact_secrets(text);
    if redacted == text {
        return false;
    }
    let visible = redacted.replace("[REDACTED]", "").trim().to_string();
    visible.len() < 8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub kind: String,
    pub text: String,
    pub source: String,
}

/// Heuristic extraction used when no Memory Agent model call is available.
pub fn extract_candidates(text: &str, source: &str) -> Vec<MemoryCandidate> {
    let mut out = Vec::new();
    for sentence in text.split(['.', '!', '?', '\n']) {
        let s = sentence.trim();
        if s.len() < 12 || s.len() > 500 {
            continue;
        }
        let lower = s.to_lowercase();
        let is_pref = lower.contains("люблю") || lower.contains("предпочитаю") || lower.contains("не люблю") || lower.contains("i prefer") || lower.contains("i like");
        let is_project = lower.contains("проект") || lower.contains("project") || lower.contains("использую") || lower.contains("работаю над");
        if is_pref || is_project {
            out.push(MemoryCandidate {
                kind: if is_pref { "preference" } else { "project" }.into(),
                text: redact_secrets(s),
                source: source.into(),
            });
        }
    }
    out.truncate(5);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_keys() {
        let s = redact_secrets("ключ sk-abcdefghijklmnopqrstuvwxyz123456 и пароль password=hunter2");
        assert!(s.contains("[REDACTED]"));
        assert!(!s.contains("hunter2"));
    }

    #[tokio::test]
    async fn save_search_and_dedupe() {
        let store = Store::open_in_memory().unwrap();
        let m = MemoryManager::new(store);
        let rec = m.save("project", "Проект использует Rust и SQLite", "chat", TrustLevel::Candidate).unwrap();
        let again = m.save("project", "проект использует rust и sqlite", "chat", TrustLevel::Candidate).unwrap();
        assert_eq!(rec.id, again.id);
        let hits = m.search("Rust SQLite", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, rec.id);
    }

    #[tokio::test]
    async fn refuses_secret_only_record() {
        let store = Store::open_in_memory().unwrap();
        let m = MemoryManager::new(store);
        assert!(m.save("fact", "sk-abcdefghijklmnopqrstuvwxyz123456", "chat", TrustLevel::Candidate).is_err());
    }
}
