//! `zsc_test.py`: zero-shot comment classifier CLI (deterministic stub + trait seam for the HF pipeline).

use crate::pyutil::*;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_LABELS: [&str; 3] = ["rules", "advice", "dos and don'ts"];

/// `(labels sorted by score desc, scores)` like the HF zero-shot pipeline output.
pub type Classification = (Vec<String>, Vec<f64>);

pub trait Classifier {
    fn classify(&self, text: &str, labels: &[String]) -> Result<Classification>;
}

/// `stub_classifier`: keyword heuristics.
pub fn stub_classifier(text: &str, labels: &[String]) -> Classification {
    let mut scores: Vec<(String, f64)> = vec![];
    for l in labels {
        if !scores.iter().any(|(k, _)| k == l) {
            scores.push((l.clone(), 0.1));
        }
    }
    let set = |scores: &mut Vec<(String, f64)>, k: &str, v: f64| {
        if let Some(e) = scores.iter_mut().find(|(n, _)| n == k) {
            e.1 = v;
        }
    };
    let lower = text.to_lowercase();
    if ["rule", "always", "never", "do:", "don't", "dont"]
        .iter()
        .any(|k| lower.contains(k))
    {
        set(&mut scores, "rules", 0.9);
        set(&mut scores, "dos and don'ts", 0.8);
    } else if ["should", "try", "recommend", "advice"]
        .iter()
        .any(|k| lower.contains(k))
    {
        set(&mut scores, "advice", 0.85);
    }
    scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    (
        scores.iter().map(|(k, _)| k.clone()).collect(),
        scores.iter().map(|(_, v)| *v).collect(),
    )
}

pub struct StubClassifier;
impl Classifier for StubClassifier {
    fn classify(&self, text: &str, labels: &[String]) -> Result<Classification> {
        Ok(stub_classifier(text, labels))
    }
}

/// `comment_sha`: first 16 hex chars of SHA-256.
pub fn comment_sha(text: &str) -> String {
    let d = Sha256::digest(text.as_bytes());
    d.iter().map(|b| format!("{b:02x}")).collect::<String>()[..16].to_string()
}

/// Why `load_comments` failed (the Python code maps these to exit code 2).
#[derive(Debug)]
pub enum LoadError {
    Handled(String),
    Crash(anyhow::Error),
}

/// `load_comments`.
pub fn load_comments(path: &Path) -> std::result::Result<Vec<String>, LoadError> {
    let text = std::fs::read_to_string(path).map_err(|e| LoadError::Handled(e.to_string()))?;
    let data: Value = serde_json::from_str(&text).map_err(|e| LoadError::Handled(e.to_string()))?;
    let Value::Array(posts) = data else {
        return Err(LoadError::Handled(format!(
            "expected JSON list in {}",
            path.display()
        )));
    };
    let mut out = vec![];
    for post in &posts {
        let Some(po) = post.as_object() else { continue };
        let cs = match po.get("comments") {
            None => continue,
            Some(Value::Array(a)) => a,
            Some(_) => return Err(LoadError::Crash(anyhow!("comments is not a list"))),
        };
        for c in cs {
            if !py_truthy(c) {
                continue;
            }
            let Some(co) = c.as_object() else {
                return Err(LoadError::Crash(anyhow!("AttributeError: get")));
            };
            match co.get("body") {
                Some(Value::String(b)) if !b.is_empty() && b != "[deleted]" && b != "removed" => {
                    out.push(b.clone())
                }
                Some(b) if py_truthy(b) && !b.is_string() => {
                    return Err(LoadError::Crash(anyhow!("non-string comment body")))
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct ZscOptions {
    pub input: PathBuf,
    pub out: Option<PathBuf>,
    pub seed: i128,
    pub num_samples: usize,
    pub labels: Vec<String>,
}

impl ZscOptions {
    pub fn new(input: impl Into<PathBuf>) -> Self {
        ZscOptions {
            input: input.into(),
            out: None,
            seed: 42,
            num_samples: 10,
            labels: DEFAULT_LABELS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// `main()`: returns the exit code (0 ok, 1 no comments, 2 input problems).
pub fn run(
    opts: &ZscOptions,
    classifier: &dyn Classifier,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    if !opts.input.is_file() {
        writeln!(err, "error: input not found: {}", opts.input.display())?;
        return Ok(2);
    }
    let comments = match load_comments(&opts.input) {
        Ok(c) => c,
        Err(LoadError::Handled(e)) => {
            writeln!(err, "error: failed to load {}: {}", opts.input.display(), e)?;
            return Ok(2);
        }
        Err(LoadError::Crash(e)) => return Err(e),
    };
    if comments.is_empty() {
        writeln!(err, "error: no comments found")?;
        return Ok(1);
    }
    let mut rng = PyRandom::new(opts.seed);
    let k = opts.num_samples.min(comments.len());
    let Some(sample) = rng.sample(&comments, k) else {
        bail!("sample larger than population")
    };
    let mut lines = vec![];
    for c in &sample {
        let (labels, scores) = classifier.classify(c, &opts.labels)?;
        let (label, score) = (labels[0].clone(), scores[0]);
        let sha = comment_sha(c);
        writeln!(out, "{sha} -> {label} ({score:.4})")?;
        let mut row = Map::new();
        row.insert("comment_sha".into(), json!(sha));
        row.insert("label".into(), json!(label));
        row.insert("score".into(), json!(score));
        lines.push(json_dumps(&Value::Object(row), None, true));
    }
    if let Some(p) = &opts.out {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(
            p,
            lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
        )?;
    }
    Ok(0)
}
