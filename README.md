# FashionDB

Rust workspace (ported from Python): fashion-rule collection, extraction and analysis.

- `crates/fashiondb` — `fashiondb` CLI: wardrobe `check`, `migrate-json`, `export` (Parquet), `embed-rules`, `similar`, `explore`, `beans …` (scrape → distill → clean → validate pipeline, `pipeline-offline`), Reddit scraper with checkpoints.
- `crates/fashion-analysis` — `fashion-analysis` CLI: spell-map, duplicates, semantic separation, rule validation, Ollama/MLX extraction, zero-shot.

```bash
cargo build --release
cargo test --workspace
target/release/fashiondb check --wardrobe tests/fixtures/wardrobe_ok.csv --rules tests/fixtures/rules.db
(cd beans && ../target/release/fashiondb beans pipeline-offline)
target/release/fashion-analysis validate-rules data_analysis/tests/fixtures/rule_valid.json
```
Config: copy `config/config.ini.example` (Reddit: script app + refresh token; password auth is rejected).

## Parity
`parity/fashiondb`, `parity/analysis` hold goldens generated from the original Python (commit `57a7382`; each has `gen_golden.py`). Rust tests replay them.
Not verified / stubbed (real Reddit, Ollama, embedding/MLX models, BERTopic, LanguageTool): `crates/*/NOT_VERIFIED.md`.
