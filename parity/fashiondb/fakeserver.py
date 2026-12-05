"""Tiny scripted HTTP server shared (as a protocol) by the Python golden generator and the Rust tests.

A scenario directory contains routes.json: a list of
  {"method": "GET", "path": "/x", "query": {"k": "v"}?, "status": 200,
   "content_type": "text/html; charset=utf-8"?, "body": "..." | "body_file": "x.html"}
First route matching method + path (+ every listed query pair) wins; otherwise 404.
Every request is logged as one canonical line (see log_line()).
"""
from __future__ import annotations

import base64
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit


def canon_query(pairs):
    return "&".join(f"{k}={v}" for k, v in sorted(pairs))


def log_line(method, target, headers, body: bytes) -> str:
    sp = urlsplit(target)
    q = canon_query(parse_qsl(sp.query, keep_blank_values=True))
    line = f"{method} {sp.path}" + (f"?{q}" if q else "")
    auth = headers.get("Authorization", "")
    if auth.lower().startswith("basic "):
        auth = "basic:" + base64.b64decode(auth[6:]).decode()
    elif auth.lower().startswith("bearer "):
        auth = "bearer:" + auth[7:]
    ctype = headers.get("Content-Type", "")
    b = ""
    if body:
        if "json" in ctype:
            b = json.dumps(json.loads(body), sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        elif "x-www-form-urlencoded" in ctype:
            b = canon_query(parse_qsl(body.decode(), keep_blank_values=True))
        else:
            b = body.decode(errors="replace")
    return f"{line} ua={headers.get('User-Agent', '')} auth={auth} body={b}"


class FakeServer:
    def __init__(self, scenario_dir: Path):
        self.dir = Path(scenario_dir)
        self.routes = json.loads((self.dir / "routes.json").read_text(encoding="utf-8"))
        self.log: list[str] = []
        outer = self

        class H(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, *a):  # silence
                pass

            def _do(self):
                n = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(n) if n else b""
                outer.log.append(log_line(self.command, self.path, self.headers, body))
                sp = urlsplit(self.path)
                q = dict(parse_qsl(sp.query, keep_blank_values=True))
                for r in outer.routes:
                    if r["method"] != self.command or r["path"] != sp.path:
                        continue
                    if any(q.get(k) != v for k, v in (r.get("query") or {}).items()):
                        continue
                    if "body_file" in r:
                        data = (outer.dir / r["body_file"]).read_bytes()
                    else:
                        data = r.get("body", "").encode()
                    self.send_response(r.get("status", 200))
                    self.send_header("Content-Type", r.get("content_type", "text/html; charset=utf-8"))
                    for k, v in (r.get("headers") or {}).items():
                        self.send_header(k, v)
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()

            do_GET = do_POST = _do

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *a):
        self.httpd.shutdown()
        self.httpd.server_close()
