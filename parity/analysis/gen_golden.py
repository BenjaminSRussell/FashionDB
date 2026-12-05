#!/usr/bin/env python3
"""Generate golden outputs by running the ORIGINAL Python data_analysis code.

Usage:  python parity/analysis/gen_golden.py
Needs:  pyspellchecker ollama pydantic numpy scikit-learn (pip install ...).
Writes: parity/analysis/fixtures/*  (hand-made edge fixtures + copies of the
        original fixtures)  and  parity/analysis/golden/*.json.
The Rust integration tests (crates/fashion-analysis/tests/parity.rs) replay the
same inputs and compare. Heavy ML (sentence-transformers, BERTopic, LanguageTool,
mlx) is NOT run: recorded/synthetic model outputs are stored instead.
"""
from __future__ import annotations

import contextlib
import hashlib
import http.server
import importlib.util
import io
import json
import logging
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SRC = ROOT / "data_analysis" / "src"
FIX = HERE / "fixtures"
GOLD = HERE / "golden"
FIX.mkdir(exist_ok=True)
GOLD.mkdir(exist_ok=True)

# ---- the real ollama client must be imported before standardization/ is on sys.path
PORT_HOLDER: dict = {}
srv_sock = http.server.HTTPServer  # placeholder to keep imports tidy


def _free_port() -> int:
    import socket

    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


OLLAMA_PORT = _free_port()
os.environ["OLLAMA_HOST"] = f"127.0.0.1:{OLLAMA_PORT}"
import ollama as real_ollama  # noqa: E402,F401

sys.path.insert(0, str(SRC))


def load_mod(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


def dump(name: str, obj) -> None:
    (GOLD / name).write_text(json.dumps(obj, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print("wrote", name)


def wfix(name: str, obj) -> Path:
    p = FIX / name
    p.write_text(json.dumps(obj, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return p


def norm(s: str, *tmps) -> str:
    for t in tmps:
        s = s.replace(str(t), "<TMP>").replace(str(t).replace("\\", "/"), "<TMP>")
    return s.replace("\\", "/")


def capture(fn, *a, **k):
    buf = io.StringIO()
    exc = None
    res = None
    with contextlib.redirect_stdout(buf):
        try:
            res = fn(*a, **k)
        except SystemExit as e:
            exc = f"SystemExit({e.code})"
        except BaseException as e:  # noqa: BLE001
            exc = type(e).__name__
    return res, buf.getvalue(), exc


# =====================================================================
# fixtures
# =====================================================================
for n in ("reddit_comments_sample.json", "rule_valid.json", "rule_invalid_extra.json"):
    shutil.copy(ROOT / "data_analysis" / "tests" / "fixtures" / n, FIX / n)
shutil.copy(SRC / "standardization" / "schema.json", FIX / "schema.json")

NESTED = {
    "malefashionadvice": [
        {"post_id": "t3_a", "title": "Fit check", "selftext": "Is this slim fit? éè", "url": "https://r/a",
         "comments": [
             {"comment_id": "t1_1", "body": "Looks good", "score": 5},
             {"comment_id": "t1_2", "body": "[deleted]", "score": 1},
             {"comment_id": "t1_1", "body": "Looks good", "score": 5},
             {"comment_id": "t1_3", "body": "Café ☕ \U0001F600 naïve   sep", "score": 12},
             {"comment_id": "", "body": "  padded body  ", "score": 2},
             {"body": "[deleted]"},
             {"comment_id": "t1_9", "body": "same", "score": 3},
             {"comment_id": "t1_9", "body": "same", "score": 4},
             {"comment_id": "t1_8", "body": "same", "score": 4},
         ]},
        {"post_id": "t3_b", "title": "Fit check", "selftext": "dup title other id", "comments": []},
        {"post_id": "t3_c", "title": "Never wear white socks", "selftext": "", "url": "u",
         "comments": [{"comment_id": "t1_5", "body": "Always wear navy with grey. Never mix brown belt with black shoes.", "score": 40},
                      {"comment_id": "t1_6", "body": "Rule: cuff once", "score": 40}]},
        {"title": "No id here", "selftext": "x", "comments": [{"body": "only body", "score": 1}]},
        {"post_id": "", "title": "", "selftext": None, "comments": [{"comment_id": "t1_7", "body": None, "score": 1}]},
        "not a dict",
    ],
    "femalefashionadvice": [
        {"post_id": "t3_a", "title": "Same id other sub", "selftext": "Tops — \"quotes\" 'single'",
         "comments": [{"comment_id": "t1_1", "body": "[deleted]", "score": 0},
                      {"comment_id": "t1_2", "body": "tab\there", "score": -3},
                      {"comment_id": "t1_3", "body": "line\nbreak", "score": 1.5}]},
    ],
    "meta": {"note": "not a list"},
    "empty": [],
}
wfix("reddit_nested.json", NESTED)
_clean = {k: [p for p in v if isinstance(p, dict)] for k, v in NESTED.items() if isinstance(v, list)}
wfix("reddit_clean.json", _clean)
wfix("reddit_clean_meta.json", {**_clean, "meta": {"note": "not a list"}})
wfix("reddit_unique_list.json", [
    {"post_id": "t3_1", "title": "White socks?", "selftext": "x", "comments": [{"comment_id": "t1_a", "body": "Dark socks", "score": 3}]},
    {"post_id": "t3_2", "title": "Belts", "selftext": "y", "comments": []},
    "skip me", 5,
])
wfix("reddit_posts_wrapper.json", {"posts": [{"post_id": "p1", "title": "T"}, "x", {"post_id": "p2"}]})
wfix("reddit_records_wrapper.json", {"records": [{"post_id": "r1", "title": "R"}, 3]})
wfix("reddit_posts_notlist.json", {"posts": "nope", "cat": [{"post_id": "q1", "source_category": "keep"}, {"post_id": "q2"}], "oops": 1})
wfix("reddit_no_comments_key.json", {"s": [{"title": "t", "comments": []}, {"title": "u"}]})
wfix("reddit_comment_no_body.json", {"s": [{"title": "t", "comments": [{"x": 1}]}]})
(FIX / "invalid.json").write_text("{not json", encoding="utf-8")

G: dict = {}

# =====================================================================
# A. posts utilities: utils, delete_comments, duplicates, reddit_unique_records, load_posts, smoke
# =====================================================================
import utils as py_utils  # noqa: E402
import runpy  # noqa: E402


def run_script(script: str, data_files: dict[str, Path | None], keep=("reddit_fashion_deletions.json", "reddit_fashion_data_unique.json")):
    """Run a top-level script (delete_comments/duplicates) with DATA_DIR patched to a tmp dir."""
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        for name, src in data_files.items():
            if src is not None:
                shutil.copy(src, td / name)
        old = py_utils.DATA_DIR
        py_utils.DATA_DIR = td
        try:
            _, out, exc = capture(runpy.run_path, str(SRC / script), run_name="__main__")
        finally:
            py_utils.DATA_DIR = old
        outs = {k: (td / k).read_text(encoding="utf-8") for k in keep if (td / k).exists()}
        return {"stdout": norm(out, td), "exc": exc, "outputs": outs}


posts_gold: dict = {"delete_comments": {}, "duplicates": {}, "unique_records": {}, "load_posts": {}}
for name in ("reddit_clean.json", "reddit_nested.json", "reddit_no_comments_key.json", "reddit_comment_no_body.json", "reddit_posts_wrapper.json", "reddit_clean_meta.json"):
    posts_gold["delete_comments"][name] = run_script("delete_comments.py", {"reddit_fashion_data.json": FIX / name})
posts_gold["delete_comments"]["<missing>"] = run_script("delete_comments.py", {})
posts_gold["delete_comments"]["invalid.json"] = run_script("delete_comments.py", {"reddit_fashion_data.json": FIX / "invalid.json"})
for name in ("reddit_clean.json", "reddit_clean_meta.json", "reddit_nested.json", "reddit_no_comments_key.json", "reddit_unique_list.json"):
    posts_gold["duplicates"][name] = run_script("duplicates.py", {"reddit_fashion_deletions.json": FIX / name})
posts_gold["duplicates"]["<missing>"] = run_script("duplicates.py", {})

uniq = load_mod("reddit_unique_records", SRC / "reddit_unique_records.py")
for name in ("reddit_nested.json", "reddit_posts_wrapper.json", "reddit_unique_list.json"):
    for skip in (False, True):
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            out = td / "out.json"
            argv = ["x", "--input", str(FIX / name), "--output", str(out)] + (["--skip-deleted"] if skip else [])
            old = sys.argv
            sys.argv = argv
            _, so, exc = capture(uniq.main)
            sys.argv = old
            posts_gold["unique_records"][f"{name}|skip={skip}"] = {
                "stdout": norm(so, td, FIX), "exc": exc,
                "output": out.read_text(encoding="utf-8") if out.exists() else None,
            }

fre = load_mod("fashion_rule_extractor", SRC / "fashion_rule_extractor.py")
for name in ("reddit_nested.json", "reddit_unique_list.json", "reddit_posts_wrapper.json", "reddit_records_wrapper.json", "reddit_posts_notlist.json"):
    posts_gold["load_posts"][name] = fre.load_posts(FIX / name)
r = subprocess.run([sys.executable, str(ROOT / "scripts" / "smoke_scrape_unique_extract.py")], capture_output=True, text=True)
posts_gold["smoke"] = {"stdout": r.stdout, "rc": r.returncode}
# utils helpers
posts_gold["utils"] = {
    "normalize_whitespace": [[s, py_utils.normalize_whitespace(s)] for s in ["  a \t b\n\nc  ", "", " x y z", "a\x1cb\x1fc", "ok"]],
    "get_top_comment": [[p, py_utils.get_top_comment(p)] for p in [
        {"comments": []}, {}, {"comments": [{"score": 1, "body": "a"}, {"score": 3, "body": "b"}, {"score": 3, "body": "c"}]},
        {"comments": [{"body": "no score"}, {"score": -1, "body": "neg"}]}]],
}
G["posts"] = posts_gold
dump("posts.json", posts_gold)

# =====================================================================
# B. validate_rules
# =====================================================================
vr = load_mod("validate_rules", SRC / "standardization" / "validate_rules.py")
valid = json.loads((FIX / "rule_valid.json").read_text(encoding="utf-8"))
cases = {"valid": valid, "invalid_extra": json.loads((FIX / "rule_invalid_extra.json").read_text(encoding="utf-8"))}
junk = [None, 5, 5.0, 1.5, True, False, "x", "", [], {}, [1], ["a", 2], {"a": 1}, -1, 0, 1, "business_formal", 1e30]
import copy  # noqa: E402


def paths(obj, prefix=()):
    yield prefix
    if isinstance(obj, dict):
        for k, v in obj.items():
            yield from paths(v, prefix + (k,))
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            yield from paths(v, prefix + (i,))


def setp(root, path, val, delete=False):
    cur = root
    for p in path[:-1]:
        cur = cur[p]
    if delete:
        if isinstance(cur, dict):
            del cur[path[-1]]
        else:
            cur.pop(path[-1])
    else:
        cur[path[-1]] = val


for p in paths(valid):
    if not p:
        continue
    c = copy.deepcopy(valid)
    setp(c, p, None, delete=True)
    cases[f"del:{'/'.join(map(str, p))}"] = c
    for j, v in enumerate(junk):
        c = copy.deepcopy(valid)
        setp(c, p, v)
        cases[f"set:{'/'.join(map(str, p))}={j}"] = c
for j, v in enumerate(junk):
    cases[f"root={j}"] = v
cases["extra_nested"] = copy.deepcopy(valid)
cases["extra_nested"]["context"]["bogus"] = 1
cases["extra_nested"]["evidence"][0]["zzz"] = [1, {"a": None}]
cases["minItems"] = copy.deepcopy(valid)
cases["minItems"]["evidence"] = []
cases["enum_float"] = copy.deepcopy(valid)
cases["enum_float"]["confidence"] = 0.7
cases["bad_enum_dict"] = copy.deepcopy(valid)
cases["bad_enum_dict"]["polarity"] = {"k": [1, "a'b", None, True, 2.5]}
cases["bad_enum_quote"] = copy.deepcopy(valid)
cases["bad_enum_quote"]["polarity"] = "it's \"q\"\né"
schema = vr.load_schema()
G["validate"] = {
    "schema_sha256": hashlib.sha256((SRC / "standardization" / "schema.json").read_bytes()).hexdigest(),
    "cases": {k: {"instance": v, "errors": vr.validate_rule(v, schema)} for k, v in cases.items()},
}
dump("validate_rules.json", G["validate"])

# =====================================================================
# C. zsc_test
# =====================================================================
big_comments = [{"id": "p%d" % i, "comments": [
    {"body": random.Random(i).choice(["Always wear navy", "I should try this", "nice pic", "Don't mix prints", "rule of thirds", "never ever", "recommend a tailor", "meh", "[deleted]", "removed", ""]) + f" #{i}"}
    for _ in range(2)]} for i in range(120)]
wfix("zsc_big.json", big_comments)
wfix("zsc_empty.json", [{"id": 1, "comments": []}, "str", {"comments": [{"body": "[deleted]"}, None if False else {"body": ""}]}])
wfix("zsc_notlist.json", {"a": 1})
zsc_gold = {}
ZSC = SRC / "zsc_test.py"
runs = [
    ("sample_seed7", "reddit_comments_sample.json", ["--seed", "7"]),
    ("sample_default", "reddit_comments_sample.json", []),
    ("sample_n3_seed1", "reddit_comments_sample.json", ["--seed", "1", "--num-samples", "3"]),
    ("big_seed42", "zsc_big.json", []),
    ("big_seed0_n25", "zsc_big.json", ["--seed", "0", "--num-samples", "25"]),
    ("big_seed99999_n200", "zsc_big.json", ["--seed", "99999", "--num-samples", "200"]),
    ("big_seed2p40_n7", "zsc_big.json", ["--seed", str(2**40 + 5), "--num-samples", "7"]),
    ("big_neg_seed", "zsc_big.json", ["--seed", "-17", "--num-samples", "9"]),
    ("big_labels", "zsc_big.json", ["--labels", "rules", "advice", "--num-samples", "12"]),
    ("big_n1", "zsc_big.json", ["--num-samples", "1"]),
    ("empty", "zsc_empty.json", []),
    ("notlist", "zsc_notlist.json", []),
    ("invalid", "invalid.json", []),
    ("missing", "nope.json", []),
]
for name, fx, extra in runs:
    with tempfile.TemporaryDirectory() as td:
        out = Path(td) / "o.jsonl"
        r = subprocess.run([sys.executable, str(ZSC), "--stub", "--input", str(FIX / fx), "--out", str(out)] + extra, capture_output=True, text=True, encoding="utf-8")
        zsc_gold[name] = {"fixture": fx, "args": extra, "rc": r.returncode, "stdout": r.stdout,
                          "stderr_prefix": r.stderr.split(":")[0] + ":" if r.stderr else "",
                          "out": out.read_text(encoding="utf-8") if out.exists() else None}
zsc_mod = load_mod("zsc_test", ZSC)
zsc_gold["stub_cases"] = [[t, ["rules", "advice", "dos and don'ts"], zsc_mod.stub_classifier(t, ["rules", "advice", "dos and don'ts"])]
                          for t in ["Always do it", "you should try", "dont", "nothing", "DON'T mix", "Rule: x", "recommend", ""]]
zsc_gold["stub_cases"] += [["never", ["advice"], zsc_mod.stub_classifier("never", ["advice"])]]
zsc_gold["sha"] = [[t, zsc_mod.comment_sha(t)] for t in ["", "abc", "café \U0001F600"]]
# raw MT / random.sample vectors
zsc_gold["sample_vectors"] = []
for seed in (0, 1, 42, 7, 2**33 + 1, -5):
    for n, k in ((5, 3), (10, 10), (40, 10), (100, 6), (300, 10), (300, 40), (86, 6), (1000, 5)):
        rng = random.Random(seed)
        zsc_gold["sample_vectors"].append({"seed": seed, "n": n, "k": k, "sample": rng.sample(list(range(n)), k), "next": rng.random()})
dump("zsc.json", zsc_gold)

# =====================================================================
# D. fashion_rule_extractor
# =====================================================================
ex = {}
posts_for_prompt = [
    {"title": " Title é ", "selftext": "s" * 700, "comments": [{"score": 1, "body": "low"}, {"score": 9, "body": "c" * 400 + " end"}]},
    {"title": "t"},
    {"title": "t", "selftext": "  x  ", "comments": [{"body": " only ", "score": 0}]},
    {},
    {"title": "t", "selftext": "", "comments": [{"score": 2, "body": ""}, {"score": 2, "body": "  "}]},
    {"title": "ex", "selftext": "e" * 500, "comments": [{"score": 1, "body": "z" * 300}]},
    {"title": "ex", "selftext": "e" * 501, "comments": [{"score": 1, "body": "z" * 301}]},
]
ex["prompts"] = [[p, fre.create_extraction_prompt(p)] for p in posts_for_prompt]
ex["system_prompt"] = fre.SYSTEM_PROMPT
raw_texts = [
    '{"has_fashion_rule": true, "rules": ["a", "b",], "category": "fit", "confidence": "high",}',
    'Sure! Here you go: {"has_fashion_rule": false, "rules": []} hope that helps',
    '{"has_fashion_rule": true, "rules": ["x"], "nested": {"a": 1}, "category": "color"}',
    'prefix {"a": {"b": {"c": 1}}} tail',
    '{"a": 1} {"b": 2}', 'no json at all', '', '[1, 2,]', '[{"a":1}]', '{"rules": ["a",\n ]\n}', '  {"x": "}"}  ',
    '{"a": "unterminated', '```json\n{"has_fashion_rule": true,\n "rules": [],}\n```', '{}', '{"k": [1, 2, {"z": 3}]}',
    '{"a": 1,\t}', "{'single': 1}", '{"u": "café ☃"}', '{"rules": [ ,]}',
]
ex["extract_json"] = [[t, fre.extract_json_from_response(t)] for t in raw_texts]
fake_outputs = {
    "p1": '{"has_fashion_rule": true, "rules": ["Never wear white socks"], "category": "formality", "confidence": "high"}',
    "p2": '{"has_fashion_rule": false}',
    "p3": 'garbage',
    "p4": 'RAISE',
    "p5": '{"has_fashion_rule": true, "rules": ["r"], "category": "fit"}',
    "p6": '{"has_fashion_rule": true, "rules": [], "category": "fit", "confidence": "low"}',
    "p7": '{"has_fashion_rule": true, "rules": ["r2"], "category": "color", "confidence": "high"}',
}
fpost = [{"post_id": k, "title": f"title {k}", "selftext": "body", "url": f"u/{k}", "source_category": "mfa", "comments": [{"score": 1, "body": "c"}]} for k in fake_outputs]
fpost.append({"post_id": "p8", "title": "no category field", "comments": []})
fake_outputs["p8"] = '{"has_fashion_rule": true, "rules": ["r8"], "category": "fit", "confidence": "medium"}'


def fake_gen_factory(calls):
    def fake_generate(model, tokenizer, prompt="", max_tokens=0, verbose=False, **kwargs):
        calls.append({"max_tokens": max_tokens, "verbose": verbose, "kwargs": kwargs})
        for k, v in fake_outputs.items():
            if f"Title: title {k}\n" in prompt:
                if v == "RAISE":
                    raise RuntimeError("boom")
                return v
        return "{}"
    return fake_generate


calls: list = []
fre._TEMP_KWARG_CACHE.clear()
fre._TEMP_FALLBACK_LOGGED = False
cfg = fre.Config()
cfg.batch_size = 3
with tempfile.TemporaryDirectory() as td:
    cfg.output_path = Path(td) / "res.json"
    old = fre.generate
    fre.generate = fake_gen_factory(calls)
    results, out, exc = capture(fre.run_full_extraction, None, None, fpost, cfg)
    _, out2, _ = capture(fre.save_results, results, cfg)
    fre.generate = old
    ex["run_full"] = {"posts": fpost, "results": results, "stdout": out, "save_stdout": norm(out2, td),
                      "saved": cfg.output_path.read_text(encoding="utf-8"), "calls": calls,
                      "config": {"model_name": cfg.model_name, "max_tokens": cfg.max_tokens, "temperature": cfg.temperature}}
# 100+ posts to hit the stats line
many = [{"post_id": f"m{i}", "title": f"title p{1 + i % 2}", "comments": []} for i in range(101)]
calls = []
fre._TEMP_KWARG_CACHE.clear()
fre.generate = fake_gen_factory(calls)
cfg2 = fre.Config()
cfg2.batch_size = 50
_, outm, _ = capture(fre.run_full_extraction, None, None, many, cfg2)
fre.generate = old
ex["run_many"] = {"posts": many, "stdout": outm}

# temperature-kwarg behaviours
temp_cases = {}


def scenario(name, accepts):
    fre._TEMP_KWARG_CACHE.clear()
    fre._TEMP_FALLBACK_LOGGED = False
    seen = []
    warnings = []

    class H(logging.Handler):
        def emit(self, rec):
            warnings.append(rec.getMessage())

    h = H()
    lg = logging.getLogger("fashion_rule_extractor")
    lg.addHandler(h)
    lg.setLevel(logging.DEBUG)

    def gen(model, tokenizer, prompt="", max_tokens=0, verbose=False, **kwargs):
        seen.append(sorted(kwargs))
        for k in kwargs:
            if k not in accepts:
                raise TypeError(f"unexpected keyword: {k}")
        return "out" + str(len(seen))

    old = fre.generate
    fre.generate = gen
    outs = [fre._generate_with_temperature(None, None, prompt="p", max_tokens=8, temperature=0.3) for _ in range(3)]
    fre.generate = old
    lg.removeHandler(h)
    temp_cases[name] = {"accepts": accepts, "seen": seen, "outs": outs, "warnings": len(warnings),
                        "cache": dict(fre._TEMP_KWARG_CACHE), "fallback_logged": fre._TEMP_FALLBACK_LOGGED}


scenario("temperature", ["temperature"])
scenario("temp_only", ["temp"])
scenario("neither", [])
scenario("both", ["temperature", "temp"])
ex["temperature"] = temp_cases
dump("extractor.json", ex)

# =====================================================================
# E. spellchecker (pyspellchecker) + spell_map module
# =====================================================================
from spellchecker import SpellChecker  # noqa: E402

sp = SpellChecker(language="en")
wf = sp.word_frequency
rnd = random.Random(1234)
top = [w for w, _ in sorted(wf.items(), key=lambda kv: (-kv[1], kv[0])) if len(w) >= 4 and w.isalpha()][:3000]
letters = "abcdefghijklmnopqrstuvwxyz"


def mutate(w):
    i = rnd.randrange(len(w))
    op = rnd.choice("dsir")
    if op == "d":
        return w[:i] + w[i + 1:]
    if op == "s" and i < len(w) - 1:
        return w[:i] + w[i + 1] + w[i] + w[i + 2:]
    if op == "i":
        return w[:i] + rnd.choice(letters) + w[i:]
    return w[:i] + rnd.choice(letters) + w[i + 1:]


words = []
for w in rnd.sample(top, 160):
    words.append(mutate(w))
for w in rnd.sample(top, 60):
    words.append(mutate(mutate(w)))
words += rnd.sample(top, 30)
words += ["beutiful", "definately", "recieve", "streetwear", "malefashionadvice", "ootd", "uniqlo", "selvedge", "jacket", "loafer", "oxfrod", "chinoes", "123", "1e5", "nan", "inf", "Infinity", "a", "!", "x'y", "isn't", "café", "café", "Zzzzzzzzzzzzzzzzzzzzzz", "q", "qq", "qzx", "teh", "adn", "thier", "wich", "ths"]
words = list(dict.fromkeys(words))


def tied_set(cands):
    if not cands:
        return []
    nd = sp._remove_diacritics
    # replicate correction(): diacritics-preferred subset first
    return None


def corr_info(w):
    cands = sp.candidates(w)
    corr = sp.correction(w)
    tied = []
    if cands:
        dc = [c for c in cands if sp._remove_diacritics(c) == sp._remove_diacritics(w)]
        pool = dc if dc else list(cands)
        m = max(sp[c] for c in pool)
        tied = sorted(c for c in pool if sp[c] == m)
    return {"w": w, "in": w in sp, "unknown": sorted(sp.unknown([w])), "freq": sp[w], "known": sorted(sp.known([w])),
            "cands": sorted(cands) if cands is not None else None, "corr": corr, "tied": tied,
            "ed1": len(sp.edit_distance_1(w)), "check": sp._check_if_should_check(w)}


sp_gold = {
    "total_words": wf.total_words, "unique_words": wf.unique_words, "longest": wf.longest_word_length,
    "letters": "".join(sorted(wf.letters)),
    "words": [corr_info(w) for w in words],
    "freq_samples": [[w, wf[w]] for w in rnd.sample(sorted(wf.words()), 400)],
    "distance1": None,
}
sp1 = SpellChecker(language="en", distance=1)
sp_gold["distance1"] = [{"w": w, "cands": sorted(sp1.candidates(w)) if sp1.candidates(w) is not None else None} for w in words[:60]]
ss = load_mod("semantic_separation", SRC / "semantic_separation.py")
skip = ss.PipelineConfig().skip_spellcheck
chk = ss.build_spellchecker(skip)
sp_gold["skip_words"] = list(skip)
sp_gold["skip_freq"] = [[w, chk.word_frequency[w]] for w in skip]
sp_gold["skip_total"] = chk.word_frequency.total_words
sp_gold["skip_unique"] = chk.word_frequency.unique_words
dump("spellchecker.json", sp_gold)

# =====================================================================
# F. semantic_separation
# =====================================================================
sem = {}
themes = {
    "shoes": ["loafers", "oxfords", "sneakers", "boots", "leather", "sole"],
    "jackets": ["blazer", "bomber", "sleeves", "lapel", "tailored", "coat"],
    "colors": ["navy", "grey", "olive", "contrast", "palette", "pattern"],
}
typos = {"loafers": "loafres", "tailored": "tailord", "contrast": "contrst", "leather": "leathr", "palette": "palete", "beautiful": "beutiful"}
nr = random.Random(7)
semdata = {}
for cat, ws in themes.items():
    plist = []
    for i in range(9):
        picks = nr.sample(ws, 4)
        picks = [typos.get(p, p) if nr.random() < 0.4 else p for p in picks]
        plist.append({
            "post_id": f"{cat}_{i}", "title": f"{picks[0]} and {picks[1]}  question",
            "selftext": f"i think {picks[2]} is great. teh {picks[3]}   matters!",
            "comments": [{"comment_id": f"c{i}a", "body": f"Top: {picks[1]} wins. thanks", "score": 10 + i},
                         {"comment_id": f"c{i}b", "body": "low", "score": 1}, "junk"],
        })
    semdata[cat] = plist
semdata["colors"].append({"post_id": "empty", "title": "", "selftext": "", "comments": []})
semdata["colors"].append({"post_id": "nulls", "title": "UPPER CASE TITLE", "selftext": None, "comments": [{"body": None, "score": 1}, {"body": "Mixed Case ok.", "score": 2}]})
semdata["shoes"].append("notadict")
semdata["extras"] = "notalist"
wfix("semantic_posts.json", semdata)

sem["load_posts"] = [[c, p] for c, p in ss.load_posts(FIX / "semantic_posts.json")]
sem["helpers"] = {
    "sentence_case": [[t, ss.sentence_case(t)] for t in ["", "hello world", "hello. world! really? yes", "  a  b. c", "123 abc. 9x", "already Done.", "no letters 123!", "école. à la", "x"]],
    "preserve_case": [[o, c, ss.preserve_case(o, c)] for o, c in [("HELLO", "world"), ("Hello", "world"), ("hello", "world"), ("", "x"), ("1A", "bc"), ("aB", "cd"), ("É", "éa")]],
    "normalize_whitespace": [[t, ss.normalize_whitespace(t)] for t in ["  a \n b\t", "", "x"]],
    "top_comment": [[p, ss.extract_top_comment(p)] for p in [
        {"comments": [{"score": 1, "body": "a"}, {"score": 5, "body": "b "}]}, {"comments": []}, {}, {"comments": "x"},
        {"comments": [{"body": None, "score": 5}]}, {"comments": [{"body": 5, "score": 5}]}, {"comments": ["x", {"score": 1, "body": "y"}]},
        {"comments": [{"score": 2.5, "body": "f"}, {"score": 2, "body": "i"}]}, {"comments": [{"score": 1, "body": ["l", 1, None, True, 2.5, {"k": "v"}]}]}]],
}
corr_texts = ["I think loafres are beutiful. teh best!", "HELLO wrld OF Fashon", "Streetwear OOTD uniqlo selvedge xyzzyq", "ok an is a to  ", "Rule: dont wear whte socks w/ sandals 123 and h&m"]
sem["correct_spelling"] = []
for t in corr_texts:
    # Skip texts where any unknown word has a tie (hash-order dependent in Python)
    sem["correct_spelling"].append([t, ss.correct_spelling(t, chk, skip)])
tie_words = {w for w in {x.lower() for t in corr_texts for x in re.findall(r"[A-Za-z]+", t)} if len(corr_info(w)["tied"]) > 1}
sem["tie_words"] = sorted(tie_words)

lt_log = {}


class FakeTool:
    def correct(self, text):
        out = text.replace(" teh ", " the ").replace("i think", "I think")
        lt_log[text] = out
        return out


for use_spell, use_lt in ((False, False), (True, False), (True, True)):
    checker = chk if use_spell else None
    _, o, exc = capture(lambda: None)
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        corpus = ss.prepare_corpus(ss.load_posts(FIX / "semantic_posts.json"), checker, skip, FakeTool() if use_lt else None)
    sem[f"corpus|spell={use_spell}|lt={use_lt}"] = {"corpus": corpus, "stdout": buf.getvalue()}
sem["lt_log"] = lt_log

# synthetic recorded embeddings
import numpy as np  # noqa: E402

corpus_nospell = sem["corpus|spell=False|lt=False"]["corpus"]
centers = {"shoes": np.array([1, 0, 0, 0, .2, 0, 0, 0.0]), "jackets": np.array([0, 1, 0, 0, 0, .2, 0, 0.0]), "colors": np.array([0, 0, 1, 0, 0, 0, .2, 0.0])}
rs = np.random.RandomState(0)
emb_map = {}
for rec in corpus_nospell:
    base = centers.get(rec["category"], np.array([0.3] * 8))
    v = base + rs.normal(0, 0.05, 8)
    emb_map[rec["clean_text"]] = (v / np.linalg.norm(v)).tolist()
# spell-corrected corpus texts need embeddings too
for key in ("corpus|spell=True|lt=False", "corpus|spell=True|lt=True"):
    for rec in sem[key]["corpus"]:
        base = centers.get(rec["category"], np.array([0.3] * 8))
        if rec["clean_text"] not in emb_map:
            v = base + rs.normal(0, 0.05, 8)
            emb_map[rec["clean_text"]] = (v / np.linalg.norm(v)).tolist()
sem["embeddings"] = emb_map


def run_pipeline_variant(use_spell, use_lt, min_k, max_k):
    labels_seen = {}
    with tempfile.TemporaryDirectory() as td:
        cfg = ss.PipelineConfig(input_path=FIX / "semantic_posts.json", output_path=Path(td) / "o" / "eval.json",
                                min_k=min_k, max_k=max_k, samples_per_cluster=2, use_spellcheck=use_spell, use_language_tool=use_lt)
        real_eval = ss.evaluate_clusters

        def eval_spy(emb, c):
            sc = real_eval(emb, c)
            for s in sc:
                labels_seen[s["k"]] = [int(x) for x in s["labels"]]
            return sc

        class FakeLT:
            @staticmethod
            def LanguageTool(lang):
                return FakeTool()

        ss.embed_texts = lambda texts, c: np.array([emb_map[t] for t in texts])
        ss.evaluate_clusters = eval_spy
        ss.language_tool_python = FakeLT
        _, out, exc = capture(ss.run_pipeline, cfg)
        ss.evaluate_clusters = real_eval
        return {"use_spell": use_spell, "use_lt": use_lt, "min_k": min_k, "max_k": max_k, "stdout": norm(out, td, FIX), "exc": exc,
                "output": json.loads(cfg.output_path.read_text(encoding="utf-8")),
                "output_text_head": cfg.output_path.read_text(encoding="utf-8")[:60], "labels": labels_seen}


sem["pipelines"] = [run_pipeline_variant(False, False, 2, 5), run_pipeline_variant(True, False, 3, 4), run_pipeline_variant(True, True, 3, 3)]

# silhouette on random labelings of the embeddings
from sklearn.metrics import silhouette_score  # noqa: E402

texts0 = [r["clean_text"] for r in corpus_nospell]
X = np.array([emb_map[t] for t in texts0])
sem["silhouette"] = []
lr = random.Random(5)
for k in (2, 3, 4, 7):
    for _ in range(3):
        lab = [lr.randrange(k) for _ in texts0]
        if len(set(lab)) < 2:
            continue
        sem["silhouette"].append({"labels": lab, "score": float(silhouette_score(X, lab))})
# summarize_clusters direct
sem["summarize"] = ss.summarize_clusters(corpus_nospell, np.array(sem["pipelines"][0]["labels"][3]), 3)
dump("semantic.json", sem)

# =====================================================================
# G. Spell_check module (spell-map + topics)
# =====================================================================
spm = load_mod("Spell_check", SRC / "Spell_check.py")


class FakeModel:
    def __init__(self, rows, t0):
        self.rows, self.t0 = rows, t0

    def get_topic_info(self):
        return self.rows

    def get_topic(self, _tid):
        return self.t0


gr = random.Random(99)
vocab = {"jacket": 40, "jackte": 20, "beautiful": 30, "beutiful": 17, "loafers": 25, "loafres": 16, "oxford": 12, "shirt": 50, "shrit": 15, "navy": 33, "nvay": 9, "cotton": 22, "coton": 16, "trousers": 18, "trousres": 15, "fit": 60, "fits": 20, "fitted": 11, "café": 15, "cafe": 20}
docs_big = []
for w, n in vocab.items():
    docs_big += [f"{w.capitalize() if gr.random() < .3 else w}" for _ in range(n)]
gr.shuffle(docs_big)
big = {"menswear": [{"title": " ".join(docs_big[i:i + 7]), "comments": [{"body": " ".join(docs_big[i + 7:i + 12])}, {"body": ""}, {"nobody": 1}]} for i in range(0, len(docs_big) - 12, 12)] + [{"title": "x", "comments": None}],
       "other": "notalist"}
wfix("spellmap_big.json", big)
small = json.loads(json.dumps({"menswear": [
    {"title": "beutiful " * 15 + "beautiful " * 8, "comments": [{"body": "nice shoes"}]}, {"title": "oxford oxford oxford", "comments": []}]}))
wfix("spellmap_small.json", small)
topic_rows = [{"topic_id": 0, "count": 2, "top_terms": "loafer oxford"}, {"topic_id": 1, "count": 7, "top_terms": "café \"q\", x"}]
topic0 = [("loafer", 0.5), ("oxford", 0.4123456789), ("it's", 1e-05), ("café", 3.0)]
sm_cases = [
    ("small_test_params", "spellmap_small.json", dict(top_k=20, min_misspell=5, min_ratio=3, min_sim=0.7, min_topic_size=2)),
    ("small_defaults", "spellmap_small.json", {}),
    ("big_defaults", "spellmap_big.json", {}),
    ("big_loose", "spellmap_big.json", dict(top_k=5, min_misspell=10, min_ratio=5, min_sim=0.6)),
    ("big_topk3", "spellmap_big.json", dict(top_k=3, min_misspell=2, min_ratio=2, min_sim=0.5)),
]
sm_gold = {"topic_rows": topic_rows, "topic0": [list(t) for t in topic0], "cases": {}}
for name, fx, kw in sm_cases:
    for with_out in (True, False):
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            seen_docs = []

            def fake_fit(docs, _s=seen_docs):
                _s.append(len(docs))
                return FakeModel(topic_rows, topic0), [0] * len(docs)

            res, out, exc = capture(spm.run, input_path=str(FIX / fx), out=str(td / "t.csv") if with_out else None,
                                    map_csv=str(td / "sub" / "m.csv"), changes_csv=str(td / "c.csv"), fit_transform=fake_fit, **kw)
            sm_gold["cases"][f"{name}|out={with_out}"] = {
                "fixture": fx, "kwargs": kw, "with_out": with_out, "result": res and {k: (norm(v, td) if isinstance(v, str) else v) for k, v in res.items()},
                "stdout": norm(out, td), "exc": exc, "n_docs": seen_docs,
                "map_csv": (td / "sub" / "m.csv").read_bytes().decode("utf-8"),
                "changes_csv": (td / "c.csv").read_bytes().decode("utf-8"),
                "topics_csv": (td / "t.csv").read_bytes().decode("utf-8") if with_out else None,
            }
sm_gold["tokenize"] = [[t, spm.tokenize([t])] for t in ["Don't stop-me now", "a b c", "x\\y-z", "café naïve", "it's -- 'quoted'", "ab1cd", "A"]]
sm_gold["load_docs"] = spm.load_docs(big)
dump("spell_map.json", sm_gold)

# =====================================================================
# H. ollama standardization (fake HTTP server, shared recorded responses)
# =====================================================================
oll = load_mod("fashion_ollama", SRC / "standardization" / "ollama.py")
OG: dict = {}
OG["format_schema"] = oll.ModelRuleDigest.model_json_schema()
(GOLD / "ollama_format_schema.json").write_text(json.dumps(OG["format_schema"], indent=2), encoding="utf-8")

LOG: list = []
QUEUE: list = []


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(n))
        LOG.append({"path": self.path, "body": body})
        item = QUEUE.pop(0) if QUEUE else "{}"
        if isinstance(item, dict) and "status" in item:
            self.send_response(item["status"])
            self.send_header("Content-Type", "application/json")
            payload = json.dumps({"error": item.get("error", "fail")}).encode()
        else:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            payload = json.dumps({"model": body.get("model"), "created_at": "2026-01-01T00:00:00Z", "message": {"role": "assistant", "content": item}, "done": True}).encode()
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


httpd = http.server.ThreadingHTTPServer(("127.0.0.1", OLLAMA_PORT), Handler)
threading.Thread(target=httpd.serve_forever, daemon=True).start()

# pure helpers
OG["helpers"] = {
    "clean_text_block": [[t, n, oll.clean_text_block(t, n)] for t, n in [("  a \n b  ", 100), ("abcdef", 3), ("", 5), ("éèêë", 2), ("a\x1cb", 10), ("x " * 10, 7)]],
    "hash_sha1": [[t, oll.hash_sha1(t)] for t in ["", "abc", "café"]],
    "build_rule_id": [[t, p, oll.build_rule_id(t, p)] for t, p in [("Break in leather shoes", "t3_1"), ("  UPPER  ", "x"), ("", ""), ("é", "p")]],
    "select_top_comments": [[c, n, oll.select_top_comments(c, n)] for c, n in [
        ([{"body": "a", "score": 1}, {"body": "b", "score": 3}, {"body": "c", "score": 3}, {"body": "", "score": 9}, {"body": "d", "score": None}, {"body": "e", "score": "7"}, "x", {"body": "f", "score": 2.9}], 3),
        ([], 5), ([{"body": "a", "score": 1}], 0)]],
}
ppost = [
    {"post_id": "t3_abc", "title": "Fit question", "selftext": "x" * 2000, "comments": [{"comment_id": f"t1_{i}", "score": 10, "body": "y" * 500} for i in range(20)]},
    {"post_id": "t3_b", "title": "short", "selftext": "s", "comments": [{"comment_id": "t1_a", "score": 5, "body": "Break in shoes"}, {"comment_id": "t1_b", "score": 4, "body": "[DELETED]"}, {"comment_id": "t1_c", "score": 3, "body": "x"}]},
    {"post_id": "t3_c", "title": "no comments"},
    {"title": "no id", "selftext": "  multi\nline \t text ", "comments": [{"score": 1, "body": "z"}]},
    {"post_id": "t3_d", "title": "t" * 400, "selftext": "s" * 3000, "comments": [{"comment_id": "c", "score": 1, "body": "w" * 700}] * 30},
    {"post_id": "t3_e", "title": "café ☃", "selftext": "é" * 1300, "comments": [{"comment_id": "ce", "score": 1, "body": "ü" * 650}]},
]
OG["prompts"] = [[p, oll.compose_prompt(p)] for p in ppost]
OG["prompt_ids"] = [[p, sorted(oll.collect_prompt_ids(p))] for p in ppost + [{"post_id": 5, "comments": [{"comment_id": 7}, None, {"x": 1}]}]]

raw = {
    "empty_rules": '{"domain_topic":"menswear","rules":[]}',
    "no_rules_key": '{"domain_topic":"workwear"}',
    "empty_obj": "{}",
    "full": json.dumps({"domain_topic": "streetwear", "rules": [{"text": "Break in leather shoes", "rule_type": "guideline", "categories": ["footwear", "fit"], "context_tags": ["office"], "examples": ["e"], "exceptions": ["x"], "rationale": "r", "confidence": 0.9, "citations": [{"source_post_id": "t3_1", "source_url": "http://u", "source_comment_id": "t1_a", "snippet": "  break \n  in  ", "upvotes": 5}], "safety": "low"}]}),
    "minimal_rule": '{"rules":[{"text":"t","rule_type":"absolute","categories":["fit"],"confidence":1}]}',
    "bad_topic": '{"domain_topic":"nope","rules":[]}',
    "bad_rule_type": '{"rules":[{"text":"t","rule_type":"bad","categories":["fit"],"confidence":0.5}]}',
    "empty_categories": '{"rules":[{"text":"t","rule_type":"trend","categories":[],"confidence":0.5}]}',
    "bad_category": '{"rules":[{"text":"t","rule_type":"trend","categories":["zzz"],"confidence":0.5}]}',
    "conf_high": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":1.5}]}',
    "conf_neg": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":-0.1}]}',
    "conf_str": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":"0.7"}]}',
    "conf_str_bad": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":"abc"}]}',
    "conf_bool": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":true}]}',
    "conf_null": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":null}]}',
    "conf_missing": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"]}]}',
    "conf_zero_one": '{"rules":[{"text":"a","rule_type":"trend","categories":["fit"],"confidence":0},{"text":"b","rule_type":"trend","categories":["fit"],"confidence":1.0}]}',
    "upvotes_str": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"snippet":"s","upvotes":"5"}]}]}',
    "upvotes_float_int": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"snippet":"s","upvotes":5.0}]}]}',
    "upvotes_float": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"snippet":"s","upvotes":5.5}]}]}',
    "upvotes_bool": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"snippet":"s","upvotes":true}]}]}',
    "snippet_long": json.dumps({"rules": [{"text": "t", "rule_type": "trend", "categories": ["fit"], "confidence": 0.5, "citations": [{"snippet": "w " * 200}]}]}),
    "snippet_missing": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"source_post_id":"p"}]}]}',
    "snippet_num": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"snippet":5}]}]}',
    "snippet_null": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"citations":[{"snippet":null}]}]}',
    "extra_fields": '{"zzz":1,"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"bonus":[1],"citations":[{"snippet":"s","extra":1}]}]}',
    "text_num": '{"rules":[{"text":5,"rule_type":"trend","categories":["fit"],"confidence":0.5}]}',
    "tags_null": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"context_tags":null}]}',
    "examples_null": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"examples":null}]}',
    "safety_bad": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"safety":"critical"}]}',
    "safety_null": '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":0.5,"safety":null,"rationale":null}]}',
    "rules_null": '{"rules":null}',
    "rules_obj": '{"rules":{}}',
    "topic_null": '{"domain_topic":null,"rules":[]}',
    "not_json": "hello",
    "array": "[]",
    "empty_str": "",
    "trailing": '{"rules":[]} trailing',
    "num": "5",
    "null_json": "null",
    "unicode": '{"rules":[{"text":"caf\\u00e9 \\u2603","rule_type":"trend","categories":["fit"],"confidence":0.25}]}',
    "dup_keys": '{"rules":[],"rules":[{"text":"d","rule_type":"trend","categories":["fit"],"confidence":0.5}]}',
    "cats_str": '{"rules":[{"text":"t","rule_type":"trend","categories":"fit","confidence":0.5}]}',
    "snippet_uniws": json.dumps({"rules": [{"text": "t", "rule_type": "trend", "categories": ["fit"], "confidence": 0.5, "citations": [{"snippet": " a b\x1cc "}]}]}),
}
OG["validate_raw"] = {}
for name, txt in raw.items():
    try:
        m = oll.ModelRuleDigest.model_validate_json(txt)
        OG["validate_raw"][name] = {"raw": txt, "ok": True, "dump": m.model_dump()}
    except oll.ValidationError:
        OG["validate_raw"][name] = {"raw": txt, "ok": False}

# model_digest_to_stored / filter_citations
stored_cases = []
mdig = [oll.ModelRuleDigest.model_validate_json(raw[k]) for k in ("full", "minimal_rule", "extra_fields", "empty_rules")]
mdig.append(oll.ModelRuleDigest.model_validate_json(json.dumps({"domain_topic": "other", "rules": [
    {"text": "keep", "rule_type": "guideline", "categories": ["fit"], "confidence": 0.5, "citations": [{"snippet": "s", "source_post_id": "t3_b", "source_comment_id": "t1_a"}]},
    {"text": "drop hallucinated", "rule_type": "guideline", "categories": ["fit"], "confidence": 0.5, "citations": [{"snippet": "s", "source_post_id": "t3_zzz"}, {"snippet": "s2", "source_comment_id": "t1_nope"}]},
    {"text": "mixed", "rule_type": "guideline", "categories": ["fit"], "confidence": 0.5, "citations": [{"snippet": "ok", "source_comment_id": "t1_c"}, {"snippet": "bad", "source_comment_id": "t1_x"}, {"snippet": "   ", "source_comment_id": "t1_a"}]},
    {"text": "no citation", "rule_type": "guideline", "categories": ["fit"], "confidence": 0.5, "url": "x"}]})))
for pi, p in enumerate([ppost[1], ppost[2], {"post_id": "t3_1", "title": "t", "url": "http://post", "comments": [{"comment_id": "t1_a"}]}]):
    for mi, md in enumerate(mdig):
        pid = str(p.get("post_id", f"post_{pi}"))
        d = oll.model_digest_to_stored(md, p, pid)
        d = oll.assign_rule_ids(d)
        dd = d.model_dump()
        dd["extracted_at"] = "<TS>"
        stored_cases.append({"post": p, "model_digest": md.model_dump(), "post_id": pid, "stored": dd})
OG["stored"] = stored_cases

# --- chat request/response recording (call_ollama + validate_with_retries)
OG["chat"] = {}
LOG.clear()
QUEUE[:] = ["R1"]
oll.AppConfig.TEMPERATURE = 0.1
r = oll.call_ollama("qwen2.5:1.5b-instruct", "hello prompt é")
OG["chat"]["call"] = {"response": r, "requests": list(LOG), "model": "qwen2.5:1.5b-instruct", "prompt": "hello prompt é"}
LOG.clear()
QUEUE[:] = ["not json", '{"rules":[{"text":"t","rule_type":"trend","categories":["fit"],"confidence":5}]}', raw["full"]]
oll.AppConfig.RETRY_ATTEMPTS = 2
with contextlib.redirect_stderr(io.StringIO()):
    vr_res = oll.validate_with_retries("m", "P")
OG["chat"]["retries_ok"] = {"result": vr_res.model_dump() if vr_res else None, "requests": list(LOG), "queue": list(QUEUE), "retry_attempts": 2}
LOG.clear()
QUEUE[:] = ["bad", "bad2"]
oll.AppConfig.RETRY_ATTEMPTS = 1
with contextlib.redirect_stderr(io.StringIO()):
    vr_res = oll.validate_with_retries("m", "P")
OG["chat"]["retries_fail"] = {"result": None if vr_res is None else "x", "requests": list(LOG), "retry_attempts": 1}
LOG.clear()
QUEUE[:] = [{"status": 500, "error": "model not found"}]
try:
    oll.call_ollama("m", "p")
    OG["chat"]["http_500"] = {"raised": False, "requests": list(LOG)}
except Exception as e:  # noqa: BLE001
    OG["chat"]["http_500"] = {"raised": True, "type": type(e).__name__, "requests": list(LOG)}

# --- full CLI run (main) with fake server
rposts = [
    {"post_id": "t3_1", "title": "Shoes", "url": "http://p1", "selftext": "sel", "comments": [{"comment_id": "t1_a", "score": 5, "body": "Break in leather shoes"}, {"comment_id": "t1_b", "score": 3, "body": "[deleted]"}]},
    {"post_id": "t3_2", "title": "Dupe", "comments": [{"comment_id": "t1_c", "score": 1, "body": "same rule"}]},
    {"post_id": "t3_3", "title": "Broken", "comments": []},
    {"title": "No id", "comments": [{"comment_id": "t1_z", "score": 1, "body": "never wear x"}]},
    {"post_id": "t3_5", "title": "Empty", "comments": []},
]
wfix("ollama_posts.json", rposts)


def rule_resp(text, cid="t1_a", conf=0.9):
    return json.dumps({"domain_topic": "menswear", "rules": [{"text": text, "rule_type": "guideline", "categories": ["footwear"], "context_tags": [], "confidence": conf, "citations": [{"snippet": text, "source_comment_id": cid}]}]})


main_resps = ["pong", rule_resp("Break in leather shoes"), rule_resp("break in leather shoes", "t1_c"), "oops", "still oops",
              rule_resp("Never wear x", "t1_z", 1), '{"rules":[]}']
# NB: post 2 text differs only by case but rule_id uses a post-specific hash so it IS novel; make a true dupe via second run below
runs = {}
for label, resps, pre_existing in (("fresh", main_resps, None), ("resume", ["pong"] + main_resps[1:2] + ["{}"] * 4, "from_fresh")):
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        out = td / "rules.jsonl"
        if pre_existing == "from_fresh":
            out.write_text(runs["fresh"]["out_raw"], encoding="utf-8")
        LOG.clear()
        QUEUE[:] = list(resps)
        old = sys.argv
        sys.argv = ["x", "--input", str(FIX / "ollama_posts.json"), "--out", str(out), "--model", "test-model"]
        oll.AppConfig.RETRY_ATTEMPTS = 1
        with contextlib.redirect_stderr(io.StringIO()) as es:
            _, so, exc = capture(oll.main)
        sys.argv = old
        text = out.read_text(encoding="utf-8")
        runs[label] = {"responses": resps, "stdout": norm(so, td, FIX), "exc": exc, "out_raw": text,
                       "out": re.sub(r'"extracted_at": "[^"]*"', '"extracted_at": "<TS>"', text),
                       "requests": list(LOG), "stderr_lines": len(es.getvalue().splitlines()) > 0}
OG["main_runs"] = {k: {kk: vv for kk, vv in v.items() if kk != "out_raw"} for k, v in runs.items()}
# ping failure => exit 1
LOG.clear()
QUEUE[:] = [{"status": 500, "error": "nope"}]
old = sys.argv
sys.argv = ["x", "--input", str(FIX / "ollama_posts.json"), "--out", str(Path(tempfile.gettempdir()) / "never.jsonl")]
with contextlib.redirect_stderr(io.StringIO()):
    _, so, exc = capture(oll.main)
sys.argv = old
OG["ping_fail"] = {"exc": exc}
# bad input file
QUEUE[:] = ["pong"]
sys.argv = ["x", "--input", str(FIX / "invalid.json"), "--out", str(Path(tempfile.gettempdir()) / "never.jsonl")]
with contextlib.redirect_stderr(io.StringIO()):
    _, so, exc = capture(oll.main)
sys.argv = old
OG["bad_input"] = {"exc": exc}
QUEUE[:] = ["pong"]
sys.argv = ["x", "--input", str(FIX / "reddit_nested.json"), "--out", str(Path(tempfile.gettempdir()) / "never.jsonl")]
with contextlib.redirect_stderr(io.StringIO()):
    _, so, exc = capture(oll.main)
sys.argv = old
OG["input_not_list"] = {"exc": exc}
httpd.shutdown()
dump("ollama.json", OG)
print("done")
