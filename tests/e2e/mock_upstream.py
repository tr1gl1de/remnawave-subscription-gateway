#!/usr/bin/env python3
"""Mock Remnawave subscription page for the e2e suite.

Every path returns the same deterministic 2 KiB body with a fixed ETag, honours
If-None-Match with 304, and records what it received so the tests can prove what the
gateway did and did not forward. Introspection lives under /__mock/ and is never counted.

  GET /__mock/stats  -> {"count": N, "log": [{"method","path","inm","ims","hwid"}, ...last 200]}
  GET /__mock/reset  -> clears the log

Synthetic data only.
"""
import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MARKER = "MOCK-SUBSCRIPTION-BODY"
BODY = MARKER + "\n" + ("vless://00000000-0000-4000-8000-000000000000@203.0.113.10:443#mock\n" * 40)
BODY = BODY.encode()[:2048].ljust(2048, b"x")
ETAG = '"mock-v1"'
LOCK = threading.Lock()
LOG = []
COUNT = 0


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _json(self, obj):
        data = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _serve(self, head):
        global COUNT
        if self.path.startswith("/__mock/"):
            if self.path == "/__mock/reset":
                with LOCK:
                    LOG.clear()
                    COUNT = 0
                return self._json({"ok": True})
            with LOCK:
                return self._json({"count": COUNT, "log": LOG[-200:]})
        inm = self.headers.get("If-None-Match")
        with LOCK:
            COUNT += 1
            LOG.append(
                {
                    "method": self.command,
                    "path": self.path,
                    "inm": inm,
                    "ims": self.headers.get("If-Modified-Since"),
                    "hwid": self.headers.get("x-hwid"),
                }
            )
        if inm is not None and inm.strip() in (ETAG, "*", "W/" + ETAG):
            self.send_response(304)
            self.send_header("ETag", ETAG)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("ETag", ETAG)
        self.send_header("Content-Length", str(len(BODY)))
        self.end_headers()
        if not head:
            self.wfile.write(BODY)

    def do_GET(self):
        self._serve(False)

    def do_HEAD(self):
        self._serve(True)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 3010
    ThreadingHTTPServer.request_queue_size = 512
    ThreadingHTTPServer(("0.0.0.0", port), Handler).serve_forever()
