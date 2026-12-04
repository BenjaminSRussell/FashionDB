//! Document-level behaviour of `clean_document` / `clean_file`, mirroring
//! `RuleCleaner.clean_rules` in beans/clean.py.

use std::path::Path;

use fashiondb_rules::{
    clean_document, clean_file, summary_lines, RuleValidationConfig, RuleValidator,
};
use serde_json::{json, Value};

const GOOD: &str = "Always pair a navy blazer with charcoal grey trousers for formal interviews";

fn validator() -> RuleValidator {
    RuleValidator::new(RuleValidationConfig::default()).unwrap()
}

fn good_rule(id: u32) -> Value {
    json!({ "id": id, "rule_text": GOOD, "quality_score": 8, "category": "color" })
}

fn bad_rule(id: u32) -> Value {
    json!({ "id": id, "rule_text": "Visit our home page today", "quality_score": 3 })
}

#[test]
fn splits_valid_and_rejected_rules_and_counts_them() {
    let doc = json!({ "rules": [good_rule(1), bad_rule(2), good_rule(3), bad_rule(4)] });
    let out = clean_document(&validator(), &doc).unwrap();

    assert_eq!(out.rules.len(), 2);
    assert_eq!(out.rejected_rules.len(), 2);
    assert_eq!(out.rules[0]["id"], 1);
    assert_eq!(out.rules[1]["id"], 3);
    assert_eq!(out.rejected_rules[0].rule["id"], 2);
    assert!(!out.rejected_rules[0].reasons.is_empty());

    assert_eq!(out.statistics["original_count"], 4);
    assert_eq!(out.statistics["valid_count"], 2);
    assert_eq!(out.statistics["rejected_count"], 2);
    assert_eq!(out.statistics["validation_rate"], json!(50.0));
}

#[test]
fn existing_statistics_are_kept_and_updated() {
    let doc = json!({
        "rules": [good_rule(1)],
        "statistics": { "source": "reddit", "original_count": 99 },
    });
    let out = clean_document(&validator(), &doc).unwrap();
    assert_eq!(out.statistics["source"], "reddit");
    assert_eq!(out.statistics["original_count"], 1);

    // Key order is preserved: pre-existing keys come first, new keys follow.
    let keys: Vec<&str> = out.statistics.keys().map(String::as_str).collect();
    assert_eq!(keys[0], "source");
}

#[test]
fn empty_document_has_zero_rate_and_no_rules() {
    let out = clean_document(&validator(), &json!({ "rules": [] })).unwrap();
    assert!(out.rules.is_empty());
    assert!(out.rejected_rules.is_empty());
    assert_eq!(out.statistics["original_count"], 0);
    assert_eq!(out.statistics["validation_rate"], json!(0));
}

#[test]
fn missing_rules_key_is_treated_as_empty() {
    let out = clean_document(&validator(), &json!({})).unwrap();
    assert_eq!(out.original_count(), 0);
}

#[test]
fn validation_rate_is_rounded_to_two_places() {
    // 1 of 3 valid -> 33.33
    let doc = json!({ "rules": [good_rule(1), bad_rule(2), bad_rule(3)] });
    let out = clean_document(&validator(), &doc).unwrap();
    assert_eq!(out.statistics["validation_rate"], json!(33.33));
}

#[test]
fn rejected_rule_json_has_rule_and_reasons_keys() {
    let doc = json!({ "rules": [bad_rule(7)] });
    let out = clean_document(&validator(), &doc).unwrap();
    let value = out.to_value();
    let rejected = &value["rejected_rules"][0];
    assert_eq!(rejected["rule"]["id"], 7);
    assert!(!rejected["reasons"].as_array().unwrap().is_empty());
}

#[test]
fn non_object_document_is_an_error() {
    assert!(clean_document(&validator(), &json!([1, 2, 3])).is_err());
}

#[test]
fn non_array_rules_is_an_error() {
    assert!(clean_document(&validator(), &json!({ "rules": "nope" })).is_err());
}

#[test]
fn summary_lists_up_to_three_rejected_samples() {
    let doc = json!({ "rules": [bad_rule(1), bad_rule(2), bad_rule(3), bad_rule(4)] });
    let out = clean_document(&validator(), &doc).unwrap();
    let lines = summary_lines(&out);
    assert_eq!(lines[0], "=== Rule Cleaning Summary ===");
    assert_eq!(lines[1], "Original rules: 4");
    assert_eq!(lines[4], "Validation rate: 0.0%");
    let rule_lines = lines.iter().filter(|l| l.starts_with("Rule: ")).count();
    assert_eq!(rule_lines, 3);
}

#[test]
fn clean_file_round_trip_writes_output() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("rules.json");
    let output = dir.path().join("cleaned.json");
    let doc = json!({ "rules": [good_rule(1), bad_rule(2)] });
    std::fs::write(&input, serde_json::to_string(&doc).unwrap()).unwrap();

    let out = clean_file(&validator(), &input, Some(&output)).unwrap();
    assert_eq!(out.rules.len(), 1);

    let written: Value = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(written["rules"].as_array().unwrap().len(), 1);
    assert_eq!(written["statistics"]["rejected_count"], 1);
    assert_eq!(written["rejected_rules"].as_array().unwrap().len(), 1);
}

#[test]
fn clean_file_reports_missing_input() {
    let err = clean_file(&validator(), Path::new("/nonexistent/rules.json"), None).unwrap_err();
    assert!(err.to_string().contains("Input file not found"));
}
