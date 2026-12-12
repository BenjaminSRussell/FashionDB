//! `utils.py`, `delete_comments.py`, `duplicates.py`, `reddit_unique_records.py`.
//!
//! Each command takes explicit paths (the Python scripts hard-code
//! `<repo>/data/...`) and writes its console output to `out`, returning the
//! process exit code. Inputs the Python code would crash on (KeyError,
//! TypeError, AttributeError ...) yield `Err`.

use crate::pyutil::*;
use anyhow::{anyhow, bail, Result};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

/// `utils.load_json`: `None` when missing or undecodable (decode errors are printed).
pub fn load_json(path: &Path, out: &mut dyn Write) -> Option<Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return None,
    };
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            let _ = writeln!(out, "JSON decode error in {}: {}", path.display(), e);
            None
        }
    }
}

/// `utils.save_json(data, path, indent=4)` (ensure_ascii=False).
pub fn save_json(data: &Value, path: &Path, indent: usize) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, json_dumps(data, Some(indent), false))?;
    Ok(())
}

/// `utils.load_posts`: flatten `{subreddit: [posts]}`.
pub fn load_posts_flat(path: &Path, out: &mut dyn Write) -> Result<Vec<Value>> {
    let Some(data) = load_json(path, out).filter(py_truthy) else {
        return Ok(vec![]);
    };
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("AttributeError: items"))?;
    let mut posts = vec![];
    for v in obj.values() {
        posts.extend(
            v.as_array()
                .ok_or_else(|| anyhow!("TypeError: posts.extend"))?
                .iter()
                .cloned(),
        );
    }
    Ok(posts)
}

/// `utils.get_top_comment` (first comment with the maximum score).
pub fn get_top_comment(post: &Value) -> Option<&Value> {
    let comments = post.get("comments").and_then(Value::as_array)?;
    let mut best: Option<&Value> = None;
    for c in comments {
        if best.is_none_or(|b| score_of(c.get("score")) > score_of(b.get("score"))) {
            best = Some(c);
        }
    }
    best
}

/// `utils.normalize_whitespace`.
pub fn normalize_whitespace(s: &str) -> String {
    collapse_ws(s)
}

fn posts_of(v: &Value) -> Result<&[Value]> {
    match v {
        Value::Array(a) => Ok(a),
        Value::Object(o) if o.is_empty() => Ok(&[]),
        Value::String(s) if s.is_empty() => Ok(&[]),
        _ => bail!("cannot iterate posts"),
    }
}

/// `delete_comments.py`: drop `[deleted]` comments.
pub fn delete_comments(input: &Path, output: &Path, out: &mut dyn Write) -> Result<i32> {
    let Some(mut data) = load_json(input, out).filter(py_truthy) else {
        writeln!(out, "Error: Could not load {}", input.display())?;
        return Ok(1);
    };
    let obj = data
        .as_object_mut()
        .ok_or_else(|| anyhow!("AttributeError: values"))?;
    let mut removed = 0usize;
    for posts in obj.values() {
        for post in posts_of(posts)? {
            let comments = post
                .get("comments")
                .ok_or_else(|| anyhow!("KeyError: comments"))?;
            for c in comments
                .as_array()
                .ok_or_else(|| anyhow!("TypeError: comments"))?
            {
                let body = c.get("body").ok_or_else(|| anyhow!("KeyError: body"))?;
                if body.as_str() == Some("[deleted]") {
                    removed += 1;
                }
            }
        }
    }
    for posts in obj.values_mut() {
        if let Value::Array(arr) = posts {
            for post in arr {
                if let Some(Value::Array(cs)) = post.get_mut("comments") {
                    cs.retain(|c| c.get("body").and_then(Value::as_str) != Some("[deleted]"));
                }
            }
        }
    }
    save_json(&data, output, 4)?;
    writeln!(out, "Removed {removed} deleted comments")?;
    Ok(0)
}

fn hash_key(v: Option<&Value>) -> String {
    match v {
        None => "null".into(),
        Some(v) => json_dumps(v, None, true),
    }
}

/// `duplicates.py`: drop duplicate posts (by title) and duplicate comments (by body).
pub fn dedupe_posts(input: &Path, output: &Path, out: &mut dyn Write) -> Result<i32> {
    let Some(data) = load_json(input, out).filter(py_truthy) else {
        writeln!(out, "Error: Could not load {}", input.display())?;
        return Ok(1);
    };
    writeln!(out, "Finding and removing duplicate posts...")?;
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("AttributeError: items"))?;
    let mut unique = Map::new();
    let (mut total, mut dup_posts, mut dup_comments) = (0usize, 0usize, 0usize);
    for (category, posts) in obj {
        let Some(arr) = posts.as_array() else {
            unique.insert(category.clone(), posts.clone());
            continue;
        };
        let mut seen_titles: HashSet<String> = HashSet::new();
        let mut kept = vec![];
        total += arr.len();
        for post in arr {
            let po = post
                .as_object()
                .ok_or_else(|| anyhow!("AttributeError: get"))?;
            if seen_titles.insert(hash_key(po.get("title"))) {
                let mut post = post.clone();
                if let Some(Value::Array(cs)) = post.get("comments").cloned() {
                    let mut seen = HashSet::new();
                    let mut uc = vec![];
                    for c in cs {
                        let co = c
                            .as_object()
                            .ok_or_else(|| anyhow!("AttributeError: get"))?;
                        if seen.insert(hash_key(co.get("body"))) {
                            uc.push(c);
                        } else {
                            dup_comments += 1;
                        }
                    }
                    post["comments"] = Value::Array(uc);
                }
                kept.push(post);
            } else {
                dup_posts += 1;
            }
        }
        unique.insert(category.clone(), Value::Array(kept));
    }
    writeln!(out, "Total posts processed: {total}")?;
    writeln!(out, "Duplicate posts removed: {dup_posts}")?;
    writeln!(out, "Duplicate comments removed: {dup_comments}")?;
    writeln!(out, "Posts remaining: {}", total - dup_posts)?;
    writeln!(out, "Writing unique data to {}...", output.display())?;
    save_json(&Value::Object(unique), output, 4)?;
    writeln!(out, "Successfully created {}", output.display())?;
    Ok(0)
}

// ------------------------------------------------------- reddit_unique_records

fn str_field(v: &Value, key: &str) -> String {
    py_strip(&v.get(key).map(py_str).unwrap_or_default()).to_string()
}

/// `clean_comments`: returns (unique comments, number removed).
pub fn clean_comments(raw: &[Value], skip_deleted: bool) -> (Vec<Value>, usize) {
    let mut unique = vec![];
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut removed = 0;
    for c in raw {
        if !c.is_object() {
            removed += 1;
            continue;
        }
        let body = str_field(c, "body");
        if skip_deleted && body == "[deleted]" {
            removed += 1;
            continue;
        }
        if !seen.insert((str_field(c, "comment_id"), body)) {
            removed += 1;
            continue;
        }
        unique.push(c.clone());
    }
    (unique, removed)
}

/// `get_top_comment_text`.
pub fn top_comment_text(comments: &[Value]) -> Option<String> {
    let mut top: Option<&Value> = None;
    for c in comments {
        let s = if c.is_object() {
            score_of(c.get("score"))
        } else {
            0.0
        };
        if top.is_none_or(|t| {
            s > if t.is_object() {
                score_of(t.get("score"))
            } else {
                0.0
            }
        }) {
            top = Some(c);
        }
    }
    let top = top?;
    if !top.is_object() {
        return None;
    }
    let body = str_field(top, "body");
    (!body.is_empty()).then_some(body)
}

/// `build_text_field`.
pub fn build_text_field(post: &Value, comments: &[Value]) -> String {
    let mut parts = vec![];
    for t in [str_field(post, "title"), str_field(post, "selftext")] {
        if !t.is_empty() {
            parts.push(t);
        }
    }
    if let Some(t) = top_comment_text(comments) {
        parts.push(t);
    }
    parts.join("\n\n")
}

pub struct Flattened {
    pub records: Vec<Value>,
    pub total_posts: usize,
    pub removed_posts: usize,
    pub removed_comments: usize,
}

/// `flatten_posts`.
pub fn flatten_posts(data: &Value, skip_deleted: bool) -> Result<Flattened> {
    let obj = data
        .as_object()
        .ok_or_else(|| anyhow!("AttributeError: items"))?;
    let mut f = Flattened {
        records: vec![],
        total_posts: 0,
        removed_posts: 0,
        removed_comments: 0,
    };
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for (subreddit, posts) in obj {
        let Some(arr) = posts.as_array() else {
            continue;
        };
        for post in arr {
            let Some(po) = post.as_object() else { continue };
            f.total_posts += 1;
            let post_id = str_field(post, "post_id");
            let title = str_field(post, "title");
            let key = (
                subreddit.clone(),
                if post_id.is_empty() { title } else { post_id },
            );
            if !seen.insert(key) {
                f.removed_posts += 1;
                continue;
            }
            let raw: &[Value] = po
                .get("comments")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or(&[]);
            let (cleaned, dropped) = clean_comments(raw, skip_deleted);
            f.removed_comments += dropped;
            let mut rec: Map<String, Value> = po
                .iter()
                .filter(|(k, _)| *k != "comments")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            rec.insert("comments".into(), Value::Array(cleaned.clone()));
            rec.insert("subreddit".into(), Value::String(subreddit.clone()));
            rec.insert("label".into(), Value::String(subreddit.clone()));
            let rec_v = Value::Object(rec.clone());
            rec.insert(
                "text".into(),
                Value::String(build_text_field(&rec_v, &cleaned)),
            );
            f.records.push(Value::Object(rec));
        }
    }
    Ok(f)
}

/// `reddit_unique_records.main` with explicit arguments.
pub fn unique_records(
    input: &Path,
    output: &Path,
    skip_deleted: bool,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(out, "Reading data from {}...", input.display())?;
    let data: Value = serde_json::from_str(&std::fs::read_to_string(input)?)?;
    writeln!(out, "Creating record-oriented export...")?;
    let f = flatten_posts(&data, skip_deleted)?;
    writeln!(out, "Total posts processed: {}", f.total_posts)?;
    writeln!(out, "Duplicate posts removed: {}", f.removed_posts)?;
    writeln!(out, "Duplicate comments removed: {}", f.removed_comments)?;
    writeln!(out, "Records retained: {}", f.records.len())?;
    writeln!(
        out,
        "Writing {} records to {}...",
        f.records.len(),
        output.display()
    )?;
    std::fs::write(output, json_dumps(&Value::Array(f.records), Some(2), false))?;
    writeln!(out, "Done.")?;
    Ok(())
}
