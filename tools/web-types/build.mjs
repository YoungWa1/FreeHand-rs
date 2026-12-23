#!/usr/bin/env node
// Emit the classic scripts served from crates/freehand-server/web/ from the TypeScript sources in
// crates/freehand-server/web-src/. Node's built-in type stripping keeps the source formatting (so the diff against
// the upstream JS that patches/web-ui.patch replays stays minimal); `tsc --noEmit` is the type-checking gate.
//   node --disable-warning=ExperimentalWarning build.mjs             emit to web/
//   node --disable-warning=ExperimentalWarning build.mjs --manifest  emit, then refresh the sha256/bytes of every
//                                                                    generated file in web/MANIFEST.json
//   node --disable-warning=ExperimentalWarning build.mjs --check     require the committed web/*.js AND their
//                                                                    MANIFEST.json rows to match the sources, and
//                                                                    every other MANIFEST row to match the bytes on
//                                                                    disk (CI gate)
//
// The output is byte-reproducible on every platform: sources are read as UTF-8, CRLF is folded to LF before
// stripping, and a product may not contain a carriage return at all. With Windows' core.autocrlf=true the sources
// are checked out as CRLF; without this the emitted web/*.js differed from the LF output the Linux CI compares.
//
// web-src is served as classic scripts (no bundler, no modules): a top-level import/export would type-check as a
// module under tsc but is a syntax error once served, so it is rejected here before it can be emitted.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..");
const srcDir = path.join(repo, "crates", "freehand-server", "web-src");
const webDir = path.join(repo, "crates", "freehand-server", "web");
const manifestPath = path.join(webDir, "MANIFEST.json");
const flags = new Set(process.argv.slice(2));
const check = flags.has("--check");
const manifest = flags.has("--manifest");
const unknown = [...flags].filter((flag) => !["--check", "--manifest"].includes(flag));
if (unknown.length) {
  console.error(`build.mjs: unknown argument ${unknown.join(", ")} (use --check or --manifest)`);
  process.exit(2);
}
// A classic script cannot be a module: any of these at the start of a line is an import/export declaration (comment
// lines start with `//`, and no template or string in web-src opens a line this way).
const MODULE_SYNTAX = /^\s*(?:import|export)\b/m;

const names = readdirSync(srcDir).filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts")).sort();
const problems = [];
const outputs = [];
for (const name of names) {
  let code = readFileSync(path.join(srcDir, name), "utf8").replace(/\r\n/g, "\n");
  if (code.includes("\r")) {
    problems.push(`${name}: has a carriage return that is not part of a CRLF line ending`);
    continue;
  }
  const mod = MODULE_SYNTAX.exec(code);
  if (mod) {
    const line = code.slice(0, mod.index).split("\n").length;
    problems.push(`${name}:${line}: import/export makes this a module; web-src is served as classic scripts`);
    continue;
  }
  // The migration marker is a source-only comment (it must not land in the served script).
  code = code.replace(/^\/\/ @ts-nocheck[^\n]*\n/, "");
  const compiled = stripTypeScriptTypes(code, { mode: "strip" });
  if (compiled.includes("\r")) {
    problems.push(`${name}: the emitted script contains a carriage return`);
    continue;
  }
  const bytes = Buffer.from(compiled, "utf8");
  outputs.push({
    name,
    out: name.replace(/\.ts$/, ".js"),
    compiled,
    bytes,
    length: bytes.length,
    sha256: createHash("sha256").update(bytes).digest("hex"),
  });
}
if (problems.length) {
  for (const line of problems) console.error(line);
  process.exit(1);
}

if (check) {
  for (const item of outputs) {
    let committed = null;
    try { committed = readFileSync(path.join(webDir, item.out), "utf8"); } catch { /* reported below */ }
    if (committed !== item.compiled) {
      problems.push(`web/${item.out} differs from web-src/${item.name} — run: node tools/web-types/build.mjs --manifest`);
    }
  }
} else {
  for (const item of outputs) writeFileSync(path.join(webDir, item.out), item.bytes);
}

if (check || manifest) {
  let doc = null;
  try {
    doc = JSON.parse(readFileSync(manifestPath, "utf8"));
  } catch (error) {
    problems.push(`web/MANIFEST.json is not readable JSON: ${error.message}`);
  }
  const rows = Array.isArray(doc?.files) ? doc.files : [];
  let updated = 0;
  for (const item of outputs) {
    const row = rows.find((entry) => entry && entry.path === item.out);
    if (!row) {
      problems.push(`web/MANIFEST.json has no row for ${item.out} (generated from web-src/${item.name}); add one by hand`);
      continue;
    }
    if (row.sha256 === item.sha256 && row.bytes === item.length) continue;
    if (check) {
      problems.push(`web/MANIFEST.json pins ${item.out} as ${String(row.sha256).slice(0, 8)}…/${row.bytes} B but `
        + `web-src/${item.name} emits ${item.sha256.slice(0, 8)}…/${item.length} B — run: node tools/web-types/build.mjs --manifest`);
    } else {
      row.sha256 = item.sha256;
      row.bytes = item.length;
      updated++;
    }
  }
  // Rows that web-src does not emit (index.html, the CSS/SVG, the untouched upstream scripts) are pinned by hand:
  // their hash is not ours to refresh, but a changed byte there must not go unnoticed. --check fails on a stale
  // row; an emit only warns, so a rebuild is never blocked by a row it cannot fix.
  const generated = new Set(outputs.map((item) => item.out));
  const stale = [];
  for (const row of rows) {
    if (!row || generated.has(row.path)) continue;
    let bytes = null;
    try { bytes = readFileSync(path.join(webDir, row.path)); } catch { /* reported below */ }
    if (!bytes) {
      stale.push(`web/${row.path} is in MANIFEST.json but not in web/`);
      continue;
    }
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    if (sha256 !== row.sha256 || bytes.length !== row.bytes) {
      stale.push(`web/${row.path} is ${sha256.slice(0, 8)}…/${bytes.length} B but MANIFEST.json pins `
        + `${String(row.sha256).slice(0, 8)}…/${row.bytes} B (not emitted from web-src: update that row by hand)`);
    }
  }
  for (const line of stale) {
    if (check) problems.push(line);
    else console.warn(`web/MANIFEST.json: ${line}`);
  }
  if (manifest && !problems.length && updated) {
    writeFileSync(manifestPath, JSON.stringify(doc, null, 2) + "\n");
  }
  if (check && !problems.length) {
    console.log(`web-src -> web: ${outputs.length} files match, MANIFEST.json agrees`);
  } else if (!check) {
    console.log(`web-src -> web: emitted ${outputs.length} files; MANIFEST.json: `
      + (updated ? `${updated} rows updated` : "already up to date"));
  }
} else {
  console.log(`web-src -> web: emitted ${outputs.length} files`);
}

if (problems.length) {
  for (const line of problems) console.error(line);
  process.exit(1);
}
