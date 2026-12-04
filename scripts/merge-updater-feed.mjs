#!/usr/bin/env node
// Build the combined updater feed for a release.
//
// The release workflow runs four platform jobs at once. tauri-action has each job
// read latest.json, add its own entries and clobber the upload, so a job that reads
// before an earlier upload lands loses those entries. v2.10.2 shipped without the
// windows keys exactly that way.
//
// This script runs once after every platform job finished and writes the union from
// the release's assets. It refuses to write a feed that is missing any platform.

import { readFileSync, writeFileSync } from "node:fs";

const args = process.argv.slice(2);
function opt(name, fallback) {
  const i = args.indexOf(name);
  if (i === -1) {
    if (fallback === undefined) throw new Error(`missing required ${name}`);
    return fallback;
  }
  return args[i + 1];
}

const releasePath = opt("--release");
const existingPath = opt("--existing", "");
const outPath = opt("--out", "latest.json");
const tag = opt("--tag");

const version = tag.replace(/^v/, "");
const release = JSON.parse(readFileSync(releasePath, "utf8"));
const assets = new Map(release.assets.map((a) => [a.name, a]));

function assetEndingWith(suffix) {
  const hits = [...assets.keys()].filter((n) => n.endsWith(suffix) && !n.endsWith(".sig"));
  if (hits.length !== 1) {
    throw new Error(`expected exactly one asset ending with ${suffix}, found ${hits.length}: ${hits.join(", ")}`);
  }
  return assets.get(hits[0]);
}

async function signatureFor(asset) {
  const sig = assets.get(`${asset.name}.sig`);
  if (!sig) throw new Error(`missing signature asset ${asset.name}.sig`);
  const res = await fetch(sig.browser_download_url);
  if (!res.ok) throw new Error(`could not read ${sig.name}: HTTP ${res.status}`);
  return (await res.text()).trim();
}

// Key order and signed files match what tauri-action emitted for 2.10.1, so the
// plugin reads the same shape it always has.
const plan = [
  ["linux-x86_64", "_amd64.AppImage"],
  ["linux-x86_64-appimage", "_amd64.AppImage"],
  ["linux-x86_64-deb", "_amd64.deb"],
  ["linux-x86_64-rpm", ".x86_64.rpm"],
  ["windows-x86_64", "_x64_en-US.msi"],
  ["windows-x86_64-msi", "_x64_en-US.msi"],
  ["windows-x86_64-nsis", "_x64-setup.exe"],
  ["darwin-x86_64", "_x64.app.tar.gz"],
  ["darwin-x86_64-app", "_x64.app.tar.gz"],
  ["darwin-aarch64", "_aarch64.app.tar.gz"],
  ["darwin-aarch64-app", "_aarch64.app.tar.gz"],
];

let existing = null;
if (existingPath) {
  try {
    const parsed = JSON.parse(readFileSync(existingPath, "utf8"));
    if (parsed.version === version) existing = parsed;
  } catch {
    existing = null;
  }
}

const platforms = {};
for (const [key, suffix] of plan) {
  const asset = assetEndingWith(suffix);
  platforms[key] = { signature: await signatureFor(asset), url: asset.url };
}

const keys = Object.keys(platforms);
for (const required of ["windows-x86_64", "windows-x86_64-nsis", "darwin-aarch64", "darwin-x86_64", "linux-x86_64"]) {
  if (!keys.includes(required)) throw new Error(`feed would be missing ${required}`);
}

const feed = {
  version,
  notes: existing?.notes ?? release.body ?? "",
  pub_date: existing?.pub_date ?? new Date().toISOString(),
  platforms,
};

writeFileSync(outPath, `${JSON.stringify(feed, null, 2)}\n`);
console.log(`wrote ${outPath} for ${version} with ${keys.length} platform keys: ${keys.join(", ")}`);
