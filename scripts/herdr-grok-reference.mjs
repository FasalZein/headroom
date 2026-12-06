#!/usr/bin/env node
// Differential reference for the Grok (xAI) mapper (ticket #14): runs herdr's usage-limits xAI
// adapter (providers/xai.js liveWindows) on every recorded billing?format=credits response in
// crates/providers/tests/fixtures/grok and writes <name>.herdr.json next to it. The Rust test
// crates/providers/tests/grok_differential.rs compares Headroom's mapper with those files.
//
//   node scripts/herdr-grok-reference.mjs [path/to/herdr/mods/usage-limits]
//   git diff --exit-code crates/providers/tests/fixtures/grok   # reference unchanged
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { homedir } from "node:os";
import { pathToFileURL } from "node:url";

const herdr = resolve(process.argv[2] ?? join(homedir(), "Dev/AI/herdr/mods/usage-limits"));
// providers/index.js first, as for Codex: it loads the adapters in herdr's own order.
const { PROXY_ADAPTERS } = await import(pathToFileURL(join(herdr, "providers/index.js")).href);
const adapter = PROXY_ADAPTERS.xai;
const dir = resolve(import.meta.dirname, "../crates/providers/tests/fixtures/grok");
for (const name of readdirSync(dir).filter((n) => n.endsWith(".json") && !n.endsWith(".herdr.json")).sort()) {
  const body = JSON.parse(readFileSync(join(dir, name), "utf8"));
  const out = { windows: adapter.liveWindows(body) };
  writeFileSync(join(dir, name.replace(/\.json$/, ".herdr.json")), JSON.stringify(out, null, 2) + "\n");
  console.log(name, JSON.stringify(out));
}
