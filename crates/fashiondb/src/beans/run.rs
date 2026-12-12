//! Pipeline driver (port of `beans/run.py`, the `Makefile` targets and the CLIs of `clean.py` /
//! `discover_and_extract.py`).

use super::clean::{RuleCleaner, RuleValidationConfig};
use super::discover::DiscoverExtract;
use super::distill::Distiller;
use super::extract::{encoder_from_env, extractor_from_env};
use super::scrape::Scraper;
use super::validate::Validator;
use crate::pyjson::{dumps, fixed};
use crate::util::{ensure_parent, iso_now};
use anyhow::{anyhow, Result};
use clap::Parser;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const USAGE: &str = "
Beans - Fashion Rule Extraction Pipeline

Commands:
  scrape <urls_file> <output>       Scrape URLs and extract rules
  distill <results_dir> <output>    Deduplicate and merge rules
  validate <db_file>                Validate rule quality
  filter <db_file> <output>         Filter out invalid rules
  full <urls_file>                  Run full pipeline

Examples:
  python run.py scrape test_urls.txt data/rules.json
  python run.py full test_urls.txt
";

fn delay_from_env(default: f64) -> f64 {
    std::env::var("FASHIONDB_DISCOVER_DELAY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub fn scrape(urls_file: &str, output: &str) -> Result<Value> {
    let urls: Vec<String> = std::fs::read_to_string(urls_file)?
        .split('\n')
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let scraper = Scraper::new(
        Path::new("config/extraction_rules.json"),
        extractor_from_env(),
    )?;
    let results = scraper.scrape_urls(&urls, Path::new(output))?;
    let s = &results["stats"];
    println!(
        "Scraped {} URLs: {} success, {} fail",
        urls.len(),
        s["success"],
        s["fail"]
    );
    println!("Extracted {} rules", s["total_rules"]);
    Ok(results)
}

pub fn distill(results_dir: &str, output: &str) -> Result<Value> {
    let db = Distiller::new(Path::new(results_dir), Path::new(output)).distill()?;
    let s = &db["statistics"];
    println!("Distilled to {} unique rules", s["total_rules"]);
    println!(
        "Domains: {} | Multi-source: {}%",
        s["unique_domains"],
        fixed(s["multi_source_percentage"].as_f64().unwrap_or(0.0), 1)
    );
    Ok(db)
}

pub fn validate(db_file: &str) -> Result<Value> {
    let result = Validator::new().validate_file(Path::new(db_file))?;
    println!(
        "Validated {} rules: {} valid ({})",
        result["total"],
        result["valid"],
        result["pass_rate"].as_str().unwrap_or("")
    );
    if let Some(issues) = result["sample_issues"].as_array().filter(|a| !a.is_empty()) {
        println!("Sample issues:");
        for issue in issues.iter().take(5) {
            println!(
                "  {}... - {}",
                issue["text"].as_str().unwrap_or(""),
                issue["error"].as_str().unwrap_or("")
            );
        }
    }
    Ok(result)
}

pub fn filter_rules(db_file: &str, output: &str) -> Result<Value> {
    let db = Validator::new().filter_invalid(Path::new(db_file), Path::new(output))?;
    let stats = db
        .get("statistics")
        .ok_or_else(|| anyhow!("KeyError: 'statistics'"))?;
    println!(
        "Filtered to {} valid rules",
        stats
            .get("total_rules")
            .ok_or_else(|| anyhow!("KeyError: 'total_rules'"))?
    );
    println!(
        "Removed {} invalid rules",
        stats.get("filtered").cloned().unwrap_or(json!(0))
    );
    Ok(db)
}

pub fn write_run_manifest(manifest: &Value, path: &str) -> Result<PathBuf> {
    let out = PathBuf::from(path);
    ensure_parent(&out)?;
    std::fs::write(&out, dumps(manifest, Some(2), true))?;
    println!("Wrote run manifest: {}", out.display());
    Ok(out)
}

fn full_pipeline(urls_file: &str) -> Result<i32> {
    println!("=== FULL PIPELINE ===");
    let started_at = iso_now();
    if Path::new(urls_file).exists() {
        println!("\n1. SCRAPING (from URL list)");
        scrape(urls_file, "data/raw_rules.json")?;
    } else {
        println!("\n1. DISCOVERY & EXTRACTION (from domain)");
        let de = DiscoverExtract::new(delay_from_env(0.5), 80, encoder_from_env());
        de.run_domain(urls_file, Some(Path::new("data/raw_rules.json")))?;
    }
    println!("\n2. DISTILLING");
    distill("data", "data/rules_raw.json")?;
    println!("\n3. CLEANING");
    let cfg = RuleValidationConfig::new(5, 50, 7);
    println!(
        "  clean thresholds: words={}\u{2013}{}, min_quality={}",
        cfg.min_word_count, cfg.max_word_count, cfg.min_quality_score
    );
    RuleCleaner::new(cfg).clean_rules(
        Path::new("data/rules_raw.json"),
        Some(Path::new("data/rules_cleaned.json")),
    )?;
    println!("\n4. FILTERING");
    filter_rules("data/rules_cleaned.json", "data/rules.json")?;
    println!("\n5. VALIDATING");
    let t0 = Instant::now();
    let result = validate("data/rules.json")?;
    let secs = (t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
    let invalid = result["invalid"].as_i64().unwrap_or(0);
    if invalid > 0 {
        write_run_manifest(
            &json!({"started_at": started_at, "finished_at": iso_now(), "input": urls_file, "stages": [], "validate": result, "status": "failed"}),
            "data/run_manifest.json",
        )?;
        eprintln!("validate failed: {invalid} invalid rules");
        return Ok(1);
    }
    write_run_manifest(
        &json!({
            "started_at": started_at, "finished_at": iso_now(), "input": urls_file,
            "stages": [{"name": "validate", "seconds": secs, "invalid": invalid}],
            "outputs": {"raw": "data/raw_rules.json", "distilled": "data/rules_raw.json", "cleaned": "data/rules_cleaned.json", "final": "data/rules.json"},
            "status": "ok",
        }),
        "data/run_manifest.json",
    )?;
    println!("\n=== COMPLETE ===");
    println!("Final database: data/rules.json");
    Ok(0)
}

/// `make pipeline-offline`: fixture JSON through distill -> clean -> filter -> validate + manifest.
pub fn pipeline_offline() -> Result<i32> {
    distill("data/fixtures", "data/rules_raw.json")?;
    RuleCleaner::new(RuleValidationConfig::new(5, 50, 7)).clean_rules(
        Path::new("data/rules_raw.json"),
        Some(Path::new("data/rules_cleaned.json")),
    )?;
    filter_rules("data/rules_cleaned.json", "data/rules.json")?;
    validate("data/rules.json")?;
    write_run_manifest(
        &json!({"started_at": iso_now(), "input": "fixtures", "status": "ok", "mode": "offline"}),
        "data/run_manifest.json",
    )?;
    Ok(0)
}

#[derive(Parser)]
#[command(
    name = "fashiondb beans clean",
    about = "Clean and validate fashion rules"
)]
struct CleanArgs {
    /// Input JSON file containing rules
    input_file: PathBuf,
    /// Output file for cleaned rules
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[arg(long = "min-words", default_value_t = 5)]
    min_words: i64,
    #[arg(long = "max-words", default_value_t = 50)]
    max_words: i64,
    #[arg(long = "min-quality", default_value_t = 7)]
    min_quality: i64,
}

#[derive(Parser)]
#[command(
    name = "fashiondb beans discover",
    about = "Discover rules on a domain"
)]
struct DiscoverArgs {
    /// Domain or seed URL to discover
    seed: String,
    /// Output file for discovered rules
    #[arg(short, long, default_value = "data/discovered_rules.json")]
    out: PathBuf,
    /// Delay between requests in seconds (default 0.5; env FASHIONDB_DISCOVER_DELAY overrides)
    #[arg(long, default_value_t = 0.5)]
    delay: f64,
}

/// Entry point for `fashiondb beans ...` (argument handling mirrors `run.py`'s manual dispatch).
pub fn beans_main(args: &[String]) -> Result<i32> {
    let Some(cmd) = args.first() else {
        println!("{USAGE}");
        return Ok(1);
    };
    let n = args.len();
    match (cmd.as_str(), n) {
        ("scrape", 3) => {
            scrape(&args[1], &args[2])?;
        }
        ("distill", 3) => {
            distill(&args[1], &args[2])?;
        }
        ("validate", 2) => {
            validate(&args[1])?;
        }
        ("filter", 3) => {
            filter_rules(&args[1], &args[2])?;
        }
        ("full", 2) | ("pipeline", 2) => return full_pipeline(&args[1]),
        ("pipeline-offline", 1) => return pipeline_offline(),
        ("clean", _) => {
            let a = CleanArgs::try_parse_from(
                std::iter::once("clean".to_string()).chain(args[1..].iter().cloned()),
            )
            .unwrap_or_else(|e| e.exit());
            let cfg = RuleValidationConfig::new(a.min_words, a.max_words, a.min_quality);
            RuleCleaner::new(cfg).clean_rules(&a.input_file, a.output.as_deref())?;
        }
        ("discover", _) => {
            let a = DiscoverArgs::try_parse_from(
                std::iter::once("discover".to_string()).chain(args[1..].iter().cloned()),
            )
            .unwrap_or_else(|e| e.exit());
            let de = DiscoverExtract::new(delay_from_env(a.delay), 80, encoder_from_env());
            let res = de.run_domain(&a.seed, Some(&a.out))?;
            println!("{}", dumps(&res, Some(2), true));
        }
        _ => {
            println!("{USAGE}");
            return Ok(1);
        }
    }
    Ok(0)
}
