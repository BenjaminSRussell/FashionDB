//! Rule cleaning (port of `beans/clean.py`).

use crate::pyjson::{dumps, py_str};
use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct RuleValidationConfig {
    pub min_word_count: i64,
    pub max_word_count: i64,
    pub min_quality_score: i64,
    pub promotional_phrases: Vec<String>,
    pub navigational_phrases: Vec<String>,
    pub required_keywords: Vec<String>,
}

impl RuleValidationConfig {
    pub fn new(min_word_count: i64, max_word_count: i64, min_quality_score: i64) -> Self {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        RuleValidationConfig {
            min_word_count,
            max_word_count,
            min_quality_score,
            promotional_phrases: s(&[
                "check out",
                "discover",
                "learn more",
                "sign up",
                "subscribe",
                "podcast",
                "newsletter",
                "article",
                "click here",
                "visit",
                "website",
                "blog",
                "download",
                "free",
                "trial",
                "today",
                "shop now",
                "buy",
                "purchase",
                "\u{2122}",
                "\u{ae}",
            ]),
            navigational_phrases: s(&[
                "menu",
                "navigation",
                "search",
                "home",
                "about",
                "contact",
                "page",
                "section",
            ]),
            required_keywords: s(&[
                "wear",
                "dress",
                "match",
                "pair",
                "combine",
                "avoid",
                "choose",
                "fit",
                "style",
                "coordinate",
                "color",
                "pattern",
                "fabric",
                "material",
                "accessory",
                "accessories",
                "suit",
                "shirt",
                "pants",
                "shoes",
                "outfit",
                "formal",
                "casual",
                "business",
                "occasion",
            ]),
        }
    }
}

impl Default for RuleValidationConfig {
    fn default() -> Self {
        Self::new(5, 50, 7)
    }
}

pub struct RuleCleaner {
    pub config: RuleValidationConfig,
    promo: Vec<Regex>,
    nav: Vec<Regex>,
}

impl RuleCleaner {
    pub fn new(config: RuleValidationConfig) -> Self {
        let mk = |v: &[String]| {
            v.iter()
                .map(|p| Regex::new(&format!("(?i){p}")).unwrap())
                .collect::<Vec<_>>()
        };
        RuleCleaner {
            promo: mk(&config.promotional_phrases),
            nav: mk(&config.navigational_phrases),
            config,
        }
    }

    /// `(valid, reasons)` for one rule.
    pub fn validate_rule(&self, rule: &Value) -> Result<(bool, Vec<String>)> {
        let obj = rule
            .as_object()
            .ok_or_else(|| anyhow!("rule is not an object"))?;
        let text = match obj.get("rule_text") {
            None => String::new(),
            Some(Value::String(s)) => s.to_lowercase(),
            Some(_) => return Err(anyhow!("rule_text is not a string")),
        };
        let mut reasons = Vec::new();
        let wc = text.split_whitespace().count() as i64;
        if wc < self.config.min_word_count {
            reasons.push(format!("Too short: {wc} words"));
        }
        if wc > self.config.max_word_count {
            reasons.push(format!("Too long: {wc} words"));
        }
        let q = obj
            .get("quality_score")
            .cloned()
            .unwrap_or_else(|| json!(0));
        let qf = match &q {
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            Value::Bool(b) => *b as i32 as f64,
            _ => {
                return Err(anyhow!(
                    "'<' not supported between instances of '{}' and 'int'",
                    crate::pyjson::py_type_name(&q)
                ))
            }
        };
        if qf < self.config.min_quality_score as f64 {
            reasons.push(format!("Low quality score: {}", py_str(&q)));
        }
        if self.promo.iter().any(|p| p.is_match(&text)) {
            reasons.push("Contains promotional content".into());
        }
        if self.nav.iter().any(|p| p.is_match(&text)) {
            reasons.push("Contains navigational content".into());
        }
        if !self
            .config
            .required_keywords
            .iter()
            .any(|k| text.contains(k.as_str()))
        {
            reasons.push("No fashion-related keywords found".into());
        }
        if ![
            "should",
            "must",
            "avoid",
            "always",
            "never",
            "try",
            "consider",
            "recommended",
        ]
        .iter()
        .any(|w| text.contains(w))
        {
            reasons.push("No advice indicators found".into());
        }
        Ok((reasons.is_empty(), reasons))
    }

    pub fn clean_rules(&self, input: &Path, output: Option<&Path>) -> Result<Value> {
        if !input.exists() {
            return Err(anyhow!("Input file not found: {}", input.display()));
        }
        let data: Value = serde_json::from_str(&std::fs::read_to_string(input)?)?;
        let obj = data.as_object().ok_or_else(|| {
            anyhow!(
                "'{}' object has no attribute 'get'",
                crate::pyjson::py_type_name(&data)
            )
        })?;
        let rules: Vec<Value> = match obj.get("rules") {
            None => vec![],
            Some(Value::Array(a)) => a.clone(),
            Some(_) => return Err(anyhow!("rules is not a list")),
        };
        let original = rules.len();
        let (mut valid, mut rejected) = (Vec::new(), Vec::new());
        for rule in rules {
            let (ok, reasons) = self.validate_rule(&rule)?;
            if ok {
                valid.push(rule);
            } else {
                rejected.push(json!({"rule": rule, "reasons": reasons}));
            }
        }
        let mut stats: Map<String, Value> = match obj.get("statistics") {
            None => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err(anyhow!("statistics is not an object")),
        };
        stats.insert("original_count".into(), json!(original));
        stats.insert("valid_count".into(), json!(valid.len()));
        stats.insert("rejected_count".into(), json!(rejected.len()));
        let rate = if original > 0 {
            let r: f64 = format!("{:.2}", valid.len() as f64 / original as f64 * 100.0)
                .parse()
                .unwrap_or(0.0);
            json!(r)
        } else {
            json!(0)
        };
        stats.insert("validation_rate".into(), rate);
        let out = json!({"rules": valid, "statistics": stats, "rejected_rules": rejected});
        if let Some(p) = output {
            std::fs::write(p, dumps(&out, Some(2), true))?;
            eprintln!("Saved cleaned rules to: {}", p.display());
        }
        // _print_summary logs the first rejected rules and indexes ['rule_text'] (KeyError when absent)
        for r in out["rejected_rules"].as_array().unwrap().iter().take(3) {
            if r["rule"].get("rule_text").is_none() {
                return Err(anyhow!("KeyError: 'rule_text'"));
            }
        }
        Ok(out)
    }
}
