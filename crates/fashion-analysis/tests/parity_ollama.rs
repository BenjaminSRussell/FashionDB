mod common;
use common::*;
use fashion_analysis::extractor::{self, GenError, Generator, TempState};
use fashion_analysis::ollama::*;
use regex::Regex;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------- fake Ollama server

struct Fake {
    url: String,
    log: Arc<Mutex<Vec<Value>>>,
    queue: Arc<Mutex<VecDeque<Value>>>,
}

impl Fake {
    fn start() -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let log = Arc::new(Mutex::new(vec![]));
        let queue: Arc<Mutex<VecDeque<Value>>> = Arc::new(Mutex::new(VecDeque::new()));
        let (log2, q2) = (log.clone(), queue.clone());
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut rd = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                rd.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut len = 0usize;
                loop {
                    line.clear();
                    rd.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; len];
                rd.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                log2.lock()
                    .unwrap()
                    .push(json!({"path": path, "body": body.clone()}));
                let item = q2.lock().unwrap().pop_front().unwrap_or(json!("{}"));
                let (status, payload) = match &item {
                    Value::Object(o) if o.contains_key("status") => {
                        (o["status"].as_u64().unwrap(), json!({"error": "fail"}))
                    }
                    c => (
                        200,
                        json!({"model": body["model"], "created_at": "2026-01-01T00:00:00Z", "message": {"role": "assistant", "content": c}, "done": true}),
                    ),
                };
                let p = payload.to_string();
                write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{p}", p.len()).unwrap();
            }
        });
        Fake { url, log, queue }
    }
    fn set(&self, items: &Value) {
        self.log.lock().unwrap().clear();
        *self.queue.lock().unwrap() = items.as_array().unwrap().iter().cloned().collect();
    }
    fn requests(&self) -> Value {
        Value::Array(self.log.lock().unwrap().clone())
    }
    fn backend(&self) -> OllamaHttp {
        OllamaHttp {
            base_url: self.url.clone(),
            temperature: 0.1,
        }
    }
}

fn arr(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

// ---------------------------------------------------------------- pure helpers

#[test]
fn format_schema_is_the_pydantic_schema() {
    let g = gold("ollama.json");
    let ours: Value = serde_json::from_str(MODEL_FORMAT_SCHEMA).unwrap();
    assert_eq!(ours, g["format_schema"]);
}

#[test]
fn ollama_helpers_match_python() {
    let g = gold("ollama.json");
    for t in arr(&g["helpers"]["clean_text_block"]) {
        assert_eq!(
            clean_text_block(s(&t[0]), t[1].as_u64().unwrap() as usize),
            s(&t[2])
        );
    }
    for t in arr(&g["helpers"]["hash_sha1"]) {
        assert_eq!(hash_sha1(s(&t[0])), s(&t[1]));
    }
    for t in arr(&g["helpers"]["build_rule_id"]) {
        assert_eq!(build_rule_id(s(&t[0]), s(&t[1])), s(&t[2]));
    }
    for t in arr(&g["helpers"]["select_top_comments"]) {
        let got = select_top_comments(arr(&t[0]), t[1].as_u64().unwrap() as usize);
        match got {
            Ok(v) => assert_eq!(Value::Array(v), t[2], "{t}"),
            Err(e) => panic!("{t}: {e}"),
        }
    }
}

#[test]
fn compose_prompt_and_prompt_ids_match_python() {
    let g = gold("ollama.json");
    let cfg = AppConfig::default();
    for t in arr(&g["prompts"]) {
        assert_eq!(
            compose_prompt(&t[0], &cfg).unwrap(),
            s(&t[1]),
            "post {}",
            t[0]["post_id"]
        );
    }
    for t in arr(&g["prompt_ids"]) {
        let mut ids: Vec<String> = collect_prompt_ids(&t[0]).into_iter().collect();
        ids.sort();
        assert_eq!(json!(ids), t[1]);
    }
}

#[test]
fn model_validation_matches_pydantic() {
    let g = gold("ollama.json");
    let mut n_ok = 0;
    for (name, c) in g["validate_raw"].as_object().unwrap() {
        let r = ModelRuleDigest::from_json_str(s(&c["raw"]));
        if c["ok"].as_bool().unwrap() {
            n_ok += 1;
            let d = r.unwrap_or_else(|e| panic!("{name}: expected valid, got {e}"));
            assert_close(&serde_json::to_value(&d).unwrap(), &c["dump"], name);
        } else {
            assert!(r.is_err(), "{name}: expected ValidationError");
        }
    }
    assert!(n_ok > 10);
}

#[test]
fn model_digest_to_stored_matches_python() {
    let g = gold("ollama.json");
    for c in arr(&g["stored"]) {
        let md =
            ModelRuleDigest::from_json_str(&serde_json::to_string(&c["model_digest"]).unwrap())
                .unwrap();
        let mut d = model_digest_to_stored(&md, &c["post"], s(&c["post_id"])).unwrap();
        assign_rule_ids(&mut d);
        let mut got = serde_json::to_value(&d).unwrap();
        got["extracted_at"] = json!("<TS>");
        assert_close(&got, &c["stored"], &format!("post {}", c["post_id"]));
    }
}

#[test]
fn timestamp_format() {
    let ts = current_iso_timestamp();
    assert!(
        Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\+00:00$")
            .unwrap()
            .is_match(&ts),
        "{ts}"
    );
}

// ---------------------------------------------------------------- HTTP against the fake server

#[test]
fn chat_request_and_retries_match_python() {
    let g = gold("ollama.json");
    let fake = Fake::start();
    let b = fake.backend();
    let c = &g["chat"]["call"];
    fake.set(&json!(["R1"]));
    assert_eq!(
        b.chat(s(&c["model"]), s(&c["prompt"])).unwrap(),
        s(&c["response"])
    );
    assert_eq!(
        fake.requests(),
        c["requests"],
        "request body sent to /api/chat"
    );

    let r = &g["chat"]["retries_ok"];
    fake.set(&json!(["not json", "{\"rules\":[{\"text\":\"t\",\"rule_type\":\"trend\",\"categories\":[\"fit\"],\"confidence\":5}]}", g["validate_raw"]["full"]["raw"]]));
    let mut err = Vec::new();
    let got = validate_with_retries(&b, "m", "P", 2, &mut err)
        .unwrap()
        .unwrap();
    assert_close(
        &serde_json::to_value(&got).unwrap(),
        &r["result"],
        "retry result",
    );
    assert_eq!(fake.requests(), r["requests"]);
    assert_eq!(String::from_utf8(err).unwrap().lines().count(), 2);

    let r = &g["chat"]["retries_fail"];
    fake.set(&json!(["bad", "bad2"]));
    assert!(validate_with_retries(&b, "m", "P", 1, &mut Vec::new())
        .unwrap()
        .is_none());
    assert_eq!(fake.requests(), r["requests"]);

    fake.set(&json!([{"status": 500}]));
    assert!(b.chat("m", "p").is_err());
}

fn ts_norm(s: &str) -> String {
    Regex::new(r#""extracted_at": "[^"]*""#)
        .unwrap()
        .replace_all(s, "\"extracted_at\": \"<TS>\"")
        .into_owned()
}

#[test]
fn full_cli_run_matches_python() {
    let g = gold("ollama.json");
    let fake = Fake::start();
    let b = fake.backend();
    let td = tempfile::tempdir().unwrap();
    let out_path = td.path().join("rules.jsonl");
    for label in ["fresh", "resume"] {
        let run = &g["main_runs"][label];
        if label == "resume" {
            std::fs::write(&out_path, s(&g["main_runs"]["fresh"]["out"])).unwrap();
        }
        fake.set(&run["responses"]);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let cfg = AppConfig::default();
        let rc = run_cli(
            &fix("ollama_posts.json"),
            &out_path,
            "test-model",
            &b,
            &cfg,
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(rc, 0, "{label}");
        assert_eq!(
            norm(&String::from_utf8(out).unwrap(), &[td.path()]),
            s(&run["stdout"]),
            "{label} stdout"
        );
        assert_eq!(
            ts_norm(&std::fs::read_to_string(&out_path).unwrap()),
            s(&run["out"]),
            "{label} jsonl bytes"
        );
        assert_eq!(fake.requests(), run["requests"], "{label} requests");
        assert_eq!(
            !err.is_empty(),
            run["stderr_lines"].as_bool().unwrap(),
            "{label} stderr"
        );
        if label == "fresh" {
            // every line is valid JSON with Python-style separators
            for l in std::fs::read_to_string(&out_path).unwrap().lines() {
                serde_json::from_str::<Value>(l).unwrap();
            }
        }
    }
    // failure exits
    for (name, queue, input) in [
        (
            "ping_fail",
            json!([{"status": 500}]),
            fix("ollama_posts.json"),
        ),
        ("bad_input", json!(["pong"]), fix("invalid.json")),
        ("input_not_list", json!(["pong"]), fix("reddit_nested.json")),
    ] {
        fake.set(&queue);
        let rc = run_cli(
            &input,
            &td.path().join("never.jsonl"),
            "m",
            &b,
            &AppConfig::default(),
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(rc, 1, "{name}");
        assert_eq!(g[name]["exc"], json!("SystemExit(1)"));
    }
    // server unreachable
    let dead = OllamaHttp {
        base_url: "http://127.0.0.1:1".into(),
        temperature: 0.1,
    };
    assert_eq!(
        run_cli(
            &fix("ollama_posts.json"),
            &td.path().join("never.jsonl"),
            "m",
            &dead,
            &AppConfig::default(),
            &mut Vec::new(),
            &mut Vec::new()
        )
        .unwrap(),
        1
    );
}

// ---------------------------------------------------------------- fashion_rule_extractor

#[test]
fn extractor_prompts_and_json_recovery_match_python() {
    let g = gold("extractor.json");
    assert_eq!(extractor::SYSTEM_PROMPT, s(&g["system_prompt"]));
    for t in arr(&g["prompts"]) {
        assert_eq!(
            extractor::create_extraction_prompt(&t[0]),
            s(&t[1]),
            "{}",
            t[0]
        );
    }
    for t in arr(&g["extract_json"]) {
        let got = extractor::extract_json_from_response(s(&t[0])).unwrap_or(Value::Null);
        assert_eq!(got, t[1], "{:?}", t[0]);
    }
}

struct FakeGen {
    outputs: Value,
    calls: RefCell<Vec<Value>>,
    accepts: Option<Vec<&'static str>>,
}
impl Generator for FakeGen {
    fn generate(
        &self,
        prompt: &str,
        max_tokens: usize,
        kwarg: Option<(&str, f64)>,
    ) -> Result<String, GenError> {
        let mut kw = serde_json::Map::new();
        if let Some((k, v)) = kwarg {
            if let Some(acc) = &self.accepts {
                if !acc.contains(&k) {
                    return Err(GenError::Type(format!("unexpected keyword: {k}")));
                }
            }
            kw.insert(k.into(), json!(v));
        }
        self.calls
            .borrow_mut()
            .push(json!({"max_tokens": max_tokens, "verbose": false, "kwargs": kw}));
        for (k, v) in self.outputs.as_object().unwrap() {
            if prompt.contains(&format!("Title: title {k}\n")) {
                if s(v) == "RAISE" {
                    return Err(GenError::Other("boom".into()));
                }
                return Ok(s(v).to_string());
            }
        }
        Ok("{}".into())
    }
}

#[test]
fn extraction_loop_and_save_match_python() {
    let g = gold("extractor.json");
    let r = &g["run_full"];
    let fake_outputs = json!({
        "p1": "{\"has_fashion_rule\": true, \"rules\": [\"Never wear white socks\"], \"category\": \"formality\", \"confidence\": \"high\"}",
        "p2": "{\"has_fashion_rule\": false}", "p3": "garbage", "p4": "RAISE",
        "p5": "{\"has_fashion_rule\": true, \"rules\": [\"r\"], \"category\": \"fit\"}",
        "p6": "{\"has_fashion_rule\": true, \"rules\": [], \"category\": \"fit\", \"confidence\": \"low\"}",
        "p7": "{\"has_fashion_rule\": true, \"rules\": [\"r2\"], \"category\": \"color\", \"confidence\": \"high\"}",
        "p8": "{\"has_fashion_rule\": true, \"rules\": [\"r8\"], \"category\": \"fit\", \"confidence\": \"medium\"}"});
    let gen = FakeGen {
        outputs: fake_outputs.clone(),
        calls: RefCell::new(vec![]),
        accepts: None,
    };
    let td = tempfile::tempdir().unwrap();
    let mut cfg = extractor::Config {
        batch_size: 3,
        output_path: td.path().join("res.json"),
        ..Default::default()
    };
    assert_eq!(json!(cfg.model_name), r["config"]["model_name"]);
    let mut state = TempState::default();
    let mut out = Vec::new();
    let results =
        extractor::run_full_extraction(&gen, &mut state, arr(&r["posts"]), &cfg, &mut out).unwrap();
    assert_eq!(Value::Array(results.clone()), r["results"]);
    assert_eq!(String::from_utf8(out).unwrap(), s(&r["stdout"]));
    assert_eq!(Value::Array(gen.calls.borrow().clone()), r["calls"]);
    let mut out = Vec::new();
    extractor::save_results(&results, &cfg, &mut out).unwrap();
    assert_eq!(
        norm(&String::from_utf8(out).unwrap(), &[td.path()]),
        s(&r["save_stdout"])
    );
    assert_eq!(
        std::fs::read_to_string(&cfg.output_path).unwrap(),
        s(&r["saved"])
    );

    // 101 posts: periodic stats line
    cfg.batch_size = 50;
    let gen = FakeGen {
        outputs: fake_outputs,
        calls: RefCell::new(vec![]),
        accepts: None,
    };
    let mut out = Vec::new();
    extractor::run_full_extraction(
        &gen,
        &mut TempState::default(),
        arr(&g["run_many"]["posts"]),
        &cfg,
        &mut out,
    )
    .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), s(&g["run_many"]["stdout"]));
}

struct SeenGen {
    accepts: Vec<String>,
    seen: RefCell<Vec<Vec<String>>>,
}
impl Generator for SeenGen {
    fn generate(
        &self,
        _p: &str,
        _m: usize,
        kwarg: Option<(&str, f64)>,
    ) -> Result<String, GenError> {
        self.seen
            .borrow_mut()
            .push(kwarg.iter().map(|(k, _)| k.to_string()).collect());
        if let Some((k, _)) = kwarg {
            if !self.accepts.iter().any(|a| a == k) {
                return Err(GenError::Type(format!("unexpected keyword: {k}")));
            }
        }
        Ok(format!("out{}", self.seen.borrow().len()))
    }
}

#[test]
fn temperature_kwarg_fallback_matches_python() {
    let g = gold("extractor.json");
    for (name, c) in g["temperature"].as_object().unwrap() {
        let gen = SeenGen {
            accepts: arr(&c["accepts"])
                .iter()
                .map(|a| s(a).to_string())
                .collect(),
            seen: RefCell::new(vec![]),
        };
        let mut st = TempState::default();
        let outs: Vec<String> = (0..3)
            .map(|_| extractor::generate_with_temperature(&gen, &mut st, "p", 8, 0.3).unwrap())
            .collect();
        assert_eq!(json!(outs), c["outs"], "{name}");
        assert_eq!(
            json!(gen.seen.into_inner()),
            c["seen"],
            "{name}: kwargs seen per attempt"
        );
        assert_eq!(
            st.warnings.len() as u64,
            c["warnings"].as_u64().unwrap(),
            "{name}"
        );
        assert_eq!(
            st.fallback_logged,
            c["fallback_logged"].as_bool().unwrap(),
            "{name}"
        );
        let cache: Value = st
            .cache
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        assert_eq!(cache, c["cache"], "{name}");
    }
}
