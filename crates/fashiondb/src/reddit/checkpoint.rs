//! Durable scrape checkpoints (port of `reddit_db/scrape_checkpoint.py`).

use crate::util::{ensure_parent, iso_now};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    pub subreddit: String,
    pub last_fullname: String,
    pub fetched_at: String,
}

pub struct CheckpointStore {
    path: PathBuf,
}

impl CheckpointStore {
    pub fn new(path: &Path) -> Result<Self> {
        ensure_parent(path)?;
        let s = CheckpointStore {
            path: path.to_path_buf(),
        };
        s.connect()?.execute_batch(
            "CREATE TABLE IF NOT EXISTS scrape_checkpoints (
 subreddit TEXT PRIMARY KEY,
 last_fullname TEXT NOT NULL,
 fetched_at TEXT NOT NULL
 )",
        )?;
        Ok(s)
    }

    fn connect(&self) -> Result<Connection> {
        Ok(Connection::open(&self.path)?)
    }

    pub fn get(&self, subreddit: &str) -> Result<Option<Checkpoint>> {
        Ok(self
            .connect()?
            .query_row("SELECT subreddit, last_fullname, fetched_at FROM scrape_checkpoints WHERE subreddit=?", [subreddit], |r| {
                Ok(Checkpoint { subreddit: r.get(0)?, last_fullname: r.get(1)?, fetched_at: r.get(2)? })
            })
            .optional()?)
    }

    pub fn set(&self, subreddit: &str, last_fullname: &str) -> Result<Checkpoint> {
        let cp = Checkpoint {
            subreddit: subreddit.into(),
            last_fullname: last_fullname.into(),
            fetched_at: iso_now(),
        };
        self.connect()?.execute(
            "INSERT INTO scrape_checkpoints(subreddit, last_fullname, fetched_at) VALUES(?,?,?)
             ON CONFLICT(subreddit) DO UPDATE SET last_fullname=excluded.last_fullname, fetched_at=excluded.fetched_at",
            rusqlite::params![cp.subreddit, cp.last_fullname, cp.fetched_at],
        )?;
        Ok(cp)
    }

    /// True when `fullname` is at or before the stored checkpoint (and `full` is not requested).
    pub fn should_skip(&self, subreddit: &str, fullname: &str, full: bool) -> Result<bool> {
        if full || fullname.is_empty() {
            return Ok(false);
        }
        Ok(match self.get(subreddit)? {
            None => false,
            Some(cp) => fullname <= cp.last_fullname.as_str(),
        })
    }
}
