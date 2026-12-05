//! Direct ports of the original Python tests (tests/test_spell_check.py, tests/test_zsc_cli.py,
//! data_analysis/tests/*.py, data_analysis/test_temperature_kwarg.py).
mod common;
use common::*;
use fashion_analysis::extractor::{self, GenError, Generator, TempState};
use fashion_analysis::ollama::*;
use fashion_analysis::rules::{load_schema, validate_rule};
use fashion_analysis::spell_map::{self, RecordedTopics};
use serde_json::{json, Value};
use std::cell::RefCell;

#[test]
fn spell_map_and_out() {
    // tests/test_spell_check.py::test_spell_map_and_out
    let td = tempfile::tempdir().unwrap();
    let data = json!({"menswear": [
        {"title": format!("{}{}", "beutiful ".repeat(15), "beautiful ".repeat(8).trim_end()), "comments": [{"body": "nice shoes"}]},
        {"title": "oxford oxford oxford", "comments": []}]});
    let inp = td.path().join("in.json");
    std::fs::write(&inp, data.to_string()).unwrap();
    let mut o = spell_map::SpellMapOptions::new(&inp);
    o.out = Some(td.path().join("topics.csv"));
    o.map_csv = Some(td.path().join("map.csv"));
    o.changes_csv = Some(td.path().join("changes.csv"));
    (
        o.top_k,
        o.min_misspell,
        o.min_ratio,
        o.min_sim,
        o.min_topic_size,
    ) = (20, 5, 3, 0.7, 2);
    let model = RecordedTopics::from_json(&json!({"rows": [{"topic_id": 0, "count": 2, "top_terms": "loafer oxford"}], "topic0": [["loafer", 0.5], ["oxford", 0.4]]})).unwrap();
    let r = spell_map::run(&o, &model, &mut Vec::new()).unwrap();
    assert!(std::fs::read_to_string(td.path().join("map.csv"))
        .unwrap()
        .contains("beutiful"));
    assert!(std::fs::read_to_string(td.path().join("topics.csv"))
        .unwrap()
        .contains("topic_id"));
    assert!(r.docs >= 2);
}

#[test]
fn zsc_stub_is_deterministic_and_missing_input_exits_2() {
    // tests/test_zsc_cli.py via the compiled binary
    let bin = env!("CARGO_BIN_EXE_fashion-analysis");
    let td = tempfile::tempdir().unwrap();
    let run = |out: &std::path::Path| {
        std::process::Command::new(bin)
            .args(["zsc", "--stub", "--seed", "7", "--out"])
            .arg(out)
            .arg("--input")
            .arg(fix("reddit_comments_sample.json"))
            .output()
            .unwrap()
    };
    let (a, b) = (td.path().join("a.jsonl"), td.path().join("b.jsonl"));
    assert!(run(&a).status.success());
    assert!(run(&b).status.success());
    let (ta, tb) = (
        std::fs::read_to_string(&a).unwrap(),
        std::fs::read_to_string(&b).unwrap(),
    );
    assert_eq!(ta, tb);
    let first: Value = serde_json::from_str(ta.lines().next().unwrap()).unwrap();
    assert!(first.get("label").is_some() && first.get("comment_sha").is_some());
    let r = std::process::Command::new(bin)
        .args(["zsc", "--stub", "--input", "/no/such/file.json"])
        .output()
        .unwrap();
    assert_eq!(r.status.code(), Some(2));
}

#[test]
fn compose_prompt_keeps_citation_instruction() {
    // data_analysis/tests/test_ollama_prompt_ids.py
    let comments: Vec<Value> = (0..20)
        .map(|i| json!({"comment_id": format!("t1_{i}"), "score": 10, "body": "y".repeat(500)}))
        .collect();
    let post = json!({"post_id": "t3_abc", "title": "Fit question", "selftext": "x".repeat(2000), "comments": comments});
    let prompt = compose_prompt(&post, &AppConfig::default()).unwrap();
    assert!(prompt.contains("citation snippet"));
    assert!(prompt.contains('\n'));
    assert!(prompt.chars().count() <= 9000 + 50);
}

#[test]
fn build_rule_id_stable_and_overrides_model_id() {
    let a = build_rule_id("Break in leather shoes", "t3_1");
    assert_eq!(a, build_rule_id("Break in leather shoes", "t3_1"));
    let mut d = RuleDigest {
        source_platform: "reddit".into(),
        extracted_at: "2026-01-01T00:00:00+00:00".into(),
        domain_topic: "menswear".into(),
        source_post_id: "t3_1".into(),
        source_title: "t".into(),
        source_url: None,
        rules: vec![Rule {
            rule_id: "rule_1".into(),
            text: "Break in leather shoes".into(),
            rule_type: "guideline".into(),
            categories: vec!["footwear".into()],
            context_tags: vec![],
            examples: vec![],
            exceptions: vec![],
            rationale: None,
            confidence: 0.9,
            citations: vec![Citation {
                source_post_id: "t3_1".into(),
                source_url: None,
                source_comment_id: None,
                snippet: "break in".into(),
                upvotes: None,
            }],
            safety: None,
        }],
    };
    assign_rule_ids(&mut d);
    assert_eq!(d.rules[0].rule_id, a);
    assert_ne!(d.rules[0].rule_id, "rule_1");
}

#[test]
fn schema_valid_golden_passes_invalid_fails() {
    // data_analysis/tests/test_schema_validate.py
    let rd = |n: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(fix(n)).unwrap()).unwrap()
    };
    let schema = load_schema();
    let valid = rd("rule_valid.json");
    assert_eq!(validate_rule(&valid, Some(&schema)), Vec::<String>::new());
    let errs = validate_rule(&rd("rule_invalid_extra.json"), Some(&schema));
    assert!(
        errs.iter().any(|e| e.contains("additional property")),
        "{errs:?}"
    );
    let mut v = valid;
    v.as_object_mut().unwrap().remove("claim");
    let errs = validate_rule(&v, None);
    assert!(
        errs.iter()
            .any(|e| e.contains("missing required property 'claim'")),
        "{errs:?}"
    );
}

struct Probe {
    calls: RefCell<Vec<Option<(String, f64)>>>,
    reject_kwargs: bool,
}
impl Generator for Probe {
    fn generate(&self, _p: &str, _m: usize, kw: Option<(&str, f64)>) -> Result<String, GenError> {
        self.calls
            .borrow_mut()
            .push(kw.map(|(k, v)| (k.to_string(), v)));
        if kw.is_some() && self.reject_kwargs {
            return Err(GenError::Type("unexpected keyword".into()));
        }
        Ok(if kw.is_some() {
            "{\"has_fashion_rule\": false, \"rules\": []}".into()
        } else {
            "ok".into()
        })
    }
}

#[test]
fn temperature_kwarg_passed_when_accepted() {
    // data_analysis/test_temperature_kwarg.py
    let g = Probe {
        calls: RefCell::new(vec![]),
        reject_kwargs: false,
    };
    let out =
        extractor::generate_with_temperature(&g, &mut TempState::default(), "hi", 16, 0.3).unwrap();
    assert!(out.starts_with('{'));
    assert_eq!(g.calls.borrow()[0], Some(("temperature".to_string(), 0.3)));
}

#[test]
fn falls_back_when_kwargs_rejected() {
    let g = Probe {
        calls: RefCell::new(vec![]),
        reject_kwargs: true,
    };
    let out =
        extractor::generate_with_temperature(&g, &mut TempState::default(), "hi", 8, 0.3).unwrap();
    assert_eq!(out, "ok");
    assert_eq!(g.calls.borrow().last().unwrap(), &None);
}

#[test]
fn smoke_subcommand() {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_fashion-analysis"))
        .arg("smoke")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(o.stdout).unwrap(), "ok\n");
}
