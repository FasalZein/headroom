#!/usr/bin/env python3
"""Fake CLIProxyAPI management API for Headroom's Proxy Hub end-to-end runs (ticket #17).

    scripts/fake-cliproxy-server.py <port> <dir>

Follows cliproxy-source internal/api/handlers/management (auth_files.go, api_tools.go):
GET /v0/management/auth-files lists four auth files (Claude, Codex, xAI, a disabled Codex);
POST /v0/management/api-call relays a Provider request: it answers from the recorded fixtures in
crates/providers/tests/fixtures by upstream URL. The management key is the first line of
<dir>/key (re-read per request, so a run can change it); a wrong key gets HTTP 401. Every request
is logged to <dir>/requests.log as JSON: path, whether the key matched, and the api-call body
(which holds $TOKEN$, never a token, and never the key).
"""
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT, DIR = int(sys.argv[1]), sys.argv[2]
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "providers", "tests", "fixtures")
UPSTREAM = {
    "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1": "claude/usage-live-max.json",
    "https://api.anthropic.com/api/oauth/profile": "claude/profile-live-max.json",
    "https://chatgpt.com/backend-api/wham/usage": "codex/plus-both-windows.json",
    "https://cli-chat-proxy.grok.com/v1/billing?format=credits": "grok/monthly.json",
}
FILES = [
    {"id": "claude-hub.json", "name": "claude-hub.json", "provider": "claude", "auth_index": "a1",
     "email": "claude-hub@example.com", "disabled": False},
    {"id": "codex-hub.json", "name": "codex-hub.json", "provider": "codex", "auth_index": "b2",
     "email": "codex-hub@example.com", "disabled": False, "id_token": {"chatgpt_account_id": "acct-e2e"}},
    {"id": "xai-hub.json", "name": "xai-hub.json", "provider": "xai", "auth_index": "c3",
     "email": "xai-hub@example.com", "disabled": False},
    {"id": "codex-off.json", "name": "codex-off.json", "provider": "codex", "auth_index": "d4",
     "email": "codex-off@example.com", "disabled": True},
]
# CLIPROXY_SECOND_CODEX=1 (e2e-unify): a second enabled Codex login, another ChatGPT account. Each
# enabled Codex login then has its own Reset Credits (CREDITS: auth_index -> count): wham/usage
# reports the count, GET wham/rate-limit-reset-credits lists "<auth_index>-credit_<i>", and each
# POST .../consume is appended to <dir>/spends.log as {"auth_index", "credit_id"} and answers "reset".
CREDITS = {}
if os.environ.get("CLIPROXY_SECOND_CODEX") == "1":
    CREDITS = {"b2": 1, "e5": 2}
    FILES.append({"id": "codex-two.json", "name": "codex-two.json", "provider": "codex", "auth_index": "e5",
                  "email": "codex-two@example.com", "disabled": False,
                  "id_token": {"chatgpt_account_id": "acct-e2e-2"}})


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, doc):
        body = json.dumps(doc).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def handle_any(self, body):
        with open(os.path.join(DIR, "key")) as f:
            key = f.readline().strip()
        key_ok = self.headers.get("Authorization") == "Bearer " + key
        with open(os.path.join(DIR, "requests.log"), "a") as log:
            log.write(json.dumps({"path": self.path, "key_ok": key_ok, "body": body}) + "\n")
        if not key_ok:
            return self.reply(401, {"error": "invalid management key"})
        if self.command == "GET" and self.path == "/v0/management/auth-files":
            return self.reply(200, {"files": FILES})
        if self.command == "POST" and self.path == "/v0/management/api-call":
            call = json.loads(body)
            if call.get("header", {}).get("Authorization") != "Bearer $TOKEN$":
                return self.reply(400, {"error": "no $TOKEN$ placeholder"})
            who = call.get("auth_index")
            wham = "https://chatgpt.com/backend-api/wham/"
            if who in CREDITS and call["url"].startswith(wham):
                return self.credits(who, call)
            fixture = UPSTREAM.get(call["url"])
            if fixture is None:
                return self.reply(200, {"status_code": 404, "header": {}, "body": "not found"})
            with open(os.path.join(ROOT, fixture)) as f:
                return self.reply(200, {"status_code": 200, "header": {"Content-Type": ["application/json"]},
                                        "body": f.read()})
        return self.reply(404, {"error": "not found"})

    def credits(self, who, call):
        """The per-login Reset Credits of CREDITS (see there)."""
        spends_path = os.path.join(DIR, "spends.log")
        spent = []
        if os.path.exists(spends_path):
            with open(spends_path) as f:
                spent = [json.loads(line) for line in f if line.strip()]
        left = [f"{who}-credit_{i}" for i in range(CREDITS[who])
                if not any(s["auth_index"] == who and s["credit_id"] == f"{who}-credit_{i}" for s in spent)]
        url = call["url"]
        if url.endswith("/wham/usage"):
            with open(os.path.join(ROOT, "codex/plus-both-windows.json")) as f:
                doc = json.load(f)
            doc["rate_limit_reset_credits"] = {"available_count": len(left)}
            out = doc
        elif url.endswith("/wham/rate-limit-reset-credits"):
            out = {"credits": [{"id": c, "status": "available", "expires_at": f"2099-01-{10 + i:02d}T00:00:00Z"}
                               for i, c in enumerate(left)]}
        elif url.endswith("/wham/rate-limit-reset-credits/consume"):
            data = json.loads(call.get("data") or "{}")
            with open(spends_path, "a") as f:
                f.write(json.dumps({"auth_index": who, "credit_id": data.get("credit_id")}) + "\n")
            out = {"code": "reset"}
        else:
            return self.reply(200, {"status_code": 404, "header": {}, "body": "not found"})
        return self.reply(200, {"status_code": 200, "header": {"Content-Type": ["application/json"]},
                                "body": json.dumps(out)})

    def do_GET(self):
        self.handle_any("")

    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        self.handle_any(self.rfile.read(n).decode())


HTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
