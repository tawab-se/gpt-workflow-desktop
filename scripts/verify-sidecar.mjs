#!/usr/bin/env node
/* global process, console */
// `pnpm verify:sidecar` (AGENTS.md section 24): the pinned Probe binary for
// this host is present, executable, matches the SHA-256 in
// scripts/sidecar.json, and reports the pinned version. Run by
// `beforeBuildCommand`, so a build with a wrong or missing sidecar fails
// rather than shipping without discovery (Phase 6 F1, Phase 8 H4).

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { accessSync, constants, existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const pin = JSON.parse(readFileSync(join(here, "sidecar.json"), "utf8"));

function hostTriple() {
  const { platform, arch } = process;
  if (platform === "win32" && arch === "x64") return "x86_64-pc-windows-msvc";
  if (platform === "linux" && arch === "x64") return "x86_64-unknown-linux-gnu";
  throw new Error(`no pinned Probe asset for ${platform}/${arch}`);
}

function fail(message) {
  console.error(`verify:sidecar FAILED — ${message}`);
  console.error("Run `pnpm fetch:sidecar` to download the pinned release.");
  process.exit(1);
}

const triple = hostTriple();
const asset = pin.assets[triple];
const target = join(root, "src-tauri", "binaries", asset.binary);

if (!existsSync(target)) fail(`${target} is missing`);
try {
  accessSync(target, constants.X_OK);
} catch {
  fail(`${target} is not executable`);
}
const sha = createHash("sha256").update(readFileSync(target)).digest("hex");
if (sha !== asset.binarySha256) {
  fail(`SHA-256 mismatch: expected ${asset.binarySha256}, got ${sha}`);
}
let version = "";
try {
  version = execFileSync(target, ["--version"], { encoding: "utf8", timeout: 10_000 }).trim();
} catch (e) {
  fail(`could not run --version: ${e.message}`);
}
if (!version.includes(pin.version)) {
  fail(`--version printed "${version}", expected version ${pin.version} (tag ${pin.tag})`);
}
console.log(`verify:sidecar ok — ${asset.binary} ${pin.tag} (${version}), sha256 ${sha.slice(0, 12)}…`);
