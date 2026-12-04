//! Whole-document cleaning, mirroring `RuleCleaner.clean_rules` in `beans/clean.py`.
//!
//! The input document is `{"rules": [...], "statistics": {...}}`. Output keeps the
//! same three top-level keys: `rules` (accepted), `statistics` (input statistics
//! merged with the counts) and `rejected_rules` (each with its `reasons`).

use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};

use crate::config::RuleValidationConfig;
use crate::validate::RuleValidator;

#[derive(Debug, Clone, PartialEq)]
pub struct RejectedRule {
    pub rule: Value,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CleanOutput {
    pub rules: Vec<Value>,
    pub statistics: Map<String, Value>,
    pub rejected_rules: Vec<RejectedRule>,
}

impl CleanOutput {
    pub fn original_count(&self) -> usize {
        self.rules.len() + self.rejected_rules.len()
    }

    /// Convert to the JSON document written by the CLI.
    pub fn to_value(&self) -> Value {
        json!({
            "rules": self.rules,
            "statistics": self.statistics,
            "rejected_rules": self.rejected_rules
                .iter()
                .map(|r| json!({ "rule": r.rule, "reasons": r.reasons }))
                .collect::<Vec<_>>(),
        })
    }
}

/// Clean a parsed rules document.
pub fn clean_document(validator: &RuleValidator, data: &Value) -> Result<CleanOutput> {
    let obj = data
        .as_object()
        .context("rules document must be a JSON object")?;

    let input_rules: &[Value] = match obj.get("rules") {
        Some(Value::Array(items)) => items,
        Some(_) => bail!("'rules' must be a JSON array"),
        None => &[],
    };
    let original_count = input_rules.len();

    let mut rules = Vec::new();
    let mut rejected_rules = Vec::new();
    for rule in input_rules {
        let result = validator.validate_rule(rule);
        if result.valid {
            rules.push(rule.clone());
        } else {
            rejected_rules.push(RejectedRule {
                rule: rule.clone(),
                reasons: result.reasons,
            });
        }
    }

    let valid_count = rules.len();
    let rejected_count = rejected_rules.len();
    let validation_rate = if original_count == 0 {
        json!(0)
    } else {
        let pct = valid_count as f64 / original_count as f64 * 100.0;
        json!((pct * 100.0).round() / 100.0)
    };

    let mut statistics = match obj.get("statistics") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    statistics.insert("original_count".into(), json!(original_count));
    statistics.insert("valid_count".into(), json!(valid_count));
    statistics.insert("rejected_count".into(), json!(rejected_count));
    statistics.insert("validation_rate".into(), validation_rate);

    Ok(CleanOutput {
        rules,
        statistics,
        rejected_rules,
    })
}

/// Read `input`, clean it, and write the result to `output` when given.
/// Returns the cleaned document.
pub fn clean_file(
    validator: &RuleValidator,
    input: &Path,
    output: Option<&Path>,
) -> Result<CleanOutput> {
    if !input.exists() {
        bail!("Input file not found: {}", input.display());
    }
    let text =
        std::fs::read_to_string(input).with_context(|| format!("reading {}", input.display()))?;
    let data: Value = serde_json::from_str(&text)
        .with_context(|| format!("parsing JSON from {}", input.display()))?;

    let cleaned = clean_document(validator, &data)?;

    if let Some(out) = output {
        let body = serde_json::to_string_pretty(&cleaned.to_value())?;
        std::fs::write(out, body).with_context(|| format!("writing {}", out.display()))?;
    }
    Ok(cleaned)
}

/// Human-readable summary, the same content `_print_summary` logs in Python.
pub fn summary_lines(output: &CleanOutput) -> Vec<String> {
    let stat = |key: &str| {
        output
            .statistics
            .get(key)
            .map(|v| v.to_string())
            .unwrap_or_default()
    };
    let mut lines = vec![
        "=== Rule Cleaning Summary ===".to_string(),
        format!("Original rules: {}", stat("original_count")),
        format!("Valid rules: {}", stat("valid_count")),
        format!("Rejected rules: {}", stat("rejected_count")),
        format!("Validation rate: {}%", stat("validation_rate")),
    ];
    if !output.rejected_rules.is_empty() {
        lines.push(String::new());
        lines.push("Sample rejected rules and reasons:".to_string());
        for rejected in output.rejected_rules.iter().take(3) {
            let text = rejected
                .rule
                .get("rule_text")
                .and_then(Value::as_str)
                .unwrap_or("");
            lines.push(format!("Rule: {text}"));
            lines.push(format!("Reasons: {}", rejected.reasons.join(", ")));
        }
    }
    lines
}

/// Convenience: build a validator from a config.
pub fn validator_from_config(config: RuleValidationConfig) -> Result<RuleValidator> {
    RuleValidator::new(config).context("compiling validation patterns")
}
