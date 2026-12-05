#!/usr/bin/env node
// Differential reference for the Claude mapper (ticket #7): runs herdr's usage-limits Claude
// adapter on every recorded response in crates/providers/tests/fixtures/claude and writes
// <name>.herdr.json next to it. usage-*.json with a `limits` list go through adapter.liveWindows
// (the api/oauth/usage path); the older five_hour/seven_day shape goes through herdr's parse()
// (its only reader of that shape), fed as a claude CLI control_response. profile-*.json go
// through adapter.planOfProfile. crates/providers/tests/claude_differential.rs compares.
//
//   node scripts/herdr-claude-reference.mjs [path/to/herdr/mods/usage-limits]
//   git diff --exit-code crates/providers/tests/fixtures/claude   # reference unchanged
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { homedir } from "node:os";
import { pathToFileURL } from "node:url";

const herdr = resolve(process.argv[2] ?? join(homedir(), "Dev/AI/herdr/mods/usage-limits"));
// providers/index.js first: a provider module imported alone hits an import cycle in herdr.
const { PROXY_ADAPTERS } = await import(pathToFileURL(join(herdr, "providers/index.js")).href);
const { parse } = await import(pathToFileURL(join(herdr, "providers/claude.js")).href);
const adapter = PROXY_ADAPTERS.claude;
const dir = resolve(import.meta.dirname, "../crates/providers/tests/fixtures/claude");
for (const name of readdirSync(dir).filter((n) => n.endsWith(".json") && !n.endsWith(".herdr.json")).sort()) {
  const body = JSON.parse(readFileSync(join(dir, name), "utf8"));
  let out;
  if (name.startsWith("profile-")) {
    out = { plan: adapter.planOfProfile(body) };
  } else if (Array.isArray(body.limits)) {
    out = { windows: adapter.liveWindows(body) };
  } else {
    const line = JSON.stringify({ type: "control_response", response: { subtype: "success", response: { rate_limits: body } } });
    out = { windows: parse(line, 0).windows ?? [] };
  }
  writeFileSync(join(dir, name.replace(/\.json$/, ".herdr.json")), JSON.stringify(out, null, 2) + "\n");
  console.log(name, JSON.stringify(out));
}
