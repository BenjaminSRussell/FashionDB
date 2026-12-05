mod common;
use common::*;
use fashion_analysis::{posts, rules, smoke, zsc};
use serde_json::Value;

fn read(p: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

#[test]
fn delete_comments_and_duplicates_match_python() {
    let g = gold("posts.json");
    for (script, in_name, out_name) in [
        (
            "delete_comments",
            "reddit_fashion_data.json",
            "reddit_fashion_deletions.json",
        ),
        (
            "duplicates",
            "reddit_fashion_deletions.json",
            "reddit_fashion_data_unique.json",
        ),
    ] {
        for (case, exp) in g[script].as_object().unwrap() {
            let td = tempfile::tempdir().unwrap();
            if case != "<missing>" {
                std::fs::copy(fix(case), td.path().join(in_name)).unwrap();
            }
            let mut out = Vec::new();
            let res = if script == "delete_comments" {
                posts::delete_comments(
                    &td.path().join(in_name),
                    &td.path().join(out_name),
                    &mut out,
                )
            } else {
                posts::dedupe_posts(
                    &td.path().join(in_name),
                    &td.path().join(out_name),
                    &mut out,
                )
            };
            let stdout = norm(&String::from_utf8(out).unwrap(), &[td.path()]);
            let tag = format!("{script}/{case}");
            match exp["exc"].as_str() {
                None => {
                    assert_eq!(res.unwrap(), 0, "{tag}");
                    assert_eq!(stdout, s(&exp["stdout"]), "{tag}");
                    let want = exp["outputs"][out_name].as_str().unwrap();
                    assert_eq!(
                        read(&td.path().join(out_name)).unwrap(),
                        want,
                        "{tag} output bytes"
                    );
                }
                Some("SystemExit(1)") => {
                    assert_eq!(res.unwrap(), 1, "{tag}");
                    // JSON decode messages differ between Python's json and serde_json: compare the stable parts.
                    let (got, want) = (
                        stdout.lines().collect::<Vec<_>>(),
                        s(&exp["stdout"]).lines().collect::<Vec<_>>(),
                    );
                    assert_eq!(got.len(), want.len(), "{tag}");
                    assert_eq!(got.last(), want.last(), "{tag}");
                    if want.len() == 2 {
                        assert!(
                            got[0].starts_with("JSON decode error in <TMP>/"),
                            "{tag}: {}",
                            got[0]
                        );
                    }
                    assert!(read(&td.path().join(out_name)).is_none());
                }
                Some(_) => assert!(res.is_err(), "{tag}: Python crashed, Rust must error"),
            }
        }
    }
}

#[test]
fn unique_records_match_python() {
    let g = gold("posts.json");
    for (case, exp) in g["unique_records"].as_object().unwrap() {
        let (name, skip) = case.split_once("|skip=").unwrap();
        let td = tempfile::tempdir().unwrap();
        let out_path = td.path().join("out.json");
        let mut out = Vec::new();
        let res = posts::unique_records(&fix(name), &out_path, skip == "True", &mut out);
        if exp["exc"].is_null() {
            res.unwrap_or_else(|e| panic!("{case}: {e}"));
            let stdout = norm(
                &String::from_utf8(out).unwrap(),
                &[
                    td.path(),
                    &fix("x")
                        .parent()
                        .unwrap()
                        .canonicalize()
                        .unwrap_or(fix("x").parent().unwrap().to_path_buf()),
                ],
            );
            let stdout = stdout.replace(
                &norm(&fix("x").parent().unwrap().display().to_string(), &[]),
                "<TMP>",
            );
            assert_eq!(stdout, s(&exp["stdout"]), "{case}");
            assert_eq!(
                read(&out_path).unwrap(),
                s(&exp["output"]),
                "{case} output bytes"
            );
        } else {
            assert!(res.is_err(), "{case}");
        }
    }
}

#[test]
fn load_posts_shapes_match_python() {
    let g = gold("posts.json");
    for (name, exp) in g["load_posts"].as_object().unwrap() {
        let got = fashion_analysis::extractor::load_posts(&fix(name)).unwrap();
        assert_eq!(&Value::Array(got), exp, "{name}");
    }
}

#[test]
fn utils_helpers_match_python() {
    let g = gold("posts.json");
    for p in g["utils"]["normalize_whitespace"].as_array().unwrap() {
        assert_eq!(posts::normalize_whitespace(s(&p[0])), s(&p[1]));
    }
    for p in g["utils"]["get_top_comment"].as_array().unwrap() {
        assert_eq!(
            posts::get_top_comment(&p[0])
                .cloned()
                .unwrap_or(Value::Null),
            p[1]
        );
    }
    let td = tempfile::tempdir().unwrap();
    let flat = posts::load_posts_flat(&fix("reddit_clean.json"), &mut Vec::new()).unwrap();
    assert!(!flat.is_empty());
    posts::save_json(
        &serde_json::json!({"a": [1, {"b": "\u{e9}"}]}),
        &td.path().join("x/y.json"),
        4,
    )
    .unwrap();
    assert_eq!(read(&td.path().join("x/y.json")).unwrap(), "{\n    \"a\": [\n        1,\n        {\n            \"b\": \"\u{e9}\"\n        }\n    ]\n}");
}

#[test]
fn smoke_prints_ok() {
    let g = gold("posts.json");
    let mut out = Vec::new();
    smoke::smoke(&mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), s(&g["smoke"]["stdout"]));
}

#[test]
fn schema_validation_matches_python_for_all_mutations() {
    let g = gold("validate_rules.json");
    use sha2::{Digest, Sha256};
    let sha: String = Sha256::digest(rules::SCHEMA_JSON.replace("\r\n", "\n").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        sha,
        s(&g["schema_sha256"]),
        "embedded schema.json differs from the original"
    );
    let schema = rules::load_schema();
    let cases = g["cases"].as_object().unwrap();
    assert!(cases.len() > 300);
    for (name, c) in cases {
        let got = rules::validate_rule(&c["instance"], Some(&schema));
        let want: Vec<String> = c["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| s(e).to_string())
            .collect();
        assert_eq!(got, want, "case {name}");
    }
    assert_eq!(
        rules::validate_rule(&cases["valid"]["instance"], None),
        Vec::<String>::new()
    );
}

#[test]
fn zsc_cli_matches_python() {
    let g = gold("zsc.json");
    for (name, exp) in g
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, v)| v.get("rc").is_some())
    {
        let td = tempfile::tempdir().unwrap();
        let mut opts = zsc::ZscOptions::new(fix(exp["fixture"].as_str().unwrap()));
        opts.out = Some(td.path().join("o.jsonl"));
        let a: Vec<&str> = exp["args"].as_array().unwrap().iter().map(s).collect();
        let mut i = 0;
        while i < a.len() {
            match a[i] {
                "--seed" => opts.seed = a[i + 1].parse().unwrap(),
                "--num-samples" => opts.num_samples = a[i + 1].parse().unwrap(),
                "--labels" => {
                    opts.labels = a[i + 1..]
                        .iter()
                        .take_while(|x| !x.starts_with("--"))
                        .map(|x| x.to_string())
                        .collect();
                    i += opts.labels.len() - 1;
                }
                other => panic!("{other}"),
            }
            i += 2;
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let rc = zsc::run(&opts, &zsc::StubClassifier, &mut out, &mut err).unwrap();
        assert_eq!(i64::from(rc), exp["rc"].as_i64().unwrap(), "{name}");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            s(&exp["stdout"]),
            "{name} stdout"
        );
        assert_eq!(
            read(opts.out.as_ref().unwrap()),
            exp["out"].as_str().map(String::from),
            "{name} out file"
        );
        let prefix = s(&exp["stderr_prefix"]);
        assert!(
            String::from_utf8(err).unwrap().starts_with(prefix),
            "{name} stderr"
        );
    }
}

#[test]
fn zsc_stub_sha_and_random_sample_match_python() {
    use fashion_analysis::pyutil::PyRandom;
    let g = gold("zsc.json");
    for c in g["stub_cases"].as_array().unwrap() {
        let labels: Vec<String> = c[1]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| s(x).to_string())
            .collect();
        let (l, sc) = zsc::stub_classifier(s(&c[0]), &labels);
        assert_eq!(serde_json::json!(l), c[2]["labels"]);
        assert_eq!(serde_json::json!(sc), c[2]["scores"]);
    }
    for c in g["sha"].as_array().unwrap() {
        assert_eq!(zsc::comment_sha(s(&c[0])), s(&c[1]));
    }
    for v in g["sample_vectors"].as_array().unwrap() {
        let (n, k) = (
            v["n"].as_u64().unwrap() as usize,
            v["k"].as_u64().unwrap() as usize,
        );
        let pop: Vec<usize> = (0..n).collect();
        let mut rng = PyRandom::new(
            v["seed"]
                .as_i64()
                .map(i128::from)
                .unwrap_or_else(|| v["seed"].as_u64().unwrap() as i128),
        );
        let got = rng.sample(&pop, k).unwrap();
        assert_eq!(
            serde_json::json!(got),
            v["sample"],
            "seed {} n {n} k {k}",
            v["seed"]
        );
        assert_eq!(rng.random(), v["next"].as_f64().unwrap());
    }
}
