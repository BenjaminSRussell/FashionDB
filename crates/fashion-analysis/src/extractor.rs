//! `fashion_rule_extractor.py`: prompt building, JSON recovery and the extraction loop.
//! The MLX-LM `generate` call sits behind [`Generator`].

use crate::pyutil::*;
use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const SYSTEM_PROMPT: &str = include_str!("../resources/extractor_system_prompt.txt");

#[derive(Debug, Clone)]
pub struct Config {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub model_name: String,
    pub max_posts: Option<usize>,
    pub batch_size: usize,
    pub max_tokens: usize,
    pub temperature: f64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            input_path: "data/reddit_fashion_data_unique.json".into(),
            output_path: "data/fashion_rules_extracted.json".into(),
            model_name: "mlx-community/Mistral-7B-Instruct-v0.2-4bit".into(),
            max_posts: None,
            batch_size: 50,
            max_tokens: 512,
            temperature: 0.3,
        }
    }
}

/// `load_posts`: nested `{subreddit: [posts]}`, flat list, `{"posts": [...]}` or `{"records": [...]}`.
pub fn load_posts(path: &Path) -> Result<Vec<Value>> {
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    Ok(posts_from_value(&data))
}

pub fn posts_from_value(data: &Value) -> Vec<Value> {
    let objs = |a: &Vec<Value>| {
        a.iter()
            .filter(|p| p.is_object())
            .cloned()
            .collect::<Vec<_>>()
    };
    match data {
        Value::Array(a) => objs(a),
        Value::Object(o) => {
            if let Some(Value::Array(a)) = o.get("posts") {
                return objs(a);
            }
            if let Some(Value::Array(a)) = o.get("records") {
                return objs(a);
            }
            let mut posts = vec![];
            for (cat, items) in o {
                if let Value::Array(a) = items {
                    for p in a.iter().filter(|p| p.is_object()) {
                        let mut p = p.clone();
                        let m = p.as_object_mut().unwrap();
                        if !m.contains_key("source_category") {
                            m.insert("source_category".into(), Value::String(cat.clone()));
                        }
                        posts.push(p);
                    }
                }
            }
            posts
        }
        _ => vec![],
    }
}

fn s(post: &Value, k: &str) -> String {
    py_strip(post.get(k).and_then(Value::as_str).unwrap_or("")).to_string()
}

/// `get_top_comment`: body of the highest-scoring comment.
pub fn get_top_comment(post: &Value) -> String {
    let Some(cs) = post
        .get("comments")
        .and_then(Value::as_array)
        .filter(|c| !c.is_empty())
    else {
        return String::new();
    };
    let mut top = &cs[0];
    for c in &cs[1..] {
        if score_of(c.get("score")) > score_of(top.get("score")) {
            top = c;
        }
    }
    s(top, "body")
}

/// `create_extraction_prompt`.
pub fn create_extraction_prompt(post: &Value) -> String {
    let title = s(post, "title");
    let mut selftext = s(post, "selftext");
    let mut top = get_top_comment(post);
    if char_len(&selftext) > 500 {
        selftext = char_prefix(&selftext, 500) + "...";
    }
    if char_len(&top) > 300 {
        top = char_prefix(&top, 300) + "...";
    }
    let mut parts = vec![format!("Title: {title}")];
    if !selftext.is_empty() {
        parts.push(format!("Post Content: {selftext}"));
    }
    if !top.is_empty() {
        parts.push(format!("Top Comment: {top}"));
    }
    let content = parts.join("\n\n");
    format!("<s>[INST] {SYSTEM_PROMPT}\n\nAnalyze this Reddit fashion post and extract any fashion rules or advice:\n\n{content}\n\nReturn only valid JSON. [/INST]")
}

fn trailing_comma_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?s),[\s\x1c-\x1f]*([}\]])").unwrap())
}
fn object_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?s)\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}").unwrap())
}
fn fix_commas(t: &str) -> String {
    trailing_comma_re().replace_all(t, "$1").into_owned()
}

/// `extract_json_from_response`.
pub fn extract_json_from_response(text: &str) -> Option<Value> {
    let text = py_strip(text);
    let text = fix_commas(text);
    if let Some(m) = object_re().find(&text) {
        let cleaned = fix_commas(m.as_str());
        if let Ok(v) = serde_json::from_str::<Value>(&cleaned) {
            return Some(v);
        }
    }
    serde_json::from_str::<Value>(&text).ok()
}

/// Failure of one `generate` call. `Type` mirrors Python's `TypeError`
/// (the installed mlx-lm rejected a keyword argument).
#[derive(Debug, Clone, PartialEq)]
pub enum GenError {
    Type(String),
    Other(String),
}

pub trait Generator {
    /// `mlx_lm.generate(model, tokenizer, prompt=, max_tokens=, verbose=False, **kwarg)`.
    fn generate(
        &self,
        prompt: &str,
        max_tokens: usize,
        kwarg: Option<(&str, f64)>,
    ) -> std::result::Result<String, GenError>;
}

/// Replays canned outputs in order (used by the CLI `--responses` option and tests).
pub struct ReplayGenerator {
    pub outputs: Vec<String>,
    pub next: std::cell::Cell<usize>,
}
impl Generator for ReplayGenerator {
    fn generate(
        &self,
        _p: &str,
        _m: usize,
        _k: Option<(&str, f64)>,
    ) -> std::result::Result<String, GenError> {
        let i = self.next.get();
        self.next.set(i + 1);
        self.outputs
            .get(i)
            .cloned()
            .ok_or_else(|| GenError::Other("no more recorded responses".into()))
    }
}

/// Module-level `_TEMP_KWARG_CACHE` / `_TEMP_FALLBACK_LOGGED`.
#[derive(Debug, Default)]
pub struct TempState {
    pub cache: BTreeMap<String, bool>,
    pub fallback_logged: bool,
    pub warnings: Vec<String>,
}

/// `_generate_with_temperature`: probe `temperature=` then `temp=` once each, else bare call.
pub fn generate_with_temperature(
    gen: &dyn Generator,
    state: &mut TempState,
    prompt: &str,
    max_tokens: usize,
    temperature: f64,
) -> std::result::Result<String, GenError> {
    for key in ["temperature", "temp"] {
        if state.cache.get(key) == Some(&false) {
            continue;
        }
        match gen.generate(prompt, max_tokens, Some((key, temperature))) {
            Ok(o) => {
                state.cache.insert(key.into(), true);
                return Ok(o);
            }
            Err(GenError::Type(e)) => {
                state.cache.insert(key.into(), false);
                if !state.fallback_logged {
                    state.warnings.push(format!("mlx_lm.generate rejected {key}=; Config.temperature={} ignored if no alt works: {e}", py_float_repr(temperature)));
                    state.fallback_logged = true;
                }
            }
            Err(e) => return Err(e),
        }
    }
    gen.generate(prompt, max_tokens, None)
}

fn base_result(post: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, d) in [
        ("post_id", ""),
        ("title", ""),
        ("source_category", ""),
        ("url", ""),
    ] {
        m.insert(k.into(), post.get(k).cloned().unwrap_or_else(|| json!(d)));
    }
    m
}

/// `extract_rule_from_post`: the result dict.
pub fn extract_rule_from_post(
    gen: &dyn Generator,
    state: &mut TempState,
    post: &Value,
    cfg: &Config,
) -> Value {
    let prompt = create_extraction_prompt(post);
    let mut m = base_result(post);
    let text = match generate_with_temperature(gen, state, &prompt, cfg.max_tokens, cfg.temperature)
    {
        Ok(t) => t,
        Err(GenError::Type(e)) | Err(GenError::Other(e)) => {
            m.insert("extraction".into(), Value::Null);
            m.insert("success".into(), json!(false));
            m.insert("error".into(), json!(e));
            return Value::Object(m);
        }
    };
    let parsed = extract_json_from_response(&text);
    let fail = |m: &mut Map<String, Value>, err: String| {
        m.insert("extraction".into(), Value::Null);
        m.insert("success".into(), json!(false));
        m.insert("error".into(), json!(err));
    };
    match parsed {
        None | Some(Value::Null) => {
            fail(
                &mut m,
                format!(
                    "Failed to parse JSON from response: {}",
                    char_prefix(&text, 200)
                ),
            );
            m.insert("raw_response".into(), json!(char_prefix(&text, 300)));
        }
        Some(Value::Object(mut r)) => {
            for (k, d) in [
                ("has_fashion_rule", json!(false)),
                ("rules", json!([])),
                ("category", json!("none")),
                ("confidence", json!("low")),
            ] {
                if !r.contains_key(k) {
                    r.insert(k.into(), d);
                }
            }
            m.insert("extraction".into(), Value::Object(r));
            m.insert("success".into(), json!(true));
        }
        Some(Value::Array(_)) => fail(
            &mut m,
            "list indices must be integers or slices, not str".into(),
        ),
        Some(Value::String(st)) => {
            if let Some(k) = ["has_fashion_rule", "rules", "category", "confidence"]
                .iter()
                .find(|k| !st.contains(**k))
            {
                let _ = k;
                fail(
                    &mut m,
                    "'str' object does not support item assignment".into(),
                );
            } else {
                m.insert("extraction".into(), Value::String(st));
                m.insert("success".into(), json!(true));
            }
        }
        Some(other) => fail(
            &mut m,
            format!(
                "argument of type '{}' is not iterable",
                py_type_name(&other)
            ),
        ),
    }
    Value::Object(m)
}

fn ok(r: &Value) -> bool {
    r["success"] == json!(true)
}
fn has_rule(r: &Value) -> bool {
    ok(r)
        && r["extraction"]
            .get("has_fashion_rule")
            .is_some_and(py_truthy)
}

/// `run_full_extraction`.
pub fn run_full_extraction(
    gen: &dyn Generator,
    state: &mut TempState,
    posts: &[Value],
    cfg: &Config,
    out: &mut dyn Write,
) -> Result<Vec<Value>> {
    let bar = "=".repeat(80);
    writeln!(out, "\n{bar}")?;
    writeln!(out, "RUNNING FULL EXTRACTION")?;
    writeln!(out, "{bar}\n")?;
    let total = posts.len();
    let mut results: Vec<Value> = vec![];
    for (i0, post) in posts.iter().enumerate() {
        let i = i0 + 1;
        if (cfg.batch_size > 0 && i % cfg.batch_size == 1) || i == total {
            writeln!(
                out,
                "Processing post {}/{} ({:.1}%)...",
                i,
                total,
                i as f64 / total as f64 * 100.0
            )?;
        }
        results.push(extract_rule_from_post(gen, state, post, cfg));
        if i % 100 == 0 {
            let successful = results.iter().filter(|r| ok(r)).count();
            let with_rules = results.iter().filter(|r| has_rule(r)).count();
            writeln!(
                out,
                "  Stats: {}/{} successful ({:.1}%), {} with rules",
                successful,
                i,
                successful as f64 / i as f64 * 100.0,
                with_rules
            )?;
        }
    }
    Ok(results)
}

/// `save_results`.
pub fn save_results(results: &[Value], cfg: &Config, out: &mut dyn Write) -> Result<()> {
    let total = results.len();
    let successful = results.iter().filter(|r| ok(r)).count();
    let has_rules = results.iter().filter(|r| has_rule(r)).count();
    let mut cats: Vec<(String, usize)> = vec![];
    let mut confs: Vec<(String, usize)> = vec![];
    let bump = |v: &mut Vec<(String, usize)>, k: String| {
        if let Some(e) = v.iter_mut().find(|e| e.0 == k) {
            e.1 += 1;
        } else {
            v.push((k, 1));
        }
    };
    for r in results.iter().filter(|r| has_rule(r)) {
        bump(
            &mut cats,
            r["extraction"]
                .get("category")
                .map(py_str)
                .unwrap_or_else(|| "unknown".into()),
        );
        bump(
            &mut confs,
            r["extraction"]
                .get("confidence")
                .map(py_str)
                .unwrap_or_else(|| "unknown".into()),
        );
    }
    let dist = |v: &Vec<(String, usize)>| {
        Value::Object(v.iter().map(|(k, n)| (k.clone(), json!(n))).collect())
    };
    let output = json!({
        "metadata": {
            "model_name": cfg.model_name,
            "total_posts": total,
            "successful_extractions": successful,
            "failed_extractions": total - successful,
            "posts_with_rules": has_rules,
            "posts_without_rules": successful - has_rules,
            "category_distribution": dist(&cats),
            "confidence_distribution": dist(&confs),
        },
        "results": results,
    });
    std::fs::write(&cfg.output_path, json_dumps(&output, Some(2), true))?;
    let bar = "=".repeat(80);
    writeln!(out, "\n{bar}")?;
    writeln!(out, "Results saved to {}", cfg.output_path.display())?;
    writeln!(out, "\nFinal Statistics:")?;
    writeln!(out, "  Total posts processed: {total}")?;
    if total == 0 {
        return Err(anyhow!("ZeroDivisionError: division by zero"));
    }
    writeln!(
        out,
        "  Successful extractions: {} ({:.1}%)",
        successful,
        successful as f64 / total as f64 * 100.0
    )?;
    writeln!(out, "  Posts with fashion rules: {has_rules}")?;
    writeln!(out, "  Posts without rules: {}", successful - has_rules)?;
    writeln!(out, "\nCategory Distribution:")?;
    cats.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (c, n) in &cats {
        writeln!(out, "  {c}: {n}")?;
    }
    writeln!(out, "\nConfidence Distribution:")?;
    confs.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (c, n) in &confs {
        writeln!(out, "  {c}: {n}")?;
    }
    writeln!(out, "{bar}\n")?;
    Ok(())
}

/// `main()` with the model already loaded behind `gen`.
pub fn run_main(gen: &dyn Generator, cfg: &Config, out: &mut dyn Write) -> Result<()> {
    writeln!(out, "Loading posts from {}...", cfg.input_path.display())?;
    let mut posts = load_posts(&cfg.input_path)?;
    writeln!(out, "Loaded {} posts", posts.len())?;
    if let Some(m) = cfg.max_posts.filter(|m| *m > 0) {
        posts.truncate(m);
        writeln!(out, "Limited to {} posts for processing", posts.len())?;
    }
    writeln!(out, "\nLoading model: {}", cfg.model_name)?;
    writeln!(out, "Model loaded successfully!\n")?;
    writeln!(out, "Processing {} posts...\n", posts.len())?;
    let mut state = TempState::default();
    let results = run_full_extraction(gen, &mut state, &posts, cfg, out)?;
    save_results(&results, cfg, out)?;
    writeln!(out, "\nDone!")?;
    Ok(())
}
