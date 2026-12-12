//! Ports of the original Python tests (`tests/test_*.py`, `beans/test_*.py`) plus Rust-only checks for
//! behaviour the golden harness cannot express (OAuth retries, Ollama backends, rate limiting).

mod common;

use common::*;
use fashiondb::beans::clean::{RuleCleaner, RuleValidationConfig};
use fashiondb::reddit::budget::RequestBudget;
use fashiondb::reddit::checkpoint::CheckpointStore;
use fashiondb::reddit::client::{ApiError, RedditClient};
use fashiondb::reddit::scrape::{create_reddit_client, read_default_section, ScraperConfig};
use fashiondb::{check, db, embeddings, export_parquet, migrate_json};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn fixture(name: &str) -> PathBuf {
    parity_dir().join("fixtures/orig").join(name)
}

// ---------------------------------------------------------------- tests/test_migrate_json.py
#[test]
fn migrate_sample_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::connect(Some(&tmp.path().join("f.db"))).unwrap();
    let sample = fixture("rules_sample.json");
    let n = migrate_json::migrate_file(&conn, &sample, "rules_sample").unwrap();
    assert_eq!(n, 2);
    assert_eq!(db::count_rules(&conn).unwrap(), 2);
    migrate_json::migrate_file(&conn, &sample, "rules_sample").unwrap();
    assert_eq!(
        db::count_rules(&conn).unwrap(),
        2,
        "re-migrate is idempotent by rule_key"
    );
    let claims: Vec<String> = db::export_rules_json(&conn).unwrap()["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["claim"].as_str().unwrap().to_string())
        .collect();
    assert!(claims.contains(&"Never wear white socks with a business suit".to_string()));
}

#[test]
fn beans_fixture_migrates() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::connect(Some(&tmp.path().join("f.db"))).unwrap();
    let n = migrate_json::migrate_file(&conn, &fixture("beans_sample_rules.json"), "beans_sample")
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!(db::count_rules(&conn).unwrap(), 2);
}

// ---------------------------------------------------------------- tests/test_embeddings.py
#[test]
fn embed_and_similar() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("f.db");
    let conn = db::connect(Some(&path)).unwrap();
    conn.execute_batch("BEGIN").unwrap();
    migrate_json::migrate_file(&conn, &fixture("rules_sample.json"), "sample").unwrap();
    conn.execute_batch("COMMIT").unwrap();
    drop(conn);
    assert_eq!(embeddings::embed_rules_from_db(Some(&path)).unwrap(), 2);
    let conn = db::connect(Some(&path)).unwrap();
    let emb = embeddings::HashEmbedder {
        backend: "hash".into(),
    };
    let hits =
        embeddings::similar(&conn, &emb, "white socks business suit", "rule", 2, None).unwrap();
    assert!(!hits.is_empty() && hits[0].score > 0.0);
}

/// Ollama embedding backend against a local fake server (no real model involved).
#[test]
fn ollama_embedder_via_fake_server() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let h = std::thread::spawn(move || {
        let mut req = server
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let mut body = String::new();
        std::io::Read::read_to_string(req.as_reader(), &mut body).unwrap();
        let mut r = tiny_http::Response::from_string(r#"{"embedding": [3.0, 4.0]}"#);
        r.add_header(
            tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap(),
        );
        let url = req.url().to_string();
        req.respond(r).unwrap();
        (url, serde_json::from_str::<Value>(&body).unwrap())
    });
    let e = embeddings::OllamaEmbedder {
        base_url: base,
        model: "nomic".into(),
    };
    let (name, v) = embeddings::Embedder::embed(&e, "white socks", None, 64).unwrap();
    assert_eq!(name, "ollama-nomic");
    assert!(
        (v[0] - 0.6).abs() < 1e-12 && (v[1] - 0.8).abs() < 1e-12,
        "L2 normalised"
    );
    let (url, body) = h.join().unwrap();
    assert_eq!(url, "/api/embeddings");
    assert_eq!(body, json!({"model": "nomic", "prompt": "white socks"}));
}

// ---------------------------------------------------------------- tests/test_export_parquet.py
#[test]
fn export_parquet_rows_and_columns() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("rules.parquet");
    assert_eq!(
        export_parquet::run(&fixture("rules_sample.json"), &out).unwrap(),
        0
    );
    let v = export_parquet::read_parquet_values(&out).unwrap();
    assert_eq!(v["rows"].as_array().unwrap().len(), 2);
    assert!(v["schema"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c[0] == "category"));
}

// ---------------------------------------------------------------- tests/test_fashiondb_check.py
#[test]
fn check_passes_ok_wardrobe_and_fails_on_violation() {
    let tmp = tempfile::tempdir().unwrap();
    let report = tmp.path().join("r.json");
    assert_eq!(
        check::run(
            &fixture("wardrobe_ok.csv"),
            &fixture("rules.db"),
            Some(&report)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        serde_json::from_str::<Value>(&std::fs::read_to_string(&report).unwrap()).unwrap()["ok"],
        json!(true)
    );
    assert_eq!(
        check::run(
            &fixture("wardrobe_bad.csv"),
            &fixture("rules_sample.json"),
            Some(&report)
        )
        .unwrap(),
        1
    );
    let data: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    assert_eq!(data["ok"], json!(false));
    assert!(!data["violations"].as_array().unwrap().is_empty());
}

// ---------------------------------------------------------------- tests/test_request_budget.py
#[test]
fn daily_max_exhausted_with_fake_clock() {
    let mut sleeps: Vec<f64> = Vec::new();
    let mut b = RequestBudget::new(1000.0, 3);
    for _ in 0..3 {
        assert!(b.wait_turn(None, &mut |s| sleeps.push(s)));
    }
    assert!(b.exhausted);
    assert!(!b.wait_turn(None, &mut |s| sleeps.push(s)));
    assert_eq!(b.remaining_today(), 0);
}

#[test]
fn rpm_paces_requests() {
    let mut sleeps: Vec<f64> = Vec::new();
    let mut b = RequestBudget::new(2.0, 10);
    for _ in 0..3 {
        assert!(b.wait_turn(Some(1000.0), &mut |s| sleeps.push(s)));
    }
    assert!(!sleeps.is_empty());
}

// ---------------------------------------------------------------- tests/test_scrape_checkpoint.py
#[test]
fn checkpoint_skips_seen() {
    let tmp = tempfile::tempdir().unwrap();
    let store = CheckpointStore::new(&tmp.path().join("cp.sqlite")).unwrap();
    store.set("malefashionadvice", "t3_bbb").unwrap();
    assert!(store
        .should_skip("malefashionadvice", "t3_aaa", false)
        .unwrap());
    assert!(!store
        .should_skip("malefashionadvice", "t3_ccc", false)
        .unwrap());
    assert!(!store
        .should_skip("malefashionadvice", "t3_aaa", true)
        .unwrap());
}

// ---------------------------------------------------------------- beans/test_clean_thresholds.py + test_run_manifest.py
const FIXTURE_TEXT: &str =
    "Always pair a navy blazer with charcoal grey trousers for formal interviews";

#[test]
fn twelve_word_rule_survives_cli_aligned_defaults() {
    assert_eq!(FIXTURE_TEXT.split_whitespace().count(), 12);
    let cleaner = RuleCleaner::new(RuleValidationConfig::new(5, 50, 7));
    let (_, reasons) = cleaner.validate_rule(&json!({"rule_text": FIXTURE_TEXT, "quality_score": 8, "source": "fixture", "category": "color"})).unwrap();
    assert!(
        !reasons
            .iter()
            .any(|r| r.contains("Too long") || r.contains("Too short")),
        "{reasons:?}"
    );
}

#[test]
fn old_max_7_would_reject_fixture() {
    let cleaner = RuleCleaner::new(RuleValidationConfig::new(5, 7, 7));
    let (_, reasons) = cleaner
        .validate_rule(&json!({"rule_text": FIXTURE_TEXT, "quality_score": 8}))
        .unwrap();
    assert!(
        reasons.iter().any(|r| r.contains("Too long")),
        "{reasons:?}"
    );
}

#[test]
fn full_pipeline_config_is_not_max_7() {
    let src = include_str!("../src/beans/run.rs");
    assert!(src.contains("RuleValidationConfig::new(5, 50, 7)"));
    assert!(!src.contains("RuleValidationConfig::new(5, 7,"));
}

#[test]
fn write_run_manifest_creates_file() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("data/run_manifest.json");
    let out = fashiondb::beans::run::write_run_manifest(
        &json!({"status": "ok", "input": "fixture"}),
        p.to_str().unwrap(),
    )
    .unwrap();
    assert!(out.exists());
    let data: Value = serde_json::from_str(&std::fs::read_to_string(out).unwrap()).unwrap();
    assert_eq!(data["status"], "ok");
    assert_eq!(data["input"], "fixture");
}

// ---------------------------------------------------------------- tests/test_oauth_config.py + test_reddit_oauth_config.py
#[test]
fn example_ini_has_refresh_token_not_password() {
    let text = std::fs::read_to_string(repo_root().join("config/config.ini.example")).unwrap();
    assert!(text.contains("refresh_token"));
    assert!(!text.contains("password = YOUR_REDDIT_PASSWORD"));
    let section = read_default_section(&text);
    assert!(section.iter().any(|(k, _)| k == "refresh_token"));
    assert!(section
        .iter()
        .find(|(k, _)| k == "password")
        .is_none_or(|(_, v)| v.trim().is_empty()));
}

fn cfg_in(dir: &Path, ini: &str) -> ScraperConfig {
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/config.ini"), ini).unwrap();
    let mut c = ScraperConfig::from_cwd();
    c.config_path = dir.join("config/config.ini");
    c
}

#[test]
fn password_only_config_fails_fast_without_network() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let server = FakeServer::start("reddit");
    std::env::set_var("FASHIONDB_REDDIT_BASE", &server.base);
    let cfg = cfg_in(tmp.path(), "[DEFAULT]\nclient_id = abc\nclient_secret = def\nusername = u\npassword = p\nuser_agent = FashionDB/1.0 by tester\n");
    assert!(create_reddit_client(&cfg).is_none());
    assert!(
        server.requests().is_empty(),
        "password grant must never reach the network: {:?}",
        server.requests()
    );
}

#[test]
fn refresh_token_builds_client_and_never_sends_password() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let server = FakeServer::start("reddit");
    std::env::set_var("FASHIONDB_REDDIT_BASE", &server.base);
    let cfg = cfg_in(tmp.path(), "[DEFAULT]\nclient_id = abc\nclient_secret = def\nrefresh_token = refresh123\nuser_agent = FashionDB/1.0 by tester\n");
    let (_client, budget) = create_reddit_client(&cfg).expect("client");
    assert_eq!(budget.requests_per_minute, 30.0);
    assert_eq!(budget.daily_max, 2000);
    let log = server.requests();
    assert!(
        log[0].starts_with("POST /api/v1/access_token")
            && log[0].contains("body=grant_type=refresh_token&refresh_token=refresh123"),
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("password")), "{log:?}");
}

// ---------------------------------------------------------------- scripted server for retry behaviour (Rust-only)
struct Script {
    base: String,
    log: Arc<Mutex<Vec<String>>>,
}

/// Serve the given `(status, extra headers, body)` responses in order, one per request.
type Response = (u16, Vec<(&'static str, &'static str)>, String);

fn script_server(responses: Vec<Response>) -> Script {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let l2 = log.clone();
    std::thread::spawn(move || {
        for (status, headers, body) in responses {
            let Ok(Some(req)) = server.recv_timeout(std::time::Duration::from_secs(5)) else {
                return;
            };
            let auth = req
                .headers()
                .iter()
                .find(|h| {
                    h.field
                        .as_str()
                        .as_str()
                        .eq_ignore_ascii_case("authorization")
                })
                .map(|h| h.value.as_str().to_string())
                .unwrap_or_default();
            l2.lock()
                .unwrap()
                .push(format!("{} {} {auth}", req.method(), req.url()));
            let mut r = tiny_http::Response::from_string(body).with_status_code(status);
            r.add_header(
                tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                    .unwrap(),
            );
            for (k, v) in headers {
                r.add_header(tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
            }
            let _ = req.respond(r);
        }
    });
    Script { base, log }
}

fn client_for(base: &str) -> RedditClient {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("FASHIONDB_REDDIT_BASE", base);
    RedditClient::new("abc", "def", "refresh123", "FashionDB/1.0 by tester")
}

#[test]
fn expired_token_is_refreshed_once_on_401() {
    let tok = |t: &str| format!(r#"{{"access_token":"{t}","token_type":"bearer"}}"#);
    let s = script_server(vec![
        (200, vec![], tok("t1")),
        (401, vec![], "{}".into()),
        (200, vec![], tok("t2")),
        (200, vec![], r#"{"name":"tester"}"#.into()),
    ]);
    let c = client_for(&s.base);
    assert_eq!(c.me_name().unwrap(), "tester");
    let log = s.log.lock().unwrap().clone();
    assert!(
        log[1].ends_with("bearer t1") && log[3].ends_with("bearer t2"),
        "{log:?}"
    );
}

#[test]
fn rate_limit_429_is_retried_after_retry_after() {
    let tok = r#"{"access_token":"t1","token_type":"bearer"}"#.to_string();
    let s = script_server(vec![
        (200, vec![], tok),
        (429, vec![("Retry-After", "0")], "{}".into()),
        (200, vec![], r#"{"name":"later"}"#.into()),
    ]);
    let c = client_for(&s.base);
    assert_eq!(c.me_name().unwrap(), "later");
}

#[test]
fn http_statuses_map_like_prawcore() {
    let tok = r#"{"access_token":"t1","token_type":"bearer"}"#.to_string();
    let s = script_server(vec![
        (200, vec![], tok),
        (
            302,
            vec![("Location", "/subreddits/search?q=x")],
            String::new(),
        ),
        (403, vec![], "{}".into()),
        (500, vec![], "{}".into()),
    ]);
    let c = client_for(&s.base);
    assert!(matches!(c.subreddit_id("a"), Err(ApiError::Redirect(p)) if p == "/subreddits/search"));
    assert!(matches!(c.subreddit_id("b"), Err(ApiError::Forbidden)));
    assert!(matches!(c.subreddit_id("c"), Err(ApiError::Status(500))));
}

#[test]
fn failed_token_request_reports_status() {
    let s = script_server(vec![(401, vec![], "{}".into())]);
    let c = client_for(&s.base);
    assert_eq!(
        c.me_name().unwrap_err().to_string(),
        "received 401 HTTP response"
    );
}
