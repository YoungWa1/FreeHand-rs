// SuperAgent 桌面入口的 Node 测试：状态目录、面板地址文件解析、带令牌与展示地址、status 输出解析，
// 以及等待面板与启动守护的可注入流程（不启动真实的 Electron 或运行时）。

import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const core = require("../dist/superagent-core.js");

const state = (overrides = {}) => ({
  url: "http://127.0.0.1:8787/",
  token: "abc123",
  pid: 42,
  ...overrides,
});

test("stateDir honours FREEHAND_SUPERAGENT_STATE_DIR and falls back to the home directory", () => {
  assert.equal(core.stateDir({}, "/home/demo"), path.join("/home/demo", ".freehand-superagent"));
  assert.equal(core.stateDir({ FREEHAND_SUPERAGENT_STATE_DIR: "  /tmp/sa  " }, "/home/demo"), "/tmp/sa");
  assert.equal(
    core.stateDir({ FREEHAND_SUPERAGENT_STATE_DIR: "   " }, "/home/demo"),
    path.join("/home/demo", ".freehand-superagent"),
  );
});

test("parsePanelState accepts only loopback http states with a token", () => {
  const parsed = core.parsePanelState(JSON.stringify(state()));
  assert.deepEqual(parsed, { url: "http://127.0.0.1:8787/", token: "abc123", pid: 42 });
  assert.deepEqual(core.parsePanelState(JSON.stringify(state({ url: "http://localhost:9000" }))), {
    url: "http://localhost:9000/",
    token: "abc123",
    pid: 42,
  });
  assert.equal(core.parsePanelState(JSON.stringify(state({ url: "https://127.0.0.1:8787/" }))), null);
  assert.equal(core.parsePanelState(JSON.stringify(state({ url: "http://10.0.0.5:8787/" }))), null);
  assert.equal(core.parsePanelState(JSON.stringify(state({ token: "" }))), null);
  assert.equal(core.parsePanelState(JSON.stringify(state({ url: "" }))), null);
  assert.equal(core.parsePanelState("{not json"), null);
});

test("panelUrl adds the one-time token while displayPanelUrl never exposes it", () => {
  const current = core.parsePanelState(JSON.stringify(state({ url: "http://127.0.0.1:8787/?x=1" })));
  assert.equal(core.panelUrl(current), "http://127.0.0.1:8787/?x=1&token=abc123");
  assert.equal(core.displayPanelUrl(current), "http://127.0.0.1:8787/?x=1");
  const bare = core.parsePanelState(JSON.stringify(state()));
  assert.equal(core.displayPanelUrl(bare), "http://127.0.0.1:8787");
});

test("readPanelState reads web.json from a state directory", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fh-sa-desktop-"));
  try {
    assert.equal(core.readPanelState(dir), null);
    fs.writeFileSync(path.join(dir, "web.json"), JSON.stringify(state()));
    assert.deepEqual(core.readPanelState(dir), { url: "http://127.0.0.1:8787/", token: "abc123", pid: 42 });
    fs.writeFileSync(path.join(dir, "web.json"), "not json");
    assert.equal(core.readPanelState(dir), null);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("parseStatus reads running and stopped answers from superagent status --json", () => {
  const running = core.parseStatus(
    JSON.stringify({ exitCode: 0, daemon: { pid: 77, url: "http://127.0.0.1:8787/?token=***" } }),
  );
  assert.equal(running.running, true);
  assert.equal(running.pid, 77);
  assert.equal(running.exitCode, 0);
  const stopped = core.parseStatus(JSON.stringify({ exitCode: 3, problems: ["no gate"] }));
  assert.equal(stopped.running, false);
  assert.equal(stopped.exitCode, 3);
  assert.equal(core.parseStatus(""), null);
  assert.equal(core.parseStatus("not json"), null);
});

test("waitForPanel polls until the panel answers and times out otherwise", async () => {
  const ready = { url: "http://127.0.0.1:8787/", token: "t", pid: 1 };
  let reads = 0;
  const result = await core.waitForPanel("/tmp/state", {
    timeoutMs: 500,
    intervalMs: 5,
    readState: () => {
      reads += 1;
      return reads >= 2 ? ready : null;
    },
    verify: async () => true,
  });
  assert.deepEqual(result, ready);
  assert.ok(reads >= 2);
  await assert.rejects(
    core.waitForPanel("/tmp/state", {
      timeoutMs: 30,
      intervalMs: 5,
      readState: () => null,
      verify: async () => true,
    }),
    /没有就绪/,
  );
  await assert.rejects(
    core.waitForPanel("/tmp/state", {
      timeoutMs: 500,
      intervalMs: 5,
      readState: () => ready,
      verify: async () => true,
      abort: () => "守护已退出（退出码 3）",
    }),
    /退出码 3/,
  );
});

test("startSuperagent reuses a running panel and otherwise spawns the daemon and waits for it", async () => {
  const ready = { url: "http://127.0.0.1:8787/", token: "t", pid: 9 };
  let spawned = 0;
  const existing = await core.startSuperagent({
    binary: "/bin/freehand-rs",
    home: "/home/demo/.freehand-home",
    directory: "/tmp/state",
    readState: () => ready,
    verify: async () => true,
    spawnDaemon: () => {
      spawned += 1;
      return { exited: () => null };
    },
  });
  assert.deepEqual(existing, ready);
  assert.equal(spawned, 0);

  let captured = null;
  let started = false;
  const launched = await core.startSuperagent({
    binary: "/bin/freehand-rs.exe",
    home: "/home/demo/.freehand-home",
    directory: "/tmp/state",
    timeoutMs: 500,
    intervalMs: 5,
    env: { EXISTING: "1", FREEHAND_HOME: "/wrong" },
    spawnDaemon: (binary, args, env, cwd) => {
      captured = { binary, args, env, cwd };
      started = true;
      return { exited: () => null };
    },
    readState: () => (started ? ready : null),
    verify: async () => true,
  });
  assert.deepEqual(launched, ready);
  assert.equal(captured.binary, "/bin/freehand-rs.exe");
  assert.deepEqual(captured.args, ["superagent", "run", "--dir", "/tmp/state"]);
  assert.equal(captured.env.FREEHAND_HOME, "/home/demo/.freehand-home");
  assert.equal(captured.env.FREEHAND_SUPERAGENT_STATE_DIR, "/tmp/state");
  assert.equal(captured.env.EXISTING, "1");
  assert.equal(captured.cwd, "/home/demo/.freehand-home");
});

test("startSuperagent reports an exited daemon, a spawn error and a timeout", async () => {
  const base = {
    binary: "/bin/freehand-rs",
    home: "/home/demo",
    directory: "/tmp/state",
    timeoutMs: 200,
    intervalMs: 5,
    readState: () => null,
    verify: async () => true,
  };
  await assert.rejects(
    core.startSuperagent({ ...base, spawnDaemon: () => ({ exited: () => 3 }) }),
    /退出码 3/,
  );
  await assert.rejects(
    core.startSuperagent({
      ...base,
      spawnDaemon: () => ({ exited: () => -1, error: () => "spawn ENOENT" }),
    }),
    /无法启动.*spawn ENOENT/,
  );
  await assert.rejects(
    core.startSuperagent({ ...base, timeoutMs: 40, spawnDaemon: () => ({ exited: () => null }) }),
    /没有就绪/,
  );
});

test("missing runtime binaries resolve as errored commands instead of hanging", async () => {
  const missing = path.join(os.tmpdir(), `fh-missing-${process.pid}`, "freehand-rs-does-not-exist.exe");
  const status = await core.queryStatus(missing, os.tmpdir(), os.tmpdir(), 3000);
  assert.equal(status.code, -1);
  assert.equal(status.status, null);
  const stopped = await core.stopSuperagent(missing, os.tmpdir(), os.tmpdir(), 3000);
  assert.equal(stopped.code, -1);
});
