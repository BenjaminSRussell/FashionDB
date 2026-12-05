"""Minimal praw/prawcore replacement that speaks the same simplified HTTP protocol as the Rust client.

Endpoints (base = $FASHIONDB_REDDIT_BASE):
  POST /api/v1/access_token   basic auth client_id:secret, form grant_type=refresh_token&refresh_token=..
  GET  /api/v1/me
  GET  /r/{sub}/about
  GET  /r/{sub}/search        q, restrict_sr=1, sort, t, limit, raw_json=1, [after]
  GET  /comments/{id}         sort, raw_json=1
"""
import os
import types
from urllib.parse import urlsplit

import requests

BASE = os.environ["FASHIONDB_REDDIT_BASE"].rstrip("/")


class PrawcoreException(Exception):
    pass


class Redirect(PrawcoreException):
    pass


class Forbidden(PrawcoreException):
    pass


exceptions = types.SimpleNamespace(PrawcoreException=PrawcoreException, Redirect=Redirect, Forbidden=Forbidden)


class _Comments:
    def __init__(self, sub):
        self._sub = sub
        self._list = None

    def _load(self):
        if self._list is None:
            r = self._sub._reddit._get(
                f"/comments/{self._sub.id}", {"sort": self._sub.comment_sort, "raw_json": 1}
            )
            kids = r[1]["data"]["children"]
            self._top = [k for k in kids if k["kind"] == "t1"]
            self._list = True

    def replace_more(self, limit=0):
        self._load()

    def list(self):
        self._load()
        out, queue = [], list(self._top)
        while queue:
            c = queue.pop(0)
            d = c["data"]
            out.append(types.SimpleNamespace(id=d["id"], body=d["body"], score=d["score"]))
            rep = d.get("replies")
            if rep:
                queue.extend(k for k in rep["data"]["children"] if k["kind"] == "t1")
        return out


class _Submission:
    def __init__(self, reddit, d):
        self._reddit = reddit
        for k in ("id", "title", "score", "permalink", "link_flair_text", "selftext"):
            setattr(self, k, d.get(k))
        self.fullname = d["name"]
        self.comment_sort = "confidence"
        self.comments = _Comments(self)


class _Subreddit:
    def __init__(self, reddit, name):
        self._reddit, self.name = reddit, name

    @property
    def id(self):
        return self._reddit._get(f"/r/{self.name}/about")["data"]["id"]

    def search(self, query, sort="relevance", time_filter="all", limit=None):
        after, remaining = None, limit
        while True:
            page = 100 if remaining is None else min(100, remaining)
            params = {"q": query, "restrict_sr": 1, "sort": sort, "t": time_filter, "limit": page, "raw_json": 1}
            if after:
                params["after"] = after
            data = self._reddit._get(f"/r/{self.name}/search", params)["data"]
            for ch in data["children"]:
                yield _Submission(self._reddit, ch["data"])
                if remaining is not None:
                    remaining -= 1
                    if remaining <= 0:
                        return
            after = data.get("after")
            if not after:
                return


class Reddit:
    def __init__(self, client_id, client_secret, refresh_token, user_agent):
        self._a = (client_id, client_secret, refresh_token, user_agent)
        self._tok = None
        self.user = types.SimpleNamespace(me=lambda: types.SimpleNamespace(name=self._get("/api/v1/me")["name"]))

    def _token(self):
        cid, sec, rt, ua = self._a
        r = requests.post(
            BASE + "/api/v1/access_token",
            auth=(cid, sec),
            data={"grant_type": "refresh_token", "refresh_token": rt},
            headers={"User-Agent": ua},
        )
        if r.status_code != 200:
            raise Exception(f"received {r.status_code} HTTP response")
        return r.json()["access_token"]

    def _get(self, path, params=None):
        if self._tok is None:
            self._tok = self._token()
        r = requests.get(
            BASE + path,
            params=params,
            headers={"User-Agent": self._a[3], "Authorization": "bearer " + self._tok},
            allow_redirects=False,
        )
        if 300 <= r.status_code < 400:
            raise Redirect("Redirect to " + urlsplit(r.headers.get("Location", "")).path)
        if r.status_code == 403:
            raise Forbidden("received 403 HTTP response")
        if r.status_code != 200:
            raise PrawcoreException(f"received {r.status_code} HTTP response")
        return r.json()

    def subreddit(self, name):
        return _Subreddit(self, name)
