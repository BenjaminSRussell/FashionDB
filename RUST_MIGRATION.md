# Rust migration plan

## Current stack

FashionDB is a Python project (about 5,200 lines across 53 `.py` files) that scrapes
Reddit and web sources for fashion rules, cleans and extracts them, and offers a CLI
and Gradio explorer.

| Area | Path | Role |
|------|------|------|
| Reddit scraping | `reddit_db/` | PRAW-based scrape with OAuth refresh token, checkpoints (SQLite), request budget |
| Web rule extraction | `beans/` | discover, scrape, distill, clean, filter, validate; Makefile pipeline |
| NLP / LLM pipeline | `data_analysis/` | Ollama and MLX prompts, spell check, semantic separation, duplicates |
| CLI and storage | `fashiondb/` | `fashiondb check`, SQLite, embeddings, Parquet export, Gradio UI |

Tests are pytest-based and sit next to the code and under `tests/`.

## What converts to Rust, and why

Phase 1 (delivered on this branch): **`beans/clean.py`**, the rule validator and
cleaner, ported to the crate in `rust/`.

Why this one first:
- It is pure, deterministic text logic with no network or LLM dependency, so parity is
  easy to check.
- It sits on the hot path of the Beans pipeline and runs over every extracted rule.
- Its behaviour is fully specified by its thresholds and phrase lists, so it can be
  ported with unit tests that mirror the Python behaviour.

The crate provides:
- `RuleValidationConfig` with the same defaults (min 5 / max 50 words, quality 7,
  promotional, navigational, required-keyword and advice-indicator lists).
- `RuleValidator::validate_rule`, which returns the same reason strings in the same order
  as Python.
- `clean_document` and `clean_file`, which keep the same JSON shape
  (`rules`, `statistics`, `rejected_rules`) and the same statistics.
- A `fashiondb-clean` binary with the same flags as `python beans/clean.py`
  (`--min-words`, `--max-words`, `--min-quality`, `-o`).

Parity: `rust/tests/parity.rs` checks the reason lists against output recorded from the
Python `RuleCleaner` on a fixture of nine rules.

Later candidates, in rough priority order:
- **Phase 2:** `fashiondb check` (`fashiondb/check.py`), the wardrobe × rules checker.
  It is a CI-facing CLI, which suits a single static binary. It needs the SQLite rule
  reader and a CSV reader, both available as crates.
- **Phase 3:** `fashiondb/export_parquet.py` and `fashiondb/migrate_json.py`, the data
  conversion steps. These can use `serde_json`, `rusqlite` and the `arrow`/`parquet`
  crates.
- **Phase 4:** `beans/safe_json_writer.py`, `beans/distill.py`, `beans/extract.py`, the
  HTML and text parsing around the scrape. Candidates are `scraper` or `select` and
  `reqwest`, but these depend on how the scrape is run.
- **Phase 5 (optional):** the Reddit checkpoint and request-budget logic in
  `reddit_db/`, if the scraper itself moves to Rust. `reddit_db/request_budget.py` is
  small and self-contained.

## What stays in Python, and why

- **LLM and NLP integration** (`data_analysis/src/standardization/ollama.py`,
  `data_analysis/src/fashion_rule_extractor.py`, `data_analysis/test_mlx.py`). These use
  Ollama and MLX, which have mature Python clients, and the prompt iteration is faster
  in Python.
- **Gradio explorer** (`fashiondb/explorer.py`). Gradio is Python-only.
- **PRAW Reddit client** (`reddit_db/scrape_malefashion.py`) until a Rust replacement
  for the OAuth refresh-token flow is verified against Reddit's current API terms.
- **Notebook-style experiments** under `data_analysis/src/`, where iteration speed matters
  more than runtime cost.

## Crate choices (Phase 1)

| Crate | Use |
|-------|-----|
| `serde_json` (with `preserve_order`) | Read and write rule documents; keeps key order, as Python dicts do |
| `regex` | Case-insensitive phrase patterns, matching Python `re.search` |
| `clap` (derive) | CLI flags |
| `anyhow` | Error context in the binary and in file I/O |
| `tempfile` (dev) | File round-trip tests |

## Build and test

```bash
cd rust
cargo build
cargo test          # 29 tests: unit, document-level, and Python parity
cargo clippy --all-targets
cargo run --bin fashiondb-clean -- path/to/rules.json -o cleaned.json
```

The Python test suite is unchanged and still runs with `pytest` as before.

## Risks

- **Parity is checked on a fixture, not on the full corpus.** Differences could appear on
  rule text with unusual Unicode, because Python `str.lower()` and Rust `to_lowercase()`
  differ on a few special-case characters. Run both implementations on a real
  `rules.json` before switching the pipeline over.
- **Numeric edge cases.** Python `round()` uses banker's rounding; the Rust code rounds
  half away from zero. For `validation_rate` this only matters at exact half-cent
  boundaries.
- **Substring matching is kept on purpose.** Phrases such as `visit` and `home` match
  inside other words, as they do in Python. Fixing that would change which rules are
  accepted, so it should be a separate, deliberate change.
- **Two sources of truth during migration.** Changes to `beans/clean.py` must be mirrored
  in `rust/src/validate.rs` until the Python copy is removed.
- **Config drift.** The Rust defaults are hand-copied from `RuleValidationConfig`. The
  default-config test in `rust/tests/validate.rs` checks the list lengths only.
