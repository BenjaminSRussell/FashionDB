//! `semantic_separation.py`: text cleaning (spell check, sentence case, optional
//! LanguageTool), embedding, K-Means sweep scored by silhouette, cluster summaries.
//!
//! Model calls sit behind [`Embedder`], [`Clusterer`] and [`GrammarTool`].
//! A deterministic [`KMeans`] and an exact [`silhouette_score`] are provided;
//! the sentence-transformers model and LanguageTool are not (see NOT_VERIFIED.md).

use crate::pyutil::*;
use crate::spellchecker::SpellChecker;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_SKIP_WORDS: [&str; 13] = [
    "reddit",
    "malefashionadvice",
    "femalefashionadvice",
    "streetwear",
    "uniqlo",
    "ootd",
    "h&m",
    "fitpic",
    "selvedge",
    "workwear",
    "athleisure",
    "menswear",
    "lookbook",
];

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub model_name: String,
    pub batch_size: usize,
    pub min_k: usize,
    pub max_k: usize,
    pub samples_per_cluster: usize,
    pub use_spellcheck: bool,
    pub use_language_tool: bool,
    pub skip_spellcheck: Vec<String>,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        PipelineConfig {
            input_path: "data/reddit_fashion_data_unique.json".into(),
            output_path: "data/semantic_engine_evaluation.json".into(),
            model_name: "sentence-transformers/all-mpnet-base-v2".into(),
            batch_size: 64,
            min_k: 6,
            max_k: 18,
            samples_per_cluster: 5,
            use_spellcheck: false,
            use_language_tool: false,
            skip_spellcheck: DEFAULT_SKIP_WORDS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

pub trait Embedder {
    /// L2-normalised sentence embeddings (`normalize_embeddings=True`).
    fn embed(&self, texts: &[String], config: &PipelineConfig) -> Result<Vec<Vec<f64>>>;
}
pub trait Clusterer {
    fn cluster(&self, embeddings: &[Vec<f64>], k: usize) -> Result<Vec<usize>>;
}
pub trait GrammarTool {
    fn correct(&self, text: &str) -> Result<String>;
}

/// Replays embeddings recorded per exact text (`{"text": [f64...]}`).
pub struct RecordedEmbedder(pub HashMap<String, Vec<f64>>);
impl Embedder for RecordedEmbedder {
    fn embed(&self, texts: &[String], _c: &PipelineConfig) -> Result<Vec<Vec<f64>>> {
        texts
            .iter()
            .map(|t| {
                self.0
                    .get(t)
                    .cloned()
                    .ok_or_else(|| anyhow!("no recorded embedding for text {:?}", t))
            })
            .collect()
    }
}
/// Replays cluster labels recorded per k (`{"3": [0,1,...]}`).
pub struct RecordedClusterer(pub HashMap<usize, Vec<usize>>);
impl Clusterer for RecordedClusterer {
    fn cluster(&self, _e: &[Vec<f64>], k: usize) -> Result<Vec<usize>> {
        self.0
            .get(&k)
            .cloned()
            .ok_or_else(|| anyhow!("no recorded labels for k={k}"))
    }
}
/// Replays LanguageTool corrections recorded per input text.
pub struct RecordedGrammar(pub HashMap<String, String>);
impl GrammarTool for RecordedGrammar {
    fn correct(&self, text: &str) -> Result<String> {
        self.0
            .get(text)
            .cloned()
            .ok_or_else(|| anyhow!("no recorded grammar output for text {:?}", text))
    }
}

/// K-Means (k-means++ seeding, Lloyd iterations). NOT bit-identical to scikit-learn
/// (different RNG / algorithm details); on well separated data the partitions agree.
pub struct KMeans {
    pub seed: i128,
    pub max_iter: usize,
}
impl Default for KMeans {
    fn default() -> Self {
        KMeans {
            seed: 42,
            max_iter: 300,
        }
    }
}

fn sqdist(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

impl Clusterer for KMeans {
    fn cluster(&self, x: &[Vec<f64>], k: usize) -> Result<Vec<usize>> {
        if k == 0 || k > x.len() {
            bail!("n_clusters={k} must be in 1..={}", x.len());
        }
        let mut rng = PyRandom::new(self.seed);
        let mut centers: Vec<Vec<f64>> = vec![x[(rng.random() * x.len() as f64) as usize].clone()];
        while centers.len() < k {
            let d2: Vec<f64> = x
                .iter()
                .map(|p| {
                    centers
                        .iter()
                        .map(|c| sqdist(p, c))
                        .fold(f64::INFINITY, f64::min)
                })
                .collect();
            let total: f64 = d2.iter().sum();
            let mut r = rng.random() * total;
            let mut pick = x.len() - 1;
            for (i, d) in d2.iter().enumerate() {
                if r < *d {
                    pick = i;
                    break;
                }
                r -= d;
            }
            centers.push(x[pick].clone());
        }
        let mut labels = vec![0usize; x.len()];
        for _ in 0..self.max_iter {
            let mut changed = false;
            for (i, p) in x.iter().enumerate() {
                let (mut best, mut bd) = (0usize, f64::INFINITY);
                for (c, ctr) in centers.iter().enumerate() {
                    let d = sqdist(p, ctr);
                    if d < bd {
                        bd = d;
                        best = c;
                    }
                }
                if labels[i] != best {
                    labels[i] = best;
                    changed = true;
                }
            }
            let dim = x[0].len();
            let mut sums = vec![vec![0.0; dim]; k];
            let mut cnt = vec![0usize; k];
            for (p, &l) in x.iter().zip(&labels) {
                cnt[l] += 1;
                for (s, v) in sums[l].iter_mut().zip(p) {
                    *s += v;
                }
            }
            for c in 0..k {
                if cnt[c] > 0 {
                    centers[c] = sums[c].iter().map(|s| s / cnt[c] as f64).collect();
                }
            }
            if !changed {
                break;
            }
        }
        Ok(labels)
    }
}

/// `sklearn.metrics.silhouette_score(X, labels)` (euclidean, full sample).
pub fn silhouette_score(x: &[Vec<f64>], labels: &[usize]) -> Result<f64> {
    let n = x.len();
    let mut ids: Vec<usize> = labels.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() < 2 || ids.len() > n.saturating_sub(1) {
        bail!(
            "Number of labels is {}. Valid values are 2 to n_samples - 1 (inclusive)",
            ids.len()
        );
    }
    let pos: HashMap<usize, usize> = ids.iter().enumerate().map(|(i, l)| (*l, i)).collect();
    let lab: Vec<usize> = labels.iter().map(|l| pos[l]).collect();
    let mut size = vec![0usize; ids.len()];
    for l in &lab {
        size[*l] += 1;
    }
    let mut total = 0.0;
    for i in 0..n {
        let mut sums = vec![0.0f64; ids.len()];
        for j in 0..n {
            sums[lab[j]] += sqdist(&x[i], &x[j]).sqrt();
        }
        let own = lab[i];
        let s = if size[own] <= 1 {
            0.0
        } else {
            let a = sums[own] / (size[own] - 1) as f64;
            let b = (0..ids.len())
                .filter(|c| *c != own)
                .map(|c| sums[c] / size[c] as f64)
                .fold(f64::INFINITY, f64::min);
            let m = a.max(b);
            if m == 0.0 {
                0.0
            } else {
                (b - a) / m
            }
        };
        total += s;
    }
    Ok(total / n as f64)
}

// ---------------------------------------------------------------- text helpers

/// `preserve_case`.
pub fn preserve_case(original: &str, correction: &str) -> String {
    if py_isupper(original) {
        return correction.to_uppercase();
    }
    if original.chars().next().is_some_and(|c| c.is_uppercase()) {
        return py_capitalize(correction);
    }
    correction.to_string()
}

fn py_isalpha(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphabetic() && !c.is_numeric())
}

/// `re.findall(r"[A-Za-z]+|[^A-Za-z]+", text)`.
fn alpha_segments(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0;
    let mut cur: Option<bool> = None;
    for (i, c) in text.char_indices() {
        let a = c.is_ascii_alphabetic();
        if cur.is_some_and(|p| p != a) {
            out.push(&text[start..i]);
            start = i;
        }
        cur = Some(a);
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// `correct_spelling(text, checker, skip_words)`.
pub fn correct_spelling(text: &str, checker: &SpellChecker, skip_words: &[String]) -> String {
    let skip: HashSet<String> = skip_words.iter().map(|w| w.to_lowercase()).collect();
    let tokens = alpha_segments(text);
    let to_check: Vec<String> = tokens
        .iter()
        .filter(|t| py_isalpha(t))
        .map(|t| t.to_lowercase())
        .filter(|l| !skip.contains(l) && char_len(l) > 2)
        .collect();
    let unknown = if to_check.is_empty() {
        Default::default()
    } else {
        checker.unknown(&to_check)
    };
    let mut out = String::new();
    for token in tokens {
        if !py_isalpha(token) {
            out.push_str(token);
            continue;
        }
        let lower = token.to_lowercase();
        if skip.contains(&lower) || char_len(&lower) <= 2 || !unknown.contains(&lower) {
            out.push_str(token);
            continue;
        }
        match checker.correction(&lower) {
            Some(best) if best != lower => out.push_str(&preserve_case(token, &best)),
            _ => out.push_str(token),
        }
    }
    out
}

/// `sentence_case`.
pub fn sentence_case(text: &str) -> String {
    if text.is_empty() {
        return text.to_string();
    }
    let t = py_strip(text);
    // re.split(r"(?<=[.!?])\s+", t)
    let chars: Vec<(usize, char)> = t.char_indices().collect();
    let mut sentences: Vec<&str> = vec![];
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let (bi, c) = chars[i];
        if is_py_space(c) && i > 0 && matches!(chars[i - 1].1, '.' | '!' | '?') {
            let mut j = i;
            while j < chars.len() && is_py_space(chars[j].1) {
                j += 1;
            }
            sentences.push(&t[start..bi]);
            start = if j < chars.len() { chars[j].0 } else { t.len() };
            i = j;
        } else {
            i += 1;
        }
    }
    sentences.push(&t[start..]);
    let mut formatted = vec![];
    for s in sentences {
        let s = py_strip(s);
        if s.is_empty() {
            continue;
        }
        let mut s: String = s.to_string();
        if !matches!(s.chars().last(), Some('.' | '!' | '?')) {
            s.push('.');
        }
        let mut res = String::new();
        let mut done = false;
        for c in s.chars() {
            if !done && py_isalpha(&c.to_string()) {
                res.extend(c.to_uppercase());
                done = true;
            } else {
                res.push(c);
            }
        }
        formatted.push(res);
    }
    formatted.join(" ")
}

/// `build_spellchecker(skip_words)`.
pub fn build_spellchecker(skip_words: &[String]) -> SpellChecker {
    let mut c = SpellChecker::english();
    c.load_words(skip_words.iter().map(|w| w.to_lowercase()));
    c
}

/// `load_posts`: `(category, post)` pairs from `{category: [posts]}`.
pub fn load_posts(path: &Path) -> Result<Vec<(String, Value)>> {
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("AttributeError: items"))?;
    let mut posts = vec![];
    for (cat, items) in obj {
        if let Some(a) = items.as_array() {
            posts.extend(
                a.iter()
                    .filter(|p| p.is_object())
                    .map(|p| (cat.clone(), p.clone())),
            );
        }
    }
    Ok(posts)
}

/// `extract_top_comment`.
pub fn extract_top_comment(post: &Value) -> String {
    let Some(cs) = post
        .get("comments")
        .and_then(Value::as_array)
        .filter(|c| !c.is_empty())
    else {
        return String::new();
    };
    let sc = |c: &Value| {
        if c.is_object() {
            score_of(c.get("score"))
        } else {
            0.0
        }
    };
    let mut top = &cs[0];
    for c in &cs[1..] {
        if sc(c) > sc(top) {
            top = c;
        }
    }
    if top.is_object() {
        py_strip(&top.get("body").map(py_str).unwrap_or_default()).to_string()
    } else {
        String::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CorpusRecord {
    pub post_id: String,
    pub title: String,
    pub category: String,
    pub clean_text: String,
}

/// `prepare_corpus`.
pub fn prepare_corpus(
    posts: &[(String, Value)],
    checker: Option<&SpellChecker>,
    skip_words: &[String],
    grammar: Option<&dyn GrammarTool>,
    out: &mut dyn Write,
) -> Result<Vec<CorpusRecord>> {
    let total = posts.len();
    let mut corpus = vec![];
    let field =
        |p: &Value, k: &str| py_strip(&p.get(k).map(py_str).unwrap_or_default()).to_string();
    for (i, (category, post)) in posts.iter().enumerate() {
        let idx = i + 1;
        if idx % 500 == 0 || idx == 1 {
            writeln!(
                out,
                "  Processing post {}/{} ({:.1}%)...",
                idx,
                total,
                idx as f64 / total as f64 * 100.0
            )?;
        }
        let title = field(post, "title");
        let selftext = field(post, "selftext");
        let top = extract_top_comment(post);
        let parts: Vec<&str> = [title.as_str(), selftext.as_str(), top.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        let combined = collapse_ws(&parts.join(" "));
        if combined.is_empty() {
            continue;
        }
        let mut cleaned = combined;
        if let Some(c) = checker {
            cleaned = correct_spelling(&cleaned, c, skip_words);
        }
        cleaned = sentence_case(&cleaned);
        if let Some(g) = grammar {
            cleaned = g.correct(&cleaned)?;
        }
        corpus.push(CorpusRecord {
            post_id: post.get("post_id").map(py_str).unwrap_or_default(),
            title,
            category: category.clone(),
            clean_text: cleaned,
        });
    }
    Ok(corpus)
}

#[derive(Debug, Clone)]
pub struct ClusterScore {
    pub k: usize,
    pub silhouette: f64,
    pub labels: Vec<usize>,
}

/// `evaluate_clusters`: sweep k, sorted by silhouette (descending, stable).
pub fn evaluate_clusters(
    embeddings: &[Vec<f64>],
    config: &PipelineConfig,
    clusterer: &dyn Clusterer,
) -> Result<Vec<ClusterScore>> {
    let mut scores = vec![];
    for k in config.min_k..=config.max_k {
        let labels = clusterer.cluster(embeddings, k)?;
        let silhouette = silhouette_score(embeddings, &labels)?;
        scores.push(ClusterScore {
            k,
            silhouette,
            labels,
        });
    }
    scores.sort_by(|a, b| {
        b.silhouette
            .partial_cmp(&a.silhouette)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(scores)
}

/// `summarize_clusters`.
pub fn summarize_clusters(
    corpus: &[CorpusRecord],
    labels: &[usize],
    samples_per_cluster: usize,
) -> Vec<Value> {
    struct Acc {
        order: Vec<String>,
        counts: HashMap<String, usize>,
        examples: Vec<Value>,
    }
    let mut clusters: std::collections::BTreeMap<usize, Acc> = Default::default();
    for (rec, &label) in corpus.iter().zip(labels) {
        let acc = clusters.entry(label).or_insert_with(|| Acc {
            order: vec![],
            counts: HashMap::new(),
            examples: vec![],
        });
        if !rec.category.is_empty() {
            let c = acc.counts.entry(rec.category.clone()).or_insert(0);
            if *c == 0 {
                acc.order.push(rec.category.clone());
            }
            *c += 1;
        }
        if acc.examples.len() < samples_per_cluster {
            acc.examples.push(
                json!({"post_id": rec.post_id, "excerpt": char_prefix(&rec.clean_text, 320)}),
            );
        }
    }
    clusters
        .into_iter()
        .map(|(label, acc)| {
            let mut cats: Vec<(&String, usize)> = acc.order.iter().map(|c| (c, acc.counts[c])).collect();
            cats.sort_by_key(|a| std::cmp::Reverse(a.1));
            cats.truncate(5);
            json!({
                "cluster": label,
                "top_categories": cats.iter().map(|(c, n)| json!({"category": c, "count": n})).collect::<Vec<_>>(),
                "examples": acc.examples,
            })
        })
        .collect()
}

/// `serialize_scores`.
pub fn serialize_scores(
    scores: &[ClusterScore],
    summary: &[Value],
    config: &PipelineConfig,
) -> Result<Value> {
    let best = scores
        .first()
        .ok_or_else(|| anyhow!("IndexError: no cluster scores"))?;
    let mut m = Map::new();
    m.insert("model_name".into(), json!(config.model_name));
    m.insert(
        "cluster_scores".into(),
        Value::Array(
            scores
                .iter()
                .map(|s| json!({"k": s.k, "silhouette": s.silhouette}))
                .collect(),
        ),
    );
    m.insert("best_k".into(), json!(best.k));
    m.insert("best_silhouette".into(), json!(best.silhouette));
    m.insert("cluster_summaries".into(), Value::Array(summary.to_vec()));
    Ok(Value::Object(m))
}

/// Model seams for [`run_pipeline`].
pub struct PipelineDeps<'a> {
    pub embedder: &'a dyn Embedder,
    pub clusterer: &'a dyn Clusterer,
    pub grammar: Option<&'a dyn GrammarTool>,
}

/// `run_pipeline(config)`.
pub fn run_pipeline(
    config: &PipelineConfig,
    deps: &PipelineDeps,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(out, "Loading posts from {}...", config.input_path.display())?;
    let posts = load_posts(&config.input_path)?;
    writeln!(out, "Loaded {} posts", posts.len())?;
    let checker = if config.use_spellcheck {
        writeln!(
            out,
            "Building spellchecker (note: this makes processing MUCH slower)..."
        )?;
        Some(build_spellchecker(&config.skip_spellcheck))
    } else {
        writeln!(out, "Spell-checking disabled for faster processing")?;
        None
    };
    let grammar =
        if config.use_language_tool {
            Some(deps.grammar.ok_or_else(|| {
                anyhow!("LanguageTool backend not available (see NOT_VERIFIED.md)")
            })?)
        } else {
            None
        };
    writeln!(out, "Cleaning and normalizing text...")?;
    let corpus = prepare_corpus(
        &posts,
        checker.as_ref(),
        &config.skip_spellcheck,
        grammar,
        out,
    )?;
    let texts: Vec<String> = corpus.iter().map(|r| r.clean_text.clone()).collect();
    writeln!(out, "Prepared {} cleaned texts", texts.len())?;
    writeln!(out, "Embedding texts with {}...", config.model_name)?;
    let embeddings = deps.embedder.embed(&texts, config)?;
    writeln!(out, "Evaluating semantic cohesion across cluster counts...")?;
    let scores = evaluate_clusters(&embeddings, config, deps.clusterer)?;
    let best = scores
        .first()
        .ok_or_else(|| anyhow!("IndexError: no cluster scores"))?;
    writeln!(
        out,
        "Best silhouette score: {:.4} at k={}",
        best.silhouette, best.k
    )?;
    writeln!(out, "Summarizing top clusters for manual inspection...")?;
    let summary = summarize_clusters(&corpus, &best.labels, config.samples_per_cluster);
    let payload = serialize_scores(&scores, &summary, config)?;
    writeln!(
        out,
        "Writing evaluation bundle to {}...",
        config.output_path.display()
    )?;
    if let Some(p) = config.output_path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(&config.output_path, json_dumps(&payload, Some(2), true))?;
    writeln!(out, "Done.")?;
    Ok(())
}
