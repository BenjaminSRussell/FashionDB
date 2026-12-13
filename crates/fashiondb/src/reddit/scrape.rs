//! Reddit scrape loop (port of `reddit_db/scrape_malefashion.py`).
//!
//! Behavioural notes kept from the original: posts are only checkpointed when the last saved post carries a
//! `fullname`/`id` key (scraped posts are stored with `post_id`, so this only happens for hand-edited data);
//! search errors surface while iterating and take the "critical error" path.  Deliberate deviations: the
//! `atexit` re-save is not reproduced; `.backup` rotation overwrites an existing backup on every platform.

use super::budget::RequestBudget;
use super::checkpoint::CheckpointStore;
use super::client::{ApiError, RedditClient};
use crate::pyjson::{dumps, float_repr, py_type_name};
use crate::util::{absolute, backup_path, clock_now, stamp_now};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const MIN_POST_SCORE: f64 = 15.0;
pub const MIN_COMMENT_SCORE: f64 = 10.0;
pub const TIME_FILTER: &str = "all";

static SAVE_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

pub struct ScraperConfig {
    pub config_path: PathBuf,
    pub output_dir: PathBuf,
    pub output_filename: PathBuf,
    pub target_subreddits_path: PathBuf,
    pub search_queries_path: PathBuf,
    pub checkpoint_path: PathBuf,
}

impl ScraperConfig {
    /// Paths relative to the current directory (`config/`, `data/`, `reddit_db/`).
    pub fn from_cwd() -> Self {
        let a = |p: &str| absolute(Path::new(p));
        ScraperConfig {
            config_path: a("config/config.ini"),
            output_dir: a("data"),
            output_filename: a("data/reddit_fashion_data.json"),
            target_subreddits_path: a("reddit_db/target_subreddits.json"),
            search_queries_path: a("reddit_db/search_queries.json"),
            checkpoint_path: a("data/reddit_checkpoints.sqlite"),
        }
    }
}

/// `read_json_data(path, expected_type)`; `want_list` selects `list` vs `dict`.
pub fn read_json_data(path: &Path, want_list: bool) -> Value {
    let tname = if want_list { "list" } else { "dict" };
    let empty = || if want_list { json!([]) } else { json!({}) };
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "Warning: {} not found. Using empty {tname}.",
                path.display()
            );
            return empty();
        }
        Err(e) => {
            println!(
                "Warning: Failed to parse {}: {e}. Using empty {tname}.",
                path.display()
            );
            return empty();
        }
    };
    match serde_json::from_str::<Value>(&text) {
        Err(e) => {
            println!(
                "Warning: Failed to parse {}: {e}. Using empty {tname}.",
                path.display()
            );
            empty()
        }
        Ok(v) if (want_list && v.is_array()) || (!want_list && v.is_object()) => v,
        Ok(_) => {
            println!(
                "Warning: {} does not contain a {tname}. Using empty fallback.",
                path.display()
            );
            empty()
        }
    }
}

/// `create_search_query_map`: loose query definitions -> ordered `(name, query string)`.
pub fn create_search_query_map(raw: &Map<String, Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, entry) in raw {
        match entry {
            Value::Array(items) => {
                let terms: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
                    .collect();
                if terms.is_empty() {
                    println!("Warning: Query '{name}' has no valid terms. Skipping.");
                    continue;
                }
                out.push((
                    name.clone(),
                    terms
                        .iter()
                        .map(|t| format!("title:\"{}\"", t.replace('"', "\\\"")))
                        .collect::<Vec<_>>()
                        .join(" OR "),
                ));
            }
            Value::String(s) if !s.trim().is_empty() => {
                out.push((name.clone(), s.trim().to_string()))
            }
            other => println!(
                "Warning: Query '{name}' has unsupported format ({}). Skipping.",
                py_type_name(other)
            ),
        }
    }
    out
}

/// Minimal `configparser` reader for the `[DEFAULT]` section (case-insensitive keys, `=` or `:`).
pub fn read_default_section(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut in_default = false;
    let mut last: Option<usize> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if let (true, true, Some(i)) = (line.starts_with(char::is_whitespace), in_default, last) {
            out[i].1.push('\n');
            out[i].1.push_str(t);
            continue;
        }
        if let Some(sec) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_default = sec == "DEFAULT";
            last = None;
            continue;
        }
        if !in_default {
            continue;
        }
        let pos = t.find(['=', ':']);
        if let Some(p) = pos {
            let key = t[..p].trim().to_lowercase();
            let val = t[p + 1..].trim().to_string();
            match out.iter().position(|(k, _)| *k == key) {
                Some(i) => {
                    out[i].1 = val;
                    last = Some(i);
                }
                None => {
                    out.push((key, val));
                    last = Some(out.len() - 1);
                }
            }
        }
    }
    out
}

fn py_float(s: &str) -> Result<f64> {
    s.trim()
        .parse::<f64>()
        .map_err(|_| anyhow::anyhow!("could not convert string to float: '{s}'"))
}

/// `create_reddit_client`: validates config (refresh-token OAuth only) and authenticates.
pub fn create_reddit_client(cfg: &ScraperConfig) -> Option<(RedditClient, RequestBudget)> {
    if !cfg.config_path.exists() {
        println!(
            "Error: Configuration file not found at {}.",
            cfg.config_path.display()
        );
        return None;
    }
    let text = std::fs::read_to_string(&cfg.config_path).unwrap_or_default();
    let section = read_default_section(&text);
    let get = |k: &str| {
        section
            .iter()
            .find(|(kk, _)| kk == k)
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default()
    };
    let ua = get("user_agent");
    if ua.is_empty() || ua.contains("YOUR_USERNAME") {
        println!("Error: config.ini user_agent is missing or still a placeholder. Set a descriptive User-Agent before scraping.");
        return None;
    }
    let (client_id, client_secret, refresh_token, password) = (
        get("client_id"),
        get("client_secret"),
        get("refresh_token"),
        get("password"),
    );
    if !password.is_empty() && refresh_token.is_empty() {
        println!("Error: password grant is no longer supported. Set refresh_token (script OAuth) in config.ini. See README 'Reddit OAuth bootstrap'.");
        return None;
    }
    if refresh_token.is_empty() || refresh_token.starts_with("YOUR_") {
        println!("Error: config.ini refresh_token is missing or still a placeholder.");
        return None;
    }
    let client = RedditClient::new(&client_id, &client_secret, &refresh_token, &ua);
    let result = (|| -> Result<(String, RequestBudget)> {
        let name = client.me_name()?;
        let rpm = section
            .iter()
            .find(|(k, _)| k == "requests_per_minute")
            .map(|(_, v)| py_float(v))
            .transpose()?
            .unwrap_or(30.0);
        let daily = section
            .iter()
            .find(|(k, _)| k == "daily_max")
            .map(|(_, v)| py_float(v))
            .transpose()?
            .unwrap_or(2000.0) as i64;
        Ok((name, RequestBudget::new(rpm, daily)))
    })();
    match result {
        Ok((name, budget)) => {
            println!("Authenticated as u/{name} (refresh_token OAuth)");
            println!(
                "Request budget: {}/min, daily_max={}",
                float_repr(budget.requests_per_minute),
                budget.daily_max
            );
            Some((client, budget))
        }
        Err(e) => {
            println!("Authentication failed: {e}");
            None
        }
    }
}

fn total_posts(data: &Map<String, Value>) -> usize {
    data.values()
        .map(|v| v.as_array().map_or(0, Vec::len))
        .sum()
}

/// Persist progress, keeping a backup of the previous file; mirrors `write_scrape_data`.
pub fn write_scrape_data(snapshot: &Map<String, Value>, target: &Path, label: &str) -> bool {
    let attempt = (|| -> Result<()> {
        if target.exists() {
            std::fs::rename(target, backup_path(target))?;
        }
        std::fs::write(
            target,
            dumps(&Value::Object(snapshot.clone()), Some(4), false),
        )?;
        Ok(())
    })();
    match attempt {
        Ok(()) => {
            let n = SAVE_ATTEMPTS.fetch_add(1, Ordering::SeqCst) + 1;
            println!(
                "\n[{}] {} SAVE #{n}: {} total posts from {} subreddits saved to {}",
                clock_now(),
                label.to_uppercase(),
                total_posts(snapshot),
                snapshot.len(),
                target.display()
            );
            true
        }
        Err(e) => {
            println!("\n!!! ERROR saving data: {e}");
            let emergency = target.with_file_name(format!("emergency_save_{}.json", stamp_now()));
            match std::fs::write(
                &emergency,
                dumps(&Value::Object(snapshot.clone()), Some(4), false),
            ) {
                Ok(()) => {
                    println!("Emergency save successful: {}", emergency.display());
                    true
                }
                Err(e2) => {
                    println!("!!! CRITICAL: Emergency save failed: {e2}");
                    false
                }
            }
        }
    }
}

fn read_existing_data(path: &Path) -> Map<String, Value> {
    if !path.exists() {
        println!("No existing data file found. Starting fresh.");
        return Map::new();
    }
    match std::fs::read_to_string(path)
        .map_err(anyhow::Error::from)
        .and_then(|t| Ok(serde_json::from_str::<Value>(&t)?))
    {
        Ok(Value::Object(m)) => {
            println!(
                "Loaded {} existing posts from {} subreddits",
                total_posts(&m),
                m.len()
            );
            m
        }
        Ok(_) => {
            println!(
                "Error reading {}: data is not an object. Starting fresh.",
                path.display()
            );
            Map::new()
        }
        Err(e) => {
            println!("Error reading {}: {e}. Starting fresh.", path.display());
            Map::new()
        }
    }
}

type Shared = Arc<Mutex<Map<String, Value>>>;

fn emergency_shutdown(data: &Shared, output: &Path) {
    println!(
        "\n\n{}\nINTERRUPT DETECTED - SAVING DATA SAFELY...\n{}",
        "=".repeat(60),
        "=".repeat(60)
    );
    let snap = data.lock().map(|g| g.clone()).unwrap_or_default();
    if !snap.is_empty() {
        if write_scrape_data(&snap, output, "emergency") {
            println!(
                "\nSafely saved {} posts from {} subreddits",
                total_posts(&snap),
                snap.len()
            );
        } else {
            println!("\n!!! WARNING: Save may have failed. Check emergency_save_*.json files.");
        }
    } else {
        println!("No data to save.");
    }
    println!("\nExiting gracefully...");
}

/// Entry point for `fashiondb reddit scrape`; returns the process exit code.
pub fn run(full: bool, checkpoint: Option<PathBuf>) -> Result<i32> {
    let cfg = ScraperConfig::from_cwd();
    let targets = read_json_data(&cfg.target_subreddits_path, true);
    let raw_queries = read_json_data(&cfg.search_queries_path, false);
    let queries = create_search_query_map(raw_queries.as_object().unwrap());
    let store = CheckpointStore::new(
        &checkpoint
            .map(|p| absolute(&p))
            .unwrap_or_else(|| cfg.checkpoint_path.clone()),
    )?;

    let shared: Shared = Arc::new(Mutex::new(Map::new()));
    {
        let (s2, out) = (shared.clone(), cfg.output_filename.clone());
        let _ = ctrlc::set_handler(move || {
            emergency_shutdown(&s2, &out);
            std::process::exit(0);
        });
    }

    println!("Reddit Fashion Scraper");
    println!("Press Ctrl+C to save and exit.");
    let Some((client, mut budget)) = create_reddit_client(&cfg) else {
        return Ok(0);
    };
    let targets: Vec<String> = targets
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    if targets.is_empty() {
        println!(
            "Error: No target subreddits loaded from {}.",
            cfg.target_subreddits_path.display()
        );
        return Ok(0);
    }
    if queries.is_empty() {
        println!(
            "Error: No search queries loaded from {}.",
            cfg.search_queries_path.display()
        );
        return Ok(0);
    }
    std::fs::create_dir_all(&cfg.output_dir)?;
    *shared.lock().unwrap() = read_existing_data(&cfg.output_filename);

    let result = scrape_all(
        &client,
        &mut budget,
        &store,
        &shared,
        &targets,
        &queries,
        &cfg,
        full,
    );
    match result {
        Ok(()) => Ok(0),
        Err(e) => {
            println!("\n\nCRITICAL ERROR: {e}");
            println!("Attempting to save data...");
            let snap = shared.lock().unwrap().clone();
            if !snap.is_empty() {
                if write_scrape_data(&snap, &cfg.output_filename, "crash") {
                    println!("Data saved successfully!");
                } else {
                    println!("Save failed. Check emergency_save_*.json files.");
                }
            }
            eprintln!("{e:?}");
            Ok(1)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scrape_all(
    client: &RedditClient,
    budget: &mut RequestBudget,
    store: &CheckpointStore,
    shared: &Shared,
    targets: &[String],
    queries: &[(String, String)],
    cfg: &ScraperConfig,
    full: bool,
) -> Result<()> {
    for name in targets {
        println!("\n--- Scraping r/{name} ---");
        match client.subreddit_id(name) {
            Ok(_) => {}
            Err(e @ (ApiError::Redirect(_) | ApiError::Forbidden | ApiError::Status(_))) => {
                println!("  [!] Skipping r/{name}: {e}");
                continue;
            }
            Err(e) => return Err(anyhow::anyhow!("{e}")),
        }
        let mut known: HashSet<String> = {
            let mut g = shared.lock().unwrap();
            let posts = g.entry(name.clone()).or_insert_with(|| json!([]));
            let mut ids = HashSet::new();
            for p in posts.as_array().cloned().unwrap_or_default() {
                match p.get("post_id").and_then(Value::as_str) {
                    Some(id) => {
                        ids.insert(id.to_string());
                    }
                    None => return Err(anyhow::anyhow!("KeyError: 'post_id'")),
                }
            }
            ids
        };
        let mut new_posts = 0usize;
        for (qname, qstring) in queries {
            println!("\n  [Query: {qname}]");
            for sub in client.search(name, qstring, "top", TIME_FILTER, None) {
                let sub = sub.map_err(|e| anyhow::anyhow!("{e}"))?;
                let fullname = sub.fullname();
                if store.should_skip(name, &fullname, full)? {
                    continue;
                }
                if !budget.wait_turn_real() {
                    println!(
                        "Daily request budget exhausted ({}). Stopping scrape.",
                        budget.daily_max
                    );
                    let snap = shared.lock().unwrap().clone();
                    write_scrape_data(&snap, &cfg.output_filename, "budget");
                    return Ok(());
                }
                if known.contains(sub.id()) || sub.score() < MIN_POST_SCORE {
                    continue;
                }
                let title = sub.data["title"].as_str().unwrap_or("");
                println!(
                    "  [+] Processing: {}... (Score: {})",
                    crate::util::head_chars(title, 60),
                    crate::pyjson::py_str(&sub.data["score"])
                );
                new_posts += 1;
                let mut post = json!({
                    "post_id": sub.data["id"],
                    "title": sub.data["title"],
                    "score": sub.data["score"],
                    "url": format!("https://reddit.com{}", sub.data["permalink"].as_str().unwrap_or("")),
                    "flair": sub.data["link_flair_text"],
                    "selftext": sub.data["selftext"],
                    "comments": [],
                });
                let mut saved = 0usize;
                for c in client.comments(sub.id(), "top")? {
                    if c.score.as_f64().unwrap_or(0.0) >= MIN_COMMENT_SCORE {
                        post["comments"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"comment_id": c.id, "body": c.body, "score": c.score}));
                        saved += 1;
                    }
                }
                println!("      -> Saved {saved} comments.");
                shared
                    .lock()
                    .unwrap()
                    .get_mut(name)
                    .and_then(Value::as_array_mut)
                    .unwrap()
                    .push(post);
                known.insert(sub.id().to_string());
            }
        }
        let (n_saved, last) = {
            let g = shared.lock().unwrap();
            let posts = g[name].as_array().unwrap();
            (posts.len(), posts.last().cloned())
        };
        println!("\n--- Finished r/{name}: Found {new_posts} new posts. Total: {n_saved} ---");
        save_checkpoint(store, name, last.as_ref(), full)?;
        let snap = shared.lock().unwrap().clone();
        write_scrape_data(&snap, &cfg.output_filename, "auto");
    }
    let snap = shared.lock().unwrap().clone();
    write_scrape_data(&snap, &cfg.output_filename, "final");
    println!(
        "\nSCRAPING COMPLETE: Saved {} posts from {} subreddits to {}",
        total_posts(&snap),
        snap.len(),
        cfg.output_filename.display()
    );
    Ok(())
}

/// Record the subreddit checkpoint from the last saved post's `post_id` (no-op on `--full`).
fn save_checkpoint(
    store: &CheckpointStore,
    name: &str,
    last: Option<&Value>,
    full: bool,
) -> Result<()> {
    if let (Some(last), false) = (last, full) {
        // Deliberate fix over the Python original (`scrape_malefashion.py:328-331`), which looked only
        // at `fullname`/`id`: saved posts carry `post_id`, so no checkpoint was ever written and resume
        // never skipped anything. `fullname`/`id` are still read for older post shapes.
        let fnm = ["post_id", "fullname", "id"]
            .iter()
            .filter_map(|k| last.get(*k))
            .find(|v| crate::pyjson::truthy(v))
            .map(crate::pyjson::py_str)
            .unwrap_or_default();
        if !fnm.is_empty() {
            store.set(
                name,
                &if fnm.starts_with("t3_") {
                    fnm
                } else {
                    format!("t3_{fnm}")
                },
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    /// Regression: posts carry `post_id` (not `id`/`fullname`), so the checkpoint was never written
    /// and a resumed scrape never skipped an already-seen post.
    #[test]
    fn checkpoint_from_saved_post_skips_it_on_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let store = CheckpointStore::new(&tmp.path().join("cp.sqlite")).unwrap();
        let post = json!({"post_id": "abc123", "title": "t", "comments": []});
        save_checkpoint(&store, "mfa", Some(&post), false).unwrap();
        // A later batch that includes the same post (fullname t3_abc123) skips it.
        assert!(store.should_skip("mfa", "t3_abc123", false).unwrap());
        assert!(!store.should_skip("mfa", "t3_abc124", false).unwrap());
        // `--full` still records nothing.
        let store2 = CheckpointStore::new(&tmp.path().join("cp2.sqlite")).unwrap();
        save_checkpoint(&store2, "mfa", Some(&post), true).unwrap();
        assert!(store2.get("mfa").unwrap().is_none());
    }

    #[test]
    fn checkpoint_still_reads_legacy_id_and_fullname() {
        let tmp = tempfile::tempdir().unwrap();
        let store = CheckpointStore::new(&tmp.path().join("cp.sqlite")).unwrap();
        save_checkpoint(&store, "a", Some(&json!({"id": "xyz"})), false).unwrap();
        assert_eq!(store.get("a").unwrap().unwrap().last_fullname, "t3_xyz");
        save_checkpoint(&store, "b", Some(&json!({"fullname": "t3_qqq"})), false).unwrap();
        assert_eq!(store.get("b").unwrap().unwrap().last_fullname, "t3_qqq");
    }
}
