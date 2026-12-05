#!/usr/bin/env python
"""Generate golden outputs by running the ORIGINAL Python implementation (commit 57a7382 sources).

    PYTHONUTF8=1 python parity/fashiondb/gen_golden.py [case-name-substring ...]

Needs the ORIGINAL Python packages (fashiondb/, beans/, reddit_db/ as of commit 57a7382) next to parity/, plus
pyarrow, numpy, scikit-learn, requests, beautifulsoup4.  Model-backed pieces are replaced by deterministic stubs in
parity/fashiondb/shims (see stubs.py); HTTP goes to the scripted local server in fakeserver.py.

Writes parity/fashiondb/golden/<case>.json (+ binary parquet copies) and units.json (see gen_units.py).
The Rust integration tests (crates/fashiondb/tests/parity.rs) replay every case against the Rust binary.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
GOLDEN = HERE / "golden"
FIX = "parity/fashiondb/fixtures/"
PY = sys.executable
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(ROOT))
from fakeserver import FakeServer  # noqa: E402
import cfg as C  # noqa: E402

# ---------------------------------------------------------------- normalisation (mirrored in tests/common/mod.rs)
RE_HOST = re.compile(r"127\.0\.0\.1:\d+")
RE_ISO = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:\+00:00|Z)?")
RE_SQLTS = re.compile(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d")
RE_CLOCK = re.compile(r"\[\d\d:\d\d:\d\d\]")
RE_SECS = re.compile(r'"seconds": [-+0-9.eE]+')
RE_TS8 = re.compile(r"\d{8}_\d{6}")


def norm(text: str, wd: Path, stdout: bool = False) -> str:
    w = str(wd)
    variants = {w, w.replace("\\", "/"), w.replace("\\", "\\\\")}
    for v in sorted(variants, key=len, reverse=True):
        text = text.replace(v, "<WD>")
    if stdout:
        text = text.replace("\\", "/")
    text = RE_HOST.sub("<HOST>", text)
    text = RE_ISO.sub("<TS>", text)
    text = RE_SQLTS.sub("<TS>", text)
    text = RE_CLOCK.sub("[<T>]", text)
    text = RE_SECS.sub('"seconds": 0', text)
    text = RE_TS8.sub("<TS8>", text)
    return text.replace("\r\n", "\n")


def jnorm(o):
    """normalise strings inside JSON-ish dumps (sqlite rows)."""
    if isinstance(o, str):
        return RE_SQLTS.sub("<TS>", RE_ISO.sub("<TS>", o))
    if isinstance(o, list):
        return [jnorm(x) for x in o]
    if isinstance(o, dict):
        return {k: jnorm(v) for k, v in o.items()}
    return o


# ---------------------------------------------------------------- case model
CASES: list[dict] = []


def S(tool, *args, rust=None, py=None, **kw):
    return {"tool": tool, "args": list(args), "rust": rust, "py": py, **kw}


def case(name, steps, setup=None, write=None, http=None, env=None):
    e = {"FASHIONDB_EXTRACTOR": "stub"}
    e.update(env or {})
    CASES.append(dict(name=name, steps=steps, setup=setup or {}, write=write or {}, http=http, env=e))


def py_argv(step):
    t, a = step["tool"], step["args"]
    shims = HERE / "shims"
    if t == "fdb":
        return [PY, "-m", "fashiondb"] + a
    if t == "beans":
        return [PY, str(shims / "run_beans.py"), "run.py"] + a
    if t == "clean":
        return [PY, str(shims / "run_beans.py"), "clean.py"] + a
    if t == "discover":
        return [PY, str(shims / "run_beans.py"), "discover_and_extract.py"] + a
    if t == "reddit":
        return [PY, str(shims / "run_reddit.py")] + a
    if t == "explore":
        return [PY, str(shims / "run_explore.py")] + a
    if t == "py":
        return [PY, "-c", a[0]]
    raise KeyError(t)


def rust_argv(step):
    if step.get("rust") is not None:
        return step["rust"]
    if step.get("rust") is None and step["tool"] == "py":
        return None
    t, a = step["tool"], step["args"]
    pre = {"fdb": [], "beans": ["beans"], "clean": ["beans", "clean"], "discover": ["beans", "discover"],
           "reddit": ["reddit", "scrape"], "explore": ["explore"]}[t]
    return pre + a


# ---------------------------------------------------------------- dumps
def dump_sqlite(path: Path) -> dict:
    con = sqlite3.connect(path)
    try:
        names = [r[0] for r in con.execute("select name from sqlite_master where type='table' order by name")]
        out = {"schema": {}, "rows": {}}
        for n in names:
            if n.startswith("sqlite_") or n.startswith("rules_fts"):
                continue
            out["schema"][n] = " ".join(con.execute("select sql from sqlite_master where name=?", (n,)).fetchone()[0].split())
            cols = [r[1] for r in con.execute(f"pragma table_info({n})")]
            rows = []
            for r in con.execute(f"select * from {n} order by rowid"):
                row = []
                for c, v in zip(cols, r):
                    if isinstance(v, bytes):
                        v = list(struct.unpack(f"{len(v)//4}f", v)) if c == "vector" else v.hex()
                    if c == "path" and isinstance(v, str):
                        v = v.replace("\\", "/")
                    row.append(v)
                rows.append(row)
            out["rows"][n] = {"columns": cols, "rows": rows}
        return jnorm(out)
    finally:
        con.close()


def dump_parquet(path: Path, golden_name: str) -> dict:
    import pyarrow.parquet as pq

    t = pq.read_table(path)
    shutil.copyfile(path, GOLDEN / golden_name)
    return {"schema": [[f.name, str(f.type)] for f in t.schema], "rows": t.to_pylist(), "file": golden_name}


def snapshot(wd: Path) -> dict:
    return {str(p.relative_to(wd)).replace("\\", "/"): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in wd.rglob("*") if p.is_file()}


def run_case(c: dict) -> dict:
    wd = Path(tempfile.mkdtemp(prefix="fdbgold_")).resolve()
    server = None
    base = ""
    try:
        if c["http"]:
            server = FakeServer(HERE / "http" / c["http"]).__enter__()
            base = server.base
        sub = lambda s: s.replace("{BASE}", base)  # noqa: E731
        for dest, src in c["setup"].items():
            d = wd / dest
            d.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / src, d)
        for dest, text in c["write"].items():
            d = wd / dest
            d.parent.mkdir(parents=True, exist_ok=True)
            d.write_text(sub(text), encoding="utf-8", newline="\n")
        before = snapshot(wd)
        env = dict(os.environ, PYTHONIOENCODING="utf-8", PYTHONPATH=str(ROOT), PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1")
        env.update({k: sub(v) for k, v in c["env"].items()})
        if base:
            env["FASHIONDB_REDDIT_BASE"] = base
        gsteps = []
        pending = ""
        for st in c["steps"]:
            args = [sub(a) for a in st["args"]]
            st2 = dict(st, args=args)
            if st2.get("rust") is not None:
                st2["rust"] = [sub(a) for a in st2["rust"]]
            pyc = st2["py"] if st2.get("py") is not None else py_argv(st2)
            pyc = [sub(a) for a in pyc]
            r = subprocess.run(pyc, cwd=wd, env=env, capture_output=True, timeout=180)
            rust = rust_argv(st)  # unsubstituted: {BASE} is resolved by the Rust test
            if os.environ.get("GOLDEN_DEBUG"):
                print("---", c["name"], pyc[2:], r.returncode, r.stderr.decode(errors="replace")[-600:])
            out = norm(r.stdout.decode("utf-8", "replace"), wd, True)
            if rust is None:
                continue
            if rust == []:  # python-only prelude step: its stdout is folded into the next Rust step
                pending += out
                continue
            gsteps.append({"rust": rust, "exit": r.returncode, "stdout": pending + out})
            pending = ""
        after = snapshot(wd)
        files = {}
        for rel, h in sorted(after.items()):
            if before.get(rel) == h:
                continue
            p = wd / rel
            key = RE_TS8.sub("<TS8>", rel)
            if rel.endswith((".db", ".sqlite")):
                files[key] = {"kind": "sqlite", **dump_sqlite(p)}
            elif rel.endswith(".parquet"):
                files[key] = {"kind": "parquet", **dump_parquet(p, f"{c['name']}__{rel.replace('/', '__')}")}
            else:
                try:
                    files[key] = {"kind": "text", "text": norm(p.read_text(encoding="utf-8"), wd)}
                except UnicodeDecodeError:
                    files[key] = {"kind": "binary", "sha": after[rel]}
        listing = sorted(RE_TS8.sub("<TS8>", k) for k in after)
        return {"name": c["name"], "setup": c["setup"], "write": c["write"], "http": c["http"], "env": c["env"],
                "steps": gsteps, "files": files, "listing": listing,
                "requests": [norm(x, wd) for x in server.log] if server else None}
    finally:
        if server:
            server.__exit__()
        shutil.rmtree(wd, ignore_errors=True)


# ---------------------------------------------------------------- fixtures generated once (sqlite binaries)
def make_fixtures():
    from fashiondb import db as fdb_db  # noqa

    fx = HERE / "fixtures"
    p = fx / "rules_alt.db"  # fallback schema (rule_text, nullable category/polarity)
    if not p.exists():
        con = sqlite3.connect(p)
        con.execute("CREATE TABLE rules (rule_text TEXT, category TEXT, polarity TEXT)")
        con.executemany("INSERT INTO rules VALUES (?,?,?)", [
            ("Never wear white socks with a business suit", "socks", None),
            ("Avoid wearing athletic socks with suits", None, "avoid"),
            ("Always match belt and shoes", "belts", "positive")])
        con.commit(); con.close()
    p = fx / "rules_native.db"  # fashiondb.db schema, ids are integers
    if not p.exists():
        con = fdb_db.connect(p)
        sid = fdb_db.upsert_source(con, "native", "json", "x.json")
        for claim, cat, pol in [("Never wear white socks with a business suit", "socks", "negative"),
                                ("Show half inch of cuff", "fit", "positive"),
                                ("Do not wear athletic socks with a suit", "socks", "avoid")]:
            fdb_db.upsert_rule(con, source_id=sid, claim=claim, category=cat, polarity=pol, confidence=0.5)
        con.commit(); con.close()
    p = fx / "checkpoint_mfa.sqlite"
    if not p.exists():
        con = sqlite3.connect(p)
        con.execute("CREATE TABLE scrape_checkpoints (subreddit TEXT PRIMARY KEY, last_fullname TEXT NOT NULL, fetched_at TEXT NOT NULL)")
        con.execute("INSERT INTO scrape_checkpoints VALUES ('malefashionadvice','t3_p3','2020-01-01T00:00:00+00:00')")
        con.commit(); con.close()


# ---------------------------------------------------------------- case definitions
def define_cases():
    T = FIX + "orig/"  # copies of the original tests/fixtures (kept here so the harness survives deleting tests/)
    sample = {"rules_sample.json": T + "rules_sample.json"}
    # --- check
    ok = {"w.csv": T + "wardrobe_ok.csv", "rules.db": T + "rules.db"}
    case("check_ok", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "rules.db", "--json-report", "out/report.json")], setup=ok)
    case("check_violation_json", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.json", "--json-report", "report.json")],
         setup={"w.csv": T + "wardrobe_bad.csv", "r.json": T + "rules_sample.json"})
    case("check_ok_json_rules", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.json")],
         setup={"w.csv": T + "wardrobe_ok.csv", "r.json": T + "rules_sample.json"})
    case("check_edge_csv_json", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.json", "--json-report", "rep.json")],
         setup={"w.csv": FIX + "wardrobe_edge.csv", "r.json": FIX + "rules_edge.json"})
    case("check_edge_list_json", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.json", "--json-report", "rep.json")],
         setup={"w.csv": FIX + "wardrobe_edge.csv", "r.json": FIX + "rules_list.json"})
    case("check_native_db", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.sqlite", "--json-report", "rep.json")],
         setup={"w.csv": T + "wardrobe_bad.csv", "r.sqlite": FIX + "rules_native.db"})
    case("check_native_db_violation", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.db", "--json-report", "rep.json")],
         setup={"w.csv": FIX + "wardrobe_ragged.csv", "r.db": FIX + "rules_native.db"})
    case("check_alt_db_rule_text", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.db", "--json-report", "rep.json")],
         setup={"w.csv": FIX + "wardrobe_ragged.csv", "r.db": FIX + "rules_alt.db"})
    case("check_ragged_csv", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.json", "--json-report", "rep.json")],
         setup={"w.csv": FIX + "wardrobe_ragged.csv", "r.json": FIX + "rules_ragged.json"})
    case("check_empty_wardrobe", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "r.json", "--json-report", "rep.json")],
         setup={"w.csv": FIX + "wardrobe_empty.csv", "r.json": T + "rules_sample.json"})
    case("check_missing_wardrobe", [S("fdb", "check", "--wardrobe", "nope.csv", "--rules", "r.json")], setup={"r.json": T + "rules_sample.json"})
    case("check_not_sqlite", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "bad.db")],
         setup={"w.csv": T + "wardrobe_ok.csv", "bad.db": FIX + "not_a_db.db"})
    case("check_malformed_rules_json", [S("fdb", "check", "--wardrobe", "w.csv", "--rules", "m.json")],
         setup={"w.csv": T + "wardrobe_ok.csv", "m.json": FIX + "malformed.json"})
    case("check_missing_args", [S("fdb", "check")])
    # --- migrate
    case("migrate_sample", [S("fdb", "migrate-json", "--db", "out.db", "rules_sample.json")], setup=sample)
    case("migrate_idempotent", [S("fdb", "migrate-json", "--db", "out.db", "rules_sample.json"),
                                S("fdb", "migrate-json", "--db", "out.db", "rules_sample.json")], setup=sample)
    case("migrate_beans_fixture", [S("fdb", "migrate-json", "--db", "out.db", "sample_rules.json")],
         setup={"sample_rules.json": FIX + "orig/beans_sample_rules.json"})
    case("migrate_edge_and_list", [S("fdb", "migrate-json", "--db", "d/out.db", "edge.json", "list.json", "rules_sample.json")],
         setup={"edge.json": FIX + "rules_edge.json", "list.json": FIX + "rules_list.json", **sample})
    case("migrate_bad_shape", [S("fdb", "migrate-json", "--db", "out.db", "bad.json")], setup={"bad.json": FIX + "rules_bad_shape.json"})
    case("migrate_malformed", [S("fdb", "migrate-json", "--db", "out.db", "m.json")], setup={"m.json": FIX + "malformed.json"})
    case("migrate_partial_failure_rolls_back", [S("fdb", "migrate-json", "--db", "out.db", "rules_sample.json", "bad.json")],
         setup={"bad.json": FIX + "rules_bad_shape.json", **sample})
    case("migrate_missing_file", [S("fdb", "migrate-json", "--db", "out.db", "nope.json")])
    case("migrate_default_inputs", [S("fdb", "migrate-json", "--db", "out.db")],
         setup={"tests/fixtures/rules_sample.json": T + "rules_sample.json",
                "beans/data/fixtures/sample_rules.json": FIX + "orig/beans_sample_rules.json"})
    case("migrate_no_inputs", [S("fdb", "migrate-json", "--db", "out.db")])
    case("migrate_underscore_alias", [S("fdb", "migrate_json", "--db", "out.db", "rules_sample.json")], setup=sample)
    # --- export
    case("export_sample", [S("fdb", "export", "--rules", "rules_sample.json", "--out", "o/rules.parquet")], setup=sample)
    case("export_edge", [S("fdb", "export", "--rules", "e.json", "--out", "rules.parquet")], setup={"e.json": FIX + "rules_export_edge.json"})
    case("export_context_not_dict", [S("fdb", "export", "--rules", "e.json", "--out", "rules.parquet")], setup={"e.json": FIX + "rules_edge.json"})
    case("export_list", [S("fdb", "export", "--rules", "e.json", "--out", "rules.parquet", "--format", "parquet")], setup={"e.json": FIX + "rules_list.json"})
    case("export_bad_confidence", [S("fdb", "export", "--rules", "e.json", "--out", "rules.parquet")],
         write={"e.json": '{"rules":[{"id":"a","claim":"c","confidence":"abc"}]}'})
    case("export_mixed_id_types", [S("fdb", "export", "--rules", "e.json", "--out", "rules.parquet")],
         write={"e.json": '{"rules":[{"id":"a","claim":"c"},{"id":5,"claim":"d"}]}'})
    case("export_missing_rules", [S("fdb", "export", "--rules", "nope.json", "--out", "rules.parquet")])
    case("export_empty_rules", [S("fdb", "export", "--rules", "e.json", "--out", "rules.parquet")], write={"e.json": '{"rules":[]}'})
    # --- embeddings
    mig = S("fdb", "migrate-json", "--db", "data/fashiondb.db", "rules_sample.json")
    case("embed_rules", [mig, S("fdb", "embed-rules")], setup=sample)
    case("embed_rules_edge_idempotent", [S("fdb", "migrate-json", "--db", "data/fashiondb.db", "e.json", "list.json"), S("fdb", "embed-rules"), S("fdb", "embed-rules")],
         setup={"e.json": FIX + "rules_edge.json", "list.json": FIX + "rules_list.json"})
    case("similar_basic", [mig, S("fdb", "embed-rules"), S("fdb", "similar", "white socks business suit", "--top-k", "2")], setup=sample)
    case("similar_edge_topk", [S("fdb", "migrate-json", "--db", "data/fashiondb.db", "e.json", "list.json"), S("fdb", "embed-rules"),
                               S("fdb", "similar", "never wear brown shoes with black belt", "--top-k", "20")],
         setup={"e.json": FIX + "rules_edge.json", "list.json": FIX + "rules_list.json"})
    case("similar_mlx_backend_falls_back", [mig, S("fdb", "embed-rules"), S("fdb", "similar", "cuff", "--top-k", "5")], setup=sample,
         env={"FASHIONDB_EMBED_BACKEND": "mlx"})
    case("similar_no_embeddings", [S("fdb", "similar", "anything")])
    case("similar_empty_query", [mig, S("fdb", "embed-rules"), S("fdb", "similar", "", "--top-k", "1")], setup=sample)
    # --- explorer logic (gradio mocked)
    sw = {"tests/fixtures/rules_sample.json": T + "rules_sample.json"}
    case("explore_all", [S("explore", "--db", "ex.db")], setup=sw)
    case("explore_filter_category", [S("explore", "--db", "ex.db", "--category", "fit", "--min-conf", "0.5")], setup=sw)
    case("explore_no_match", [S("explore", "--db", "ex.db", "--query", "zzz")], setup=sw)
    case("explore_query", [S("explore", "--db", "ex.db", "--query", "SOCKS")], setup=sw)
    case("explore_outfit", [S("explore", "--db", "ex.db", "--outfit", "white socks with a suit")], setup=sw)
    case("explore_no_sample", [S("explore", "--db", "ex.db")])
    case("fdb_unknown_command", [S("fdb", "bogus")])
    case("fdb_no_command", [S("fdb")])
    # --- beans: clean / validate / filter / distill
    raw = {"raw.json": FIX + "beans_raw.json"}
    case("clean_defaults", [S("clean", "raw.json", "-o", "cleaned.json")], setup=raw)
    case("clean_custom_thresholds", [S("clean", "raw.json", "--output", "cleaned.json", "--min-words", "3", "--max-words", "9", "--min-quality", "5")], setup=raw)
    case("clean_no_output", [S("clean", "raw.json")], setup=raw)
    case("clean_missing_input", [S("clean", "nope.json")])
    case("clean_malformed_input", [S("clean", "m.json", "-o", "o.json")], setup={"m.json": FIX + "malformed.json"})
    case("validate_raw", [S("beans", "validate", "raw.json")], setup=raw)
    case("validate_empty", [S("beans", "validate", "e.json")], write={"e.json": '{"rules": []}'})
    case("validate_missing", [S("beans", "validate", "nope.json")])
    case("filter_raw", [S("beans", "filter", "raw.json", "filtered.json")], setup=raw)
    case("filter_no_statistics", [S("beans", "filter", "r.json", "o.json")], write={"r.json": '{"rules": [{"rule_text": "Always wear a belt with your pants."}]}'})
    case("run_usage_error", [S("beans", "bogus")])
    case("distill_dir", [S("beans", "distill", "data/results", "data/rules_raw.json")],
         setup={"data/results/a_first.json": FIX + "results_dir/a_first.json", "data/results/b_second.json": FIX + "results_dir/b_second.json",
                "data/results/c_malformed.json": FIX + "results_dir/c_malformed.json", "data/results/d_list.json": FIX + "results_dir/d_list.json",
                "data/results/e_norules.json": FIX + "results_dir/e_norules.json"})
    case("distill_creates_backup", [S("beans", "distill", "data/results", "data/rules_raw.json"), S("beans", "distill", "data/results", "data/rules_raw.json")],
         setup={"data/results/a_first.json": FIX + "results_dir/a_first.json", "data/results/b_second.json": FIX + "results_dir/b_second.json"})
    case("distill_original_fixture_missing_rule_type", [S("beans", "distill", "data/fixtures", "data/rules_raw.json")],
         setup={"data/fixtures/sample_rules_original.json": FIX + "results_broken/sample_rules_original.json"})
    case("distill_empty_dir", [S("beans", "distill", "data/empty", "data/rules_raw.json")], write={"data/empty/readme.txt": "x"})
    # offline pipeline (Makefile pipeline-offline)
    fixt = {"data/fixtures/sample_rules.json": FIX + "orig/beans_sample_rules.json"}
    clean_code = "import sys; sys.path.insert(0,r'%s'); from clean import RuleCleaner, RuleValidationConfig; RuleCleaner(RuleValidationConfig(min_word_count=5,max_word_count=50,min_quality_score=7)).clean_rules('data/rules_raw.json','data/rules_cleaned.json')" % (ROOT / "beans")
    manifest_code = "import sys; sys.path.insert(0,r'%s'); from run import write_run_manifest; from datetime import datetime, timezone; write_run_manifest({'started_at':datetime.now(timezone.utc).isoformat(),'input':'fixtures','status':'ok','mode':'offline'})" % (ROOT / "beans")
    case("beans_pipeline_offline", [
        S("beans", "distill", "data/fixtures", "data/rules_raw.json", rust=[]),
        S("py", clean_code, rust=[]), S("beans", "filter", "data/rules_cleaned.json", "data/rules.json", rust=[]),
        S("beans", "validate", "data/rules.json", rust=[]), S("py", manifest_code, rust=[]),
        S("beans", "noop-marker", rust=["beans", "pipeline-offline"], py=[PY, "-c", "pass"])], setup=fixt)
    # --- beans: web (scrape / discover / full)
    urls = "{BASE}/guide/suits\n\n{BASE}/tips-for-ties?ref=x\n{BASE}/nonexistent\n{BASE}/broken-how\n{BASE}/empty-tips\n{BASE}/rules/shoes\n"
    case("scrape_urls", [S("beans", "scrape", "urls.txt", "data/raw.json")], write={"urls.txt": urls}, http="web")
    case("scrape_connection_refused", [S("beans", "scrape", "urls.txt", "data/raw.json")], write={"urls.txt": "http://127.0.0.1:9/x\nnot-a-url\n"})
    case("scrape_with_extraction_rules_config", [S("beans", "scrape", "urls.txt", "data/raw.json")],
         write={"urls.txt": "{BASE}/\n", "config/extraction_rules.json": '{"sites": {}}'}, http="web_isolated")
    case("scrape_bad_config_json", [S("beans", "scrape", "urls.txt", "data/raw.json")],
         write={"urls.txt": "{BASE}/\n", "config/extraction_rules.json": "{oops"}, http="web_isolated")
    case("discover_domain", [S("discover", "{BASE}", "--out", "data/found.json")], http="web", env={"FASHIONDB_DISCOVER_DELAY": "0"})
    case("discover_domain_hash_embedder", [S("discover", "{BASE}", "--out", "data/found.json")], http="web", env={"FASHIONDB_EMBEDDER": "hash", "FASHIONDB_DISCOVER_DELAY": "0"})
    case("discover_isolated_seed_fallback", [S("discover", "{BASE}/", "--out", "data/found.json")], http="web_isolated", env={"FASHIONDB_DISCOVER_DELAY": "0"})
    case("full_pipeline_from_url_file", [S("beans", "full", "urls.txt")], write={"urls.txt": urls}, http="web")
    case("full_pipeline_from_domain", [S("beans", "full", "{BASE}")], http="web", env={"FASHIONDB_DISCOVER_DELAY": "0"})
    # --- reddit
    subs = '["malefashionadvice","ghostsub","forbiddensub","redirsub","streetwear"]'
    queries = '{"basic": ["how to wear", "guide"], "rules": "title:\\"always\\"", "empty": ["", "  "], "num": 5}'
    def rcfg(cfg=C.CFG_OK.format(daily=2000), subs_=subs, q=queries, extra=None, http="reddit"):
        w = {"config/config.ini": cfg, "reddit_db/target_subreddits.json": subs_, "reddit_db/search_queries.json": q}
        w.update(extra or {})
        return dict(write=w, http=http)
    scr = lambda *a: [S("reddit", *a)]  # noqa: E731
    case("reddit_scrape_basic", scr(), **rcfg())
    case("reddit_scrape_budget_exhausted", scr(), **rcfg(cfg=C.CFG_OK.format(daily=3)))
    case("reddit_scrape_incremental_existing_data", scr(), **rcfg(extra={"data/reddit_fashion_data.json": json.dumps(
        {"malefashionadvice": [{"post_id": "p1", "title": "old", "score": 5, "url": "u", "flair": None, "selftext": "", "comments": []}]})}))
    case("reddit_scrape_checkpoint_set_from_existing", scr(), **rcfg(subs_='["malefashionadvice"]', extra={"data/reddit_fashion_data.json": json.dumps(
        {"malefashionadvice": [{"post_id": pid, "fullname": "t3_" + pid, "title": "t", "score": 20, "comments": []} for pid in ("p1", "p3", "p4", "p5", "p6")]})}))
    case("reddit_scrape_checkpoint_skips", [S("reddit", "--checkpoint", "cp/mine.sqlite")], setup={"cp/mine.sqlite": FIX + "checkpoint_mfa.sqlite"}, **rcfg(subs_='["malefashionadvice"]'))
    case("reddit_scrape_full_ignores_checkpoint", [S("reddit", "--full", "--checkpoint", "cp/mine.sqlite")], setup={"cp/mine.sqlite": FIX + "checkpoint_mfa.sqlite"}, **rcfg(subs_='["malefashionadvice"]'))
    case("reddit_search_error_is_critical", scr(), **rcfg(subs_='["streetwear"]', q='{"quoted": ["say \\"hi\\""]}'))
    case("reddit_no_config", scr(), write={"reddit_db/target_subreddits.json": subs}, http="reddit")
    case("reddit_password_only_fails_fast", scr(), **rcfg(cfg=C.CFG_PW))
    case("reddit_placeholder_user_agent", scr(), **rcfg(cfg=C.CFG_PLACEHOLDER_UA))
    case("reddit_placeholder_refresh_token", scr(), **rcfg(cfg=C.CFG_PLACEHOLDER_RT))
    case("reddit_bad_auth", scr(), **rcfg(cfg=C.CFG_BADTOKEN, http="reddit_badauth"))
    case("reddit_no_subreddits_or_queries", scr(), write={"config/config.ini": C.CFG_OK.format(daily=5), "reddit_db/search_queries.json": "[]"}, http="reddit")


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    GOLDEN.mkdir(exist_ok=True)
    make_fixtures()
    define_cases()
    pats = sys.argv[1:]
    n = 0
    for c in CASES:
        if pats and not any(p in c["name"] for p in pats):
            continue
        g = run_case(c)
        (GOLDEN / f"{c['name']}.json").write_text(json.dumps(g, indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
        n += 1
    print(f"wrote {n} golden cases")
    if not pats:
        import gen_units
        gen_units.main(GOLDEN)


if __name__ == "__main__":
    main()
