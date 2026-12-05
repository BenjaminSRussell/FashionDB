//! Shared helpers for the parity tests: normalisation (mirrors `parity/fashiondb/gen_golden.py`),
//! SQLite/Parquet dumps, a scripted fake HTTP server (mirrors `parity/fashiondb/fakeserver.py`) and a
//! tolerant JSON comparison (floats within 1e-9).
#![allow(dead_code)]

use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub fn parity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parity/fashiondb")
}

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

// ------------------------------------------------------------------ normalisation
pub fn norm(text: &str, wd: &Path, stdout: bool) -> String {
    let w = wd.to_string_lossy().to_string();
    let mut variants = vec![w.clone(), w.replace('\\', "/"), w.replace('\\', "\\\\")];
    variants.sort_by_key(|v| std::cmp::Reverse(v.len()));
    variants.dedup();
    let mut t = text.to_string();
    for v in variants {
        if !v.is_empty() {
            t = t.replace(&v, "<WD>");
        }
    }
    if stdout {
        t = t.replace('\\', "/");
    }
    let t = Regex::new(r"127\.0\.0\.1:\d+")
        .unwrap()
        .replace_all(&t, "<HOST>")
        .to_string();
    let t = Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:\+00:00|Z)?")
        .unwrap()
        .replace_all(&t, "<TS>")
        .to_string();
    let t = Regex::new(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d")
        .unwrap()
        .replace_all(&t, "<TS>")
        .to_string();
    let t = Regex::new(r"\[\d\d:\d\d:\d\d\]")
        .unwrap()
        .replace_all(&t, "[<T>]")
        .to_string();
    let t = Regex::new(r#""seconds": [-+0-9.eE]+"#)
        .unwrap()
        .replace_all(&t, "\"seconds\": 0")
        .to_string();
    let t = Regex::new(r"\d{8}_\d{6}")
        .unwrap()
        .replace_all(&t, "<TS8>")
        .to_string();
    t.replace("\r\n", "\n")
}

fn jnorm(v: Value) -> Value {
    match v {
        Value::String(s) => {
            let s = Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:\+00:00|Z)?")
                .unwrap()
                .replace_all(&s, "<TS>")
                .to_string();
            Value::String(
                Regex::new(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d")
                    .unwrap()
                    .replace_all(&s, "<TS>")
                    .to_string(),
            )
        }
        Value::Array(a) => Value::Array(a.into_iter().map(jnorm).collect()),
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (k, jnorm(v))).collect()),
        o => o,
    }
}

// ------------------------------------------------------------------ comparison
/// Compare JSON values; numbers within 1e-9 (relative for large values); returns a path-annotated diff.
pub fn json_close(a: &Value, b: &Value, path: &str) -> Result<(), String> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            if (x - y).abs() <= 1e-9 * y.abs().max(1.0) || (x.is_nan() && y.is_nan()) {
                Ok(())
            } else {
                Err(format!("{path}: {x} != {y}"))
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Err(format!("{path}: array length {} != {}", x.len(), y.len()));
            }
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                json_close(p, q, &format!("{path}[{i}]"))?;
            }
            Ok(())
        }
        (Value::Object(x), Value::Object(y)) => {
            let mut kx: Vec<_> = x.keys().collect();
            let mut ky: Vec<_> = y.keys().collect();
            kx.sort();
            ky.sort();
            if kx != ky {
                return Err(format!("{path}: keys {kx:?} != {ky:?}"));
            }
            for (k, v) in x {
                json_close(v, &y[k], &format!("{path}.{k}"))?;
            }
            Ok(())
        }
        _ if a == b => Ok(()),
        _ => Err(format!("{path}: {a} != {b}")),
    }
}

// ------------------------------------------------------------------ sqlite dump
pub fn dump_sqlite(path: &Path) -> Value {
    let conn = rusqlite::Connection::open(path).unwrap();
    let names: Vec<String> = conn
        .prepare("select name from sqlite_master where type='table' order by name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut schema = Map::new();
    let mut rows = Map::new();
    for n in names {
        if n.starts_with("sqlite_") || n.starts_with("rules_fts") {
            continue;
        }
        let sql: String = conn
            .query_row("select sql from sqlite_master where name=?", [&n], |r| {
                r.get(0)
            })
            .unwrap();
        schema.insert(
            n.clone(),
            json!(sql.split_whitespace().collect::<Vec<_>>().join(" ")),
        );
        let cols: Vec<String> = conn
            .prepare(&format!("pragma table_info({n})"))
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let mut stmt = conn
            .prepare(&format!("select * from {n} order by rowid"))
            .unwrap();
        let mut q = stmt.query([]).unwrap();
        let mut out = Vec::new();
        while let Some(r) = q.next().unwrap() {
            let mut row = Vec::new();
            for (i, c) in cols.iter().enumerate() {
                use rusqlite::types::ValueRef::*;
                row.push(match r.get_ref(i).unwrap() {
                    Null => Value::Null,
                    Integer(i) => json!(i),
                    Real(f) => json!(f),
                    Text(t) => {
                        let s = String::from_utf8_lossy(t).to_string();
                        json!(if c == "path" { s.replace('\\', "/") } else { s })
                    }
                    Blob(b) => {
                        if c == "vector" {
                            Value::Array(
                                b.as_chunks::<4>()
                                    .0
                                    .iter()
                                    .map(|x| json!(f32::from_le_bytes(*x) as f64))
                                    .collect(),
                            )
                        } else {
                            json!(b.iter().map(|x| format!("{x:02x}")).collect::<String>())
                        }
                    }
                });
            }
            out.push(Value::Array(row));
        }
        rows.insert(n, json!({"columns": cols, "rows": out}));
    }
    jnorm(json!({"schema": schema, "rows": rows}))
}

// ------------------------------------------------------------------ fake http server
pub struct FakeServer {
    pub base: String,
    pub log: Arc<Mutex<Vec<String>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

fn canon_query(mut pairs: Vec<(String, String)>) -> String {
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn canon_json(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<_, _> =
                m.iter().map(|(k, v)| (k.clone(), canon_json(v))).collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(canon_json).collect()),
        o => o.clone(),
    }
}

fn b64decode(s: &str) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        acc = (acc << 6) | T.iter().position(|t| *t == c).unwrap_or(0) as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

impl FakeServer {
    pub fn start(scenario: &str) -> FakeServer {
        let dir = parity_dir().join("http").join(scenario);
        let routes: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(dir.join("routes.json")).unwrap())
                .unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!(
            "http://127.0.0.1:{}",
            server.server_addr().to_ip().unwrap().port()
        );
        let log = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (l2, s2) = (log.clone(), stop.clone());
        let handle = std::thread::spawn(move || {
            while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok(Some(mut req)) = server.recv_timeout(std::time::Duration::from_millis(50))
                else {
                    continue;
                };
                let mut body = Vec::new();
                let _ = std::io::Read::read_to_end(req.as_reader(), &mut body);
                let hdr = |name: &str| -> String {
                    req.headers()
                        .iter()
                        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                        .map(|h| h.value.as_str().to_string())
                        .unwrap_or_default()
                };
                let url = format!("http://x{}", req.url());
                let parsed = url::Url::parse(&url).unwrap();
                let pairs: Vec<(String, String)> = parsed
                    .query_pairs()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                let q = canon_query(pairs.clone());
                let auth = hdr("Authorization");
                let auth = if auth.to_lowercase().starts_with("basic ") {
                    format!("basic:{}", b64decode(&auth[6..]))
                } else if auth.to_lowercase().starts_with("bearer ") {
                    format!("bearer:{}", &auth[7..])
                } else {
                    auth
                };
                let ctype = hdr("Content-Type");
                let b = if body.is_empty() {
                    String::new()
                } else if ctype.contains("json") {
                    serde_json::to_string(&canon_json(&serde_json::from_slice(&body).unwrap()))
                        .unwrap()
                } else if ctype.contains("x-www-form-urlencoded") {
                    canon_query(
                        url::form_urlencoded::parse(&body)
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .collect(),
                    )
                } else {
                    String::from_utf8_lossy(&body).to_string()
                };
                let method = req.method().as_str().to_string();
                let path = parsed.path().to_string();
                l2.lock().unwrap().push(format!(
                    "{method} {path}{} ua={} auth={auth} body={b}",
                    if q.is_empty() {
                        String::new()
                    } else {
                        format!("?{q}")
                    },
                    hdr("User-Agent")
                ));
                let route = routes.iter().find(|r| {
                    r["method"] == method.as_str()
                        && r["path"] == path.as_str()
                        && r.get("query").and_then(|q| q.as_object()).is_none_or(|qq| {
                            qq.iter().all(|(k, v)| {
                                pairs
                                    .iter()
                                    .any(|(pk, pv)| pk == k && Some(pv.as_str()) == v.as_str())
                            })
                        })
                });
                match route {
                    Some(r) => {
                        let data = match r.get("body_file") {
                            Some(f) => std::fs::read(dir.join(f.as_str().unwrap())).unwrap(),
                            None => r
                                .get("body")
                                .and_then(|b| b.as_str())
                                .unwrap_or("")
                                .as_bytes()
                                .to_vec(),
                        };
                        let mut resp = tiny_http::Response::from_data(data).with_status_code(
                            r.get("status").and_then(|s| s.as_u64()).unwrap_or(200) as u16,
                        );
                        let ct = r
                            .get("content_type")
                            .and_then(|c| c.as_str())
                            .unwrap_or("text/html; charset=utf-8");
                        resp.add_header(
                            tiny_http::Header::from_bytes(&b"Content-Type"[..], ct.as_bytes())
                                .unwrap(),
                        );
                        if let Some(h) = r.get("headers").and_then(|h| h.as_object()) {
                            for (k, v) in h {
                                resp.add_header(
                                    tiny_http::Header::from_bytes(
                                        k.as_bytes(),
                                        v.as_str().unwrap().as_bytes(),
                                    )
                                    .unwrap(),
                                );
                            }
                        }
                        let _ = req.respond(resp);
                    }
                    None => {
                        let _ = req.respond(tiny_http::Response::empty(404));
                    }
                }
            }
        });
        FakeServer {
            base,
            log,
            stop,
            handle: Some(handle),
        }
    }

    pub fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
