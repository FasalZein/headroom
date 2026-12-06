#!/usr/bin/env node
// Differential reference for spending a Reset Credit (ticket #27): runs herdr's usage-limits spend
// request builders (providers/claude.js and codex.js `spend`), its answer mapping (lib/resets.js
// answerOutcome with claudeOutcome / codexOutcome), its Codex credit choice (codexCreditsOf +
// chooseCredit) and its Claude grant choice per kind (claudeResetsOf + chooseGrant, resetKinds) on fixed inputs and writes crates/providers/tests/fixtures/spend/herdr.json. The
// Rust test crates/providers/tests/spend_differential.rs compares Headroom's spend module with it.
//
//   node scripts/herdr-spend-reference.mjs [path/to/herdr/mods/usage-limits]
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { homedir } from "node:os";
import { pathToFileURL } from "node:url";

const herdr = resolve(process.argv[2] ?? join(homedir(), "Dev/AI/herdr/mods/usage-limits"));
const { PROXY_ADAPTERS } = await import(pathToFileURL(join(herdr, "providers/index.js")).href);
const R = await import(pathToFileURL(join(herdr, "lib/resets.js")).href);

const jobs = [
  { id: "grant_01abc", key: "hr-0123456789abcdef0123456789abcdef" },
  { id: "g-2", key: "k_2" },
];
const orgs = ["8f3c2a10-1b2c-4d5e-8f90-0a1b2c3d4e5f", "00000000-0000-0000-0000-000000000000"];
const requests = [];
for (const job of jobs) {
  for (const org of orgs) {
    const r = PROXY_ADAPTERS.claude.spend({ plan: { org } }, "2.1.332", job);
    requests.push({ provider: "claude", org, credit: job.id, key: job.key, method: r.method, url: r.url, header: r.header, body: JSON.parse(r.data) });
  }
  for (const account of ["acct-123", null]) {
    const r = PROXY_ADAPTERS.codex.spend({ chatgptAccountId: account }, null, job);
    requests.push({ provider: "codex", account, credit: job.id, key: job.key, method: r.method, url: r.url, header: r.header, body: JSON.parse(r.data) });
  }
}

const claudeBodies = ["reset", "already_used", "not_limited", "ineligible", "no_grant", "unknown_grant", "not_next_grant", "cooldown", "paused", "low_priority_active", "reset_unconfirmed", "stamp_indeterminate", "weird"]
  .map((result) => ({ result })).concat([{ result: "unavailable", reason: "cooldown" }, { result: "unavailable", reason: "no_grant" }, {}, null]);
const codexBodies = ["reset", "already_redeemed", "nothing_to_reset", "no_credit", "weird"].map((code) => ({ code })).concat([{}, null]);
const statuses = [200, 201, 204, 299, 400, 401, 403, 404, 408, 409, 422, 429, 500, 503];
const outcomes = [];
for (const status of statuses) {
  // settled: herdr clears the held key (lib/spend.js finishSpend) only on a settled answer.
  for (const body of claudeBodies) { const o = R.answerOutcome(status, body, R.claudeOutcome); outcomes.push({ provider: "claude", status, body, result: o.result, settled: o.settled }); }
  for (const body of codexBodies) { const o = R.answerOutcome(status, body, R.codexOutcome); outcomes.push({ provider: "codex", status, body, result: o.result, settled: o.settled }); }
}

const now = 1_800_000_000;
const creditBodies = [
  { credits: [{ id: "c_late", expires_at: "2027-12-01T00:00:00Z" }, { id: "c_soon", expires_at: "2027-01-01T00:00:00Z" }] },
  { credits: [{ id: "c_used", status: "redeemed", expires_at: "2027-01-01T00:00:00Z" }, { id: "c_ok", status: "available", expires_at: "2027-06-01T00:00:00Z" }] },
  { credits: [{ id: "c_gone", expires_at: "2020-01-01T00:00:00Z" }, { id: "c_open" }] },
  { credits: [{ id: "bad id!" }] },
  { credits: [] },
  {},
];
const credits = creditBodies.map((body) => ({ body, now, chosen: R.chooseCredit(R.codexCreditsOf(body), now) }));

// Claude grants per kind (review P1): herdr claudeResetsOf + chooseGrant(kind) + resetKinds counts on
// mixed-kind cedar_ember blocks.
const g = (id, extra) => ({ id, resets_left: 1, usable_now: true, ends_at: "2027-03-01T00:00:00Z", ...extra });
const cedars = [
  { eligible: true, grants: [g("s1", { type: "session", ends_at: "2027-01-01T00:00:00Z" }), g("w1", { type: "weekly" }), g("f1", { gives_back_weekly: true, type: "weekly" }), g("a1", { type: "full" })] },
  { eligible: true, next_grant_id: "s2", grants: [g("s1", { type: "session", ends_at: "2027-01-01T00:00:00Z" }), g("s2", { type: "session" }), g("w1", { clears: ["seven_day"] })] },
  { eligible: true, grants: [g("x1", { clears: ["five_hour", "seven_day_opus"] }), g("x2", { clears: ["five_hour"] }), g("x3", { clears: ["other"] })] },
  { eligible: true, grants: [g("p1", { type: "session", paused: true }), g("u1", { type: "session", usable_now: false }), g("s3", { type: "session", resets_left: 3 })] },
  { eligible: true, grants: [g("old", { type: "weekly", ends_at: "2020-01-01T00:00:00Z" }), g("none", { type: "weekly", resets_left: 0 }), g("BAD ID", { type: "weekly" })] },
  { eligible: true, next_grant_id: "w9", grants: [g("w8", { type: "weekly", ends_at: "2027-02-01T00:00:00Z" }), g("w9", { type: "weekly", usable_now: false })] },
  { eligible: false, grants: [g("s1", { type: "session" })] },
];
const grants = cedars.map((cedar) => {
  const r = R.claudeResetsOf(cedar, now);
  const chosen = Object.fromEntries(R.KINDS.map((k) => [k, R.chooseGrant(r, k, now)]));
  const counts = Object.fromEntries(R.resetKinds(r, now).map((k) => [k.kind, k.count]));
  return { cedar, now, chosen, counts };
});

const dir = resolve(import.meta.dirname, "../crates/providers/tests/fixtures/spend");
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, "herdr.json"), JSON.stringify({ requests, outcomes, credits, grants }, null, 2) + "\n");
console.log(requests.length, "requests,", outcomes.length, "outcomes,", credits.length, "credit choices,", grants.length, "grant sets");
