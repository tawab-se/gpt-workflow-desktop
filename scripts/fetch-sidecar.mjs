#!/usr/bin/env node
/* global process, Buffer, console, fetch */
// Downloads the pinned Probe release (scripts/sidecar.json) for the current
// host — or every listed target with `--all` — verifies the archive SHA-256,
// extracts the single binary into src-tauri/binaries/, and verifies its
// SHA-256. Dependency-free: tar.gz and zip are read with Node's zlib.
//
// AGENTS.md section 15/23: pinned by exact tag, verified by SHA-256 at build
// time, never fetched at runtime. This is a build-time step.

import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync, inflateRawSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const pin = JSON.parse(readFileSync(join(here, "sidecar.json"), "utf8"));
const outDir = join(root, "src-tauri", "binaries");

function hostTriple() {
  const { platform, arch } = process;
  if (platform === "win32" && arch === "x64") return "x86_64-pc-windows-msvc";
  if (platform === "linux" && arch === "x64") return "x86_64-unknown-linux-gnu";
  throw new Error(`no pinned Probe asset for ${platform}/${arch} — see scripts/sidecar.json`);
}

function sha256(buf) {
  return createHash("sha256").update(buf).digest("hex");
}

async function download(url) {
  const res = await fetch(url, { redirect: "follow" });
  if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
  return Buffer.from(await res.arrayBuffer());
}

/** Minimal tar reader: returns the first entry whose basename matches. */
function extractFromTarGz(archive, basename) {
  const tar = gunzipSync(archive);
  let offset = 0;
  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every((b) => b === 0)) break;
    const name = header.subarray(0, 100).toString("utf8").replace(/\0.*$/, "");
    const size = parseInt(header.subarray(124, 136).toString("utf8").replace(/\0.*$/, "").trim(), 8);
    const type = String.fromCharCode(header[156]);
    const dataStart = offset + 512;
    if ((type === "0" || type === "\0") && name.split("/").pop() === basename) {
      return tar.subarray(dataStart, dataStart + size);
    }
    offset = dataStart + Math.ceil(size / 512) * 512;
  }
  throw new Error(`${basename} not found in the tar archive`);
}

/** Minimal zip reader (stored or deflated entries) via the central directory. */
function extractFromZip(archive, basename) {
  // End of central directory record.
  let eocd = -1;
  for (let i = archive.length - 22; i >= Math.max(0, archive.length - 65557); i--) {
    if (archive.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error("zip: end of central directory not found");
  const entries = archive.readUInt16LE(eocd + 10);
  let cd = archive.readUInt32LE(eocd + 16);
  for (let n = 0; n < entries; n++) {
    if (archive.readUInt32LE(cd) !== 0x02014b50) throw new Error("zip: bad central directory entry");
    const method = archive.readUInt16LE(cd + 10);
    const compressedSize = archive.readUInt32LE(cd + 20);
    const nameLen = archive.readUInt16LE(cd + 28);
    const extraLen = archive.readUInt16LE(cd + 30);
    const commentLen = archive.readUInt16LE(cd + 32);
    const localOffset = archive.readUInt32LE(cd + 42);
    const name = archive.subarray(cd + 46, cd + 46 + nameLen).toString("utf8");
    cd += 46 + nameLen + extraLen + commentLen;
    if (name.split(/[\\/]/).pop() !== basename) continue;
    if (archive.readUInt32LE(localOffset) !== 0x04034b50) throw new Error("zip: bad local header");
    const localNameLen = archive.readUInt16LE(localOffset + 26);
    const localExtraLen = archive.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLen + localExtraLen;
    const data = archive.subarray(dataStart, dataStart + compressedSize);
    if (method === 0) return Buffer.from(data);
    if (method === 8) return inflateRawSync(data);
    throw new Error(`zip: unsupported compression method ${method}`);
  }
  throw new Error(`${basename} not found in the zip archive`);
}

async function fetchOne(triple) {
  const asset = pin.assets[triple];
  if (!asset) throw new Error(`no asset pinned for ${triple}`);
  const url = `${pin.repository}/releases/download/${pin.tag}/${asset.archive}`;
  process.stdout.write(`fetching ${asset.archive} … `);
  const archive = await download(url);
  const got = sha256(archive);
  if (got !== asset.archiveSha256) {
    throw new Error(`archive SHA-256 mismatch for ${asset.archive}: expected ${asset.archiveSha256}, got ${got}`);
  }
  const innerName = triple.includes("windows") ? "probe.exe" : "probe";
  const binary = asset.archive.endsWith(".zip")
    ? extractFromZip(archive, innerName)
    : extractFromTarGz(archive, innerName);
  const binarySha = sha256(binary);
  if (binarySha !== asset.binarySha256) {
    throw new Error(`binary SHA-256 mismatch for ${asset.binary}: expected ${asset.binarySha256}, got ${binarySha}`);
  }
  mkdirSync(outDir, { recursive: true });
  const target = join(outDir, asset.binary);
  writeFileSync(target, binary);
  if (!triple.includes("windows")) chmodSync(target, 0o755);
  console.log(`ok → ${target} (${(binary.length / 1024 / 1024).toFixed(1)} MB, sha256 ${binarySha.slice(0, 12)}…)`);
}

const all = process.argv.includes("--all");
const triples = all ? Object.keys(pin.assets) : [hostTriple()];
for (const triple of triples) {
  const asset = pin.assets[triple];
  const target = join(outDir, asset.binary);
  if (existsSync(target) && sha256(readFileSync(target)) === asset.binarySha256 && !process.argv.includes("--force")) {
    console.log(`${asset.binary} already present and verified`);
    continue;
  }
  await fetchOne(triple);
}
