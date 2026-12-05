"""Deterministic stand-ins for the model-backed parts so the ORIGINAL beans code can run offline.

- extract.Extractor        -> keyword stub (mirrors fashiondb::beans::extract::StubExtractor)
- SentenceTransformer      -> hash-projection encoder (mirrors fashiondb::embeddings hash embed, 64-d)
  only when FASHIONDB_EMBEDDER=hash; otherwise raises (the original then uses its keyword fallback)
"""
import hashlib
import math
import os
import re
import sys
import types

import numpy as np


def hash_embed(text, dim=64):
    vec = [0.0] * dim
    tokens = (text or "").lower().split() or ["_empty_"]
    for tok in tokens:
        d = hashlib.sha256(tok.encode()).digest()
        for i in range(0, min(len(d), dim)):
            vec[i % dim] += (d[i] - 128) / 128.0
    n = math.sqrt(sum(v * v for v in vec)) or 1.0
    return [v / n for v in vec]


BIAS = hash_embed("fashion rule bias")


def biased_embed(text):
    """hash embedding + 1.5 * constant bias, re-normalised (mirrors fashiondb BiasedHashEmbedder)."""
    t = hash_embed(text)
    v = [a + 1.5 * b for a, b in zip(t, BIAS)]
    n = math.sqrt(sum(x * x for x in v)) or 1.0
    return [x / n for x in v]


class FakeTransformer:
    def __init__(self, *a, **k):
        pass

    def encode(self, texts):
        return np.array([biased_embed(t) for t in texts])


class StubExtractor:
    def extract(self, text):
        if not text or len(text.strip()) < 20:
            return []
        out = []
        for s in re.split(r"[.!?]+", text):
            s = s.strip()
            if len(s) > 20 and any(k in s.lower() for k in ("should", "never", "always", "avoid", "must")):
                out.append({"rule_text": s + ".", "rule_type": "general", "quality_score": 8, "word_count": len(s.split())})
        return out


def install(extract_stub=True):
    st = types.ModuleType("sentence_transformers")
    if os.environ.get("FASHIONDB_EMBEDDER") == "hash":
        st.SentenceTransformer = FakeTransformer
    else:
        def _raise(*a, **k):
            raise RuntimeError("no model")
        st.SentenceTransformer = _raise
    sys.modules["sentence_transformers"] = st
    if extract_stub:
        ex = types.ModuleType("extract")
        ex.Extractor = StubExtractor
        sys.modules["extract"] = ex
