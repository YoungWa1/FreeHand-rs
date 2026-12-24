// 桌面首次启动的审批门默认配置：新数据目录写入 enabled + deny；已有配置不覆盖。
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const extras = require("../dist/extras-config.js");

test("first start writes a deny-by-default approval gate config", () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "fh-extras-home-"));
  assert.equal(extras.ensureExtrasConfig(home), "created");
  const written = JSON.parse(fs.readFileSync(path.join(home, "extras.json"), "utf8"));
  assert.equal(written.approval.enabled, true);
  assert.equal(written.approval.mode, "deny");
  assert.deepEqual(written.approval.extra_patterns, []);
  assert.equal(extras.ensureExtrasConfig(home), "exists", "second start does not rewrite it");
  fs.rmSync(home, { recursive: true, force: true });
});

test("an existing extras.json is never overwritten", () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "fh-extras-existing-"));
  const file = path.join(home, "extras.json");
  fs.writeFileSync(file, '{"approval":{"enabled":true,"mode":"yolo"}}');
  assert.equal(extras.ensureExtrasConfig(home), "exists");
  assert.equal(JSON.parse(fs.readFileSync(file, "utf8")).approval.mode, "yolo");
  fs.rmSync(home, { recursive: true, force: true });
});

test("the packaged shell calls ensureExtrasConfig on startup", () => {
  const main = fs.readFileSync(new URL("../dist/main.js", import.meta.url), "utf8");
  assert.ok(main.includes("ensureExtrasConfig"), "main.js must call the default approval config writer");
});
