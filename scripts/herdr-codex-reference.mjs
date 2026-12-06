#!/usr/bin/env node
// Differential reference for the Codex mapper (tickets #2, #12): runs herdr's usage-limits Codex parser
// (providers/codex.js liveWindows + livePlan) on every recorded wham/usage response in
// crates/providers/tests/fixtures/codex and writes <name>.herdr.json next to it. The Rust test
// crates/providers/tests/codex_differential.rs compares Headroom's mapper with those files.
//
//   node scripts/herdr-codex-reference.mjs [path/to/herdr/mods/usage-limits]
//   git diff --exit-code crates/providers/tests/fixtures/codex   # reference unchanged
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { homedir } from "node:os";
import { pathToFileURL } from "node:url";

const herdr = resolve(process.argv[2] ?? join(homedir(), "Dev/AI/herdr/mods/usage-limits"));
// providers/index.js first: codex.js imported alone hits an import cycle in herdr's module graph.
const { PROXY_ADAPTERS } = await import(pathToFileURL(join(herdr, "providers/index.js")).href);
const adapter = PROXY_ADAPTERS.codex;
// Reset Credit count (ticket #12): herdr's codexCountOf reads rate_limit_reset_credits from the same body.
const { codexCountOf } = await import(pathToFileURL(join(herdr, "lib/resets.js")).href);
const dir = resolve(import.meta.dirname, "../crates/providers/tests/fixtures/codex");
for (const name of readdirSync(dir).filter((n) => n.endsWith(".json") && !n.endsWith(".herdr.json")).sort()) {
  const body = JSON.parse(readFileSync(join(dir, name), "utf8"));
  const out = { plan: adapter.livePlan(body), windows: adapter.liveWindows(body), resetCredits: codexCountOf(body)?.count ?? null };
  writeFileSync(join(dir, name.replace(/\.json$/, ".herdr.json")), JSON.stringify(out, null, 2) + "\n");
  console.log(name, JSON.stringify(out));
}
