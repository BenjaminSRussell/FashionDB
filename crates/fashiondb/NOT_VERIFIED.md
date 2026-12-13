# Not verified against the original / live systems

Everything below is implemented but could **not** be compared with the original Python in this
environment. All other behaviour is covered by the parity harness (`parity/fashiondb`, golden files
generated from the ORIGINAL Python at commit 57a7382; replayed by `tests/parity.rs`, `tests/units.rs`).

## Live network and real models

| Area | What is not verified |
| --- | --- |
| Reddit API | Live Reddit (OAuth token endpoint, `oauth.reddit.com`, rate-limit headers, `more` comment expansion). The client speaks a simplified subset of the API (`/api/v1/access_token`, `/api/v1/me`, `/r/{sub}/about|search`, `/comments/{id}`); PRAW is gone. Tested against a scripted local server whose recorded responses are shaped like Reddit listings. `replace_more(limit=0)` semantics (drop `more` nodes) are reproduced; PRAW's other behaviours (automatic retries on 5xx, token expiry timing, `count` paging parameter) are not. 401 -> token refresh and 429 -> `Retry-After` retry are Rust additions covered only by fake-server tests. |
| Web scraping | Real sites (TLS, cookies, JS-rendered pages, robots, encodings other than UTF-8). Tested over plain HTTP against a local fake server. HTML parsing is html5ever (`scraper`) instead of BeautifulSoup+`html.parser`: identical on well-formed markup (golden-compared), may differ on malformed markup. |
| Local LLM extraction | MLX-LM (`mlx_lm`) is replaced by an Ollama `/api/generate` client (`FASHIONDB_EXTRACTOR=ollama`, default; `FASHIONDB_OLLAMA_URL`, `FASHIONDB_OLLAMA_MODEL`). The prompt, truncation, JSON salvage and post-processing are verified against Python (recorded model responses served by a fake Ollama). Real model output quality is not. |
| Sentence-transformers | `all-MiniLM-L6-v2` (used by `discover_and_extract` and the extract fallback) has no Rust equivalent here. Provided behind the `TextEncoder` trait: Ollama `/api/embeddings` (`FASHIONDB_EMBEDDER=ollama`) or none (keyword fallback, the original's behaviour when the model is missing; default). The classification/scoring logic is verified with a deterministic fake encoder on both sides; real embedding quality and thresholds (0.5 / 0.55) are not. |
| Embedding backends | `FASHIONDB_EMBED_BACKEND=ollama` is new (fake-server test only). `mlx` falls back to the hash projection exactly as the Python does when `mlx` is not importable; a real MLX encoder was never implemented in the original either. |
| Explorer UI | The Gradio web UI is not ported. The two table callbacks (rule filter, outfit match) are exposed as `fashiondb explore` (JSON on stdout) and golden-compared against the original callbacks run with a mocked `gradio`. |
| Ctrl-C handling | The emergency save on SIGINT/SIGTERM in the Reddit scraper (Ctrl-C handler) is implemented but not exercised by tests. |
| `beans/quick_test.py` | Not ported: it imports `data_analysis/src` + `mlx_lm` and is a manual smoke script, not a test. |

## Deliberate / known differences from the Python

* `discover_and_extract.run_domain(out_file=...)` raises `NameError` in the original when used as a module
  (`json` is only imported under `__main__`), which breaks `run.py full <domain>`. Rust writes the file.
  The goldens inject `json` into the module to compare the rest.
* `beans/data/fixtures/sample_rules.json` lacked `rule_type`/`quality_score`/`word_count`, so the original
  `make pipeline-offline` crashed with `KeyError: 'rule_type'` in distill (golden `distill_original_fixture_missing_rule_type`
  asserts both fail). The fixture was completed (additive keys), after which the offline pipeline works in both.
* Reddit scraper: the original registers an `atexit` hook that re-saves and prints an "INTERRUPT DETECTED" block on
  every exit; not reproduced. `Path.rename` onto an existing `.backup` fails on Windows in the original (turning
  every second save into an "emergency save"); Rust overwrites the backup like POSIX `rename` (goldens use `os.replace`).
  The original checkpointed a post only if the last saved post had a `fullname`/`id` key, but scraped posts carry
  `post_id`, so its checkpoint was always empty and `--checkpoint` resume never skipped anything. Rust deliberately
  fixes this: it checkpoints from `post_id` (still accepting `fullname`/`id`). The three goldens that recorded the
  empty table (`reddit_scrape_basic`, `reddit_scrape_checkpoint_skips`, `reddit_scrape_incremental_existing_data`)
  skip only their checkpoint sqlite file via `CHECKPOINT_FIX_FILES` in `tests/parity.rs`; everything else is compared.
* JSON parse error texts in warnings (`Failed to parse ...: <reason>`) differ (serde vs `json.JSONDecodeError`); not golden-tested.
* `check`/`export` read `rules` JSON given as a top-level list: the original crashes (`AttributeError`), Rust errors too (exit 1).
* `export`: columns are always string/double like pyarrow's inference for string rules; rules with non-string `id`/`claim`/... values
  (pyarrow would infer int64 etc., or fail when mixed) are rejected with an error instead.
* Text files are read as UTF-8. The original uses the locale encoding in several places (`open()` / `read_text()` without
  `encoding`), i.e. cp1252 on Windows; goldens were generated with `PYTHONUTF8=1`.
* `Path.glob('*.json')` order in distill is filesystem order in Python; Rust sorts by file name (identical on NTFS).
* `domains` in discovery stats is a Python `set` (random order) -> sorted in Rust.
* `urllib.parse.urljoin` is re-implemented (golden-tested on typical cases); IDNA/params/odd schemes are not covered.
* Comparison tolerances: floats 1e-9; JSON text outputs are compared byte-for-byte (Python `json.dumps` formatting is reproduced);
  numbers are compared as numbers in SQLite dumps. Timestamps, ports, temp paths and timings are normalised (see `tests/common`).
