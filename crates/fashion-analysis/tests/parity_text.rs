mod common;
use common::*;
use fashion_analysis::semantic::*;
use fashion_analysis::spell_map::{self, RecordedTopics};
use fashion_analysis::spellchecker::SpellChecker;
use serde_json::{json, Value};
use std::collections::HashMap;

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| s(x).to_string())
        .collect()
}

#[test]
fn pyspellchecker_matches_python_on_generated_typos() {
    let g = gold("spellchecker.json");
    let sp = SpellChecker::english();
    assert_eq!(sp.total_words(), g["total_words"].as_u64().unwrap());
    assert_eq!(
        sp.unique_words() as u64,
        g["unique_words"].as_u64().unwrap()
    );
    assert_eq!(
        sp.longest_word_length() as u64,
        g["longest"].as_u64().unwrap()
    );
    assert_eq!(sp.letters(), s(&g["letters"]));
    for f in g["freq_samples"].as_array().unwrap() {
        assert_eq!(
            sp.frequency(s(&f[0])),
            f[1].as_u64().unwrap(),
            "freq {}",
            f[0]
        );
    }
    let (mut n, mut ties) = (0, 0);
    for w in g["words"].as_array().unwrap() {
        let word = s(&w["w"]);
        assert_eq!(sp.contains(word), w["in"].as_bool().unwrap(), "in {word}");
        assert_eq!(
            sp.frequency(word),
            w["freq"].as_u64().unwrap(),
            "freq {word}"
        );
        assert_eq!(
            sp.unknown([word]).into_iter().collect::<Vec<_>>(),
            strs(&w["unknown"]),
            "unknown {word}"
        );
        assert_eq!(
            sp.known([word]).into_iter().collect::<Vec<_>>(),
            strs(&w["known"]),
            "known {word}"
        );
        assert_eq!(
            sp.edit_distance_1(word).len() as u64,
            w["ed1"].as_u64().unwrap(),
            "ed1 {word}"
        );
        let cands = sp
            .candidates(word)
            .map(|c| json!(c.into_iter().collect::<Vec<_>>()))
            .unwrap_or(Value::Null);
        assert_eq!(cands, w["cands"], "candidates {word}");
        let (corr, tied) = sp.correction_ties(word);
        assert_eq!(tied, strs(&w["tied"]), "tie set {word}");
        match (&w["corr"], corr) {
            (Value::Null, None) => {}
            (Value::String(py), Some(rs)) => {
                if tied.len() > 1 {
                    ties += 1;
                    assert!(
                        tied.contains(py),
                        "{word}: python picked {py} outside tie set"
                    );
                } else {
                    assert_eq!(py, &rs, "correction {word}");
                }
            }
            (a, b) => panic!("{word}: {a} vs {b:?}"),
        }
        n += 1;
    }
    assert!(n > 250, "{n}");
    println!("checked {n} words ({ties} frequency ties)");
    let mut sp1 = SpellChecker::english();
    sp1.set_distance(1);
    for w in g["distance1"].as_array().unwrap() {
        let c = sp1
            .candidates(s(&w["w"]))
            .map(|c| json!(c.into_iter().collect::<Vec<_>>()))
            .unwrap_or(Value::Null);
        assert_eq!(c, w["cands"], "distance=1 {}", w["w"]);
    }
}

#[test]
fn skip_words_are_added_like_python() {
    let g = gold("spellchecker.json");
    let skip = strs(&g["skip_words"]);
    let chk = build_spellchecker(&skip);
    for f in g["skip_freq"].as_array().unwrap() {
        assert_eq!(chk.frequency(s(&f[0])), f[1].as_u64().unwrap(), "{}", f[0]);
    }
    assert_eq!(chk.total_words(), g["skip_total"].as_u64().unwrap());
    assert_eq!(
        chk.unique_words() as u64,
        g["skip_unique"].as_u64().unwrap()
    );
}

#[test]
fn spell_map_and_topics_match_python() {
    let g = gold("spell_map.json");
    let topics =
        RecordedTopics::from_json(&json!({"rows": g["topic_rows"], "topic0": g["topic0"]}))
            .unwrap();
    for (name, c) in g["cases"].as_object().unwrap() {
        let td = tempfile::tempdir().unwrap();
        let mut o = spell_map::SpellMapOptions::new(fix(s(&c["fixture"])));
        let kw = &c["kwargs"];
        if let Some(v) = kw["top_k"].as_u64() {
            o.top_k = v as usize;
        }
        if let Some(v) = kw["min_misspell"].as_i64() {
            o.min_misspell = v;
        }
        if let Some(v) = kw["min_ratio"].as_i64() {
            o.min_ratio = v;
        }
        if let Some(v) = kw["min_sim"].as_f64() {
            o.min_sim = v;
        }
        o.map_csv = Some(td.path().join("sub/m.csv"));
        o.changes_csv = Some(td.path().join("c.csv"));
        if c["with_out"].as_bool().unwrap() {
            o.out = Some(td.path().join("t.csv"));
        }
        let mut out = Vec::new();
        let r = spell_map::run(&o, &topics, &mut out).unwrap();
        assert_eq!(
            r.docs as u64,
            c["result"]["docs"].as_u64().unwrap(),
            "{name}"
        );
        assert_eq!(
            r.map_rows as u64,
            c["result"]["map_rows"].as_u64().unwrap(),
            "{name}"
        );
        assert_eq!(
            r.change_rows as u64,
            c["result"]["change_rows"].as_u64().unwrap(),
            "{name}"
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            s(&c["stdout"]),
            "{name} stdout"
        );
        assert_eq!(
            std::fs::read_to_string(td.path().join("sub/m.csv")).unwrap(),
            s(&c["map_csv"]),
            "{name} map csv"
        );
        assert_eq!(
            std::fs::read_to_string(td.path().join("c.csv")).unwrap(),
            s(&c["changes_csv"]),
            "{name} changes csv"
        );
        if let Some(t) = c["topics_csv"].as_str() {
            assert_eq!(
                std::fs::read_to_string(td.path().join("t.csv")).unwrap(),
                t,
                "{name} topics csv"
            );
        }
    }
    for t in g["tokenize"].as_array().unwrap() {
        assert_eq!(json!(spell_map::tokenize(&[s(&t[0]).to_string()])), t[1]);
    }
    let data: Value =
        serde_json::from_str(&std::fs::read_to_string(fix("spellmap_big.json")).unwrap()).unwrap();
    assert_eq!(json!(spell_map::load_docs(&data).unwrap()), g["load_docs"]);
}

#[test]
fn spell_map_big_fixture_is_non_trivial() {
    // guard against a vacuous parity pass
    let g = gold("spell_map.json");
    let n = g["cases"]["big_defaults|out=True"]["result"]["map_rows"]
        .as_u64()
        .unwrap();
    assert!(n >= 5, "{n}");
}

#[test]
fn semantic_text_helpers_match_python() {
    let g = gold("semantic.json");
    for t in g["helpers"]["sentence_case"].as_array().unwrap() {
        assert_eq!(
            sentence_case(s(&t[0])),
            s(&t[1]),
            "sentence_case {:?}",
            t[0]
        );
    }
    for t in g["helpers"]["preserve_case"].as_array().unwrap() {
        assert_eq!(
            preserve_case(s(&t[0]), s(&t[1])),
            s(&t[2]),
            "preserve_case {:?}",
            t
        );
    }
    for t in g["helpers"]["normalize_whitespace"].as_array().unwrap() {
        assert_eq!(fashion_analysis::pyutil::collapse_ws(s(&t[0])), s(&t[1]));
    }
    for t in g["helpers"]["top_comment"].as_array().unwrap() {
        assert_eq!(
            extract_top_comment(&t[0]),
            s(&t[1]),
            "top_comment {:?}",
            t[0]
        );
    }
    let posts = load_posts(&fix("semantic_posts.json")).unwrap();
    let got: Vec<Value> = posts.into_iter().map(|(c, p)| json!([c, p])).collect();
    assert_eq!(Value::Array(got), g["load_posts"]);
}

#[test]
fn correct_spelling_matches_python() {
    let g = gold("semantic.json");
    assert!(
        g["tie_words"].as_array().unwrap().is_empty(),
        "fixtures must avoid frequency ties"
    );
    let skip: Vec<String> = DEFAULT_SKIP_WORDS.iter().map(|s| s.to_string()).collect();
    let chk = build_spellchecker(&skip);
    for t in g["correct_spelling"].as_array().unwrap() {
        assert_eq!(
            correct_spelling(s(&t[0]), &chk, &skip),
            s(&t[1]),
            "{:?}",
            t[0]
        );
    }
}

fn corpus_json(c: &[CorpusRecord]) -> Value {
    json!(c.iter().map(|r| json!({"post_id": r.post_id, "title": r.title, "category": r.category, "clean_text": r.clean_text})).collect::<Vec<_>>())
}

#[test]
fn prepare_corpus_matches_python() {
    let g = gold("semantic.json");
    let skip: Vec<String> = DEFAULT_SKIP_WORDS.iter().map(|s| s.to_string()).collect();
    let chk = build_spellchecker(&skip);
    let lt = RecordedGrammar(
        g["lt_log"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), s(v).to_string()))
            .collect(),
    );
    let posts = load_posts(&fix("semantic_posts.json")).unwrap();
    for (spell, use_lt) in [(false, false), (true, false), (true, true)] {
        let key = format!(
            "corpus|spell={}|lt={}",
            if spell { "True" } else { "False" },
            if use_lt { "True" } else { "False" }
        );
        let mut out = Vec::new();
        let got = prepare_corpus(
            &posts,
            spell.then_some(&chk),
            &skip,
            use_lt.then_some(&lt as &dyn GrammarTool),
            &mut out,
        )
        .unwrap();
        assert_eq!(corpus_json(&got), g[&key]["corpus"], "{key}");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            s(&g[&key]["stdout"]),
            "{key} stdout"
        );
    }
}

fn load_emb(g: &Value) -> HashMap<String, Vec<f64>> {
    g["embeddings"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap())
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn pipeline_with_recorded_embeddings_and_labels_matches_python() {
    let g = gold("semantic.json");
    let emb = RecordedEmbedder(load_emb(&g));
    let lt = RecordedGrammar(
        g["lt_log"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), s(v).to_string()))
            .collect(),
    );
    for p in g["pipelines"].as_array().unwrap() {
        let labels: HashMap<usize, Vec<usize>> = p["labels"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                (
                    k.parse().unwrap(),
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| x.as_u64().unwrap() as usize)
                        .collect(),
                )
            })
            .collect();
        let clus = RecordedClusterer(labels);
        let td = tempfile::tempdir().unwrap();
        let cfg = PipelineConfig {
            input_path: fix("semantic_posts.json"),
            output_path: td.path().join("o/eval.json"),
            min_k: p["min_k"].as_u64().unwrap() as usize,
            max_k: p["max_k"].as_u64().unwrap() as usize,
            samples_per_cluster: 2,
            use_spellcheck: p["use_spell"].as_bool().unwrap(),
            use_language_tool: p["use_lt"].as_bool().unwrap(),
            ..Default::default()
        };
        let mut out = Vec::new();
        run_pipeline(
            &cfg,
            &PipelineDeps {
                embedder: &emb,
                clusterer: &clus,
                grammar: Some(&lt),
            },
            &mut out,
        )
        .unwrap();
        let stdout = norm(
            &String::from_utf8(out).unwrap(),
            &[td.path(), fix("x").parent().unwrap()],
        );
        assert_eq!(stdout, s(&p["stdout"]));
        let got: Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg.output_path).unwrap()).unwrap();
        assert_close(&got, &p["output"], "pipeline output");
    }
}

#[test]
fn silhouette_matches_sklearn() {
    let g = gold("semantic.json");
    let emb = load_emb(&g);
    let texts: Vec<String> = g["corpus|spell=False|lt=False"]["corpus"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| s(&r["clean_text"]).to_string())
        .collect();
    let x: Vec<Vec<f64>> = texts.iter().map(|t| emb[t].clone()).collect();
    for c in g["silhouette"].as_array().unwrap() {
        let lab: Vec<usize> = c["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        let got = silhouette_score(&x, &lab).unwrap();
        assert!(
            (got - c["score"].as_f64().unwrap()).abs() < 1e-9,
            "{got} vs {}",
            c["score"]
        );
    }
    assert!(silhouette_score(&x, &vec![0; x.len()]).is_err());
}

fn same_partition(a: &[usize], b: &[usize]) -> bool {
    let mut m: HashMap<usize, usize> = HashMap::new();
    let mut r: HashMap<usize, usize> = HashMap::new();
    a.iter()
        .zip(b)
        .all(|(x, y)| *m.entry(*x).or_insert(*y) == *y && *r.entry(*y).or_insert(*x) == *x)
}

#[test]
fn kmeans_recovers_python_partition_on_separated_blobs() {
    let g = gold("semantic.json");
    let emb = load_emb(&g);
    let corpus = g["corpus|spell=False|lt=False"]["corpus"]
        .as_array()
        .unwrap();
    let x: Vec<Vec<f64>> = corpus
        .iter()
        .map(|r| emb[s(&r["clean_text"])].clone())
        .collect();
    let py: Vec<usize> = g["pipelines"][0]["labels"]["3"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect();
    let rs = KMeans::default().cluster(&x, 3).unwrap();
    assert!(same_partition(&py, &rs), "py {py:?} rust {rs:?}");
    let (a, b) = (
        silhouette_score(&x, &py).unwrap(),
        silhouette_score(&x, &rs).unwrap(),
    );
    assert!((a - b).abs() < 1e-9);
}

#[test]
fn summarize_clusters_matches_python() {
    let g = gold("semantic.json");
    let corpus: Vec<CorpusRecord> = g["corpus|spell=False|lt=False"]["corpus"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| CorpusRecord {
            post_id: s(&r["post_id"]).into(),
            title: s(&r["title"]).into(),
            category: s(&r["category"]).into(),
            clean_text: s(&r["clean_text"]).into(),
        })
        .collect();
    let labels: Vec<usize> = g["pipelines"][0]["labels"]["3"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect();
    assert_eq!(
        Value::Array(summarize_clusters(&corpus, &labels, 3)),
        g["summarize"]
    );
}
