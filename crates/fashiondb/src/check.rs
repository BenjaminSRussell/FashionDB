//! CI-friendly wardrobe x rules check (port of `fashiondb/check.py`).

use crate::db::sql_to_json;
use crate::pyjson::{dumps, truthy};
use crate::util::ensure_parent;
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Rule {
    pub id: Value,
    pub claim: Value,
    pub category: Value,
    pub polarity: Value,
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => crate::pyjson::py_str(other),
    }
}

pub fn load_rules_sqlite(path: &Path) -> Result<Vec<Rule>> {
    let conn = rusqlite::Connection::open(path)?;
    let primary = "SELECT id, claim, category, polarity FROM rules";
    let fallback = "SELECT rowid AS id, rule_text AS claim, COALESCE(category,'') AS category, COALESCE(polarity,'nuanced') AS polarity FROM rules";
    let sql = match conn.prepare(primary) {
        Ok(_) => primary,
        // sqlite3.OperationalError (SQLITE_ERROR: no such table/column) -> flexible schema; anything else propagates
        Err(rusqlite::Error::SqliteFailure(e, _))
        | Err(rusqlite::Error::SqlInputError { error: e, .. })
            if e.code == rusqlite::ErrorCode::Unknown =>
        {
            fallback
        }
        Err(e) => return Err(e.into()),
    };
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Rule {
            id: sql_to_json(r.get_ref(0)?)?,
            claim: sql_to_json(r.get_ref(1)?)?,
            category: sql_to_json(r.get_ref(2)?)?,
            polarity: sql_to_json(r.get_ref(3)?)?,
        });
    }
    Ok(out)
}

pub fn load_rules_json(path: &Path) -> Result<Vec<Rule>> {
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    // data.get("rules", ...) -> AttributeError for a top-level list (kept: exit 1)
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("'list' object has no attribute 'get'"))?;
    let rules = match obj.get("rules") {
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(anyhow!("rules is not a list")),
        None => vec![],
    };
    let or = |r: &Map<String, Value>, keys: &[&str], default: &str| -> Value {
        for k in keys {
            if let Some(v) = r.get(*k).filter(|v| truthy(v)) {
                return v.clone();
            }
        }
        json!(default)
    };
    let mut out = Vec::new();
    for (i, r) in rules.iter().enumerate() {
        let r = r
            .as_object()
            .ok_or_else(|| anyhow!("rule entry is not an object"))?;
        out.push(Rule {
            id: r.get("id").cloned().unwrap_or_else(|| json!(i.to_string())),
            claim: or(r, &["claim", "rule_text"], ""),
            category: or(r, &["category"], ""),
            polarity: or(r, &["polarity"], "nuanced"),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Str(String),
    None,
    List(Vec<String>),
}

/// One `csv.DictReader` row: ordered (key, cell) with key `None` for surplus cells.
pub type Row = Vec<(Option<String>, Cell)>;

pub fn py_repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut o = String::new();
    o.push(q);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c == q => {
                o.push('\\');
                o.push(c)
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                o.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => o.push(c),
        }
    }
    o.push(q);
    o
}

fn cell_str(c: &Cell) -> String {
    match c {
        Cell::Str(s) => s.clone(),
        Cell::None => "None".into(),
        Cell::List(v) => format!(
            "[{}]",
            v.iter()
                .map(|s| py_repr_str(s))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub fn load_wardrobe_csv(path: &Path) -> Result<Vec<Row>> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_path(path)?;
    let mut recs = rdr.records();
    let Some(head) = recs.next() else {
        return Ok(vec![]);
    };
    let head: Vec<String> = head?.iter().map(str::to_string).collect();
    let mut rows = Vec::new();
    for rec in recs {
        let rec = rec?;
        let cells: Vec<String> = rec.iter().map(str::to_string).collect();
        let mut row: Row = Vec::new();
        let mut put = |k: Option<String>, v: Cell| {
            if let Some(slot) = row.iter_mut().find(|(kk, _)| *kk == k) {
                slot.1 = v;
            } else {
                row.push((k, v));
            }
        };
        for (k, v) in head.iter().zip(cells.iter()) {
            put(Some(k.clone()), Cell::Str(v.clone()));
        }
        if head.len() < cells.len() {
            put(None, Cell::List(cells[head.len()..].to_vec()));
        } else {
            for k in &head[cells.len()..] {
                put(Some(k.clone()), Cell::None);
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

fn get<'a>(row: &'a Row, key: &str) -> Option<&'a Cell> {
    row.iter()
        .find(|(k, _)| k.as_deref() == Some(key))
        .map(|(_, c)| c)
}

fn truthy_str(c: Option<&Cell>) -> Option<&str> {
    match c {
        Some(Cell::Str(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

pub fn check_wardrobe(wardrobe: &[Row], rules: &[Rule]) -> Value {
    let mut violations: Vec<Value> = Vec::new();
    for item in wardrobe {
        let blob = item
            .iter()
            .map(|(_, c)| cell_str(c))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let cat = truthy_str(get(item, "category"))
            .or_else(|| truthy_str(get(item, "Category")))
            .unwrap_or("")
            .to_lowercase();
        for rule in rules {
            let polarity = text_of(&rule.polarity).to_lowercase();
            let claim = text_of(&rule.claim).to_lowercase();
            if polarity != "negative" && polarity != "avoid" && !claim.contains("never") {
                continue;
            }
            let rule_cat = text_of(&rule.category).to_lowercase();
            if !rule_cat.is_empty() && !cat.is_empty() && rule_cat != cat {
                continue;
            }
            let claim_sp = claim.replace(',', " ");
            let tokens: Vec<&str> = claim_sp
                .split_whitespace()
                .filter(|t| t.chars().count() > 3)
                .take(6)
                .collect();
            if !tokens.is_empty() {
                let hits = tokens.iter().filter(|t| blob.contains(**t)).count();
                if hits >= std::cmp::max(1, tokens.len() / 2) {
                    let mut it = Map::new();
                    for k in ["id", "brand", "name", "category"] {
                        if let Some(v) = truthy_str(get(item, k)) {
                            it.insert(k.into(), json!(v));
                        }
                    }
                    violations.push(json!({"item": it, "rule_id": rule.id, "claim": rule.claim, "polarity": rule.polarity}));
                }
            }
        }
    }
    json!({
        "ok": violations.is_empty(),
        "checked": wardrobe.len(),
        "rules_loaded": rules.len(),
        "violations": violations,
        "schema": "fashiondb.check.v1",
    })
}

pub fn run(wardrobe: &Path, rules: &Path, json_report: Option<&Path>) -> Result<i32> {
    let ext = rules
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let rules = if [".db", ".sqlite", ".sqlite3"].contains(&ext.as_str()) {
        load_rules_sqlite(rules)?
    } else {
        load_rules_json(rules)?
    };
    let wardrobe = load_wardrobe_csv(wardrobe)?;
    let report = check_wardrobe(&wardrobe, &rules);
    if let Some(p) = json_report {
        ensure_parent(p)?;
        std::fs::write(p, dumps(&report, Some(2), true))?;
    }
    let ok = report["ok"].as_bool().unwrap_or(false);
    let summary = json!({"ok": ok, "violations": report["violations"].as_array().map_or(0, Vec::len), "checked": report["checked"]});
    println!("{}", crate::pyjson::dumps_default(&summary));
    Ok(if ok { 0 } else { 1 })
}
