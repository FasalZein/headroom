#!/usr/bin/env python3
"""Fake Codex usage endpoint for end-to-end runs (test-endpoints builds only).

    scripts/fake-codex-server.py <port> <dir>

Each GET /backend-api/wham/usage reads <dir>/control.json, such as
{"status": 200, "used": 42} or {"status": 429, "retry_after": 600}, answers with it, and appends
"<unix time> <path> <status>" to <dir>/requests.log. "shape": "changed" answers 200 with a body
that lacks rate_limit's windows' fields (a changed response shape). "delay" (seconds) holds the
answer back; "primary_reset_in" (seconds, default 3 h) sets the first window's Window Reset, or
"reset_at" (unix time) fixes it; "weekly" (percent used) and "weekly_reset_at" (unix time, default
4 days ahead) do the same for the second window.

Reset Credits (ticket #27): "credits" (count) adds rate_limit_reset_credits to wham/usage and
answers GET .../wham/rate-limit-reset-credits with that many credits (credit_0 … credit_<n-1>,
credit_i expiring 2099-01-(n - i), so the higher id expires first); each POST .../consume appends
its JSON body to <dir>/spends.log (a key already spent answers already_redeemed and spends nothing) and answers by the next entry of "consume" (one per call, the
last repeats): "ok" (code reset; one credit fewer), "refuse" (code no_credit), "fail" (HTTP 503), "unauth" (HTTP 401: an expired token)
or "delay:<s>" (holds the answer back, then ok)."""
import json, os, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, root = int(sys.argv[1]), sys.argv[2]
lock, calls = threading.Lock(), [None, 0]


def spends():
    try:
        with open(f"{root}/spends.log") as f:
            return [json.loads(line) for line in f]
    except FileNotFoundError:
        return []


def spent():
    """Credits spent: distinct redeem_request_ids answered ok (a repeated key spends nothing)."""
    return len({s["body"].get("redeem_request_id") for s in spends() if s["answer"] == "ok"})


class H(BaseHTTPRequestHandler):
    def send_json(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        with open(f"{root}/control.json") as f:
            c = json.load(f)
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"null")
        # Calls are counted on arrival (a held answer is not in spends.log yet); a new control.json resets it.
        global calls
        with lock:
            stamp = os.stat(f"{root}/control.json").st_mtime_ns
            if calls[0] != stamp:
                calls[:] = [stamp, 0]
            n = calls[1]
            calls[1] += 1
        plan = c.get("consume", ["ok"])
        how = plan[min(n, len(plan) - 1)]
        if how.startswith("delay:"):
            time.sleep(float(how.split(":")[1]))
            how = "ok"
        key = (body or {}).get("redeem_request_id")
        if how == "ok" and any(s["body"].get("redeem_request_id") == key and s["answer"] in ("ok", "again") for s in spends()):
            how = "again"
        with open(f"{root}/spends.log", "a") as log:
            log.write(json.dumps({"at": int(time.time()), "path": self.path, "body": body, "answer": how}) + "\n")
        with open(f"{root}/requests.log", "a") as log:
            log.write(f"{int(time.time())} POST {self.path} {how}\n")
        if how == "fail":
            self.send_json(503, {"error": "unavailable"})
        elif how == "unauth":
            self.send_json(401, {"error": "unauthorized"})
        elif how == "refuse":
            self.send_json(200, {"code": "no_credit"})
        elif how == "again":
            self.send_json(200, {"code": "already_redeemed"})
        else:
            self.send_json(200, {"code": "reset"})

    def do_GET(self):
        if self.path.endswith("/wham/rate-limit-reset-credits"):
            with open(f"{root}/control.json") as f:
                c = json.load(f)
            left = max(0, int(c.get("credits", 0)) - spent())
            with open(f"{root}/requests.log", "a") as log:
                log.write(f"{int(time.time())} {self.path} 200\n")
            # credit_i expires on 2099-01-(left - i): the higher id expires first, so the listing's
            # soonest-first order differs from the id order (the e2e checks which id a row spends).
            self.send_json(200, {"credits": [{"id": f"credit_{i}", "status": "available",
                                              "expires_at": f"2099-01-{left - i:02d}T00:00:00Z"} for i in range(left)]})
            return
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
                                         "reset_at": int(c.get("weekly_reset_at", now + 4 * 86400))},
                },
            }
            if "credits" in c:
                left = max(0, int(c["credits"]) - spent())
                body["rate_limit_reset_credits"] = {"available_count": left}
                if spent() and c.get("refill", True):
                    body["rate_limit"]["primary_window"]["used_percent"] = 0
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
