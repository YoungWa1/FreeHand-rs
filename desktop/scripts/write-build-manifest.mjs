#!/usr/bin/env node
// Record the sha256 of every desktop/src/**/*.ts file in desktop/dist/build-manifest.json. The acceptance gate
// (crates/freehand-gates/src/acceptance/verified_ui.rs) compares these hashes instead of file mtimes, which git
// checkout or archive extraction can rewrite without the compiled output being rebuilt.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const desktopDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const srcDir = join(desktopDir, "src");
const distDir = join(desktopDir, "dist");

function walk(dir, out = []) {
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
  for (const entry of entries) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) walk(path, out);
    else if (entry.isFile() && entry.name.endsWith(".ts")) out.push(path);
  }
  return out;
}

const files = walk(srcDir);
if (files.length === 0) {
  console.error("write-build-manifest: no .ts sources under desktop/src");
  process.exit(1);
}

const sources = {};
for (const file of files) {
  const rel = relative(desktopDir, file).split(sep).join("/");
  const output = rel.replace(/^src\//, "dist/").replace(/\.ts$/, ".js");
  if (!existsSync(join(desktopDir, output))) {
    console.error(`write-build-manifest: compiled output ${output} is missing for ${rel}`);
    process.exit(1);
  }
  sources[rel] = createHash("sha256").update(readFileSync(file)).digest("hex");
}

mkdirSync(distDir, { recursive: true });
writeFileSync(join(distDir, "build-manifest.json"), `${JSON.stringify({ schema: 1, sources }, null, 2)}\n`);
console.log(`write-build-manifest: wrote desktop/dist/build-manifest.json (${Object.keys(sources).length} sources)`);
