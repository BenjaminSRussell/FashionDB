//! Rule extraction from text (port of `beans/extract.py`).
//!
//! The original loads MLX-LM or a sentence-transformers model in-process.  Here the model parts sit behind
//! traits: [`LlmExtractor`] talks to a local Ollama server (`/api/generate`) with the original prompt and
//! JSON salvage logic; [`TransformerExtractor`] keeps the original sentence-embedding heuristic over any
//! [`TextEncoder`].  The real models are NOT verified (see NOT_VERIFIED.md); the surrounding logic is
//! verified against the Python code with injected fakes.

use crate::embeddings::biased_hash_embed;
use crate::pyjson::truthy;
use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Value};

pub const SYSTEM_PROMPT: &str = include_str!("system_prompt.txt");

pub trait Extractor {
    /// Extract fashion rules (JSON objects with rule_text/rule_type/quality_score/word_count) from text.
    fn extract(&self, text: &str) -> Vec<Value>;
}

/// Something that maps texts to embedding vectors.
pub trait TextEncoder {
    fn encode(&self, texts: &[String]) -> Result<Vec<Vec<f64>>>;
}

/// Deterministic encoder used in tests (hash projection + bias; see `parity/fashiondb/shims/stubs.py`).
pub struct BiasedHashEncoder;

impl TextEncoder for BiasedHashEncoder {
    fn encode(&self, texts: &[String]) -> Result<Vec<Vec<f64>>> {
        Ok(texts.iter().map(|t| biased_hash_embed(t)).collect())
    }
}

/// Ollama `/api/embeddings` encoder (NOT verified against a real model).
pub struct OllamaEncoder {
    pub base_url: String,
    pub model: String,
}

impl TextEncoder for OllamaEncoder {
    fn encode(&self, texts: &[String]) -> Result<Vec<Vec<f64>>> {
        let url = format!("{}/api/embeddings", self.base_url.trim_end_matches('/'));
        texts
            .iter()
            .map(|t| {
                let r: Value =
                    crate::http::post_json(&url, &json!({"model": self.model, "prompt": t}))?;
                Ok(r["embedding"]
                    .as_array()
                    .ok_or_else(|| anyhow!("no embedding"))?
                    .iter()
                    .filter_map(Value::as_f64)
                    .collect())
            })
            .collect()
    }
}

/// sklearn `cosine_similarity` of two vectors (normalise, then dot).
pub fn cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    let na = a.iter().map(|x| x * x).sum::<f64>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f64>().sqrt();
    let (na, nb) = (
        if na == 0.0 { 1.0 } else { na },
        if nb == 0.0 { 1.0 } else { nb },
    );
    a.iter().zip(b).map(|(x, y)| (x / na) * (y / nb)).sum()
}

/// Keyword stub used by the offline tests (mirrors `parity/fashiondb/shims/stubs.py::StubExtractor`).
pub struct StubExtractor;

impl Extractor for StubExtractor {
    fn extract(&self, text: &str) -> Vec<Value> {
        if text.trim().chars().count() < 20 {
            return vec![];
        }
        let split = Regex::new(r"[.!?]+").unwrap();
        split
            .split(text)
            .map(str::trim)
            .filter(|s| s.chars().count() > 20)
            .filter(|s| {
                let l = s.to_lowercase();
                ["should", "never", "always", "avoid", "must"].iter().any(|k| l.contains(k))
            })
            .map(|s| json!({"rule_text": format!("{s}."), "rule_type": "general", "quality_score": 8, "word_count": s.split_whitespace().count()}))
            .collect()
    }
}

pub fn determine_rule_type(text: &str) -> &'static str {
    let t = text.to_lowercase();
    let any = |ws: &[&str]| ws.iter().any(|w| t.contains(w));
    if any(&["fit", "size", "tight", "loose"]) {
        "fit"
    } else if any(&["color", "colour", "pattern", "print"]) {
        "color"
    } else if any(&["formal", "casual", "business", "dress code"]) {
        "formality"
    } else if any(&["accessory", "accessories", "jewelry", "watch"]) {
        "accessories"
    } else if any(&["style", "trend", "fashion"]) {
        "style"
    } else {
        "general"
    }
}

pub fn create_prompt(text: &str) -> String {
    format!("<s>[INST] {SYSTEM_PROMPT}\n\nAnalyze this text and extract any fashion rules or advice:\n\n{text}\n\nReturn only valid JSON. [/INST]")
}

fn strip_trailing_commas(s: &str) -> String {
    Regex::new(r",\s*([}\]])")
        .unwrap()
        .replace_all(s, "$1")
        .to_string()
}

/// Salvage a JSON value from a model response (`Extractor._extract_json`).
pub fn extract_json(text: &str) -> Option<Value> {
    let text = strip_trailing_commas(text.trim());
    let re = Regex::new(r"\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}").unwrap();
    if let Some(m) = re.find(&text) {
        let cleaned = strip_trailing_commas(m.as_str());
        if let Ok(v) = serde_json::from_str::<Value>(&cleaned) {
            return Some(v);
        }
    }
    serde_json::from_str::<Value>(&text).ok()
}

fn truncate(text: &str) -> String {
    if text.chars().count() > 2000 {
        format!("{}...", text.chars().take(2000).collect::<String>())
    } else {
        text.to_string()
    }
}

/// Parse an LLM response into rules (`_extract_mlx` after generation).
pub fn rules_from_response(response: &str) -> Vec<Value> {
    let Some(Value::Object(result)) = extract_json(response) else {
        return vec![];
    };
    if !result.get("has_fashion_rule").is_some_and(truthy) {
        return vec![];
    }
    let mut rules = match result.get("rules") {
        Some(Value::Array(a)) => a.clone(),
        _ => vec![],
    };
    for r in rules.iter_mut() {
        if let Some(o) = r.as_object_mut() {
            if !o.contains_key("word_count") {
                let n = o
                    .get("rule_text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .split_whitespace()
                    .count();
                o.insert("word_count".into(), json!(n));
            }
        }
    }
    rules
}

/// Local-LLM extractor over Ollama's `/api/generate` (NOT verified against a real model).
pub struct LlmExtractor {
    pub base_url: String,
    pub model: String,
}

impl LlmExtractor {
    pub fn from_env() -> Self {
        LlmExtractor {
            base_url: std::env::var("FASHIONDB_OLLAMA_URL")
                .unwrap_or_else(|_| "http://localhost:11434".into()),
            model: std::env::var("FASHIONDB_OLLAMA_MODEL")
                .unwrap_or_else(|_| "mistral:7b-instruct".into()),
        }
    }
}

impl Extractor for LlmExtractor {
    fn extract(&self, text: &str) -> Vec<Value> {
        if text.trim().chars().count() < 20 {
            return vec![];
        }
        let prompt = create_prompt(&truncate(text));
        let body = json!({"model": self.model, "prompt": prompt, "stream": false, "options": {"num_predict": 512}});
        match crate::http::post_json::<Value>(
            &format!("{}/api/generate", self.base_url.trim_end_matches('/')),
            &body,
        ) {
            Ok(r) => rules_from_response(r["response"].as_str().unwrap_or("")),
            Err(e) => {
                eprintln!("Extraction error: {e}");
                vec![]
            }
        }
    }
}

/// Sentence-embedding heuristic extractor (the sentence-transformers fallback of the original).
pub struct TransformerExtractor<E: TextEncoder> {
    pub encoder: E,
}

impl<E: TextEncoder> Extractor for TransformerExtractor<E> {
    fn extract(&self, text: &str) -> Vec<Value> {
        if text.trim().chars().count() < 20 {
            return vec![];
        }
        self.run(&truncate(text)).unwrap_or_else(|e| {
            eprintln!("Extraction error: {e}");
            vec![]
        })
    }
}

impl<E: TextEncoder> TransformerExtractor<E> {
    fn run(&self, text: &str) -> Result<Vec<Value>> {
        let sentences: Vec<String> = Regex::new(r"[.!?]+")
            .unwrap()
            .split(text)
            .map(|s| s.trim().to_string())
            .filter(|s| s.chars().count() > 20)
            .collect();
        if sentences.is_empty() {
            return Ok(vec![]);
        }
        let keywords = [
            "wear",
            "dress",
            "outfit",
            "style",
            "fashion",
            "clothes",
            "shoes",
            "accessories",
            "fit",
            "color",
            "pattern",
            "formal",
            "casual",
            "match",
            "coordinate",
            "combination",
        ];
        let embeddings = self.encoder.encode(&sentences)?;
        let templates: Vec<String> = [
            "This is a clear fashion rule or guideline",
            "This describes how to wear clothing properly",
            "This explains fashion dos and don'ts",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rule_embs = self.encoder.encode(&templates)?;
        let mut rules = Vec::new();
        for (i, s) in sentences.iter().enumerate() {
            let l = s.to_lowercase();
            if !keywords.iter().any(|k| l.contains(k)) {
                continue;
            }
            let sim = rule_embs
                .iter()
                .map(|r| cosine_similarity(&embeddings[i], r))
                .fold(f64::NEG_INFINITY, f64::max);
            if sim > 0.5 {
                rules.push(json!({"rule_text": s, "rule_type": determine_rule_type(s), "quality_score": (sim * 10.0) as i64, "word_count": s.split_whitespace().count()}));
            }
        }
        Ok(rules)
    }
}

/// Extractor selection: `FASHIONDB_EXTRACTOR=stub|ollama|transformer-hash` (default `ollama`).
pub fn extractor_from_env() -> Box<dyn Extractor> {
    match std::env::var("FASHIONDB_EXTRACTOR")
        .unwrap_or_default()
        .as_str()
    {
        "stub" => Box::new(StubExtractor),
        "transformer-hash" => Box::new(TransformerExtractor {
            encoder: BiasedHashEncoder,
        }),
        "transformer-ollama" => Box::new(TransformerExtractor {
            encoder: encoder_ollama(),
        }),
        _ => Box::new(LlmExtractor::from_env()),
    }
}

pub fn encoder_ollama() -> OllamaEncoder {
    OllamaEncoder {
        base_url: std::env::var("FASHIONDB_OLLAMA_URL")
            .unwrap_or_else(|_| "http://localhost:11434".into()),
        model: std::env::var("FASHIONDB_OLLAMA_EMBED_MODEL")
            .unwrap_or_else(|_| "nomic-embed-text".into()),
    }
}

/// Encoder selection for discovery classification: `FASHIONDB_EMBEDDER=none|hash|ollama` (default `none`,
/// i.e. the keyword fallback the original uses when no sentence-transformer is available).
pub fn encoder_from_env() -> Option<Box<dyn TextEncoder>> {
    match std::env::var("FASHIONDB_EMBEDDER")
        .unwrap_or_default()
        .as_str()
    {
        "hash" => Some(Box::new(BiasedHashEncoder)),
        "ollama" => Some(Box::new(encoder_ollama())),
        _ => None,
    }
}
