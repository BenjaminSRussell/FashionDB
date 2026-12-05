//! Domain discovery + candidate extraction (port of `beans/discover_and_extract.py`).
//!
//! Note: the Python module forgets to `import json` outside `__main__`, so `run_domain(out_file=...)` (and
//! therefore `run.py full <domain>`) raises `NameError` there; the Rust port writes the file as intended.

use super::extract::{cosine_similarity, TextEncoder};
use super::html::Doc;
use crate::http;
use crate::pyjson::dumps;
use crate::util::ensure_parent;
use anyhow::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const DEFAULT_KEYWORDS: [&str; 13] = [
    "guide",
    "rules",
    "how",
    "do",
    "dont",
    "tips",
    "tutorial",
    "etiquette",
    "fit",
    "style",
    "ways",
    "ways-to",
    "dos-and-donts",
];
const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/91.0.4472.124 Safari/537.36";
const RULE_PROTO: &str =
    "This is a concrete, actionable fashion rule about how to wear or combine clothing.";
const PROMO_PROTO: &str =
    "This is promotional text, or navigational or call-to-action, not a specific rule.";

// ---------------------------------------------------------------- python urllib.parse subset
#[derive(Debug, Clone, Default)]
pub struct Parsed {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

pub fn urlparse(url: &str, default_scheme: &str) -> Parsed {
    let mut rest = url.to_string();
    let mut scheme = default_scheme.to_string();
    if let Some(i) = rest.find(':') {
        let cand = &rest[..i];
        if !cand.is_empty()
            && cand.chars().next().unwrap().is_ascii_alphabetic()
            && cand
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            scheme = cand.to_lowercase();
            rest = rest[i + 1..].to_string();
        }
    }
    let mut netloc = String::new();
    if let Some(r) = rest.strip_prefix("//") {
        let end = r.find(['/', '?', '#']).unwrap_or(r.len());
        netloc = r[..end].to_string();
        rest = r[end..].to_string();
    }
    let mut fragment = String::new();
    if let Some(i) = rest.find('#') {
        fragment = rest[i + 1..].to_string();
        rest.truncate(i);
    }
    let mut query = String::new();
    if let Some(i) = rest.find('?') {
        query = rest[i + 1..].to_string();
        rest.truncate(i);
    }
    Parsed {
        scheme,
        netloc,
        path: rest,
        query,
        fragment,
    }
}

fn urlunparse(p: &Parsed) -> String {
    let mut url = p.path.clone();
    let uses_netloc = ["http", "https", "ftp", "file", "ws", "wss"].contains(&p.scheme.as_str());
    if !p.netloc.is_empty() || (!p.scheme.is_empty() && uses_netloc && !url.starts_with("//")) {
        if !url.is_empty() && !url.starts_with('/') {
            url = format!("/{url}");
        }
        url = format!("//{}{url}", p.netloc);
    }
    if !p.scheme.is_empty() {
        url = format!("{}:{url}", p.scheme);
    }
    if !p.query.is_empty() {
        url = format!("{url}?{}", p.query);
    }
    if !p.fragment.is_empty() {
        url = format!("{url}#{}", p.fragment);
    }
    url
}

/// `urllib.parse.urljoin` (CPython 3.11) for hierarchical schemes (query params `;` not split).
pub fn urljoin(base: &str, url: &str) -> String {
    if base.is_empty() {
        return url.to_string();
    }
    if url.is_empty() {
        return base.to_string();
    }
    let b = urlparse(base, "");
    let mut u = urlparse(url, &b.scheme);
    let relative = [
        "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms",
        "prospero", "rtsp", "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
    ];
    if u.scheme != b.scheme || !relative.contains(&u.scheme.as_str()) {
        return url.to_string();
    }
    let uses_netloc = [
        "", "ftp", "http", "gopher", "nntp", "telnet", "imap", "wais", "file", "mms", "https",
        "shttp", "snews", "prospero", "rtsp", "rtspu", "rsync", "svn", "svn+ssh", "sftp", "nfs",
        "git", "git+ssh", "ws", "wss",
    ];
    if uses_netloc.contains(&u.scheme.as_str()) {
        if !u.netloc.is_empty() {
            return urlunparse(&u);
        }
        u.netloc = b.netloc.clone();
    }
    if u.path.is_empty() {
        u.path = b.path.clone();
        if u.query.is_empty() {
            u.query = b.query.clone();
        }
        return urlunparse(&u);
    }
    let mut base_parts: Vec<&str> = b.path.split('/').collect();
    if base_parts.last() != Some(&"") {
        base_parts.pop();
    }
    let mut segments: Vec<String> = if u.path.starts_with('/') {
        u.path.split('/').map(str::to_string).collect()
    } else {
        let mut s: Vec<String> = base_parts.iter().map(|x| x.to_string()).collect();
        s.extend(u.path.split('/').map(str::to_string));
        let n = s.len();
        if n > 2 {
            let mid: Vec<String> = s[1..n - 1]
                .iter()
                .filter(|x| !x.is_empty())
                .cloned()
                .collect();
            let mut t = vec![s[0].clone()];
            t.extend(mid);
            t.push(s[n - 1].clone());
            s = t;
        }
        s
    };
    let mut resolved: Vec<String> = Vec::new();
    for seg in segments.iter() {
        match seg.as_str() {
            ".." => {
                resolved.pop();
            }
            "." => {}
            s => resolved.push(s.to_string()),
        }
    }
    if matches!(segments.last().map(String::as_str), Some(".") | Some("..")) {
        resolved.push(String::new());
    }
    segments.clear();
    let path = resolved.join("/");
    u.path = if path.is_empty() { "/".into() } else { path };
    urlunparse(&u)
}

// ---------------------------------------------------------------- discovery
pub struct DiscoverExtract {
    pub max_pages: usize,
    pub delay: f64,
    agent: ureq::Agent,
    encoder: Option<Box<dyn TextEncoder>>,
    rule_emb: Vec<f64>,
    promo_emb: Vec<f64>,
}

impl DiscoverExtract {
    pub fn new(delay: f64, max_pages: usize, encoder: Option<Box<dyn TextEncoder>>) -> Self {
        let (mut rule_emb, mut promo_emb) = (vec![], vec![]);
        let mut encoder = encoder;
        if let Some(e) = &encoder {
            match (
                e.encode(&[RULE_PROTO.to_string()]),
                e.encode(&[PROMO_PROTO.to_string()]),
            ) {
                (Ok(mut r), Ok(mut p)) if !r.is_empty() && !p.is_empty() => {
                    rule_emb = r.remove(0);
                    promo_emb = p.remove(0);
                }
                _ => {
                    eprintln!("Failed to load sentence-transformer model; using keyword fallback");
                    encoder = None;
                }
            }
        }
        DiscoverExtract {
            max_pages,
            delay,
            agent: http::agent(10, true),
            encoder,
            rule_emb,
            promo_emb,
        }
    }

    fn headers() -> [(&'static str, &'static str); 3] {
        [
            ("User-Agent", UA),
            (
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,image/webp,*/*;q=0.8",
            ),
            ("Accept-Language", "en-US,en;q=0.5"),
        ]
    }

    fn pause(&self) {
        if self.delay > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(self.delay));
        }
    }

    pub fn discover_urls_from_domain(&self, seed: &str, keywords: &[&str]) -> Vec<String> {
        let seed_url = if seed.starts_with("http") {
            seed.to_string()
        } else {
            format!("https://{seed}")
        };
        let parsed = urlparse(&seed_url, "");
        let base = format!("{}://{}", parsed.scheme, parsed.netloc);
        let mut to_visit: std::collections::VecDeque<String> =
            std::collections::VecDeque::from([base.clone()]);
        let mut seen: Vec<String> = Vec::new();
        let mut candidates: Vec<String> = Vec::new();
        while !to_visit.is_empty() && seen.len() < self.max_pages {
            let url = to_visit.pop_front().unwrap();
            if seen.contains(&url) {
                continue;
            }
            seen.push(url.clone());
            self.pause();
            let Ok((status, body)) = http::get_text(&self.agent, &url, &Self::headers()) else {
                continue;
            };
            if status != 200 {
                continue;
            }
            let doc = Doc::parse(&body);
            for id in doc.select_ids(None, "a[href]") {
                let href = doc.attr(id, "href").unwrap_or_default();
                let full = urljoin(&base, &href);
                let p = urlparse(&full, "");
                if p.netloc != parsed.netloc {
                    continue;
                }
                let path = p.path.to_lowercase();
                if (keywords.iter().any(|k| path.contains(k))
                    || keywords.iter().any(|k| p.netloc.contains(k)))
                    && !candidates.contains(&full)
                {
                    candidates.push(full.clone());
                }
                if !seen.contains(&full)
                    && !to_visit.contains(&full)
                    && seen.len() + to_visit.len() < self.max_pages
                {
                    to_visit.push_back(full);
                }
            }
        }
        eprintln!(
            "Discovered {} candidate pages on {}",
            candidates.len(),
            parsed.netloc
        );
        candidates
    }

    pub fn fetch_page(&self, url: &str) -> String {
        self.pause();
        match http::get_text(&self.agent, url, &Self::headers()) {
            Ok((200, body)) => body,
            _ => String::new(),
        }
    }

    /// Candidate texts as `(text, source)` pairs.
    pub fn extract_candidates(&self, html: &str, source: &str) -> Vec<(String, String)> {
        let mut doc = Doc::parse(html);
        doc.decompose_all("script, style, nav, footer, aside, header, form, iframe");
        let content = doc
            .first_of(&[
                "article",
                ".article",
                ".post-content",
                ".entry-content",
                ".content",
                "main",
            ])
            .or_else(|| doc.body_or_root());
        let mut cands: Vec<String> = Vec::new();
        for id in doc.select_ids(content, "ol li, ul li") {
            let t = doc.joined_text(id);
            if t.chars().count() > 20 {
                cands.push(t);
            }
        }
        let numbered = Regex::new(r"^(\d+\.|\d+\))\s+").unwrap();
        let splitter = Regex::new(r"\d+\.|\d+\)").unwrap();
        for id in doc.select_ids(content, "p, li") {
            let line = doc.joined_text(id);
            let n = line.chars().count();
            if numbered.is_match(&line) && n > 30 {
                for part in splitter.split(&line) {
                    let t = part.trim();
                    if t.chars().count() > 30 {
                        cands.push(t.to_string());
                    }
                }
            } else if n > 60 {
                let l = line.to_lowercase();
                if ["should", "never", "always", "avoid", "must"]
                    .iter()
                    .any(|w| l.contains(w))
                {
                    cands.push(line);
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        cands
            .into_iter()
            .filter(|t| seen.insert(t.trim().to_string()))
            .map(|t| (t, source.to_string()))
            .collect()
    }

    pub fn is_fashion_rule(&self, texts: &[String], threshold: f64) -> Result<Vec<bool>> {
        let Some(enc) = &self.encoder else {
            return Ok(texts
                .iter()
                .map(|t| {
                    let l = t.to_lowercase();
                    [
                        "should", "never", "always", "avoid", "must", "match", "pair", "choose",
                    ]
                    .iter()
                    .any(|w| l.contains(w))
                        && [
                            "suit", "jacket", "tie", "belt", "shoes", "shirt", "pants", "match",
                            "fit", "lapel", "sleeve", "cuff",
                        ]
                        .iter()
                        .any(|w| l.contains(w))
                })
                .collect());
        };
        let emb = enc.encode(texts)?;
        Ok(emb
            .iter()
            .map(|e| {
                let (r, p) = (
                    cosine_similarity(e, &self.rule_emb),
                    cosine_similarity(e, &self.promo_emb),
                );
                r > threshold && r > p
            })
            .collect())
    }

    pub fn standardize(&self, cands: &[(String, String)]) -> Result<Vec<Value>> {
        let embs = match &self.encoder {
            Some(e) => Some(e.encode(&cands.iter().map(|c| c.0.clone()).collect::<Vec<_>>())?),
            None => None,
        };
        let mut out = Vec::new();
        for (i, (text, source)) in cands.iter().enumerate() {
            let text = text.trim().to_string();
            let tl = text.to_lowercase();
            let has = |ws: &[&str]| ws.iter().any(|k| tl.contains(k));
            let rtype = if has(&["fit", "sleeve", "hem", "cuff", "waist", "size", "length"]) {
                "fit"
            } else if has(&["color", "colour", "match", "contrast", "brown", "black"]) {
                "color"
            } else if has(&["accessor", "belt", "tie", "watch", "shoe"]) {
                "accessories"
            } else if has(&["formal", "casual", "dress code"]) {
                "formality"
            } else if has(&["style", "trend", "fashion", "pair", "combine"]) {
                "style"
            } else {
                "general"
            };
            let wc = text.split_whitespace().count();
            let mut score: i64 = 5;
            if wc >= 8 {
                score += 2;
            }
            if let Some(e) = &embs {
                let sim = cosine_similarity(&e[i], &self.rule_emb);
                score += (sim * 3.0).round_ties_even() as i64;
            }
            let score = score.clamp(1, 10);
            out.push(json!({
                "rule_text": text, "rule_type": rtype, "quality_score": score, "word_count": wc,
                "sources": [{"url": source, "domain": urlparse(source, "").netloc}], "source_count": 1
            }));
        }
        Ok(out)
    }

    pub fn run_domain(&self, seed: &str, out_file: Option<&Path>) -> Result<Value> {
        let mut urls = self.discover_urls_from_domain(seed, &DEFAULT_KEYWORDS);
        if urls.is_empty() {
            urls = vec![if seed.starts_with("http") {
                seed.to_string()
            } else {
                format!("https://{seed}")
            }];
        }
        let mut all: Vec<(String, String)> = Vec::new();
        for u in urls.iter().take(self.max_pages) {
            let html = self.fetch_page(u);
            if html.is_empty() {
                continue;
            }
            let c = self.extract_candidates(&html, u);
            eprintln!("Extracted {} candidates from {u}", c.len());
            all.extend(c);
        }
        let texts: Vec<String> = all.iter().map(|c| c.0.clone()).collect();
        let mask = self.is_fashion_rule(&texts, 0.55)?;
        let selected: Vec<(String, String)> = all
            .into_iter()
            .zip(mask)
            .filter(|(_, ok)| *ok)
            .map(|(c, _)| c)
            .collect();
        let rules = self.standardize(&selected)?;
        let domains: std::collections::BTreeSet<String> = rules
            .iter()
            .map(|r| urlparse(r["sources"][0]["url"].as_str().unwrap_or(""), "").netloc)
            .collect();
        let mut type_counts: Vec<(String, usize)> = Vec::new();
        for r in &rules {
            let t = r["rule_type"].as_str().unwrap_or("").to_string();
            match type_counts.iter_mut().find(|(k, _)| *k == t) {
                Some(e) => e.1 += 1,
                None => type_counts.push((t, 1)),
            }
        }
        let avg = |k: &str| -> Value {
            if rules.is_empty() {
                json!(0)
            } else {
                json!(
                    rules
                        .iter()
                        .map(|r| r[k].as_f64().unwrap_or(0.0))
                        .sum::<f64>()
                        / rules.len() as f64
                )
            }
        };
        let types: Map<String, Value> = type_counts
            .into_iter()
            .map(|(k, v)| (k, json!(v)))
            .collect();
        let _ = BTreeMap::<u8, u8>::new();
        let out = json!({
            "rules": rules,
            "statistics": {
                "total_rules": rules.len(),
                "unique_domains": domains.len(),
                "domains": domains.iter().collect::<Vec<_>>(),
                "rule_types": types,
                "multi_source_rules": 0,
                "multi_source_percentage": 0.0,
                "avg_quality_score": avg("quality_score"),
                "avg_word_count": avg("word_count"),
                "completeness_rate": 100.0,
            }
        });
        if let Some(p) = out_file {
            ensure_parent(p)?;
            std::fs::write(p, dumps(&out, Some(2), true))?;
            eprintln!("Saved discovery results to {}", p.display());
        }
        Ok(out)
    }
}
