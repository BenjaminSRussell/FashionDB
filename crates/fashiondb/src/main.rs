use anyhow::Result;
use clap::{Parser, Subcommand};
use fashiondb::{check, db, embeddings, explorer, export_parquet, migrate_json, pyjson};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "fashiondb",
    version,
    about = "FashionDB rules store, wardrobe checker, beans pipeline and Reddit scraper"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check a wardrobe CSV against rules (SQLite .db or rules JSON)
    Check {
        #[arg(long)]
        wardrobe: PathBuf,
        #[arg(long, help = "SQLite .db or rules JSON")]
        rules: PathBuf,
        #[arg(long = "json-report", help = "Write JSON report path")]
        json_report: Option<PathBuf>,
    },
    /// Export rules JSON to Parquet
    Export {
        #[arg(long, help = "rules JSON")]
        rules: PathBuf,
        #[arg(long, default_value = "parquet", value_parser = ["parquet"])]
        format: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Migrate fashion rules JSON into SQLite
    #[command(name = "migrate-json", alias = "migrate_json")]
    MigrateJson {
        #[arg(long, help = "SQLite path (default data/fashiondb.db)")]
        db: Option<PathBuf>,
        #[arg(help = "JSON files (default: fixtures + beans sample if present)")]
        paths: Vec<PathBuf>,
    },
    /// Embed every rule in data/fashiondb.db
    #[command(name = "embed-rules", alias = "embed_rules")]
    EmbedRules,
    /// Top-k similar rules for a query
    Similar {
        query: String,
        #[arg(long = "top-k", default_value_t = 5)]
        top_k: usize,
    },
    /// Beans pipeline: scrape | distill | validate | filter | full | clean | discover | pipeline-offline
    Beans {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Reddit scraper
    Reddit {
        #[command(subcommand)]
        cmd: RedditCmd,
    },
    /// Rule explorer callbacks (the Gradio UI is not ported): prints table rows as JSON
    Explore {
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long, default_value = "all")]
        category: String,
        #[arg(long = "min-conf", default_value_t = 0.0)]
        min_conf: f64,
        #[arg(long, default_value = "")]
        query: String,
        #[arg(long, help = "Run the outfit-match callback instead of the filter")]
        outfit: Option<String>,
    },
}

#[derive(Subcommand)]
enum RedditCmd {
    /// Scrape the configured subreddits (OAuth refresh-token only; config/config.ini)
    Scrape {
        /// Ignore checkpoints and re-scan everything
        #[arg(long)]
        full: bool,
        /// Checkpoint database (default data/reddit_checkpoints.sqlite)
        #[arg(long)]
        checkpoint: Option<PathBuf>,
    },
}

fn run() -> Result<i32> {
    let cli = Cli::parse();
    let Some(cmd) = cli.command else {
        println!(
            "Usage: fashiondb check|export|migrate-json|embed-rules|similar|explore|beans|reddit"
        );
        return Ok(2);
    };
    match cmd {
        Cmd::Check {
            wardrobe,
            rules,
            json_report,
        } => check::run(&wardrobe, &rules, json_report.as_deref()),
        Cmd::Export { rules, out, .. } => export_parquet::run(&rules, &out),
        Cmd::MigrateJson { db, paths } => migrate_json::run(db, paths),
        Cmd::EmbedRules => {
            let n = embeddings::embed_rules_from_db(None)?;
            println!("embedded {n} rules");
            Ok(0)
        }
        Cmd::Similar { query, top_k } => {
            let conn = db::connect(None)?;
            let emb = embeddings::default_embedder();
            for hit in embeddings::similar(&conn, emb.as_ref(), &query, "rule", top_k, None)? {
                println!(
                    "{}\t{}\t{}",
                    pyjson::fixed(hit.score, 4),
                    hit.owner_id,
                    hit.model
                );
            }
            Ok(0)
        }
        Cmd::Beans { args } => fashiondb::beans::run::beans_main(&args),
        Cmd::Reddit {
            cmd: RedditCmd::Scrape { full, checkpoint },
        } => fashiondb::reddit::scrape::run(full, checkpoint),
        Cmd::Explore {
            db,
            category,
            min_conf,
            query,
            outfit,
        } => explorer::run(db, &category, min_conf, &query, outfit.as_deref()),
    }
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
}
