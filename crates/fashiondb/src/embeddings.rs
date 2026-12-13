//! Local embedding store (port of `fashiondb/embeddings.py`).
//!
//! The deterministic hash projection is the default and is verified against Python.  An optional
//! Ollama (`/api/embeddings`) backend is available via `FASHIONDB_EMBED_BACKEND=ollama` (NOT verified
//! against a real model; only against a local fake HTTP server).  `mlx` falls back to the hash
//! projection exactly like Python does when `mlx` is not importable.

use crate::db;
use anyhow::{anyhow, Result};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::path::Path;

pub const DEFAULT_MODEL: &str = "hash-proj-v1";
pub const DEFAULT_DIM: usize = 64;

pub fn hash_embed(text: &str, dim: usize) -> Vec<f64> {
    let mut vec = vec![0.0f64; dim];
    let lower = text.to_lowercase();
    let mut tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.is_empty() {
        tokens.push("_empty_");
    }
    for tok in tokens {
        let digest = Sha256::digest(tok.as_bytes());
        for i in 0..digest.len().min(dim) {
            vec[i % dim] += (digest[i] as f64 - 128.0) / 128.0;
        }
    }
    let mut norm = vec.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm == 0.0 {
        norm = 1.0;
    }
    vec.iter().map(|v| v / norm).collect()
}

/// Deterministic stand-in for a sentence-transformer used to exercise model-dependent code paths in
/// tests: hash embedding + 1.5 * constant bias, re-normalised (mirrors `parity/fashiondb/shims/stubs.py`).
pub fn biased_hash_embed(text: &str) -> Vec<f64> {
    let t = hash_embed(text, DEFAULT_DIM);
    let b = hash_embed("fashion rule bias", DEFAULT_DIM);
    let v: Vec<f64> = t.iter().zip(&b).map(|(a, b)| a + 1.5 * b).collect();
    let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let n = if n == 0.0 { 1.0 } else { n };
    v.iter().map(|x| x / n).collect()
}

pub fn pack(vec: &[f64]) -> Vec<u8> {
    vec.iter().flat_map(|v| (*v as f32).to_le_bytes()).collect()
}

pub fn unpack(blob: &[u8], dim: usize) -> Vec<f64> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c) as f64)
        .take(dim)
        .collect()
}

pub fn ensure_embeddings_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS embeddings (
          id INTEGER PRIMARY KEY,
          owner_type TEXT NOT NULL,
          owner_id TEXT NOT NULL,
          model TEXT NOT NULL,
          dim INTEGER NOT NULL,
          vector BLOB NOT NULL,
          UNIQUE(owner_type, owner_id, model)
        );",
    )?;
    Ok(())
}

/// Something that turns text into an embedding (hash projection or an HTTP backend).
pub trait Embedder {
    fn embed(&self, text: &str, model: Option<&str>, dim: usize) -> Result<(String, Vec<f64>)>;
}

pub struct HashEmbedder {
    pub backend: String,
}

impl Embedder for HashEmbedder {
    fn embed(&self, text: &str, model: Option<&str>, dim: usize) -> Result<(String, Vec<f64>)> {
        let name = model.map(str::to_string).unwrap_or_else(|| {
            if self.backend == "mlx" {
                "mlx-mlx".into()
            } else {
                DEFAULT_MODEL.into()
            }
        });
        if self.backend == "mlx" {
            // `import mlx.core` fails off Apple Silicon -> python falls back to the default model name
            return Ok((DEFAULT_MODEL.into(), hash_embed(text, dim)));
        }
        Ok((name, hash_embed(text, dim)))
    }
}

/// Ollama `/api/embeddings` backend (NOT verified against a real model).
pub struct OllamaEmbedder {
    pub base_url: String,
    pub model: String,
}

impl Embedder for OllamaEmbedder {
    fn embed(&self, text: &str, model: Option<&str>, _dim: usize) -> Result<(String, Vec<f64>)> {
        let model = model.unwrap_or(&self.model).to_string();
        let body = serde_json::json!({"model": model, "prompt": text});
        let resp: serde_json::Value = crate::http::post_json(
            &format!("{}/api/embeddings", self.base_url.trim_end_matches('/')),
            &body,
        )?;
        let v: Vec<f64> = resp["embedding"]
            .as_array()
            .ok_or_else(|| anyhow!("no embedding in response"))?
            .iter()
            .filter_map(|x| x.as_f64())
            .collect();
        let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        let n = if n == 0.0 { 1.0 } else { n };
        Ok((format!("ollama-{model}"), v.iter().map(|x| x / n).collect()))
    }
}

/// Backend chosen by `FASHIONDB_EMBED_BACKEND` (`hash` default, `mlx` -> hash fallback, `ollama`).
pub fn default_embedder() -> Box<dyn Embedder> {
    let backend = std::env::var("FASHIONDB_EMBED_BACKEND")
        .unwrap_or_else(|_| "hash".into())
        .to_lowercase();
    if backend == "ollama" {
        return Box::new(OllamaEmbedder {
            base_url: std::env::var("FASHIONDB_OLLAMA_URL")
                .unwrap_or_else(|_| "http://localhost:11434".into()),
            model: std::env::var("FASHIONDB_OLLAMA_EMBED_MODEL")
                .unwrap_or_else(|_| "nomic-embed-text".into()),
        });
    }
    Box::new(HashEmbedder { backend })
}

pub fn upsert_embedding(
    conn: &Connection,
    emb: &dyn Embedder,
    owner_type: &str,
    owner_id: &str,
    text: &str,
) -> Result<String> {
    ensure_embeddings_schema(conn)?;
    let (model_name, vec) = emb.embed(text, None, DEFAULT_DIM)?;
    conn.execute(
        "INSERT INTO embeddings (owner_type, owner_id, model, dim, vector) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(owner_type, owner_id, model) DO UPDATE SET dim=excluded.dim, vector=excluded.vector",
        rusqlite::params![owner_type, owner_id, model_name, vec.len() as i64, pack(&vec)],
    )?;
    Ok(model_name)
}

pub fn cosine(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub owner_id: String,
    pub model: String,
    pub score: f64,
}

pub fn similar(
    conn: &Connection,
    emb: &dyn Embedder,
    query: &str,
    owner_type: &str,
    top_k: usize,
    model: Option<&str>,
) -> Result<Vec<Hit>> {
    ensure_embeddings_schema(conn)?;
    let (query_model, q) = emb.embed(query, model, DEFAULT_DIM)?;
    // Without an explicit model, compare only against vectors from the query's own model: vectors from
    // another model live in a different space, and zipping them gives meaningless scores.
    let want_model = model.unwrap_or(query_model.as_str());
    let mut stmt =
        conn.prepare("SELECT owner_id, model, dim, vector FROM embeddings WHERE owner_type=?")?;
    let mut rows = stmt.query([owner_type])?;
    let mut scored = Vec::new();
    while let Some(r) = rows.next()? {
        let (owner_id, m, dim, blob): (String, String, i64, Vec<u8>) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
        if m != want_model {
            continue;
        }
        let vec = unpack(&blob, dim.max(0) as usize);
        scored.push(Hit {
            owner_id,
            model: m,
            score: cosine(&q, &vec),
        });
    }
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(top_k);
    Ok(scored)
}

pub fn embed_rules_from_db(db_path: Option<&Path>) -> Result<usize> {
    let conn = db::connect(db_path)?;
    ensure_embeddings_schema(&conn)?;
    let emb = default_embedder();
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT rule_key, claim FROM rules")?;
        let it = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        it.collect::<rusqlite::Result<_>>()?
    };
    conn.execute_batch("BEGIN")?;
    for (k, c) in &rows {
        upsert_embedding(&conn, emb.as_ref(), "rule", k, c)?;
    }
    conn.execute_batch("COMMIT")?;
    Ok(rows.len())
}
