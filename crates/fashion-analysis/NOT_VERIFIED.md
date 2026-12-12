# fashion-analysis: what is NOT verified against the Python original

Parity goldens come from `parity/analysis/gen_golden.py` (runs the original `data_analysis/` Python;
needs `pip install pyspellchecker ollama pydantic numpy scikit-learn`). Everything not listed here is
compared against Python output (JSON parsed with floats within 1e-9, CSV/JSONL/stdout byte-exact).

## Heavy-ML paths (model call behind a trait; deterministic logic around it IS verified)

| Python | Rust seam | Status | Question for the lead |
|---|---|---|---|
| `semantic_separation.embed_texts` (sentence-transformers `all-mpnet-base-v2`) | `semantic::Embedder` (`RecordedEmbedder` replays a text -> vector JSON) | The real model was not run. Goldens use synthetic, deterministic embeddings (3 blobs, numpy seed 0) fed to BOTH Python and Rust. | Which embedding model do you want in Rust (ONNX via `ort`/`fastembed`, `candle`, or keep Python as a sidecar)? ~420 MB download for mpnet; runs on CPU, CUDA/Metal optional. I did not download weights without approval. |
| `KMeans(random_state=42, n_init="auto")` | `semantic::KMeans` (own k-means++ + Lloyd, seeded) | NOT bit-identical to scikit-learn (numpy RNG / init differ). Verified: on well separated blobs it recovers sklearn's k=3 partition and the same silhouette. The k sweep + best-k selection + summaries are verified by replaying sklearn's recorded labels (`RecordedClusterer`). On real, non-separated embeddings the partitions will differ from sklearn's. | Is exact sklearn label parity required, or is "best k / silhouette within tolerance" enough? |
| `silhouette_score` | `semantic::silhouette_score` | Verified against sklearn on random labelings (1e-9). | |
| BERTopic (`Spell_check.default_fit_transform`) | `spell_map::TopicModeler` (`RecordedTopics` replays rows + topic 0) | BERTopic/UMAP/HDBSCAN not run or ported. CSV/stdout formatting around it is verified with a fake model (same as the original test). | Keep BERTopic in Python for topic modelling, or drop the topic pass? |
| `language_tool_python.LanguageTool("en-US").correct` | `semantic::GrammarTool` (`RecordedGrammar`) | Needs Java + LanguageTool server; replaced by a fake tool in both Python and Rust. `--use-language-tool` has no real backend in the CLI. | Is LanguageTool still wanted (it is off by default)? |
| `mlx_lm.load/generate` (`fashion_rule_extractor`, `test_extraction.py`, `test_mlx.py`) | `extractor::Generator` (`ReplayGenerator` replays recorded generations) | MLX only runs on Apple Silicon; never run. Prompt building, JSON recovery, temperature-kwarg probing, stats and result files are verified with a fake generator. `test_extraction.py`/`test_mlx.py` are interactive probes of the model with no logic of their own and are not ported. | Which model (default `mlx-community/Mistral-7B-Instruct-v0.2-4bit`) and on what hardware: Apple Silicon (then use Python MLX or `mistral.rs`/`candle` Metal) or a CUDA/CPU box with GGUF via llama.cpp/Ollama? Simplest is to point `extract-rules` at the Ollama path (`ollama-extract`). |
| HF `pipeline("zero-shot-classification", typeform/distilbert-base-uncased-mnli)` (`zsc_test --model`) | `zsc::Classifier` (only `StubClassifier` implemented) | Only `--stub` works; non-stub exits with an error. The stub, sampling (CPython `random.Random(seed).sample` re-implemented, MT19937, verified for many seeds/sizes) and output format are verified. | Which NLI model / hardware? |
| Ollama server (`ollama.chat`) | `ollama::ChatBackend` / `OllamaHttp` (`POST /api/chat`) | Verified against a local fake HTTP server: the request bodies Python's `ollama` client sent to a fake server are byte-equal as JSON to what Rust sends, replies are the recorded ones. A real Ollama server/model was not run. | Which model/tag to pull (default `qwen2.5:1.5b-instruct`)? |

## Spell checker
`spellchecker::SpellChecker` is a port of pyspellchecker 0.9.1 with the package's own `en.json.gz`
(`resources/en.json.gz`, MIT license, copied unchanged). Verified: dictionary stats, ~280 generated
typos (1- and 2-edit mutations + edge strings): `known`, `unknown`, candidate sets, edit-distance-1
sizes, distance=1 mode, and corrections. Known deviation: when several candidates tie on frequency Python
chooses by set-iteration (PYTHONHASHSEED dependent) order. We choose the lexicographically smallest;
the test requires Python's pick to be inside the tie set (the generated fixture had 0 such ties).
`float(word)` detection (words like `1e5` are never checked) is re-implemented with a regex (ASCII + Unicode digits).

## Other known behavioural differences
* serde_json vs Python `json`: NaN/Infinity literals and ints beyond u64 are not accepted; JSON decode
  error *messages* differ (only the prefix is compared in tests).
* Where the Python code crashes on malformed shapes (KeyError/TypeError/AttributeError) the Rust code returns an error
  (non-zero exit); the exception text is not reproduced. Non-string `title` etc. in the extractor prompt builders
  are treated as empty instead of crashing.
* `str.isprintable`/`isalpha`/`isupper` and `lower()` use Rust's Unicode tables (can differ from Python's for rare code points).
* The original `standardization/ollama.py` cannot be run as `python ollama.py` from its own directory: the file
  shadows the `ollama` pip package (`import ollama` imports itself, `ollama.chat` -> AttributeError, which `main()` reports as
  "Could not connect to Ollama"). The Rust port does not have this problem; goldens were produced by loading the file under another module name.
* CLI paths default to `data/...` relative to the current directory instead of `<repo>/data` (Python computes it from `__file__`).
