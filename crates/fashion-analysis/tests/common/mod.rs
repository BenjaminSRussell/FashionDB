#![allow(dead_code)]
//! Shared helpers for the parity tests. Goldens are produced by
//! `parity/analysis/gen_golden.py` running the original Python.
//!
//! Normalisation (documented): paths -> `<TMP>` with `/` separators; JSON compared as parsed
//! values with floats within 1e-9 (key order ignored); CSV / JSONL / text outputs byte-exact;
//! `extracted_at` timestamps replaced by `<TS>`.

use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn parity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parity/analysis")
}
pub fn gold(name: &str) -> Value {
    let p = parity_dir().join("golden").join(name);
    serde_json::from_str(
        &std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())),
    )
    .unwrap()
}
pub fn fix(name: &str) -> PathBuf {
    parity_dir().join("fixtures").join(name)
}
pub fn norm(s: &str, dirs: &[&Path]) -> String {
    let mut s = s.to_string();
    for d in dirs {
        let a = d.display().to_string();
        s = s
            .replace(&a, "<TMP>")
            .replace(&a.replace('\\', "/"), "<TMP>");
    }
    s.replace('\\', "/")
}

/// Parsed-value equality with float tolerance; Err describes the first difference.
pub fn close(a: &Value, b: &Value, tol: f64, path: &str) -> Result<(), String> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if x.is_f64() || y.is_f64() {
                let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
                if (x - y).abs() <= tol {
                    Ok(())
                } else {
                    Err(format!("{path}: {x} != {y}"))
                }
            } else if x == y {
                Ok(())
            } else {
                Err(format!("{path}: {x} != {y}"))
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Err(format!("{path}: len {} != {}", x.len(), y.len()));
            }
            x.iter()
                .zip(y)
                .enumerate()
                .try_for_each(|(i, (p, q))| close(p, q, tol, &format!("{path}[{i}]")))
        }
        (Value::Object(x), Value::Object(y)) => {
            if x.len() != y.len() || x.keys().any(|k| !y.contains_key(k)) {
                return Err(format!(
                    "{path}: keys {:?} != {:?}",
                    x.keys().collect::<Vec<_>>(),
                    y.keys().collect::<Vec<_>>()
                ));
            }
            x.iter()
                .try_for_each(|(k, v)| close(v, &y[k], tol, &format!("{path}.{k}")))
        }
        _ if a == b => Ok(()),
        _ => Err(format!("{path}: {a} != {b}")),
    }
}
pub fn assert_close(a: &Value, b: &Value, what: &str) {
    if let Err(e) = close(a, b, 1e-9, "$") {
        panic!("{what}: {e}");
    }
}
pub fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}
