//! `Spell_check.py`: frequency-based spell-map / changes CSVs plus a topic pass.
//! The BERTopic fit is behind [`TopicModeler`].

use crate::pyutil::*;
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

fn word_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[A-Za-z][A-Za-z'\\-]{1,}").unwrap())
}

/// `load_docs`: titles and comment bodies of `{category: [posts]}`.
pub fn load_docs(data: &Value) -> Result<Vec<String>> {
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("AttributeError: items"))?;
    let mut docs = vec![];
    for posts in obj.values() {
        let Some(posts) = posts.as_array() else {
            continue;
        };
        for p in posts {
            let p = p
                .as_object()
                .ok_or_else(|| anyhow!("AttributeError: get"))?;
            if let Some(t) = p.get("title").filter(|t| py_truthy(t)) {
                docs.push(py_str(t));
            }
            match p.get("comments") {
                None => {}
                Some(Value::Array(cs)) => {
                    for c in cs {
                        let c = c
                            .as_object()
                            .ok_or_else(|| anyhow!("AttributeError: get"))?;
                        if let Some(b) = c.get("body").filter(|b| py_truthy(b)) {
                            docs.push(py_str(b));
                        }
                    }
                }
                Some(other) if !py_truthy(other) => {}
                Some(_) => bail!("AttributeError: comments not iterable of dicts"),
            }
        }
    }
    Ok(docs)
}

/// `tokenize`.
pub fn tokenize(docs: &[String]) -> Vec<String> {
    docs.iter()
        .flat_map(|d| word_re().find_iter(d).map(|m| m.as_str().to_string()))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapRow {
    pub miss: String,
    pub corr: String,
    pub sim: f64,
    pub miss_n: usize,
    pub corr_n: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRow {
    pub original: String,
    pub replacement: String,
    pub sim: f64,
}

/// Insertion-ordered counter, `most_common()` is a stable sort like CPython's.
struct Counter {
    order: Vec<String>,
    n: HashMap<String, usize>,
}

impl Counter {
    fn new() -> Self {
        Counter {
            order: vec![],
            n: HashMap::new(),
        }
    }
    fn add(&mut self, k: String) {
        if let Some(c) = self.n.get_mut(&k) {
            *c += 1;
        } else {
            self.n.insert(k.clone(), 1);
            self.order.push(k);
        }
    }
    fn get(&self, k: &str) -> usize {
        self.n.get(k).copied().unwrap_or(0)
    }
    fn most_common(&self, limit: usize) -> Vec<(&str, usize)> {
        let mut v: Vec<(&str, usize)> =
            self.order.iter().map(|k| (k.as_str(), self.n[k])).collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.1));
        v.truncate(limit);
        v
    }
}

/// `build_spell_map(words, top_k, min_misspell, min_ratio, min_sim)`.
pub fn build_spell_map(
    words: &[String],
    top_k: usize,
    min_misspell: i64,
    min_ratio: i64,
    min_sim: f64,
) -> (Vec<MapRow>, Vec<ChangeRow>) {
    let mut counts = Counter::new();
    for w in words {
        counts.add(w.to_lowercase());
    }
    let mut surface: HashMap<String, String> = HashMap::new();
    let mut surface_counts: HashMap<&str, usize> = HashMap::new();
    for w in words {
        let key = w.to_lowercase();
        let c = surface_counts.entry(w.as_str()).or_insert(0);
        *c += 1;
        let c = *c;
        let replace = match surface.get(&key) {
            None => true,
            Some(cur) => c > surface_counts.get(cur.as_str()).copied().unwrap_or(0),
        };
        if replace {
            surface.insert(key, w.clone());
        }
    }
    let vocab = counts.most_common((top_k * 5).max(500));
    let correct_pool: Vec<&str> = vocab
        .iter()
        .filter(|(w, _)| counts.get(w) as i64 >= min_ratio)
        .map(|(w, _)| *w)
        .collect();
    let mut rows: Vec<MapRow> = vec![];
    let ratio_f = min_ratio as f64 / min_misspell.max(1) as f64;
    for (miss, miss_n) in counts.most_common(top_k * 2) {
        if (miss_n as i64) < min_misspell {
            continue;
        }
        if rows.iter().any(|r| r.miss == miss) {
            continue;
        }
        let mut best: Option<&str> = None;
        let mut best_sim = 0.0f64;
        for cand in &correct_pool {
            if *cand == miss {
                continue;
            }
            let cc = counts.get(cand);
            if (cc as f64) < miss_n as f64 * ratio_f && cc < counts.get(miss) {
                continue;
            }
            let sim = sequence_ratio(miss, cand);
            let dl = (char_len(miss) as i64 - char_len(cand) as i64).abs();
            if sim >= min_sim && sim > best_sim && dl <= 3 {
                best = Some(cand);
                best_sim = sim;
            }
        }
        let Some(best) = best else { continue };
        rows.push(MapRow {
            miss: miss.to_string(),
            corr: best.to_string(),
            sim: round4(best_sim),
            miss_n,
            corr_n: counts.get(best),
        });
        if rows.len() >= top_k {
            break;
        }
    }
    let changes = rows
        .iter()
        .map(|r| ChangeRow {
            original: surface
                .get(&r.miss)
                .cloned()
                .unwrap_or_else(|| r.miss.clone()),
            replacement: surface
                .get(&r.corr)
                .cloned()
                .unwrap_or_else(|| r.corr.clone()),
            sim: r.sim,
        })
        .collect();
    (rows, changes)
}

fn write_text(path: &Path, text: &str) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

pub fn write_map_csv(path: &Path, rows: &[MapRow]) -> Result<()> {
    let mut s = csv_row(&[
        "misspelling",
        "correction",
        "similarity",
        "misspell_count",
        "correct_count",
    ]);
    for r in rows {
        s.push_str(&csv_row(&[
            r.miss.clone(),
            r.corr.clone(),
            py_float_repr(r.sim),
            r.miss_n.to_string(),
            r.corr_n.to_string(),
        ]));
    }
    write_text(path, &s)
}

pub fn write_changes_csv(path: &Path, rows: &[ChangeRow]) -> Result<()> {
    let mut s = csv_row(&["original", "replacement", "similarity"]);
    for r in rows {
        s.push_str(&csv_row(&[
            r.original.clone(),
            r.replacement.clone(),
            py_float_repr(r.sim),
        ]));
    }
    write_text(path, &s)
}

/// Output of the topic model: `get_topic_info()` rows (dicts with topic_id / count / top_terms)
/// and `get_topic(0)` (term, weight) pairs.
#[derive(Debug, Clone, Default)]
pub struct TopicInfo {
    pub rows: Vec<Value>,
    pub topic0: Option<Vec<(String, f64)>>,
}

/// Seam for BERTopic (`fit_transform` + `get_topic_info` + `get_topic(0)`).
pub trait TopicModeler {
    fn fit(&self, docs: &[String], min_topic_size: usize) -> Result<TopicInfo>;
}

/// Replays topic output recorded from the Python run (`{"rows": [...], "topic0": [[term, w], ...]}`).
pub struct RecordedTopics(pub TopicInfo);

impl RecordedTopics {
    pub fn from_json(v: &Value) -> Result<Self> {
        let rows = v
            .get("rows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let topic0 = match v.get("topic0") {
            Some(Value::Array(a)) => Some(
                a.iter()
                    .map(|p| {
                        Ok((
                            p[0].as_str()
                                .ok_or_else(|| anyhow!("bad term"))?
                                .to_string(),
                            p[1].as_f64().ok_or_else(|| anyhow!("bad weight"))?,
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?,
            ),
            _ => None,
        };
        Ok(RecordedTopics(TopicInfo { rows, topic0 }))
    }
}

impl TopicModeler for RecordedTopics {
    fn fit(&self, _docs: &[String], _min: usize) -> Result<TopicInfo> {
        Ok(self.0.clone())
    }
}

fn topic0_repr(t: &Option<Vec<(String, f64)>>) -> String {
    match t {
        None => "None".into(),
        Some(v) => format!(
            "[{}]",
            v.iter()
                .map(|(s, f)| format!("({}, {})", py_str_repr(s), py_float_repr(*f)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `write_topics_out` for list-of-dict topic info.
pub fn write_topics_out(path: &Path, info: &TopicInfo) -> Result<()> {
    let cell = |r: &Value, k: &str| -> String {
        match r.get(k) {
            None | Some(Value::Null) => String::new(),
            Some(v) => py_str(v),
        }
    };
    let mut s = csv_row(&["topic_id", "count", "top_terms"]);
    for r in &info.rows {
        s.push_str(&csv_row(&[
            cell(r, "topic_id"),
            cell(r, "count"),
            cell(r, "top_terms"),
        ]));
    }
    if info.topic0.is_some() {
        s.push_str(&format!("# topic_0_terms\t{}\n", topic0_repr(&info.topic0)));
    }
    write_text(path, &s)
}

#[derive(Debug, Clone)]
pub struct SpellMapOptions {
    pub input: std::path::PathBuf,
    pub out: Option<std::path::PathBuf>,
    pub map_csv: Option<std::path::PathBuf>,
    pub changes_csv: Option<std::path::PathBuf>,
    pub top_k: usize,
    pub min_misspell: i64,
    pub min_ratio: i64,
    pub min_sim: f64,
    pub min_topic_size: usize,
}

impl SpellMapOptions {
    pub fn new(input: impl Into<std::path::PathBuf>) -> Self {
        SpellMapOptions {
            input: input.into(),
            out: None,
            map_csv: None,
            changes_csv: None,
            top_k: 200,
            min_misspell: 15,
            min_ratio: 8,
            min_sim: 0.85,
            min_topic_size: 150,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunSummary {
    pub docs: usize,
    pub map_rows: usize,
    pub change_rows: usize,
}

/// `run(...)`: spell map + changes CSVs, then the topic pass.
pub fn run(
    opts: &SpellMapOptions,
    modeler: &dyn TopicModeler,
    out: &mut dyn Write,
) -> Result<RunSummary> {
    let data: Value = serde_json::from_str(&std::fs::read_to_string(&opts.input)?)?;
    let docs = load_docs(&data)?;
    let words = tokenize(&docs);
    let (map_rows, change_rows) = build_spell_map(
        &words,
        opts.top_k,
        opts.min_misspell,
        opts.min_ratio,
        opts.min_sim,
    );
    if let Some(p) = &opts.map_csv {
        write_map_csv(p, &map_rows)?;
    }
    if let Some(p) = &opts.changes_csv {
        write_changes_csv(p, &change_rows)?;
    }
    let info = modeler.fit(&docs, opts.min_topic_size)?;
    if let Some(p) = &opts.out {
        write_topics_out(p, &info)?;
    } else {
        let head: Vec<Value> = info.rows.iter().take(15).cloned().collect();
        writeln!(out, "{}", py_repr(&Value::Array(head)))?;
        writeln!(out, "{}", topic0_repr(&info.topic0))?;
    }
    Ok(RunSummary {
        docs: docs.len(),
        map_rows: map_rows.len(),
        change_rows: change_rows.len(),
    })
}
