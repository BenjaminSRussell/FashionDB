use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use fashion_analysis::{extractor, ollama, posts, rules, semantic, smoke, spell_map, zsc};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "fashion-analysis",
    version,
    about = "FashionDB data_analysis tools (Rust port)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Drop "[deleted]" comments (delete_comments.py)
    DeleteComments {
        #[arg(long, default_value = "data/reddit_fashion_data.json")]
        input: PathBuf,
        #[arg(long, default_value = "data/reddit_fashion_deletions.json")]
        output: PathBuf,
    },
    /// Remove duplicate posts/comments (duplicates.py)
    DedupePosts {
        #[arg(long, default_value = "data/reddit_fashion_deletions.json")]
        input: PathBuf,
        #[arg(long, default_value = "data/reddit_fashion_data_unique.json")]
        output: PathBuf,
    },
    /// Flatten subreddit JSON into records (reddit_unique_records.py)
    UniqueRecords {
        #[arg(long, default_value = "data/reddit_fashion_data.json")]
        input: PathBuf,
        #[arg(long, default_value = "data/reddit_fashion_data_unique.json")]
        output: PathBuf,
        #[arg(long)]
        skip_deleted: bool,
    },
    /// Spell-map / changes CSVs + topic pass (Spell_check.py). BERTopic is not available: pass recorded topics.
    SpellMap {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        map_csv: Option<PathBuf>,
        #[arg(long)]
        changes_csv: Option<PathBuf>,
        #[arg(long, default_value_t = 200)]
        top_k: usize,
        #[arg(long, default_value_t = 15)]
        min_misspell: i64,
        #[arg(long, default_value_t = 8)]
        min_ratio: i64,
        #[arg(long, default_value_t = 0.85)]
        min_sim: f64,
        #[arg(long, default_value_t = 150)]
        min_topic_size: usize,
        /// JSON {"rows": [...], "topic0": [[term, weight], ...]} recorded from BERTopic
        #[arg(long)]
        topics_recorded: PathBuf,
    },
    /// Embedding + K-Means silhouette sweep (semantic_separation.py). Needs recorded embeddings.
    Semantic {
        #[arg(long, default_value = "data/reddit_fashion_data_unique.json")]
        input: PathBuf,
        #[arg(long, default_value = "data/semantic_engine_evaluation.json")]
        output: PathBuf,
        #[arg(long, default_value_t = 6)]
        min_k: usize,
        #[arg(long, default_value_t = 18)]
        max_k: usize,
        #[arg(long, default_value_t = 5)]
        samples_per_cluster: usize,
        #[arg(long)]
        use_spellcheck: bool,
        /// JSON {"clean text": [f64,...]} recorded from sentence-transformers
        #[arg(long)]
        embeddings: PathBuf,
        /// Optional JSON {"k": [labels]} to replay instead of the built-in K-Means
        #[arg(long)]
        labels: Option<PathBuf>,
    },
    /// Validate rule JSON files against the embedded schema.json
    ValidateRules { files: Vec<PathBuf> },
    /// Extract rules with a local Ollama server (standardization/ollama.py)
    OllamaExtract {
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value = "rules.jsonl")]
        out: PathBuf,
        #[arg(long)]
        model: Option<String>,
    },
    /// Extract rules with MLX-LM (fashion_rule_extractor.py). MLX is not available: replay recorded generations.
    ExtractRules {
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        max_posts: Option<usize>,
        /// JSON array of generation strings consumed in order
        #[arg(long)]
        responses: PathBuf,
    },
    /// Zero-shot classify fashion comments (zsc_test.py)
    Zsc {
        #[arg(
            long,
            default_value = "parity/analysis/fixtures/reddit_comments_sample.json"
        )]
        input: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 42, allow_hyphen_values = true)]
        seed: i128,
        #[arg(long, default_value_t = 10)]
        num_samples: usize,
        #[arg(long)]
        stub: bool,
        #[arg(long, default_value = "typeform/distilbert-base-uncased-mnli")]
        model: String,
        #[arg(long, num_args = 1.., default_values_t = zsc::DEFAULT_LABELS.map(String::from))]
        labels: Vec<String>,
    },
    /// scripts/smoke_scrape_unique_extract.py
    Smoke,
}

fn read_json(p: &PathBuf) -> Result<serde_json::Value> {
    serde_json::from_str(
        &std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?,
    )
    .map_err(Into::into)
}

fn real_main() -> Result<i32> {
    let cli = Cli::parse();
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    match cli.cmd {
        Cmd::DeleteComments { input, output } => posts::delete_comments(&input, &output, &mut out),
        Cmd::DedupePosts { input, output } => posts::dedupe_posts(&input, &output, &mut out),
        Cmd::UniqueRecords {
            input,
            output,
            skip_deleted,
        } => posts::unique_records(&input, &output, skip_deleted, &mut out).map(|_| 0),
        Cmd::SpellMap {
            input,
            out: o,
            map_csv,
            changes_csv,
            top_k,
            min_misspell,
            min_ratio,
            min_sim,
            min_topic_size,
            topics_recorded,
        } => {
            let modeler = spell_map::RecordedTopics::from_json(&read_json(&topics_recorded)?)?;
            let mut opts = spell_map::SpellMapOptions::new(input);
            (opts.out, opts.map_csv, opts.changes_csv, opts.top_k) =
                (o, map_csv, changes_csv, top_k);
            (
                opts.min_misspell,
                opts.min_ratio,
                opts.min_sim,
                opts.min_topic_size,
            ) = (min_misspell, min_ratio, min_sim, min_topic_size);
            spell_map::run(&opts, &modeler, &mut out).map(|_| 0)
        }
        Cmd::Semantic {
            input,
            output,
            min_k,
            max_k,
            samples_per_cluster,
            use_spellcheck,
            embeddings,
            labels,
        } => {
            let cfg = semantic::PipelineConfig {
                input_path: input,
                output_path: output,
                min_k,
                max_k,
                samples_per_cluster,
                use_spellcheck,
                ..Default::default()
            };
            let emb: HashMap<String, Vec<f64>> = serde_json::from_value(read_json(&embeddings)?)?;
            let embedder = semantic::RecordedEmbedder(emb);
            let recorded = match labels {
                Some(p) => Some(semantic::RecordedClusterer(
                    serde_json::from_value::<HashMap<String, Vec<usize>>>(read_json(&p)?)?
                        .into_iter()
                        .map(|(k, v)| Ok((k.parse()?, v)))
                        .collect::<Result<_>>()?,
                )),
                None => None,
            };
            let kmeans = semantic::KMeans::default();
            let clusterer: &dyn semantic::Clusterer = match &recorded {
                Some(r) => r,
                None => &kmeans,
            };
            semantic::run_pipeline(
                &cfg,
                &semantic::PipelineDeps {
                    embedder: &embedder,
                    clusterer,
                    grammar: None,
                },
                &mut out,
            )
            .map(|_| 0)
        }
        Cmd::ValidateRules { files } => {
            let schema = rules::load_schema();
            let mut bad = 0;
            for f in files {
                let errs = rules::validate_rule(&read_json(&f)?, Some(&schema));
                if errs.is_empty() {
                    println!("{}: ok", f.display());
                } else {
                    bad += 1;
                    for e in errs {
                        println!("{}: {e}", f.display());
                    }
                }
            }
            Ok(i32::from(bad > 0))
        }
        Cmd::OllamaExtract {
            input,
            out: o,
            model,
        } => {
            let cfg = ollama::AppConfig::from_env()?;
            let backend = ollama::OllamaHttp::from_env(cfg.temperature);
            let model = model.unwrap_or_else(|| cfg.default_model.clone());
            ollama::run_cli(&input, &o, &model, &backend, &cfg, &mut out, &mut err)
        }
        Cmd::ExtractRules {
            input,
            output,
            max_posts,
            responses,
        } => {
            let outputs: Vec<String> = serde_json::from_value(read_json(&responses)?)?;
            let gen = extractor::ReplayGenerator {
                outputs,
                next: Default::default(),
            };
            let mut cfg = extractor::Config::default();
            if let Some(i) = input {
                cfg.input_path = i;
            }
            if let Some(o) = output {
                cfg.output_path = o;
            }
            cfg.max_posts = max_posts;
            extractor::run_main(&gen, &cfg, &mut out).map(|_| 0)
        }
        Cmd::Zsc {
            input,
            out: o,
            seed,
            num_samples,
            stub,
            model,
            labels,
        } => {
            if !stub {
                bail!("the Hugging Face zero-shot pipeline ('{model}') is not available in the Rust port; use --stub (see NOT_VERIFIED.md)");
            }
            let mut opts = zsc::ZscOptions::new(input);
            (opts.out, opts.seed, opts.num_samples, opts.labels) = (o, seed, num_samples, labels);
            zsc::run(&opts, &zsc::StubClassifier, &mut out, &mut err)
        }
        Cmd::Smoke => smoke::smoke(&mut out).map(|_| 0),
    }
}

fn main() {
    match real_main() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
}
