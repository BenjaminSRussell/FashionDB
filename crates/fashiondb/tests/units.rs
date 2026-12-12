//! Unit-level parity: pure functions and injected-model code paths compared with `golden/units.json`
//! (generated from the original Python by `parity/fashiondb/gen_units.py`).

mod common;

use common::*;
use fashiondb::beans::clean::{RuleCleaner, RuleValidationConfig};
use fashiondb::beans::difflib;
use fashiondb::beans::discover::{urljoin, urlparse, DiscoverExtract};
use fashiondb::beans::distill::normalize;
use fashiondb::beans::extract::*;
use fashiondb::beans::scrape;
use fashiondb::beans::validate::Validator;
use fashiondb::reddit::budget::RequestBudget;
use fashiondb::reddit::checkpoint::CheckpointStore;
use fashiondb::{db, embeddings, pyjson};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn units() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(parity_dir().join("golden/units.json"))
            .expect("run gen_golden.py"),
    )
    .unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn close(a: &Value, b: &Value, what: &str) {
    if let Err(e) = json_close(a, b, what) {
        panic!("{e}");
    }
}

#[test]
fn json_dumps_matches_python() {
    for c in units()["json"].as_array().unwrap() {
        let v: Value = serde_json::from_str(s(&c["text"])).unwrap();
        assert_eq!(
            pyjson::dumps(&v, None, true),
            s(&c["compact"]),
            "{}",
            c["text"]
        );
        assert_eq!(pyjson::dumps(&v, None, false), s(&c["compact_utf8"]));
        assert_eq!(pyjson::dumps(&v, Some(2), true), s(&c["i2"]));
        assert_eq!(pyjson::dumps(&v, Some(2), false), s(&c["i2_utf8"]));
        assert_eq!(pyjson::dumps(&v, Some(4), false), s(&c["i4_utf8"]));
    }
}

#[test]
fn float_repr_matches_python() {
    for c in units()["float_repr"].as_array().unwrap() {
        assert_eq!(pyjson::float_repr(c["f"].as_f64().unwrap()), s(&c["repr"]));
    }
}

#[test]
fn difflib_ratio_matches_python() {
    for c in units()["seqmatcher"].as_array().unwrap() {
        let got = difflib::ratio(s(&c["a"]), s(&c["b"]));
        assert!(
            (got - c["ratio"].as_f64().unwrap()).abs() < 1e-12,
            "{} vs {}: {got}",
            c["a"],
            c["b"]
        );
    }
}

#[test]
fn normalize_embed_and_keys_match_python() {
    let u = units();
    for c in u["normalize"].as_array().unwrap() {
        assert_eq!(normalize(s(&c["in"])), s(&c["out"]));
    }
    for c in u["hash_embed"].as_array().unwrap() {
        let v = embeddings::hash_embed(s(&c["text"]), 64);
        close(&json!(v), &c["vec"], "hash_embed");
        let f = embeddings::unpack(&embeddings::pack(&v), 64);
        close(&json!(f), &c["f32"], "f32 round trip");
    }
    for c in u["rule_key"].as_array().unwrap() {
        assert_eq!(
            db::rule_key_for(s(&c["claim"]), c["url"].as_str()),
            s(&c["key"])
        );
    }
}

#[test]
fn extraction_helpers_match_python() {
    let u = units();
    for c in u["extract_json"].as_array().unwrap() {
        let got = extract_json(s(&c["text"])).unwrap_or(Value::Null);
        close(&got, &c["out"], "extract_json");
    }
    for c in u["rule_type"].as_array().unwrap() {
        assert_eq!(determine_rule_type(s(&c["text"])), s(&c["out"]));
    }
    assert_eq!(
        hex(&Sha256::digest(SYSTEM_PROMPT.as_bytes())),
        s(&u["system_prompt_sha"])
    );
    for c in u["prompt"].as_array().unwrap() {
        assert_eq!(create_prompt(s(&c["text"])), s(&c["prompt"]));
    }
    for c in u["transformer"].as_array().unwrap() {
        let ex = TransformerExtractor {
            encoder: BiasedHashEncoder,
        };
        close(
            &json!(ex.extract(s(&c["text"]))),
            &c["rules"],
            "transformer",
        );
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The LLM extractor against a local fake Ollama server serving the recorded model responses.
#[test]
fn llm_extractor_against_fake_ollama_matches_python() {
    for c in units()["llm"].as_array().unwrap() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!(
            "http://127.0.0.1:{}",
            server.server_addr().to_ip().unwrap().port()
        );
        let resp = s(&c["response"]).to_string();
        let handle = std::thread::spawn(move || {
            let mut seen = None;
            if let Ok(Some(mut req)) = server.recv_timeout(std::time::Duration::from_millis(1500)) {
                let mut body = String::new();
                std::io::Read::read_to_string(req.as_reader(), &mut body).unwrap();
                seen = Some((
                    req.url().to_string(),
                    serde_json::from_str::<Value>(&body).unwrap(),
                ));
                let out = serde_json::to_string(&json!({"response": resp})).unwrap();
                let mut r = tiny_http::Response::from_string(out);
                r.add_header(
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                        .unwrap(),
                );
                req.respond(r).unwrap();
            }
            seen
        });
        let ex = LlmExtractor {
            base_url: base,
            model: "m".into(),
        };
        let rules = ex.extract(s(&c["text"]));
        close(&json!(rules), &c["rules"], "llm rules");
        let seen = handle.join().unwrap();
        match c["prompt"].as_str() {
            Some(p) => {
                let (url, body) = seen.expect("request expected");
                assert_eq!(url, "/api/generate");
                assert_eq!(
                    body["prompt"].as_str().unwrap(),
                    p,
                    "prompt must equal the original _create_prompt output"
                );
                assert_eq!(body["options"]["num_predict"], c["max_tokens"]);
            }
            None => assert!(seen.is_none(), "no request expected for short text"),
        }
    }
}

#[test]
fn validator_and_cleaner_match_python() {
    let u = units();
    let v = Validator::new();
    for c in u["validator"].as_array().unwrap() {
        let (ok, err) = v.check(&c["rule"]).unwrap();
        assert_eq!(ok, c["ok"].as_bool().unwrap(), "{}", c["rule"]);
        assert_eq!(err.as_deref(), c["err"].as_str(), "{}", c["rule"]);
    }
    for set in u["cleaner"].as_array().unwrap() {
        let g = |k: &str, d: i64| set["config"].get(k).and_then(Value::as_i64).unwrap_or(d);
        let cl = RuleCleaner::new(RuleValidationConfig::new(
            g("min_word_count", 5),
            g("max_word_count", 50),
            g("min_quality_score", 7),
        ));
        for c in set["results"].as_array().unwrap() {
            let (ok, reasons) = cl.validate_rule(&c["rule"]).unwrap();
            assert_eq!(ok, c["res"]["valid"].as_bool().unwrap(), "{}", c["rule"]);
            assert_eq!(json!(reasons), c["res"]["reasons"], "{}", c["rule"]);
        }
    }
}

#[test]
fn html_helpers_match_python() {
    let u = units();
    for c in u["html_text"].as_array().unwrap() {
        assert_eq!(
            scrape::extract_text(s(&c["html"])),
            s(&c["text"]),
            "{}",
            c["html"]
        );
    }
    for c in u["domain"].as_array().unwrap() {
        assert_eq!(scrape::domain(s(&c["url"])), s(&c["domain"]));
    }
    let de = DiscoverExtract::new(0.0, 80, None);
    for c in u["candidates"].as_array().unwrap() {
        let got: Vec<Value> = de
            .extract_candidates(s(&c["html"]), s(&c["source"]))
            .into_iter()
            .map(|(t, src)| json!({"text": t, "source": src}))
            .collect();
        close(&json!(got), &c["out"], &format!("candidates {}", c["html"]));
    }
    for c in u["urljoin"].as_array().unwrap() {
        let full = urljoin(s(&c["base"]), s(&c["href"]));
        assert_eq!(full, s(&c["full"]), "urljoin({}, {})", c["base"], c["href"]);
        let p = urlparse(&full, "");
        assert_eq!(p.netloc, s(&c["netloc"]));
        assert_eq!(p.path, s(&c["path"]));
    }
}

#[test]
fn discovery_classification_matches_python() {
    let u = units();
    let texts: Vec<String> = u["classify"]["texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| s(t).to_string())
        .collect();
    let de0 = DiscoverExtract::new(0.0, 80, None);
    let de1 = DiscoverExtract::new(0.0, 80, Some(Box::new(BiasedHashEncoder)));
    assert_eq!(
        json!(de0.is_fashion_rule(&texts, 0.55).unwrap()),
        u["classify"]["fallback"]
    );
    assert_eq!(
        json!(de1.is_fashion_rule(&texts, 0.55).unwrap()),
        u["classify"]["hash_model"]
    );
    let cands: Vec<(String, String)> = u["standardize"]["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (s(&c["text"]).to_string(), s(&c["source"]).to_string()))
        .collect();
    close(
        &json!(de0.standardize(&cands).unwrap()),
        &u["standardize"]["fallback"],
        "standardize fallback",
    );
    close(
        &json!(de1.standardize(&cands).unwrap()),
        &u["standardize"]["hash_model"],
        "standardize hash model",
    );
}

#[test]
fn request_budget_matches_python() {
    for sc in units()["budget"].as_array().unwrap() {
        let mut b = RequestBudget::new(sc["rpm"].as_f64().unwrap(), sc["daily"].as_i64().unwrap());
        for call in sc["calls"].as_array().unwrap() {
            let mut sleeps = Vec::new();
            let now = call["now"].as_f64();
            let ok = b.wait_turn(now, &mut |x| sleeps.push(x));
            assert_eq!(ok, call["ok"].as_bool().unwrap(), "{sc} {call}");
            if now.is_some() {
                close(&json!(sleeps), &call["sleeps"], "sleeps");
            }
            assert_eq!(b.remaining_today(), call["remaining"].as_i64().unwrap());
            assert_eq!(b.exhausted, call["exhausted"].as_bool().unwrap());
        }
    }
}

#[test]
fn checkpoint_store_matches_python() {
    let tmp = tempfile::tempdir().unwrap();
    let store = CheckpointStore::new(&tmp.path().join("x").join("cp.sqlite")).unwrap();
    for op in units()["checkpoint"].as_array().unwrap() {
        let o = op["op"].as_array().unwrap();
        let res = match s(&o[0]) {
            "get" => store.get(s(&o[1])).unwrap().map_or(
                Value::Null,
                |c| json!({"subreddit": c.subreddit, "last_fullname": c.last_fullname}),
            ),
            "set" => {
                let c = store.set(s(&o[1]), s(&o[2])).unwrap();
                json!({"subreddit": c.subreddit, "last_fullname": c.last_fullname})
            }
            _ => json!(store
                .should_skip(s(&o[1]), s(&o[2]), o[3].as_bool().unwrap())
                .unwrap()),
        };
        assert_eq!(res, op["res"], "{op}");
    }
}
