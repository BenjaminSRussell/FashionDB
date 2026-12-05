"""Unit-level goldens (pure functions + injected-model paths) from the ORIGINAL Python code -> golden/units.json."""
from __future__ import annotations

import difflib
import json
import math
import os
import sqlite3
import struct
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / "beans"))
sys.path.insert(0, str(ROOT / "reddit_db"))
sys.path.insert(0, str(HERE / "shims"))

JSON_TEXTS = [
    '{"a": 1, "b": [1, 2, {"c": null}], "d": {}, "e": [], "f": "x"}',
    '[1.0, 0.1, 1e16, 1e-5, 123456789.123456789, -0.0, 1e22, 1.5e-7, 100000.0, 1e15, 12345678901234567890]',
    '{"u": "café — 👔 \\u0000 \\n \\t \\" \\\\ \\u001f \\u007f", "kéy": true}',
    '{"nested": {"deep": [[], [[]], {"x": {}}]}, "n": -12, "t": false}',
    '"just a string"', '42', '[]', '{}',
]
FLOATS = [0.0, 1.0, 0.1, 0.30000000000000004, 1e16, 1e15, 9999999999999998.0, 1e-4, 1e-5, 0.00012345, 123456.789, 5e-324, 1.7976931348623157e308, 2.5, 100.0, 85.71428571428571, 66.67, 7.5]
SEQ = [
    ("always match your belt to your shoes", "always match your belt to your shoe"),
    ("", ""), ("a", ""), ("abc", "abc"), ("abcd", "bcde"), ("café au lait", "cafe au lait"),
    ("never wear white socks with a suit", "always wear white socks with a business suit"),
    ("x" * 250, "x" * 240 + "y" * 10),
    (("ab " * 120).strip(), ("ba " * 120).strip()),
    ("the quick brown fox " * 12, "the quick brown dog " * 12 + "extra tail"),
    ("lorem ipsum dolor sit amet " * 9, "dolor sit amet lorem ipsum " * 9),
]
NORMALIZE = ["Hello, World!!  It's   me", "Été chic — DON'T", "   ", "tabs\tand\nnewlines", "snake_case_word 123"]
EMBED_TEXTS = ["white socks business suit", "", "  UPPER lower  ", "café élégant", "a " * 50]
KEYS = [("Never wear white socks", None), ("  Never wear white socks  ", "https://x.example/a "), ("A", "u"), ("École", ""), ("", None)]
EXTRACT_JSON = [
    '{"has_fashion_rule": true, "rules": [{"rule_text": "Never do x", "rule_type": "fit", "quality_score": 7}]}',
    'Sure! Here you go: {"has_fashion_rule": true, "rules": [{"rule_text": "A", "quality_score": 9,},],} thanks',
    'no json at all', '', '{"has_fashion_rule": false, "rules": []}', '   {"a": {"b": {"c": 1}}}   ',
    '{"a": 1} and {"b": 2}', '[1,2,3]', '{"unterminated": ', '```json\n{"has_fashion_rule": true, "rules": []}\n```',
]
RULE_TYPE_TEXTS = ["a tight FIT", "match colour and print", "formal vs casual dress code", "wear a watch", "this is style", "random text", "size matters and color too"]
LLM_CASES = [
    ("Never button the bottom button of a suit jacket, it is bad form.", '{"has_fashion_rule": true, "rules": [{"rule_text": "Never button the bottom button of a suit jacket", "rule_type": "formality", "quality_score": 9}]}'),
    ("Shirt cuffs should show about half an inch beyond the jacket sleeve always.", 'Here: {"has_fashion_rule": true, "rules": [{"rule_text": "Show half an inch of cuff", "rule_type": "fit", "quality_score": 8, "word_count": 99},]}'),
    ("Check out our top 10 fashion tips for this season everyone!", '{"has_fashion_rule": false, "rules": []}'),
    ("Garbage response test text that is long enough to be processed ok.", "I cannot comply."),
    ("L" * 2300, '{"has_fashion_rule": true, "rules": [{"rule_text": "Long input rule text here", "rule_type": "general", "quality_score": 5}]}'),
    ("short", '{"has_fashion_rule": true, "rules": []}'),
]
TRANSFORMER_TEXTS = [
    "You should always wear a belt that matches your shoes for a formal outfit. Buy now! Casual style is about fit and color coordination of clothes. Short one.",
    "Nothing relevant here at all, just weather talk and sports results today.",
    "Wear a dark formal suit to a business dinner; pair shoes and accessories carefully with a watch? Yes! Match color and pattern.",
]
VALIDATOR_RULES = [
    {"rule_text": "Always match your belt to your shoes."}, {"rule_text": "never lower case start."}, {"rule_text": "Always match belts and shoes"},
    {"rule_text": "Should you wear a suit with brown shoes?"}, {"rule_text": "Wear it."}, {"rule_text": "Always wear a very long suit " + "word " * 30 + "."},
    {"rule_text": "Always buy a shirt from our shop today."}, {"rule_text": "Wear what you like, honestly, truly."}, {"rule_text": "Always eat well and sleep early tonight."},
    {"rule_text": "Always Wear Your Best Suit To Every Event Today."}, {"rule_text": "Always wear a suit.", "word_count": 12}, {"rule_text": "Always wear a suit.", "word_count": 2.5},
    {"rule_text": ""}, {}, {"rule_text": "Always click here for the best shirt style."}, {"rule_text": "You must wear a tie, I've heard so for each suit."},
    {"rule_text": "Étoile: always wear a good suit jacket here."}, {"rule_text": "Always pay $20 for a shirt that you wear."}, {"rule_text": "Always ensure your jacket fits well, it is best."},
]
CLEAN_RULES = [
    {"rule_text": "Always pair a navy blazer with charcoal grey trousers for formal interviews", "quality_score": 8},
    {"rule_text": "Check out our newsletter to learn more about style", "quality_score": 8},
    {"rule_text": "Wear it", "quality_score": 9}, {"rule_text": "You should avoid low quality ideas about shoes always", "quality_score": 3},
    {"rule_text": "Visit the home page to search for shirts you should buy today", "quality_score": 9},
    {"rule_text": "Consider matching your belt and your shoes together for a polished outfit", "quality_score": 7.5},
    {"rule_text": "Consider pairing shoes with a subscribe™ jacket you must wear", "quality_score": 7}, {"quality_score": 8}, {"rule_text": "Try a ®ed shirt look", "quality_score": 7},
    {"rule_text": "Should wear this suit.", "quality_score": 7}, {"rule_text": "Dress to avoid sections", "quality_score": "9" if False else 9},
]
HTML = [
    "<html><body><article><h1>Title of the big guide to everything</h1><p>Paragraph one is quite long enough to survive the filter.</p><p>tiny</p></article></body></html>",
    "<html><body><main><p>Main paragraph text that is long enough to be included here ok.</p><ul><li>List <b>item</b> with <i>inline</i> markup that is long enough to count.</li></ul></main></body></html>",
    "<html><body><div class='post-content'><p>Inside post content div with a sufficiently long paragraph of text.</p></div><div class='widget'><p>Widget text that is long enough but removed by the class filter.</p></div></body></html>",
    "<html><body><p>Entities &amp; &lt;things&gt; &mdash; café are decoded in this sufficiently long paragraph.</p><!-- a comment that is long enough to count if it were text -->\n<p>  Whitespace   collapsing\n  across\tlines in a long enough paragraph here.  </p></body></html>",
    "<html><body><nav><p>Nav text which is long enough to count but removed.</p></nav><div class='article-body'><h2>Heading level two long enough to count as text</h2><p>Para with<br>break tag inside is long enough to count.</p></div></body></html>",
    "<html><body><div class='header-bar'><p>Contains the letters ad so it is removed by selector.</p></div><p>Plain paragraph outside any container that is long enough to keep.</p></body></html>",
    "<html><body><script>alert('x should never appear in the output at all, really not')</script><style>p{color:red}</style><p>Only this paragraph with a long enough text remains.</p></body></html>",
    "",
    "<html><body><ol><li>First numbered rule you should always follow in the wardrobe.</li><li>Second numbered rule: never wear a belt with brown shoes at formal events.</li></ol></body></html>",
]
CANDIDATE_HTML = [
    HTML[0], HTML[1], HTML[8],
    "<html><body><article><p>1. Always match your shoes with your belt for a clean look. 2. Never wear white socks with a suit jacket ever. 3) Avoid pairing patterns on patterns in outfits.</p><p>You should never roll your sleeves above the elbow because it looks sloppy overall.</p><p>Plain paragraph without any advice words but it is long enough to be a line really.</p></article></body></html>",
    "<html><body><div class='content'><ul><li>Item one long enough to be a candidate item okay.</li><li>Item one long enough to be a candidate item okay.</li></ul></div><main><p>main should be skipped because content div is found first, really long text, always.</p></main></body></html>",
    "<html><body><p>Duplicate candidate paragraph that must never appear twice in the output list here.</p><p>Duplicate candidate paragraph that must never appear twice in the output list here.</p></body></html>",
]
URLJOIN = [("http://h:1", "/a/b"), ("http://h:1", "rules/x?y=1"), ("http://h:1", "#frag"), ("http://h:1", "mailto:a@b.c"), ("http://h:1", "https://o.example/p"),
           ("http://h:1", "//cdn.example/x"), ("http://h:1", "/a/../b/./c"), ("http://h:1", "/guide/suits#fit"), ("https://h", "/x?q=a b")]
CLASSIFY = ["You should never wear a brown belt with black shoes.", "Buy our newsletter today for exclusive deals on suits!", "Always match your jacket and pants.",
            "Never forget the weather forecast.", "A tie must fit properly and match the shirt well.", "Sleeve cuffs: avoid showing too much shirt cuff here."]
STANDARDIZE = [{"text": "Match the belt width and fit of your trousers with the shoe color today, always.", "source": "https://x.example/a?b=1"},
               {"text": "Avoid a loud tie.", "source": "http://y.example:8080/p"}, {"text": "Dress code formal or casual should drive your sleeve choice always.", "source": "https://z.example"},
               {"text": "Pair and combine the trend of fashion in all your style choices.", "source": "https://z.example/q"}, {"text": "Nothing special about this plain sentence at all.", "source": "https://z.example/r"},
               {"text": "The watch and belt are accessories to wear with a tie.", "source": "https://z.example/t"}]


def seq_ratio(a, b):
    return difflib.SequenceMatcher(None, a, b).ratio()


def main(golden: Path):
    import stubs
    import numpy as np  # noqa
    os.environ["FASHIONDB_EMBEDDER"] = "hash"
    stubs.install(extract_stub=False)
    from fashiondb import embeddings as emb
    from fashiondb.db import rule_key_for
    import extract as ex_mod
    import clean as clean_mod
    import validate as val_mod
    import distill as dist_mod
    import scrape as scrape_mod
    import discover_and_extract as de_mod
    import request_budget as rb
    import scrape_checkpoint as sc
    from urllib.parse import urljoin, urlparse

    U: dict = {}
    U["json"] = []
    for t in JSON_TEXTS:
        v = json.loads(t)
        U["json"].append({"text": t, "compact": json.dumps(v), "i2": json.dumps(v, indent=2), "i2_utf8": json.dumps(v, indent=2, ensure_ascii=False),
                          "i4_utf8": json.dumps(v, indent=4, ensure_ascii=False), "compact_utf8": json.dumps(v, ensure_ascii=False)})
    U["float_repr"] = [{"f": repr(f) if False else f, "repr": repr(f)} for f in FLOATS]
    U["seqmatcher"] = [{"a": a, "b": b, "ratio": seq_ratio(a, b)} for a, b in SEQ]
    d = dist_mod.Distiller("x", "y")
    U["normalize"] = [{"in": t, "out": d._normalize(t)} for t in NORMALIZE]
    U["hash_embed"] = []
    for t in EMBED_TEXTS:
        v = emb._hash_embed(t)
        U["hash_embed"].append({"text": t, "vec": v, "f32": emb._unpack(emb._pack(v), 64)})
    U["rule_key"] = [{"claim": c, "url": u, "key": rule_key_for(c, u)} for c, u in KEYS]
    # --- extractor (original class, model parts injected)
    e = ex_mod.Extractor.__new__(ex_mod.Extractor)
    e.use_mlx = False
    U["extract_json"] = [{"text": t, "out": e._extract_json(t)} for t in EXTRACT_JSON]
    U["rule_type"] = [{"text": t, "out": e._determine_rule_type(t)} for t in RULE_TYPE_TEXTS]
    U["system_prompt_sha"] = __import__("hashlib").sha256(ex_mod.SYSTEM_PROMPT.encode()).hexdigest()
    U["prompt"] = [{"text": "Never button the bottom button of a suit jacket", "prompt": e._create_prompt("Never button the bottom button of a suit jacket")}]
    U["llm"] = []
    for text, resp in LLM_CASES:
        e2 = ex_mod.Extractor.__new__(ex_mod.Extractor)
        e2.use_mlx, e2.model, e2.tokenizer, e2.transformer = True, object(), object(), None
        seen = {}

        def fake_generate(model, tok, prompt=None, max_tokens=None, verbose=None, _r=resp, _s=seen):
            _s["prompt"] = prompt
            _s["max_tokens"] = max_tokens
            return _r
        ex_mod.generate = fake_generate
        out = e2.extract(text)
        U["llm"].append({"text": text, "response": resp, "rules": out, "prompt": seen.get("prompt"), "max_tokens": seen.get("max_tokens")})
    U["transformer"] = []
    et = ex_mod.Extractor.__new__(ex_mod.Extractor)
    et.use_mlx, et.model, et.tokenizer, et.transformer = False, None, None, stubs.FakeTransformer()
    for t in TRANSFORMER_TEXTS:
        U["transformer"].append({"text": t, "rules": et.extract(t)})
    # --- validator / cleaner
    v = val_mod.Validator()
    U["validator"] = []
    for r in VALIDATOR_RULES:
        ok, err = v._check(r)
        U["validator"].append({"rule": r, "ok": ok, "err": err})
    U["cleaner"] = []
    for cfgd in [dict(), dict(min_word_count=3, max_word_count=9, min_quality_score=5)]:
        cl = clean_mod.RuleCleaner(clean_mod.RuleValidationConfig(**cfgd))
        U["cleaner"].append({"config": cfgd, "results": [{"rule": r, "res": cl.validate_rule(r)} for r in CLEAN_RULES]})
    # --- html
    sc_ = scrape_mod.Scraper.__new__(scrape_mod.Scraper)
    U["html_text"] = [{"html": h, "text": sc_._extract_text(h)} for h in HTML]
    U["domain"] = [{"url": u, "domain": sc_._domain(u)} for u in ["http://a.example/x", "http://h:1", "nonsense", "a/b/c", "https://x.y.z:99/p?q"]]
    de0 = _discover(de_mod, model=False)
    de1 = _discover(de_mod, model=True)
    U["candidates"] = [{"html": h, "source": "http://s.example/p", "out": de0.extract_candidates(h, "http://s.example/p")} for h in CANDIDATE_HTML]
    U["urljoin"] = []
    for b, h in URLJOIN:
        full = urljoin(b, h)
        p = urlparse(full)
        U["urljoin"].append({"base": b, "href": h, "full": full, "netloc": p.netloc, "path": p.path})
    U["classify"] = {"fallback": de0.is_fashion_rule(CLASSIFY), "hash_model": [bool(x) for x in de1.is_fashion_rule(CLASSIFY)], "texts": CLASSIFY}
    U["standardize"] = {"fallback": de0.standardize(STANDARDIZE), "hash_model": de1.standardize(STANDARDIZE), "input": STANDARDIZE}
    # --- request budget scenarios
    U["budget"] = []
    for rpm, daily, calls in [(1000, 3, [None] * 5), (2, 10, [1000.0] * 4), (60, 5, [100.0, 100.5, 101.0, 130.0, 130.0]), (3, 100, [0.0, 0.0, 0.0, 0.0, 5.0, 61.0, 61.0]),
                              (0, 2, [10.0, 10.0, 10.0]), (120, 4, [500.0, 500.2, 500.2, 1000.0])]:
        b = rb.RequestBudget(requests_per_minute=rpm, daily_max=daily)
        sleeps, res = [], []
        for now in calls:
            n0 = len(sleeps)
            r = b.wait_turn(now=now, sleep=sleeps.append) if now is not None else b.wait_turn(sleep=lambda s: None)
            res.append({"now": now, "ok": r, "sleeps": sleeps[n0:] if now is not None else [], "remaining": b.remaining_today(), "exhausted": b.exhausted})
        U["budget"].append({"rpm": rpm, "daily": daily, "calls": res})
    # --- checkpoint ops
    ops = [("get", "a"), ("skip", "a", "t3_aaa", False), ("set", "a", "t3_bbb"), ("get", "a"), ("skip", "a", "t3_aaa", False), ("skip", "a", "t3_bbb", False),
           ("skip", "a", "t3_ccc", False), ("skip", "a", "t3_aaa", True), ("skip", "a", "", False), ("skip", "b", "t3_aaa", False), ("set", "a", "t3_zzz"), ("get", "a")]
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
        store = sc.CheckpointStore(Path(td) / "x" / "cp.sqlite")
        out = []
        for op in ops:
            if op[0] == "get":
                cp = store.get(op[1])
                out.append({"op": op, "res": None if cp is None else {"subreddit": cp.subreddit, "last_fullname": cp.last_fullname}})
            elif op[0] == "set":
                cp = store.set(op[1], op[2])
                out.append({"op": op, "res": {"subreddit": cp.subreddit, "last_fullname": cp.last_fullname}})
            else:
                out.append({"op": op, "res": store.should_skip(op[1], op[2], full=op[3])})
        U["checkpoint"] = out
    (golden / "units.json").write_text(json.dumps(U, indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
    print("wrote units.json")


def _discover(de_mod, model: bool):
    import stubs
    de_mod.SentenceTransformer = stubs.FakeTransformer if model else None
    return de_mod.DiscoverExtract(delay=0)


if __name__ == "__main__":
    main(HERE / "golden")
