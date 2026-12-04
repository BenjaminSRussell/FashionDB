//! Parity with `beans/clean.py`: the expected reasons below were produced by running
//! the Python `RuleCleaner` with default settings on `tests/fixtures/parity_rules.json`.

use std::path::Path;

use fashiondb_rules::{clean_file, RuleValidationConfig, RuleValidator};

fn expected() -> Vec<Vec<&'static str>> {
    vec![
        vec!["Too short: 4 words"],
        vec![
            "Too short: 2 words",
            "Low quality score: 1",
            "Contains promotional content",
            "Contains navigational content",
            "No fashion-related keywords found",
            "No advice indicators found",
        ],
        vec![
            "Contains promotional content",
            "No fashion-related keywords found",
            "No advice indicators found",
        ],
        vec!["Low quality score: 6.5", "No advice indicators found"],
        vec!["Low quality score: 0", "No fashion-related keywords found"],
        vec!["Contains promotional content"],
        vec!["Contains promotional content"],
        vec![
            "Too short: 0 words",
            "No fashion-related keywords found",
            "No advice indicators found",
        ],
    ]
}

#[test]
fn rejection_reasons_match_python_reference() {
    let validator = RuleValidator::new(RuleValidationConfig::default()).unwrap();
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parity_rules.json");
    let out = clean_file(&validator, &input, None).unwrap();

    let actual: Vec<Vec<&str>> = out
        .rejected_rules
        .iter()
        .map(|r| r.reasons.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(actual, expected());
    assert_eq!(out.rules.len(), 1);
    assert_eq!(out.statistics["validation_rate"], serde_json::json!(11.11));
}
