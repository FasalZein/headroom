#!/usr/bin/env python3
"""Fake Claude API for the Reset Credit end-to-end run (test-endpoints builds only; never a real
spend endpoint).

    scripts/fake-claude-server.py <port> <dir>

GET /api/oauth/usage answers a 5-hour window at 91 % and a weekly one at 40 % plus a cedar_ember
block with one session grant (g_session) and one weekly grant with two resets (g_weekly). GET
/api/oauth/profile names organization ORG. Each POST /api/organizations/<org>/reset_rate_limits
appends its JSON body to <dir>/spends.log and answers {"result": "reset"} (a request_id seen before
answers already_used and spends nothing); a spent session grant refills the 5-hour window, a weekly
one the weekly window. Every request is logged to <dir>/requests.log."""
import json, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, root = int(sys.argv[1]), sys.argv[2]
ORG = "8f3c2a10-1b2c-4d5e-8f90-0a1b2c3d4e5f"
lock = threading.Lock()
left = {"g_session": 1, "g_weekly": 2}
seen = {}


class H(BaseHTTPRequestHandler):
    def reply(self, status, body):
        with open(f"{root}/requests.log", "a") as log:
            log.write(f"{int(time.time())} {self.command} {self.path} {status}\n")
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        now = int(time.time())
        if self.path.startswith("/api/oauth/profile"):
            return self.reply(200, {"organization": {"uuid": ORG, "plan_display_name": "Max 5x"}})
        if not self.path.startswith("/api/oauth/usage"):
            return self.reply(404, {})
        iso = lambda t: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t))
        with lock:
            grants = [
                {"id": g, "type": g[2:], "resets_left": n, "usable_now": True, "ends_at": iso(now + 20 * 86400)}
                for g, n in left.items() if n > 0
            ]
            session = 0 if any(v == "g_session" for v in seen.values()) else 91
            weekly = 0 if any(v == "g_weekly" for v in seen.values()) else 40
        self.reply(200, {
            "limits": [
                {"kind": "session", "percent": session, "resets_at": iso(now + 3 * 3600)},
                {"kind": "weekly_all", "percent": weekly, "resets_at": iso(now + 4 * 86400)},
            ],
            "cedar_ember": {"eligible": True, "grants": grants},
        })

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"null")
        with lock:
            rid, grant = body.get("request_id"), body.get("grant_id")
            if rid in seen:
                answer = {"result": "already_used"}
            elif left.get(grant, 0) > 0:
                left[grant] -= 1
                seen[rid] = grant
                answer = {"result": "reset"}
            else:
                answer = {"result": "unavailable", "reason": "no_grant"}
            with open(f"{root}/spends.log", "a") as log:
                log.write(json.dumps({"path": self.path, "body": body, "answer": answer["result"]}) + "\n")
        self.reply(200, answer)

    def log_message(self, *a):
        pass


ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
