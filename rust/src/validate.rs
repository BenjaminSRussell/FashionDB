//! Single-rule validation, mirroring `RuleCleaner.validate_rule` in `beans/clean.py`.

use regex::{Regex, RegexBuilder};
use serde_json::Value;

use crate::config::RuleValidationConfig;

/// Result of validating one rule. `reasons` is empty exactly when `valid` is true.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationResult {
    pub valid: bool,
    pub reasons: Vec<String>,
}

/// A validator with its regular expressions compiled once.
#[derive(Debug)]
pub struct RuleValidator {
    config: RuleValidationConfig,
    promotional: Vec<Regex>,
    navigational: Vec<Regex>,
}

impl RuleValidator {
    pub fn new(config: RuleValidationConfig) -> Result<Self, regex::Error> {
        let promotional = compile_all(&config.promotional_phrases)?;
        let navigational = compile_all(&config.navigational_phrases)?;
        Ok(Self {
            config,
            promotional,
            navigational,
        })
    }

    pub fn config(&self) -> &RuleValidationConfig {
        &self.config
    }

    /// Validate one rule object. Missing `rule_text` is treated as empty text and
    /// missing `quality_score` as 0, matching the Python `.get(..., default)` calls.
    pub fn validate_rule(&self, rule: &Value) -> ValidationResult {
        let text = rule
            .get("rule_text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let quality = rule
            .get("quality_score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        self.validate_text(&text, quality)
    }

    /// Validate already-extracted text and score. `text` is lowercased here so the
    /// caller may pass the raw rule text.
    pub fn validate_text(&self, raw_text: &str, quality_score: f64) -> ValidationResult {
        let text = raw_text.to_lowercase();
        let mut reasons = Vec::new();

        let word_count = text.split_whitespace().count();
        if word_count < self.config.min_word_count {
            reasons.push(format!("Too short: {word_count} words"));
        }
        if word_count > self.config.max_word_count {
            reasons.push(format!("Too long: {word_count} words"));
        }

        if quality_score < self.config.min_quality_score as f64 {
            reasons.push(format!(
                "Low quality score: {}",
                format_score(quality_score)
            ));
        }

        if self.promotional.iter().any(|re| re.is_match(&text)) {
            reasons.push("Contains promotional content".to_string());
        }

        if self.navigational.iter().any(|re| re.is_match(&text)) {
            reasons.push("Contains navigational content".to_string());
        }

        if !self
            .config
            .required_keywords
            .iter()
            .any(|kw| text.contains(kw.as_str()))
        {
            reasons.push("No fashion-related keywords found".to_string());
        }

        if !self
            .config
            .advice_indicators
            .iter()
            .any(|w| text.contains(w.as_str()))
        {
            reasons.push("No advice indicators found".to_string());
        }

        ValidationResult {
            valid: reasons.is_empty(),
            reasons,
        }
    }
}

fn compile_all(patterns: &[String]) -> Result<Vec<Regex>, regex::Error> {
    patterns
        .iter()
        .map(|p| RegexBuilder::new(p).case_insensitive(true).build())
        .collect()
}

/// Python prints an integral score without a fractional part; do the same.
fn format_score(score: f64) -> String {
    if score.fract() == 0.0 && score.is_finite() {
        format!("{}", score as i64)
    } else {
        format!("{score}")
    }
}
