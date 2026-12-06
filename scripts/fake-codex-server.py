#!/usr/bin/env python3
"""Fake Codex usage endpoint for end-to-end runs (test-endpoints builds only).

    scripts/fake-codex-server.py <port> <dir>

Each GET /backend-api/wham/usage reads <dir>/control.json, such as
{"status": 200, "used": 42} or {"status": 429, "retry_after": 600}, answers with it, and appends
"<unix time> <path> <status>" to <dir>/requests.log. "shape": "changed" answers 200 with a body
that lacks rate_limit's windows' fields (a changed response shape). "delay" (seconds) holds the
answer back; "primary_reset_in" (seconds, default 3 h) sets the first window's Window Reset, or
"reset_at" (unix time) fixes it."""
import json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, root = int(sys.argv[1]), sys.argv[2]


class H(BaseHTTPRequestHandler):
    def do_GET(self):
        with open(f"{root}/control.json") as f:
            c = json.load(f)
        status = int(c.get("status", 200))
        time.sleep(float(c.get("delay", 0)))
        now = int(time.time())
        with open(f"{root}/requests.log", "a") as log:
            log.write(f"{now} {self.path} {status}\n")
        if status == 200 and c.get("shape") == "changed":
            body = {"plan_type": "plus", "limits": [{"pct": c.get("used", 0)}]}
        elif status == 200:
            body = {
                "plan_type": "plus",
                "rate_limit": {
                    "allowed": True,
                    "limit_reached": False,
                    "primary_window": {"used_percent": c.get("used", 0), "limit_window_seconds": 18000,
                                       "reset_at": int(c.get("reset_at", now + int(c.get("primary_reset_in", 3 * 3600))))},
                    "secondary_window": {"used_percent": c.get("weekly", 5), "limit_window_seconds": 604800,
                                         "reset_at": now + 4 * 86400},
                },
            }
        else:
            body = {"error": status}
        data = json.dumps(body).encode()
        self.send_response(status)
        if "retry_after" in c:
            self.send_header("Retry-After", str(c["retry_after"]))
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
