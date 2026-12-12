//! `scripts/smoke_scrape_unique_extract.py`: both scrape shapes load through `load_posts`.

use crate::extractor::load_posts;
use anyhow::{ensure, Result};
use serde_json::json;
use std::io::Write;

pub fn smoke(out: &mut dyn Write) -> Result<()> {
    let nested = json!({"malefashionadvice": [{"id": "t1", "title": "White socks?", "selftext": "x", "comments": []}]});
    let unique = json!([{"id": "t1", "title": "White socks?", "selftext": "x", "comments": []}]);
    let dir = std::env::temp_dir().join(format!("fashion-analysis-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("n.json"), nested.to_string())?;
    std::fs::write(dir.join("u.json"), unique.to_string())?;
    let r = (|| -> Result<()> {
        ensure!(load_posts(&dir.join("n.json"))?.len() == 1, "nested shape");
        ensure!(load_posts(&dir.join("u.json"))?.len() == 1, "unique shape");
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    r?;
    writeln!(out, "ok")?;
    Ok(())
}
