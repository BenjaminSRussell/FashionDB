//! SQLite fashion rules store (port of `fashiondb/db.py`).

use crate::util::ensure_parent;
use anyhow::{anyhow, Result};
use rusqlite::{types::Value as Sql, types::ValueRef, Connection};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const DEFAULT_DB: &str = "data/fashiondb.db";

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sources (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL DEFAULT 'json',
  path TEXT
);

CREATE TABLE IF NOT EXISTS scrape_runs (
  id INTEGER PRIMARY KEY,
  source_id INTEGER REFERENCES sources(id),
  started_at TEXT NOT NULL DEFAULT (datetime('now')),
  finished_at TEXT,
  notes TEXT
);

CREATE TABLE IF NOT EXISTS posts (
  id INTEGER PRIMARY KEY,
  source_id INTEGER REFERENCES sources(id),
  external_id TEXT,
  url TEXT,
  title TEXT,
  raw_json TEXT,
  UNIQUE(source_id, external_id)
);

CREATE TABLE IF NOT EXISTS rules (
  id INTEGER PRIMARY KEY,
  source_id INTEGER REFERENCES sources(id),
  rule_key TEXT NOT NULL,
  claim TEXT NOT NULL,
  category TEXT,
  formality TEXT,
  confidence REAL,
  polarity TEXT,
  strength TEXT,
  embedding_ref TEXT,
  context_json TEXT,
  source_url TEXT,
  UNIQUE(source_id, rule_key)
);

CREATE VIRTUAL TABLE IF NOT EXISTS rules_fts USING fts5(
  claim, category, content='rules', content_rowid='id'
);
";

pub fn connect(db_path: Option<&Path>) -> Result<Connection> {
    let path: PathBuf = db_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DB));
    ensure_parent(&path)?;
    let conn = Connection::open(&path)?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

/// `sha256(claim.strip().lower() [+ "|" + source_url.strip()])[:24]`
pub fn rule_key_for(claim: &str, source_url: Option<&str>) -> String {
    let mut h = Sha256::new();
    h.update(claim.trim().to_lowercase().as_bytes());
    if let Some(u) = source_url.filter(|u| !u.is_empty()) {
        h.update(b"|");
        h.update(u.trim().as_bytes());
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex[..24].to_string()
}

pub fn upsert_source(conn: &Connection, slug: &str, kind: &str, path: Option<&str>) -> Result<i64> {
    conn.execute(
        "INSERT INTO sources (slug, kind, path) VALUES (?, ?, ?) ON CONFLICT(slug) DO UPDATE SET kind=excluded.kind, path=excluded.path",
        rusqlite::params![slug, kind, path],
    )?;
    Ok(conn.query_row("SELECT id FROM sources WHERE slug=?", [slug], |r| r.get(0))?)
}

/// Convert a JSON value to the SQLite value Python's `sqlite3` would bind (bool -> int; list/dict unsupported).
pub fn json_to_sql(v: &Value) -> Result<Sql> {
    Ok(match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(*b as i64),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().ok_or_else(|| anyhow!("number out of range"))?),
        },
        Value::String(s) => Sql::Text(s.clone()),
        _ => {
            return Err(anyhow!(
                "Error binding parameter: type '{}' is not supported",
                crate::pyjson::py_type_name(v)
            ))
        }
    })
}

/// Rule fields as loosely typed JSON values (mirrors the Python keyword arguments).
#[derive(Default)]
pub struct RuleParams {
    pub source_id: i64,
    pub claim: Value,
    pub category: Value,
    pub formality: Value,
    pub confidence: Value,
    pub polarity: Value,
    pub strength: Value,
    pub embedding_ref: Value,
    pub context: Option<Map<String, Value>>,
    pub source_url: Value,
    pub rule_key: Value,
}

pub fn upsert_rule(conn: &Connection, p: &RuleParams) -> Result<()> {
    let key: Sql = if crate::pyjson::truthy(&p.rule_key) {
        json_to_sql(&p.rule_key)?
    } else {
        let claim = match &p.claim {
            Value::String(s) => s.as_str(),
            Value::Null => "",
            _ => return Err(anyhow!("claim must be a string to derive rule_key")),
        };
        let url = p.source_url.as_str();
        Sql::Text(rule_key_for(claim, url))
    };
    let ctx = crate::pyjson::dumps(
        &Value::Object(p.context.clone().unwrap_or_default()),
        None,
        false,
    );
    conn.execute(
        "INSERT INTO rules (source_id, rule_key, claim, category, formality, confidence, polarity, strength, embedding_ref, context_json, source_url)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(source_id, rule_key) DO UPDATE SET
           claim=excluded.claim, category=excluded.category, formality=excluded.formality, confidence=excluded.confidence,
           polarity=excluded.polarity, strength=excluded.strength, embedding_ref=excluded.embedding_ref,
           context_json=excluded.context_json, source_url=excluded.source_url",
        rusqlite::params![
            p.source_id,
            key,
            json_to_sql(&p.claim)?,
            json_to_sql(&p.category)?,
            json_to_sql(&p.formality)?,
            json_to_sql(&p.confidence)?,
            json_to_sql(&p.polarity)?,
            json_to_sql(&p.strength)?,
            json_to_sql(&p.embedding_ref)?,
            ctx,
            json_to_sql(&p.source_url)?,
        ],
    )?;
    Ok(())
}

pub fn count_rules(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT count(*) FROM rules", [], |r| r.get(0))?)
}

/// SQLite value -> JSON (blobs unsupported).
pub fn sql_to_json(v: ValueRef<'_>) -> Result<Value> {
    Ok(match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => return Err(anyhow!("blob values are not supported here")),
    })
}

pub fn export_rules_json(conn: &Connection) -> Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT rule_key AS id, claim, category, polarity, confidence, strength, context_json, source_url FROM rules ORDER BY id",
    )?;
    let mut rows = stmt.query([])?;
    let mut rules = Vec::new();
    while let Some(r) = rows.next()? {
        let g = |i: usize| -> Result<Value> { sql_to_json(r.get_ref(i)?) };
        let ctx = match g(6)? {
            Value::String(s) if !s.is_empty() => serde_json::from_str(&s)?,
            _ => json!({}),
        };
        let mut m = Map::new();
        for (k, i) in [
            ("id", 0),
            ("claim", 1),
            ("category", 2),
            ("polarity", 3),
            ("confidence", 4),
            ("strength", 5),
            ("source_url", 7),
        ] {
            m.insert(k.into(), g(i)?);
        }
        m.insert("context".into(), ctx);
        rules.push(Value::Object(m));
    }
    Ok(json!({ "rules": rules }))
}
