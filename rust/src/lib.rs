//! Rust port of `beans/clean.py`: validate and clean extracted fashion rules.
//!
//! * [`config`] holds thresholds and phrase lists (defaults match the Python).
//! * [`validate`] checks a single rule and returns the rejection reasons.
//! * [`clean`] applies that to a whole `{"rules": [...]}` document.

pub mod clean;
pub mod config;
pub mod validate;

pub use clean::{clean_document, clean_file, summary_lines, CleanOutput, RejectedRule};
pub use config::RuleValidationConfig;
pub use validate::{RuleValidator, ValidationResult};
