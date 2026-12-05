//! Rule validator / filter (port of `beans/validate.py`).

use crate::pyjson::{dumps, float_repr, truthy};
use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::Path;

pub struct Validator {
    min_w: f64,
    max_w: f64,
    advice: Vec<&'static str>,
    fashion: Vec<&'static str>,
    skip: Vec<Regex>,
}

impl Default for Validator {
    fn default() -> Self {
        Self::new()
    }
}

fn num_str(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_f64() => float_repr(n.as_f64().unwrap()),
        other => crate::pyjson::py_str(other),
    }
}

impl Validator {
    pub fn new() -> Self {
        let pats = [
            r"\$\d+",
            r"shop\s+",
            r"buy\s+",
            r"click",
            r"subscribe",
            r"question #\d+:",
            r"how to",
            r"i've",
            r"i'm",
            r"in this article",
            r"article title",
            r"\?$",
            r"what should you",
            r"which style",
        ];
        Validator {
            min_w: 5.0,
            max_w: 30.0,
            advice: vec![
                "always",
                "never",
                "should",
                "must",
                "avoid",
                "best",
                "recommend",
                "ensure",
                "make sure",
            ],
            fashion: vec![
                "suit", "jacket", "pants", "shirt", "shoes", "tie", "belt", "fit", "style", "wear",
                "dress", "color", "collar", "sleeve",
            ],
            skip: pats
                .iter()
                .map(|p| Regex::new(&format!("(?i){p}")).unwrap())
                .collect(),
        }
    }

    pub fn validate_file(&self, db_path: &Path) -> Result<Value> {
        let data: Value = serde_json::from_str(&std::fs::read_to_string(db_path)?)?;
        let rules = rules_of(&data)?;
        let (mut valid, mut invalid) = (0usize, 0usize);
        let mut issues = Vec::new();
        for r in rules {
            let (ok, err) = self.check(r)?;
            if ok {
                valid += 1;
            } else {
                invalid += 1;
                if issues.len() < 10 {
                    let text = r.get("rule_text").and_then(|t| t.as_str()).unwrap_or("");
                    issues.push(json!({"text": crate::util::head_chars(text, 60), "error": err}));
                }
            }
        }
        let pass_rate = if rules.is_empty() {
            "0%".to_string()
        } else {
            format!(
                "{}%",
                crate::pyjson::fixed(valid as f64 / rules.len() as f64 * 100.0, 1)
            )
        };
        Ok(
            json!({"total": rules.len(), "valid": valid, "invalid": invalid, "pass_rate": pass_rate, "sample_issues": issues}),
        )
    }

    /// Returns `(ok, error)` exactly like `Validator._check`.
    pub fn check(&self, rule: &Value) -> Result<(bool, Option<String>)> {
        let rule = rule.as_object().ok_or_else(|| {
            anyhow!(
                "'{}' object has no attribute 'get'",
                crate::pyjson::py_type_name(rule)
            )
        })?;
        let text_v = rule.get("rule_text").cloned().unwrap_or_else(|| json!(""));
        if !truthy(&text_v) {
            return Ok((false, Some("No capital start".into())));
        }
        let text = text_v
            .as_str()
            .ok_or_else(|| anyhow!("rule_text is not a string"))?;
        if !text.chars().next().is_some_and(|c| c.is_uppercase()) {
            return Ok((false, Some("No capital start".into())));
        }
        if !matches!(text.chars().last(), Some('.') | Some('!')) {
            return Ok((false, Some("No punctuation".into())));
        }
        if text.contains('?') {
            return Ok((false, Some("Contains question".into())));
        }
        let wc_v = rule
            .get("word_count")
            .cloned()
            .unwrap_or_else(|| json!(text.split_whitespace().count()));
        let wc = match &wc_v {
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            Value::Bool(b) => *b as i32 as f64,
            _ => {
                return Err(anyhow!(
                    "'<' not supported between instances of '{}' and 'int'",
                    crate::pyjson::py_type_name(&wc_v)
                ))
            }
        };
        if wc < self.min_w {
            return Ok((false, Some(format!("Too short ({} words)", num_str(&wc_v)))));
        }
        if wc > self.max_w {
            return Ok((false, Some(format!("Too long ({} words)", num_str(&wc_v)))));
        }
        if self.skip.iter().any(|p| p.is_match(text)) {
            return Ok((false, Some("Prohibited content".into())));
        }
        let low = text.to_lowercase();
        if !self.advice.iter().any(|a| low.contains(a)) {
            return Ok((false, Some("No advice indicator".into())));
        }
        if !self.fashion.iter().any(|f| low.contains(f)) {
            return Ok((false, Some("No fashion terms".into())));
        }
        let capital_words = text
            .split_whitespace()
            .filter(|w| w.chars().next().is_some_and(|c| c.is_uppercase()))
            .count();
        if capital_words as f64 > wc * 0.4 {
            return Ok((false, Some("Too many capitals (article title)".into())));
        }
        Ok((true, None))
    }

    /// `filter_invalid`: writes the filtered database JSON (indent 2, ASCII-escaped) and returns it.
    pub fn filter_invalid(&self, db_path: &Path, output: &Path) -> Result<Value> {
        let mut data: Value = serde_json::from_str(&std::fs::read_to_string(db_path)?)?;
        let rules: Vec<Value> = rules_of(&data)?.clone();
        let mut valid = Vec::new();
        for r in &rules {
            if self.check(r)?.0 {
                valid.push(r.clone());
            }
        }
        let obj = data
            .as_object_mut()
            .ok_or_else(|| anyhow!("database is not an object"))?;
        obj.insert("rules".into(), Value::Array(valid.clone()));
        if let Some(stats) = obj.get_mut("statistics") {
            let m: &mut Map<String, Value> = stats
                .as_object_mut()
                .ok_or_else(|| anyhow!("statistics is not an object"))?;
            m.insert("total_rules".into(), json!(valid.len()));
            m.insert("filtered".into(), json!(rules.len() - valid.len()));
        }
        std::fs::write(output, dumps(&data, Some(2), true))?;
        Ok(data)
    }
}

fn rules_of(data: &Value) -> Result<&Vec<Value>> {
    static EMPTY: Vec<Value> = Vec::new();
    let obj = data.as_object().ok_or_else(|| {
        anyhow!(
            "'{}' object has no attribute 'get'",
            crate::pyjson::py_type_name(data)
        )
    })?;
    match obj.get("rules") {
        None => Ok(&EMPTY),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(anyhow!("rules is not a list")),
    }
}
