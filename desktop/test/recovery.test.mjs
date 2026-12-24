import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const recovery = require("../dist/recovery.js");

test("draft recovery saves, acknowledges and enforces key/value limits asynchronously", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fh-recovery-"));
  const file = path.join(dir, "draft-recovery.json");
  await recovery.save(file, { "freehand.drafts": { a: 1 }, folded: true });
  assert.deepEqual(JSON.parse(fs.readFileSync(file, "utf8")), { "freehand.drafts": { a: 1 }, folded: true });
  await recovery.ack(file, { "freehand.drafts": { a: 1 }, folded: true });
  assert.equal(JSON.parse(fs.readFileSync(file, "utf8"))["freehand.drafts"], undefined);
  await assert.rejects(() => recovery.save(file, { "bad-key": 1 }), /Invalid UI preference key/);
  const many = {};
  for (let i = 0; i < 101; i++) many[`freehand.k${i}`] = i;
  await assert.rejects(() => recovery.save(file, many), /Too many UI preference keys/);
  fs.rmSync(dir, { recursive: true, force: true });
});
