//! Rule explorer logic (port of the callbacks inside `fashiondb/explorer.py`).
//!
//! The Gradio web UI itself is NOT ported (see NOT_VERIFIED.md); the two table callbacks are available
//! from the CLI (`fashiondb explore`) and print the rows as JSON.

use crate::db;
use crate::embeddings::{default_embedder, embed_rules_from_db, similar};
use crate::migrate_json::migrate_file;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn ensure_sample_db(db_path: &Path) -> Result<()> {
    let conn = db::connect(Some(db_path))?;
    if db::count_rules(&conn)? == 0 {
        let sample = Path::new("tests/fixtures/rules_sample.json");
        if sample.exists() {
            conn.execute_batch("BEGIN")?;
            migrate_file(&conn, sample, "rules_sample")?;
            conn.execute_batch("COMMIT")?;
        }
    }
    drop(conn);
    embed_rules_from_db(Some(db_path))?;
    Ok(())
}

fn as_float(v: &Value) -> Result<f64> {
    match v {
        Value::Null => Ok(0.0),
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| anyhow!("could not convert string to float: '{s}'")),
        _ => Err(anyhow!(
            "float() argument must be a string or a real number"
        )),
    }
}

pub fn list_filtered(db_path: &Path, category: &str, min_conf: f64, q: &str) -> Result<Value> {
    let conn = db::connect(Some(db_path))?;
    let rules = db::export_rules_json(&conn)?;
    let mut out = Vec::new();
    for r in rules["rules"].as_array().cloned().unwrap_or_default() {
        let cat = r["category"].as_str().unwrap_or("");
        if !category.is_empty() && category != "all" && cat != category {
            continue;
        }
        let conf = match &r["confidence"] {
            v if crate::pyjson::truthy(v) => as_float(v)?,
            _ => 0.0,
        };
        if conf < min_conf {
            continue;
        }
        let claim = r["claim"].as_str().unwrap_or("");
        if !q.is_empty() && !claim.to_lowercase().contains(&q.to_lowercase()) {
            continue;
        }
        out.push(json!([
            r["id"],
            r["category"],
            r["claim"],
            conf,
            r["polarity"]
        ]));
    }
    if out.is_empty() {
        out.push(json!(["", "", "No rules match", "", ""]));
    }
    Ok(Value::Array(out))
}

pub fn outfit_test(db_path: &Path, items: &str) -> Result<Value> {
    let conn = db::connect(Some(db_path))?;
    let emb = default_embedder();
    let q = if items.is_empty() { "outfit" } else { items };
    let hits = similar(&conn, emb.as_ref(), q, "rule", 5, None)?;
    let rules = db::export_rules_json(&conn)?;
    let claim_of = |id: &str| -> Value {
        rules["rules"]
            .as_array()
            .and_then(|a| a.iter().find(|r| r["id"].as_str() == Some(id)))
            .map(|r| r["claim"].clone())
            .unwrap_or_else(|| json!(""))
    };
    let rows: Vec<Value> = hits
        .iter()
        .map(|h| {
            let rounded: f64 = format!("{:.4}", h.score).parse().unwrap_or(h.score);
            json!([h.owner_id, claim_of(&h.owner_id), rounded, h.model])
        })
        .collect();
    Ok(Value::Array(rows))
}

pub fn run(
    db_path: Option<PathBuf>,
    category: &str,
    min_conf: f64,
    query: &str,
    outfit: Option<&str>,
) -> Result<i32> {
    let db_path = db_path.unwrap_or_else(|| PathBuf::from(db::DEFAULT_DB));
    ensure_sample_db(&db_path)?;
    let rows = match outfit {
        Some(t) => outfit_test(&db_path, t)?,
        None => list_filtered(&db_path, category, min_conf, query)?,
    };
    println!("{}", crate::pyjson::dumps_default(&rows));
    Ok(0)
}
