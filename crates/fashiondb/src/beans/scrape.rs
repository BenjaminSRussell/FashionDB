//! URL list scraper (port of `beans/scrape.py`).

use super::extract::Extractor;
use super::html::Doc;
use crate::http;
use crate::pyjson::dumps;
use crate::util::ensure_parent;
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;

const UNWANTED: &str = "script, style, nav, footer, aside, header, form, iframe";
const ARTICLE_SELECTORS: [&str; 10] = [
    "article",
    "div[class*=\"article\"]",
    "div[class*=\"post\"]",
    "div[class*=\"content\"]",
    "div[class*=\"main\"]",
    ".article",
    ".post",
    ".post-content",
    ".entry-content",
    "main",
];
const PROMO: &str = "[class*=\"promo\"], [class*=\"sidebar\"], [class*=\"widget\"], [class*=\"banner\"], [class*=\"ad\"], [class*=\"newsletter\"]";

pub struct Scraper {
    ext: Box<dyn Extractor>,
    agent: ureq::Agent,
}

impl Scraper {
    /// `config_path` mirrors `config/extraction_rules.json` (loaded, validated as JSON, otherwise unused).
    pub fn new(config_path: &Path, ext: Box<dyn Extractor>) -> Result<Self> {
        if config_path.exists() {
            let _cfg: Value = serde_json::from_str(&std::fs::read_to_string(config_path)?)?;
        }
        Ok(Scraper {
            ext,
            agent: http::agent(10, true),
        })
    }

    pub fn scrape_urls(&self, urls: &[String], output: &Path) -> Result<Value> {
        let mut rules: Vec<Value> = Vec::new();
        let (mut success, mut fail) = (0usize, 0usize);
        for (i, url) in urls.iter().enumerate() {
            eprintln!("Processing {}/{}: {url}", i + 1, urls.len());
            let found = self.scrape_url(url);
            if found.is_empty() {
                fail += 1;
            } else {
                success += 1;
                rules.extend(found);
            }
        }
        let total = rules.len();
        let results = json!({"rules": rules, "stats": {"success": success, "fail": fail, "total_rules": total}});
        ensure_parent(output)?;
        std::fs::write(output, dumps(&results, Some(2), true))?;
        eprintln!("Results saved to {}", output.display());
        Ok(results)
    }

    fn scrape_url(&self, url: &str) -> Vec<Value> {
        let (status, body) =
            match http::get_text(&self.agent, url, &[("User-Agent", "Mozilla/5.0")]) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("Request failed for {url}: {e}");
                    return vec![];
                }
            };
        if status != 200 {
            eprintln!("HTTP {status} for {url}");
            return vec![];
        }
        let text = extract_text(&body);
        self.ext
            .extract(&text)
            .into_iter()
            .map(|mut r| {
                if let Some(o) = r.as_object_mut() {
                    o.insert(
                        "sources".into(),
                        json!([{"url": url, "domain": domain(url)}]),
                    );
                }
                r
            })
            .collect()
    }
}

/// `url.split('/')[2]` or `unknown`
pub fn domain(url: &str) -> String {
    let parts: Vec<&str> = url.split('/').collect();
    if parts.len() > 2 {
        parts[2].to_string()
    } else {
        "unknown".into()
    }
}

/// `Scraper._extract_text`
pub fn extract_text(html: &str) -> String {
    let mut doc = Doc::parse(html);
    doc.decompose_all(UNWANTED);
    let article = doc.first_of(&ARTICLE_SELECTORS);
    doc.decompose_within(article, PROMO);
    let root = article.or_else(|| doc.body_or_root());
    let mut lines = Vec::new();
    for id in doc.select_ids(root, "p, h1, h2, h3, h4, h5, h6, li") {
        let text = doc.joined_text(id);
        if text.chars().count() > 30 {
            lines.push(text);
        }
    }
    lines.join(" ")
}
