//! Mirrors beans/test_clean_thresholds.py and the per-rule checks in beans/clean.py.

use fashiondb_rules::{RuleValidationConfig, RuleValidator};
use serde_json::json;

const FIXTURE: &str = "Always pair a navy blazer with charcoal grey trousers for formal interviews";

fn validator() -> RuleValidator {
    RuleValidator::new(RuleValidationConfig::default()).unwrap()
}

fn with_max_words(max: usize) -> RuleValidator {
    RuleValidator::new(RuleValidationConfig {
        max_word_count: max,
        ..RuleValidationConfig::default()
    })
    .unwrap()
}

fn rule(text: &str, score: f64) -> serde_json::Value {
    json!({ "rule_text": text, "quality_score": score })
}

#[test]
fn twelve_word_rule_survives_default_thresholds() {
    assert_eq!(FIXTURE.split_whitespace().count(), 12);
    let result = validator().validate_rule(&json!({
        "rule_text": FIXTURE,
        "quality_score": 8,
        "source": "fixture",
        "category": "color",
    }));
    assert!(result.valid, "{:?}", result.reasons);
    assert!(result.reasons.is_empty());
}

#[test]
fn old_max_seven_would_reject_fixture() {
    let result = with_max_words(7).validate_rule(&rule(FIXTURE, 8.0));
    assert!(!result.valid);
    assert!(result.reasons.iter().any(|r| r == "Too long: 12 words"));
}

#[test]
fn default_config_matches_python_defaults() {
    let cfg = RuleValidationConfig::default();
    assert_eq!(cfg.min_word_count, 5);
    assert_eq!(cfg.max_word_count, 50);
    assert_eq!(cfg.min_quality_score, 7);
    assert_eq!(cfg.required_keywords.len(), 25);
    assert_eq!(cfg.navigational_phrases.len(), 8);
    assert_eq!(cfg.promotional_phrases.len(), 21);
}

#[test]
fn too_short_reports_word_count() {
    let result = validator().validate_rule(&rule("Always wear a belt", 9.0));
    assert!(!result.valid);
    assert!(result.reasons.contains(&"Too short: 4 words".to_string()));
}

#[test]
fn quality_score_below_minimum_is_rejected() {
    let result = validator().validate_rule(&rule(FIXTURE, 6.0));
    assert_eq!(result.reasons, vec!["Low quality score: 6".to_string()]);
}

#[test]
fn missing_quality_score_defaults_to_zero() {
    let result = validator().validate_rule(&json!({ "rule_text": FIXTURE }));
    assert!(result.reasons.contains(&"Low quality score: 0".to_string()));
}

#[test]
fn fractional_quality_score_is_printed_as_is() {
    let result = validator().validate_rule(&rule(FIXTURE, 6.5));
    assert_eq!(result.reasons, vec!["Low quality score: 6.5".to_string()]);
}

#[test]
fn promotional_phrase_is_flagged_case_insensitively() {
    let result = validator().validate_rule(&rule(
        "Always wear a navy blazer; Click Here for our fashion newsletter today",
        9.0,
    ));
    assert!(result
        .reasons
        .contains(&"Contains promotional content".to_string()));
}

#[test]
fn trademark_symbol_is_promotional() {
    let result =
        validator().validate_rule(&rule("Always pair a navy blazer™ with grey trousers", 9.0));
    assert!(result
        .reasons
        .contains(&"Contains promotional content".to_string()));
}

#[test]
fn navigation_phrase_is_flagged() {
    let result = validator().validate_rule(&rule(
        "Always pair a navy blazer with grey trousers from the menu page",
        9.0,
    ));
    assert!(result
        .reasons
        .contains(&"Contains navigational content".to_string()));
}

#[test]
fn substring_matching_is_kept_from_python() {
    // Python uses `re.search` without word boundaries, so "visit" matches "visiting".
    let result = validator().validate_rule(&rule("Always wear a suit when visiting the bank", 9.0));
    assert!(result
        .reasons
        .contains(&"Contains promotional content".to_string()));
}

#[test]
fn text_without_fashion_keyword_is_rejected() {
    let result = validator().validate_rule(&rule(
        "You should always eat vegetables with lunch every single day",
        9.0,
    ));
    assert!(result
        .reasons
        .contains(&"No fashion-related keywords found".to_string()));
}

#[test]
fn text_without_advice_indicator_is_rejected() {
    let result = validator().validate_rule(&rule(
        "A navy suit with charcoal grey trousers looks sharp at interviews",
        9.0,
    ));
    assert_eq!(
        result.reasons,
        vec!["No advice indicators found".to_string()]
    );
}

#[test]
fn reasons_are_reported_in_python_order() {
    let result = validator().validate_rule(&rule("Visit home", 1.0));
    assert_eq!(
        result.reasons,
        vec![
            "Too short: 2 words".to_string(),
            "Low quality score: 1".to_string(),
            "Contains promotional content".to_string(),
            "Contains navigational content".to_string(),
            "No fashion-related keywords found".to_string(),
            "No advice indicators found".to_string(),
        ]
    );
}

#[test]
fn rule_text_is_lowercased_before_matching() {
    let result =
        validator().validate_rule(&rule("ALWAYS PAIR A NAVY BLAZER WITH GREY TROUSERS", 9.0));
    assert!(result.valid, "{:?}", result.reasons);
}

#[test]
fn missing_rule_text_is_treated_as_empty() {
    let result = validator().validate_rule(&json!({ "quality_score": 9 }));
    assert!(result.reasons.contains(&"Too short: 0 words".to_string()));
    assert!(!result.valid);
}

#[test]
fn whitespace_runs_do_not_inflate_word_count() {
    let result = validator().validate_rule(&rule("Always   pair\ta  navy blazer  with grey", 9.0));
    assert!(!result.reasons.iter().any(|r| r.starts_with("Too")));
    assert!(result.valid, "{:?}", result.reasons);
}
