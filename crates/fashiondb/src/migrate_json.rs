//! One-shot JSON -> SQLite migration (port of `fashiondb/migrate_json.py`).

use crate::db::{self, RuleParams};
use crate::pyjson::truthy;
use anyhow::{anyhow, Result};
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

fn load_rules(path: &Path) -> Result<Vec<Value>> {
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    match data {
        Value::Object(mut m) if m.contains_key("rules") => match m.remove("rules") {
            Some(Value::Array(a)) => Ok(a),
            Some(Value::Object(o)) => Ok(o.keys().map(|k| Value::String(k.clone())).collect()),
            _ => Err(anyhow!("'rules' is not a list")),
        },
        Value::Array(a) => Ok(a),
        _ => Err(anyhow!(
            "unrecognized rules JSON shape in {}",
            path.display()
        )),
    }
}

fn first_truthy<'a>(item: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().filter_map(|k| item.get(*k)).find(|v| truthy(v))
}

/// Python `a or b or ...` over keys; falls back to Null when all are falsy.
fn or_chain(item: &Map<String, Value>, keys: &[&str]) -> Value {
    first_truthy(item, keys).cloned().unwrap_or_else(|| {
        // `a or b` yields the last operand when everything is falsy
        keys.last()
            .and_then(|k| item.get(*k))
            .cloned()
            .unwrap_or(Value::Null)
    })
}

pub fn migrate_file(conn: &Connection, path: &Path, slug: &str) -> Result<usize> {
    let source_id = db::upsert_source(conn, slug, "json", Some(&path.to_string_lossy()))?;
    let mut n = 0;
    for item in load_rules(path)? {
        let item = item
            .as_object()
            .ok_or_else(|| anyhow!("rule entry is not an object"))?;
        let Some(claim) = first_truthy(item, &["claim", "rule_text", "text"]) else {
            continue;
        };
        let ctx: Option<Map<String, Value>> = match item.get("context") {
            Some(Value::Object(m)) => Some(m.clone()),
            _ => None,
        };
        // item.get("formality") or (ctx.get("dress_code_level") if ctx else None)
        let formality = match first_truthy(item, &["formality"]) {
            Some(v) => v.clone(),
            None => ctx
                .as_ref()
                .filter(|c| !c.is_empty())
                .and_then(|c| c.get("dress_code_level"))
                .cloned()
                .unwrap_or(Value::Null),
        };
        let get = |k: &str| item.get(k).cloned().unwrap_or(Value::Null);
        let params = RuleParams {
            source_id,
            claim: claim.clone(),
            category: or_chain(item, &["category", "domain"]),
            formality,
            confidence: get("confidence"),
            polarity: get("polarity"),
            strength: get("strength"),
            embedding_ref: get("embedding_ref"),
            context: Some(ctx.unwrap_or_default()),
            source_url: or_chain(item, &["source_url", "url"]),
            rule_key: or_chain(item, &["id", "rule_key"]),
        };
        db::upsert_rule(conn, &params)?;
        n += 1;
    }
    Ok(n)
}

pub fn run(db_path: Option<PathBuf>, paths: Vec<PathBuf>) -> Result<i32> {
    let mut paths = paths;
    if paths.is_empty() {
        let defaults = [
            "tests/fixtures/rules_sample.json",
            "beans/data/fixtures/sample_rules.json",
            "beans/data/rules.json",
            "data/reddit_fashion_data.json",
        ];
        paths = defaults
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
    }
    if paths.is_empty() {
        println!("no JSON inputs found");
        return Ok(1);
    }
    let conn = db::connect(db_path.as_deref())?;
    // sqlite3 (python) opens an implicit transaction on the first DML and only commits explicitly.
    conn.execute_batch("BEGIN")?;
    let mut total = 0;
    for path in &paths {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().replace(' ', "_"))
            .unwrap_or_default();
        let n = migrate_file(&conn, path, &stem)?;
        total += n;
        println!("migrated {n} rules from {}", path.display());
    }
    let _ = total;
    conn.execute_batch("COMMIT")?;
    println!("db now has {} rules", db::count_rules(&conn)?);
    Ok(0)
}
