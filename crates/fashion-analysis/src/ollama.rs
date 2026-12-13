//! `standardization/ollama.py`: prompt building, Ollama chat call, pydantic-style
//! validation of the model reply, rule-id hashing, JSONL output.
//!
//! The Python file `import ollama`s the pip package; here the HTTP call goes through
//! [`ChatBackend`] (real implementation: [`OllamaHttp`] using `POST /api/chat`).

use crate::pyutil::*;
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

/// `ModelRuleDigest.model_json_schema()` as produced by pydantic 2.x (sent as `format`).
pub const MODEL_FORMAT_SCHEMA: &str = include_str!("../resources/model_rule_digest.schema.json");

pub const SYSTEM_PROMPT: &str = "You convert discussions into structured menswear rules. Output MUST strictly follow the provided JSON schema. Do not add fields. Do not include prose outside JSON.";

const RULE_TYPES: [&str; 4] = ["absolute", "guideline", "trend", "contrarian"];
const CATEGORIES: [&str; 12] = [
    "fit",
    "color",
    "formality",
    "fabric",
    "footwear",
    "accessories",
    "season",
    "pattern",
    "proportion",
    "grooming",
    "occasion",
    "general",
];
const SEVERITIES: [&str; 3] = ["low", "medium", "high"];
const DOMAINS: [&str; 8] = [
    "menswear",
    "general_style",
    "streetwear",
    "classic_menswear",
    "workwear",
    "formalwear",
    "athleisure",
    "other",
];

/// `AppConfig` (environment-driven defaults).
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub default_model: String,
    pub temperature: f64,
    pub top_k_comments: usize,
    pub max_posts: usize,
    pub max_chars_per_post: usize,
    pub retry_attempts: usize,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            default_model: "qwen2.5:1.5b-instruct".into(),
            temperature: 0.1,
            top_k_comments: 16,
            max_posts: 0,
            max_chars_per_post: 9000,
            retry_attempts: 1,
        }
    }
}

impl AppConfig {
    /// Reads MODEL, TEMPERATURE, TOP_K_COMMENTS, MAX_POSTS, MAX_CHARS_PER_POST, RETRY_ATTEMPTS.
    pub fn from_env() -> Result<Self> {
        let mut c = AppConfig::default();
        if let Ok(v) = std::env::var("MODEL") {
            c.default_model = v;
        }
        if let Ok(v) = std::env::var("TEMPERATURE") {
            c.temperature = v.trim().parse()?;
        }
        let num = |name: &str, dst: &mut usize| -> Result<()> {
            if let Ok(v) = std::env::var(name) {
                *dst = v.trim().parse()?;
            }
            Ok(())
        };
        num("TOP_K_COMMENTS", &mut c.top_k_comments)?;
        num("MAX_POSTS", &mut c.max_posts)?;
        num("MAX_CHARS_PER_POST", &mut c.max_chars_per_post)?;
        num("RETRY_ATTEMPTS", &mut c.retry_attempts)?;
        Ok(c)
    }
}

// ------------------------------------------------------------------ stored models

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Citation {
    pub source_post_id: String,
    pub source_url: Option<String>,
    pub source_comment_id: Option<String>,
    pub snippet: String,
    pub upvotes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Rule {
    pub rule_id: String,
    pub text: String,
    pub rule_type: String,
    pub categories: Vec<String>,
    pub context_tags: Vec<String>,
    pub examples: Vec<String>,
    pub exceptions: Vec<String>,
    pub rationale: Option<String>,
    pub confidence: f64,
    pub citations: Vec<Citation>,
    pub safety: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RuleDigest {
    pub source_platform: String,
    pub extracted_at: String,
    pub domain_topic: String,
    pub source_post_id: String,
    pub source_title: String,
    pub source_url: Option<String>,
    pub rules: Vec<Rule>,
}

// ------------------------------------------------------------------ model-facing models

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelCitation {
    pub source_post_id: Option<String>,
    pub source_url: Option<String>,
    pub source_comment_id: Option<String>,
    pub snippet: String,
    pub upvotes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelRule {
    pub text: String,
    pub rule_type: String,
    pub categories: Vec<String>,
    pub context_tags: Vec<String>,
    pub examples: Vec<String>,
    pub exceptions: Vec<String>,
    pub rationale: Option<String>,
    pub confidence: f64,
    pub citations: Vec<ModelCitation>,
    pub safety: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelRuleDigest {
    pub domain_topic: String,
    pub rules: Vec<ModelRule>,
}

/// Stand-in for `pydantic.ValidationError`.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationError(pub String);
impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "validation error: {}", self.0)
    }
}
impl std::error::Error for ValidationError {}

type V<T> = std::result::Result<T, ValidationError>;
fn bad<T>(msg: impl Into<String>) -> V<T> {
    Err(ValidationError(msg.into()))
}

fn v_str(v: &Value, what: &str) -> V<String> {
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| ValidationError(format!("{what}: input should be a valid string")))
}
fn v_opt_str(v: Option<&Value>, what: &str) -> V<Option<String>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(x) => v_str(x, what).map(Some),
    }
}
fn v_str_list(v: Option<&Value>, what: &str) -> V<Vec<String>> {
    match v {
        None => Ok(vec![]),
        Some(Value::Array(a)) => a.iter().map(|x| v_str(x, what)).collect(),
        Some(_) => bad(format!("{what}: input should be a valid list")),
    }
}
fn v_literal(v: &Value, allowed: &[&str], what: &str) -> V<String> {
    match v.as_str() {
        Some(s) if allowed.contains(&s) => Ok(s.to_string()),
        _ => bad(format!("{what}: input should be one of {allowed:?}")),
    }
}
/// pydantic lax-mode float: int/float/bool/numeric string.
fn v_float(v: &Value, what: &str) -> V<f64> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .or_else(|_| bad(format!("{what}: input should be a valid number"))),
        _ => bad(format!("{what}: input should be a valid number")),
    }
}
/// pydantic lax-mode int: int, integral float, bool, integer string.
fn v_int(v: &Value, what: &str) -> V<i64> {
    match v {
        Value::Number(n) if !n.is_f64() => n
            .as_i64()
            .ok_or_else(|| ValidationError(format!("{what}: out of range"))),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            if f.fract() == 0.0 && f.abs() < 9.0e18 {
                Ok(f as i64)
            } else {
                bad(format!("{what}: fractional part"))
            }
        }
        Value::Bool(b) => Ok(*b as i64),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .or_else(|_| bad(format!("{what}: input should be a valid integer"))),
        _ => bad(format!("{what}: input should be a valid integer")),
    }
}

/// `" ".join(s.split()).strip()[:240]`
fn clean_snippet(s: &str) -> String {
    char_prefix(py_strip(&collapse_ws(s)), 240)
}

fn parse_model_citation(v: &Value) -> V<ModelCitation> {
    let o = v
        .as_object()
        .ok_or_else(|| ValidationError("citation: input should be an object".into()))?;
    Ok(ModelCitation {
        source_post_id: v_opt_str(o.get("source_post_id"), "source_post_id")?,
        source_url: v_opt_str(o.get("source_url"), "source_url")?,
        source_comment_id: v_opt_str(o.get("source_comment_id"), "source_comment_id")?,
        snippet: clean_snippet(&v_str(o.get("snippet").unwrap_or(&Value::Null), "snippet")?),
        upvotes: match o.get("upvotes") {
            None | Some(Value::Null) => None,
            Some(x) => Some(v_int(x, "upvotes")?),
        },
    })
}

fn parse_model_rule(v: &Value) -> V<ModelRule> {
    let o = v
        .as_object()
        .ok_or_else(|| ValidationError("rule: input should be an object".into()))?;
    let get = |k: &str| o.get(k);
    let categories: Vec<String> = match get("categories") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| v_literal(x, &CATEGORIES, "categories"))
            .collect::<V<_>>()?,
        _ => return bad("categories: input should be a valid list"),
    };
    if categories.is_empty() {
        return bad("categories: list should have at least 1 item");
    }
    let confidence = v_float(get("confidence").unwrap_or(&Value::Null), "confidence")?;
    if !(0.0..=1.0).contains(&confidence) {
        return bad("confidence: input should be between 0 and 1");
    }
    let citations = match get("citations") {
        None => vec![],
        Some(Value::Array(a)) => a.iter().map(parse_model_citation).collect::<V<_>>()?,
        Some(_) => return bad("citations: input should be a valid list"),
    };
    Ok(ModelRule {
        text: v_str(get("text").unwrap_or(&Value::Null), "text")?,
        rule_type: v_literal(
            get("rule_type").unwrap_or(&Value::Null),
            &RULE_TYPES,
            "rule_type",
        )?,
        categories,
        context_tags: v_str_list(get("context_tags"), "context_tags")?,
        examples: v_str_list(get("examples"), "examples")?,
        exceptions: v_str_list(get("exceptions"), "exceptions")?,
        rationale: v_opt_str(get("rationale"), "rationale")?,
        confidence,
        citations,
        safety: match get("safety") {
            None | Some(Value::Null) => None,
            Some(x) => Some(v_literal(x, &SEVERITIES, "safety")?),
        },
    })
}

impl ModelRuleDigest {
    /// `ModelRuleDigest.model_validate_json(raw)`.
    pub fn from_json_str(raw: &str) -> std::result::Result<Self, ValidationError> {
        let v: Value =
            serde_json::from_str(raw).map_err(|e| ValidationError(format!("invalid JSON: {e}")))?;
        let o = v
            .as_object()
            .ok_or_else(|| ValidationError("input should be an object".into()))?;
        let domain_topic = match o.get("domain_topic") {
            None => "menswear".to_string(),
            Some(x) => v_literal(x, &DOMAINS, "domain_topic")?,
        };
        let rules = match o.get("rules") {
            None => vec![],
            Some(Value::Array(a)) => a.iter().map(parse_model_rule).collect::<V<_>>()?,
            Some(_) => return bad("rules: input should be a valid list"),
        };
        Ok(ModelRuleDigest {
            domain_topic,
            rules,
        })
    }
}

// ------------------------------------------------------------------ helpers

/// `current_iso_timestamp()` (UTC, seconds): `2026-01-01T00:00:00+00:00`.
pub fn current_iso_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn hash_sha1(text: &str) -> String {
    Sha1::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `clean_text_block`.
pub fn clean_text_block(text: &str, max_chars: usize) -> String {
    let c = collapse_ws(text);
    if char_len(&c) > max_chars {
        char_prefix(&c, max_chars)
    } else {
        c
    }
}

/// `build_rule_id(text, post_id)`.
pub fn build_rule_id(canonical_text: &str, post_id: &str) -> String {
    hash_sha1(&format!(
        "{}::{}",
        py_strip(canonical_text).to_lowercase(),
        post_id
    ))
}

/// `int(x)` for a JSON value.
fn py_int(v: &Value) -> Result<i64> {
    match v {
        Value::Bool(b) => Ok(*b as i64),
        Value::Number(n) if !n.is_f64() => n.as_i64().ok_or_else(|| anyhow!("int too large")),
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0).trunc() as i64),
        Value::String(s) => py_strip(s)
            .replace('_', "")
            .parse::<i64>()
            .map_err(|_| anyhow!("ValueError: invalid literal for int(): {s:?}")),
        _ => bail!("TypeError: int() argument"),
    }
}

fn comments_slice(post: &Value) -> Result<Vec<Value>> {
    match post.get("comments") {
        None => Ok(vec![]),
        Some(Value::Array(a)) => Ok(a.clone()),
        Some(Value::String(_)) | Some(Value::Object(_)) => Ok(vec![]),
        Some(_) => bail!("TypeError: comments is not iterable"),
    }
}

/// `select_top_comments(comments, max_count)`.
pub fn select_top_comments(comments: &[Value], max_count: usize) -> Result<Vec<Value>> {
    let mut clean: Vec<&Value> = comments
        .iter()
        .filter(|c| {
            c.is_object()
                && c.get("body").is_some_and(py_truthy)
                && c.get("score").is_some_and(|s| !s.is_null())
        })
        .collect();
    let mut keyed = vec![];
    for c in clean.drain(..) {
        keyed.push((py_int(&c["score"])?, c));
    }
    keyed.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok(keyed
        .into_iter()
        .take(max_count)
        .map(|(_, c)| c.clone())
        .collect())
}

fn text_field(post: &Value, key: &str) -> Result<String> {
    match post.get(key) {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => bail!("AttributeError: {key} is not a string"),
    }
}

const CITATION_INSTRUCTION: &str = "For each rule, include at least one citation snippet (<=240 chars) with the comment_id or post_id from the lists above. If the post contains no actionable style rule, return an empty rules list.";
const HEADER: &str = "You are an expert menswear editor. Extract concrete, atomic style rules from this discussion.\nFocus on durable rules (fit, proportion, color, formality), not product shilling.\n";

/// `compose_prompt(post_record)`.
pub fn compose_prompt(post: &Value, cfg: &AppConfig) -> Result<String> {
    let max_chars = cfg.max_chars_per_post as i64;
    let title = clean_text_block(&text_field(post, "title")?, 300);
    let post_id = post.get("post_id").map(py_str).unwrap_or_default();
    let selftext = clean_text_block(&text_field(post, "selftext")?, 1200);
    let post_block = format!("Post:\n- id: {post_id}\n- title: {title}\n- selftext: {selftext}\n");
    let top = select_top_comments(&comments_slice(post)?, cfg.top_k_comments)?;
    let mut lines = vec![];
    for c in &top {
        let body = match c.get("body") {
            None => String::new(),
            Some(Value::String(s)) => clean_text_block(s, 600),
            Some(_) => bail!("AttributeError: comment body is not a string"),
        };
        if body.is_empty() || body.to_lowercase() == "[deleted]" {
            continue;
        }
        let score = c.get("score").map(py_str).unwrap_or_else(|| "None".into());
        let cid = c.get("comment_id").map(py_str).unwrap_or_default();
        lines.push(format!("- ({score}\u{2191}) [{cid}] {body}"));
    }
    let reserved =
        (char_len(HEADER) + char_len(&post_block) + char_len(CITATION_INSTRUCTION) + 40) as i64;
    let budget = 500.max(max_chars - reserved);
    let mut kept = vec![];
    let mut used = 0i64;
    for l in &lines {
        let extra = char_len(l) as i64 + 1;
        if used + extra > budget {
            break;
        }
        kept.push(l.as_str());
        used += extra;
    }
    let section = format!(
        "Top comments:\n{}",
        if kept.is_empty() {
            "(none)".to_string()
        } else {
            kept.join("\n")
        }
    );
    let mut prompt = format!("{HEADER}\n{post_block}\n{section}\n\n{CITATION_INSTRUCTION}\n");
    if char_len(&prompt) as i64 > max_chars {
        let overflow = char_len(&prompt) as i64 - max_chars;
        let keep = (char_len(&selftext) as i64 - overflow - 20).max(0) as usize;
        let selftext = char_prefix(&selftext, keep);
        let post_block =
            format!("Post:\n- id: {post_id}\n- title: {title}\n- selftext: {selftext}\n");
        prompt = format!("{HEADER}\n{post_block}\n{section}\n\n{CITATION_INSTRUCTION}\n");
    }
    Ok(prompt)
}

/// `collect_prompt_ids`.
pub fn collect_prompt_ids(post: &Value) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Some(p) = post.get("post_id").filter(|p| py_truthy(p)) {
        ids.insert(py_str(p));
    }
    if let Some(Value::Array(cs)) = post.get("comments") {
        for c in cs {
            if let Some(id) = c.get("comment_id").filter(|i| py_truthy(i)) {
                ids.insert(py_str(id));
            }
        }
    }
    ids
}

/// `filter_citations`.
pub fn filter_citations(rule: &mut Rule, allowed: &HashSet<String>, post_id: &str) {
    rule.citations.retain(|c| {
        let ok_post = c.source_post_id.is_empty()
            || allowed.contains(&c.source_post_id)
            || c.source_post_id == post_id;
        let ok_comment = c
            .source_comment_id
            .as_deref()
            .is_none_or(|s| s.is_empty() || allowed.contains(s));
        ok_post && ok_comment && !c.snippet.is_empty()
    });
}

fn opt_url(post: &Value) -> Result<Option<String>> {
    match post.get("url") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => bail!("ValidationError: url must be a string"),
    }
}

/// `model_digest_to_stored(model_digest, post_record, post_id)`.
pub fn model_digest_to_stored(
    md: &ModelRuleDigest,
    post: &Value,
    post_id: &str,
) -> Result<RuleDigest> {
    let allowed = collect_prompt_ids(post);
    let url = opt_url(post)?;
    let mut rules = vec![];
    for mr in &md.rules {
        let mut citations: Vec<Citation> = mr
            .citations
            .iter()
            .map(|c| Citation {
                source_post_id: c
                    .source_post_id
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| post_id.to_string()),
                source_url: match c.source_url.as_ref().filter(|s| !s.is_empty()) {
                    Some(u) => Some(u.clone()),
                    None => url.clone(),
                },
                source_comment_id: c.source_comment_id.clone(),
                snippet: c.snippet.clone(),
                upvotes: c.upvotes,
            })
            .collect();
        if citations.is_empty() {
            citations.push(Citation {
                source_post_id: post_id.to_string(),
                source_url: url.clone(),
                source_comment_id: None,
                snippet: clean_snippet(&char_prefix(&mr.text, 240)),
                upvotes: None,
            });
        }
        let mut rule = Rule {
            rule_id: build_rule_id(&mr.text, post_id),
            text: mr.text.clone(),
            rule_type: mr.rule_type.clone(),
            categories: mr.categories.clone(),
            context_tags: mr.context_tags.clone(),
            examples: mr.examples.clone(),
            exceptions: mr.exceptions.clone(),
            rationale: mr.rationale.clone(),
            confidence: mr.confidence,
            citations,
            safety: mr.safety.clone(),
        };
        filter_citations(&mut rule, &allowed, post_id);
        if rule.citations.is_empty() {
            continue;
        }
        rules.push(rule);
    }
    let title = match post.get("title") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => bail!("ValidationError: source_title must be a string"),
    };
    Ok(RuleDigest {
        source_platform: "reddit".into(),
        extracted_at: current_iso_timestamp(),
        domain_topic: md.domain_topic.clone(),
        source_post_id: post_id.to_string(),
        source_title: title,
        source_url: url,
        rules,
    })
}

/// `assign_rule_ids`: always the stable text+post hash.
pub fn assign_rule_ids(d: &mut RuleDigest) {
    for r in &mut d.rules {
        r.rule_id = build_rule_id(&r.text, &d.source_post_id);
    }
}

// ------------------------------------------------------------------ chat backend

pub trait ChatBackend {
    /// `call_ollama(model, prompt)`: raw `message.content` of the reply.
    fn chat(&self, model: &str, prompt: &str) -> Result<String>;
    /// The `ollama.chat(model, messages=[ping])` probe used by `main`.
    fn ping(&self, model: &str) -> Result<()>;
}

/// Plain HTTP client for a local Ollama server (`/api/chat`, non-streaming).
pub struct OllamaHttp {
    pub base_url: String,
    pub temperature: f64,
}

impl OllamaHttp {
    /// Honours `OLLAMA_HOST` like the Python client (`host:port` or full URL).
    pub fn from_env(temperature: f64) -> Self {
        let base_url = ollama_base_url(&std::env::var("OLLAMA_HOST").unwrap_or_default());
        OllamaHttp {
            base_url,
            temperature,
        }
    }

    fn post(&self, body: &Value) -> Result<String> {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(900))
            .build();
        let resp: Value = agent
            .post(&format!("{}/api/chat", self.base_url))
            .send_json(body.clone())?
            .into_json()?;
        resp.pointer("/message/content")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Ollama reply has no message.content"))
    }
}

impl ChatBackend for OllamaHttp {
    fn chat(&self, model: &str, prompt: &str) -> Result<String> {
        let schema: Value = serde_json::from_str(MODEL_FORMAT_SCHEMA)?;
        self.post(&json!({
            "model": model,
            "messages": [{"role": "system", "content": SYSTEM_PROMPT}, {"role": "user", "content": prompt}],
            "tools": [],
            "stream": false,
            "format": schema,
            "options": {"temperature": self.temperature},
        }))
    }
    fn ping(&self, model: &str) -> Result<()> {
        self.post(&json!({"model": model, "messages": [{"role": "user", "content": "ping"}], "tools": [], "stream": false})).map(|_| ())
    }
}

/// `validate_with_retries`.
pub fn validate_with_retries(
    backend: &dyn ChatBackend,
    model: &str,
    prompt: &str,
    retry_attempts: usize,
    err: &mut dyn Write,
) -> Result<Option<ModelRuleDigest>> {
    let mut prompt = prompt.to_string();
    for attempt in 0..1 + retry_attempts {
        let raw = backend.chat(model, &prompt)?;
        match ModelRuleDigest::from_json_str(&raw) {
            Ok(d) => return Ok(Some(d)),
            Err(e) => {
                writeln!(err, "Validation attempt {} failed: {}", attempt + 1, e)?;
                prompt.push_str("\n\nSTRICT: Your previous output did not validate. Reply with VALID JSON ONLY matching the schema. No explanations.");
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Ok(None)
}

/// `load_existing_rule_ids`.
pub fn load_existing_rule_ids(path: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return ids;
    };
    for line in text.lines() {
        if let Ok(rec) = serde_json::from_str::<Value>(line) {
            if let Some(Value::Array(rules)) = rec.get("rules") {
                for r in rules {
                    if let Some(id) = r.get("rule_id").filter(|i| py_truthy(i)) {
                        ids.insert(py_str(id));
                    }
                }
            }
        }
    }
    ids
}

/// `process_post_file`: returns the process exit code.
pub fn process_post_file(
    input: &Path,
    out_path: &Path,
    model: &str,
    backend: &dyn ChatBackend,
    cfg: &AppConfig,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    let posts: Value = match std::fs::read_to_string(input)
        .map_err(anyhow::Error::from)
        .and_then(|t| Ok(serde_json::from_str(&t)?))
    {
        Ok(v) => v,
        Err(e) => {
            writeln!(err, "Error reading input file: {e}")?;
            return Ok(1);
        }
    };
    let Value::Array(posts) = posts else {
        writeln!(err, "Input must be a list of posts.")?;
        return Ok(1);
    };
    let mut existing = load_existing_rule_ids(out_path);
    let (mut processed, mut new_total) = (0usize, 0usize);
    for (idx, post) in posts.iter().enumerate() {
        if cfg.max_posts > 0 && processed >= cfg.max_posts {
            break;
        }
        if !post.is_object() {
            bail!("AttributeError: post record is not an object");
        }
        let post_id = post
            .get("post_id")
            .map(py_str)
            .unwrap_or_else(|| format!("post_{idx}"));
        let prompt = compose_prompt(post, cfg)?;
        let Some(md) = validate_with_retries(backend, model, &prompt, cfg.retry_attempts, err)?
        else {
            writeln!(
                err,
                "[skip] {post_id}: Failed to get a valid response from the model."
            )?;
            processed += 1;
            continue;
        };
        let mut digest = model_digest_to_stored(&md, post, &post_id)?;
        assign_rule_ids(&mut digest);
        let novel: Vec<Rule> = digest
            .rules
            .iter()
            .filter(|r| !existing.contains(&r.rule_id))
            .cloned()
            .collect();
        if novel.is_empty() {
            writeln!(out, "[dupe] {post_id}: No new rules found.")?;
            processed += 1;
            continue;
        }
        let mut rec = serde_json::to_value(&digest)?;
        rec["rules"] = serde_json::to_value(&novel)?;
        for r in &novel {
            existing.insert(r.rule_id.clone());
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(out_path)?;
        writeln!(f, "{}", json_dumps(&rec, None, false))?;
        new_total += novel.len();
        processed += 1;
        writeln!(
            out,
            "[ok] {post_id}: Added {} new rules. Total saved: {}",
            novel.len(),
            existing.len()
        )?;
    }
    writeln!(
        out,
        "\nProcessing complete. Processed {processed} posts and saved {new_total} new rules to {}.",
        out_path.display()
    )?;
    Ok(0)
}

/// `main()` after argument parsing: ping, then [`process_post_file`].
pub fn run_cli(
    input: &Path,
    out_path: &Path,
    model: &str,
    backend: &dyn ChatBackend,
    cfg: &AppConfig,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32> {
    if backend.ping(model).is_err() {
        writeln!(err, "Could not connect to Ollama with model '{model}'. Ensure Ollama is running and the model is pulled.")?;
        return Ok(1);
    }
    process_post_file(input, out_path, model, backend, cfg, out, err)
}

/// `OLLAMA_HOST` as a base URL, like the Python client's `_parse_host`: a bare `host[:port][/path]`
/// gets `http://`, `127.0.0.1` when the host part is empty and port 11434 when none is given; a full
/// URL is used as given (its scheme supplies the default port).
fn ollama_base_url(host: &str) -> String {
    let host = host.trim();
    if host.contains("://") {
        return host.trim_end_matches('/').to_string();
    }
    let (hostport, path) = host.split_once('/').unwrap_or((host, ""));
    // The port follows the last ':' unless that ':' is inside a bare or bracketed IPv6 address.
    let (name, port) = match hostport.rsplit_once(':') {
        Some((n, p)) if !p.contains(']') && (!n.contains(':') || n.ends_with(']')) => (n, p),
        _ => (hostport, ""),
    };
    let name = if name.is_empty() { "127.0.0.1" } else { name };
    let port = if port.is_empty() { "11434" } else { port };
    match path.trim_matches('/') {
        "" => format!("http://{name}:{port}"),
        path => format!("http://{name}:{port}/{path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::OllamaHttp;

    #[test]
    fn ollama_host_gets_the_default_port_when_it_has_none() {
        let url = |host: &str| {
            // SAFETY: this crate's only test that touches OLLAMA_HOST.
            unsafe { std::env::set_var("OLLAMA_HOST", host) };
            OllamaHttp::from_env(0.0).base_url
        };
        assert_eq!(url("myhost"), "http://myhost:11434");
        assert_eq!(url("0.0.0.0"), "http://0.0.0.0:11434");
        assert_eq!(url("gpu-box:9000"), "http://gpu-box:9000");
        assert_eq!(url("[::1]"), "http://[::1]:11434");
        assert_eq!(
            url("http://ollama.local:11434/"),
            "http://ollama.local:11434"
        );
        assert_eq!(url(""), "http://127.0.0.1:11434");
    }
}

#[cfg(test)]
mod review_low_tests {
    use super::*;

    #[test]
    fn ollama_host_parses_like_the_python_client() {
        let cases = [
            ("", "http://127.0.0.1:11434"),
            ("myhost", "http://myhost:11434"),
            ("0.0.0.0", "http://0.0.0.0:11434"),
            ("gpu-box:9000", "http://gpu-box:9000"),
            (":9000", "http://127.0.0.1:9000"),
            ("[::1]", "http://[::1]:11434"),
            ("[::1]:9000", "http://[::1]:9000"),
            ("myhost/sub/", "http://myhost:11434/sub"),
            ("myhost:9000/sub", "http://myhost:9000/sub"),
            ("http://ollama.local:11434/", "http://ollama.local:11434"),
            ("https://ollama.example.com", "https://ollama.example.com"),
        ];
        for (host, want) in cases {
            assert_eq!(ollama_base_url(host), want, "OLLAMA_HOST={host:?}");
        }
    }

    #[test]
    fn https_host_is_supported() {
        // A listener that hangs up at once: with a TLS backend the handshake fails on EOF; without
        // one ureq refuses the https scheme before it sends anything.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || drop(l.accept()));
        let o = OllamaHttp {
            base_url: format!("https://127.0.0.1:{port}"),
            temperature: 0.0,
        };
        let err = o.ping("m").unwrap_err();
        let kind = err.downcast_ref::<ureq::Error>().map(|e| e.kind());
        assert_ne!(kind, Some(ureq::ErrorKind::UnknownScheme), "{err:#}");
        drop(t);
    }
}
