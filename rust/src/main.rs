//! `fashiondb-clean`: CLI equivalent of `python beans/clean.py`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use fashiondb_rules::{clean_file, summary_lines, RuleValidationConfig, RuleValidator};

/// Clean and validate fashion rules (Rust port of beans/clean.py).
#[derive(Debug, Parser)]
#[command(name = "fashiondb-clean", version, about)]
struct Args {
    /// Input JSON file containing a top-level "rules" array.
    input_file: PathBuf,

    /// Output file for cleaned rules.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Minimum word count.
    #[arg(long, default_value_t = 5)]
    min_words: usize,

    /// Maximum word count.
    #[arg(long, default_value_t = 50)]
    max_words: usize,

    /// Minimum quality score.
    #[arg(long, default_value_t = 7)]
    min_quality: i64,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> anyhow::Result<()> {
    let config = RuleValidationConfig {
        min_word_count: args.min_words,
        max_word_count: args.max_words,
        min_quality_score: args.min_quality,
        ..RuleValidationConfig::default()
    };
    let validator = RuleValidator::new(config)?;
    let cleaned = clean_file(&validator, &args.input_file, args.output.as_deref())?;
    for line in summary_lines(&cleaned) {
        eprintln!("{line}");
    }
    Ok(())
}
