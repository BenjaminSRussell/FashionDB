//! Atomic JSON writer (port of `beans/safe_json_writer.py`).

use crate::pyjson::dumps;
use crate::util::{backup_path, ensure_parent};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `data` as JSON via a temp file in the same directory, optionally keeping `<file>.backup`.
pub fn safe_write_json(
    path: &Path,
    data: &Value,
    indent: usize,
    create_backup: bool,
) -> Result<()> {
    ensure_parent(path)?;
    if path.exists() && create_backup {
        std::fs::copy(path, backup_path(path))?;
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{stem}_{}_{n}.tmp", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(dumps(data, Some(indent), false).as_bytes())?;
        f.flush()?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow!("Failed to write JSON to {}: {e}", path.display()));
    }
    Ok(())
}

/// Read JSON; if the main file is unreadable/corrupt fall back to `<file>.backup`.
pub fn safe_read_json(path: &Path) -> Result<Value> {
    let first = std::fs::read_to_string(path)
        .map_err(anyhow::Error::from)
        .and_then(|t| serde_json::from_str(&t).map_err(Into::into));
    match first {
        Ok(v) => Ok(v),
        Err(e) => {
            let bp = backup_path(path);
            if bp.exists() {
                println!(
                    "Warning: Main file corrupted, reading from backup: {}",
                    bp.display()
                );
                return Ok(serde_json::from_str(&std::fs::read_to_string(bp)?)?);
            }
            Err(e)
        }
    }
}
