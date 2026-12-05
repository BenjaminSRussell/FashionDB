//! Rule distiller: dedupe + merge sources + statistics (port of `beans/distill.py`).

use super::difflib::ratio;
use super::safe_json::safe_write_json;
use crate::pyjson::truthy;
use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct Distiller {
    dir: PathBuf,
    out: PathBuf,
    sim: f64,
    rules_seen: usize,
}

pub fn normalize(text: &str) -> String {
    let lower = text.to_lowercase();
    let no_punct = Regex::new(r"[^\w\s]")
        .unwrap()
        .replace_all(&lower, "")
        .to_string();
    let collapsed = Regex::new(r"\s+")
        .unwrap()
        .replace_all(&no_punct, " ")
        .to_string();
    collapsed.trim().to_string()
}

fn rule_text(r: &Value) -> Result<&str> {
    r.get("rule_text")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("KeyError: 'rule_text'"))
}

impl Distiller {
    pub fn new(results_dir: &Path, output: &Path) -> Self {
        Distiller {
            dir: results_dir.to_path_buf(),
            out: output.to_path_buf(),
            sim: 0.85,
            rules_seen: 0,
        }
    }

    pub fn distill(&mut self) -> Result<Value> {
        let rules = self.load_all();
        let unique = self.deduplicate(rules)?;
        let merged = merge_sources(unique)?;
        let db = self.build_database(merged)?;
        safe_write_json(&self.out, &db, 2, true)?;
        Ok(db)
    }

    fn load_all(&mut self) -> Vec<Value> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let mut rules = Vec::new();
        for f in files {
            let parsed = std::fs::read_to_string(&f)
                .map_err(anyhow::Error::from)
                .and_then(|t| serde_json::from_str::<Value>(&t).map_err(Into::into));
            match parsed {
                Ok(Value::Object(m)) => match m.get("rules") {
                    None => {}
                    Some(Value::Array(a)) => {
                        self.rules_seen += a.len();
                        rules.extend(a.iter().cloned());
                    }
                    Some(_) => eprintln!("Error loading {}: rules is not a list", f.display()),
                },
                Ok(_) => eprintln!("Error loading {}: not an object", f.display()),
                Err(e) => eprintln!("Failed to parse JSON in {}: {e}", f.display()),
            }
        }
        rules
    }

    fn deduplicate(&self, rules: Vec<Value>) -> Result<Vec<Value>> {
        let mut unique = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for r in rules {
            let text = normalize(rule_text(&r)?);
            if !seen.iter().any(|s| ratio(&text, s) >= self.sim) {
                unique.push(r);
                seen.push(text);
            }
        }
        Ok(unique)
    }

    fn build_database(&self, rules: Vec<Value>) -> Result<Value> {
        let mut by_type: Vec<(String, usize)> = Vec::new();
        let mut domains: BTreeSet<String> = BTreeSet::new();
        for r in &rules {
            let t = match r.get("rule_type") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => crate::pyjson::py_str(other),
                None => return Err(anyhow!("KeyError: 'rule_type'")),
            };
            match by_type.iter_mut().find(|(k, _)| *k == t) {
                Some(e) => e.1 += 1,
                None => by_type.push((t, 1)),
            }
            if let Some(srcs) = r.get("sources").and_then(Value::as_array) {
                for s in srcs {
                    let d = s
                        .as_object()
                        .ok_or_else(|| anyhow!("source is not an object"))?
                        .get("domain")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    domains.insert(d.to_string());
                }
            }
        }
        let total = rules.len();
        let multi = rules
            .iter()
            .filter(|r| r.get("source_count").and_then(Value::as_f64).unwrap_or(0.0) > 1.0)
            .count();
        let avg = |key: &str| -> Value {
            if rules.is_empty() {
                json!(0)
            } else {
                let s: f64 = rules
                    .iter()
                    .map(|r| r.get(key).and_then(Value::as_f64).unwrap_or(0.0))
                    .sum();
                json!(s / rules.len() as f64)
            }
        };
        let rule_types: Map<String, Value> =
            by_type.into_iter().map(|(k, v)| (k, json!(v))).collect();
        let completeness = if self.rules_seen > 0 {
            let v: f64 = format!("{:.2}", 100.0 * total as f64 / self.rules_seen as f64)
                .parse()
                .unwrap_or(0.0);
            json!(v)
        } else {
            json!(0.0)
        };
        let stats = json!({
            "total_rules": total,
            "unique_domains": domains.len(),
            "domains": domains.into_iter().collect::<Vec<_>>(),
            "rule_types": rule_types,
            "multi_source_rules": multi,
            "multi_source_percentage": if total > 0 { json!(multi as f64 / total as f64 * 100.0) } else { json!(0) },
            "avg_quality_score": avg("quality_score"),
            "avg_word_count": avg("word_count"),
            "completeness_rate": completeness,
        });
        Ok(json!({"rules": rules, "statistics": stats}))
    }
}

fn merge_sources(rules: Vec<Value>) -> Result<Vec<Value>> {
    let mut order: Vec<String> = Vec::new();
    let mut by_text: std::collections::HashMap<String, (Value, Vec<Value>)> =
        std::collections::HashMap::new();
    for r in rules {
        let key = normalize(rule_text(&r)?);
        let srcs: Vec<Value> = match r.get("sources") {
            Some(Value::Array(a)) => a.clone(),
            Some(v) if truthy(v) => return Err(anyhow!("sources is not a list")),
            _ => vec![],
        };
        match by_text.get_mut(&key) {
            Some(e) => e.1.extend(srcs),
            None => {
                order.push(key.clone());
                by_text.insert(key, (r, srcs));
            }
        }
    }
    let mut merged = Vec::new();
    for k in order {
        let (mut rule, srcs) = by_text.remove(&k).unwrap();
        let obj = rule
            .as_object_mut()
            .ok_or_else(|| anyhow!("rule is not an object"))?;
        let n = srcs.len();
        obj.insert("sources".into(), Value::Array(srcs));
        obj.insert("source_count".into(), json!(n));
        merged.push(rule);
    }
    Ok(merged)
}
