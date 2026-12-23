#!/usr/bin/env node
// Emit the classic scripts served from crates/freehand-server/web/ from the TypeScript sources in
// crates/freehand-server/web-src/. Node's built-in type stripping keeps the source formatting (so the diff against
// the upstream JS that patches/web-ui.patch replays stays minimal); `tsc --noEmit` is the type-checking gate.
//   node --disable-warning=ExperimentalWarning build.mjs            emit to web/
//   node --disable-warning=ExperimentalWarning build.mjs --check    require the committed web/*.js to match
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..");
const srcDir = path.join(repo, "crates", "freehand-server", "web-src");
const webDir = path.join(repo, "crates", "freehand-server", "web");
const check = process.argv.includes("--check");
const names = readdirSync(srcDir).filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts")).sort();
let bad = 0;
for (const name of names) {
  let code = readFileSync(path.join(srcDir, name), "utf8");
  // The migration marker is a source-only comment (it must not land in the served script).
  code = code.replace(/^\/\/ @ts-nocheck[^\n]*\n/, "");
  const compiled = stripTypeScriptTypes(code, { mode: "strip" });
  const target = path.join(webDir, name.replace(/\.ts$/, ".js"));
  if (check) {
    let committed = "";
    try { committed = readFileSync(target, "utf8"); } catch { /* reported below */ }
    if (committed !== compiled) { console.error(`web/${path.basename(target)} differs from web-src/${name} — run: node tools/web-types/build.mjs`); bad++; }
  } else {
    writeFileSync(target, compiled);
  }
}
if (check) {
  if (bad) process.exit(1);
  console.log(`web-src -> web: ${names.length} files match`);
} else {
  console.log(`web-src -> web: emitted ${names.length} files`);
}
