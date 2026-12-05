//! Small shared helpers: timestamps, python-like string helpers, path helpers.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn civil(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's days -> civil algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parts() -> (i64, u32, u32, u32, u32, u32, u32) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400) as u32;
    (
        y,
        m,
        d,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        now.subsec_micros(),
    )
}

/// `datetime.now(timezone.utc).isoformat()`
pub fn iso_now() -> String {
    let (y, mo, d, h, mi, s, us) = parts();
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{us:06}+00:00")
}

/// `HH:MM:SS` (UTC)
pub fn clock_now() -> String {
    let (_, _, _, h, mi, s, _) = parts();
    format!("{h:02}:{mi:02}:{s:02}")
}

/// `%Y%m%d_%H%M%S` (UTC)
pub fn stamp_now() -> String {
    let (y, mo, d, h, mi, s, _) = parts();
    format!("{y:04}{mo:02}{d:02}_{h:02}{mi:02}{s:02}")
}

/// Absolute path without touching the filesystem or adding `\\?\` prefixes.
pub fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Python `Path.with_suffix(suffix + ".backup")` for a file name: `x.json` -> `x.json.backup`.
pub fn backup_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(".backup");
    PathBuf::from(s)
}

/// `str.split()` (Unicode whitespace)
pub fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

/// `s[:n]` by code points
pub fn head_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Create the parent directory of `p` (`mkdir(parents=True, exist_ok=True)`), ignoring an empty parent.
pub fn ensure_parent(p: &Path) -> std::io::Result<()> {
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => std::fs::create_dir_all(d),
        _ => Ok(()),
    }
}
