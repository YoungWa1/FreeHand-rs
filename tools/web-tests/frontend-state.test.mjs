// Regression guards for the 2026-12-18 frontend fixes: the initial EventSource carries the history snapshot cursor,
// and a failed send restores into its own conversation without overwriting newer input.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = readFileSync(path.join(here, "..", "..", "crates", "freehand-server", "web", "app.js"), "utf8");
const workbench = readFileSync(path.join(here, "..", "..", "crates", "freehand-server", "web", "workbench.js"), "utf8");
const i18n = readFileSync(path.join(here, "..", "..", "crates", "freehand-server", "web", "i18n.js"), "utf8");

function arrowLine(name) {
  const line = source.split("\n").find((text) => text.startsWith(`const ${name} = `));
  assert.ok(line, `app.js must define ${name}`);
  return line;
}

test("the first event stream carries the snapshot sequence and authenticates with the page's Bearer header", () => {
  const sandbox = {};
  vm.runInNewContext(
    `${arrowLine("eventsPath")}\nresult = [eventsPath("s-1", 42), eventsPath("s-1", null), eventsPath("s-1", undefined)];`,
    sandbox,
  );
  assert.equal(sandbox.result[0], "/api/sessions/s-1/events?after=42");
  assert.equal(sandbox.result[1], "/api/sessions/s-1/events");
  assert.equal(sandbox.result[2], "/api/sessions/s-1/events");
  assert.ok(
    source.includes("const stream = openEventStream(eventsPath(id, data.seq))"),
    "openSession uses the cursor-bearing event path",
  );
  assert.ok(
    source.includes("headers: window.freehandAuthHeaders()"),
    "the event stream sends the page's Authorization header",
  );
  assert.ok(!source.includes("new EventSource("), "a ticket-bearing EventSource URL is not used for the event stream");
  assert.ok(source.includes("ev.type === \"hello\" && (greeted || hadCursor)"), "an expired initial cursor reloads history");
});

test("a failed send restores by conversation and never assigns over newer input", () => {
  const start = source.indexOf("const giveBack = () => {");
  const end = source.indexOf("input.value = \"\";", start);
  assert.ok(start > 0 && end > start, "giveBack block is present");
  const block = source.slice(start, end);
  assert.ok(block.includes("if (draftKey() === sentKey)"), "same-conversation failures check the current draft key");
  assert.ok(block.includes("input.value = text + (typed ?"), "newer typed text is kept after the unsent text");
  assert.ok(block.includes("drafts[sentKey]"), "failures after switching conversations return to the sender's draft");
  assert.ok(!block.includes("input.value = text; view.images = images; view.files = files;"), "the old overwriting restore is gone");
  assert.ok(source.includes("kept in its original conversation's draft"), "the user is told where a moved draft went");
});

test("installing an update shows a downloading state until the awaited installer result arrives", () => {
  const start = workbench.indexOf('installButton = button(tr("Install update"');
  const end = workbench.indexOf("updates.append(installButton);", start);
  assert.ok(start > 0 && end > start, "the Install update handler is present");
  const handler = workbench.slice(start, end);
  assert.ok(handler.includes('label.textContent = tr("Downloading update…", "正在下载更新…")'), "the button says it is downloading");
  assert.ok(handler.includes('label.setAttribute("aria-busy", "true")'), "busy state is exposed to accessibility tools");
  assert.ok(handler.includes("const answer = await desktop.installUpdate(pending.url)"), "the page waits for the real result");
  assert.ok(handler.includes("restore();") && handler.includes("answer?.error"), "a failed download restores the button and shows the error");
  assert.ok(i18n.includes('"Downloading update…": "正在下载更新…"'), "the new state is localized");
});

test("toast capitalisation tolerates a missing message and the update check falls back to its error", () => {
  const lines = source.split("\n");
  const from = lines.findIndex((line) => line.startsWith("const cap = "));
  assert.ok(from >= 0, "app.js must define cap");
  const to = lines.indexOf("};", from + 1);
  assert.ok(to > from, "cap must be a complete block");
  const sandbox = {};
  vm.runInNewContext(
    `${lines.slice(from, to + 1).join("\n")}\nr0 = cap(undefined); r1 = cap(null); r2 = cap(""); r3 = cap("hello"); r4 = cap("中文");`,
    sandbox,
  );
  assert.equal(sandbox.r0, "");
  assert.equal(sandbox.r1, "");
  assert.equal(sandbox.r2, "");
  assert.equal(sandbox.r3, "Hello");
  assert.equal(sandbox.r4, "中文");

  const start = workbench.indexOf("const result = await desktop.checkUpdates();");
  const end = workbench.indexOf("toast(result.message);", start);
  assert.ok(start > 0 && end > start, "the Check for updates handler is present");
  const handler = workbench.slice(start, end);
  assert.ok(handler.includes("result?.error"), "a refused or failed check shows its error instead of crashing");
  assert.ok(
    handler.includes('tr("Could not check for updates.", "无法检查更新。")'),
    "a response without a message has a localized fallback",
  );
});

test("the About page can turn automatic update checks off", () => {
  assert.ok(workbench.includes('recall("freehand.autoCheckUpdates", true)'), "auto update checks default on");
  assert.ok(workbench.includes("keep(\"freehand.autoCheckUpdates\", on)"), "the switch persists its value");
  assert.ok(workbench.includes('tr("Check for updates automatically", "自动检查更新")'), "the switch is localized");
  assert.ok(
    workbench.includes('tr("Check once shortly after startup and download signed updates in the background.",'),
    "the switch explains what the shell does",
  );
  assert.ok(
    workbench.includes('tr("Automatic update checks are off.", "已关闭自动检查更新。")'),
    "turning it off confirms in both languages",
  );
});

test("the insert-into-reply / queue choice is a visible switch instead of a confirmation dialog", () => {
  const web = path.join(here, "..", "..", "crates", "freehand-server", "web");
  const html = readFileSync(path.join(web, "index.html"), "utf8");
  assert.ok(html.includes('id="insert-mode"'), "the composer bar has the mode switch");
  assert.ok(!source.includes("busySendChoice") && !source.includes("window.confirm"), "no confirmation dialog is left");
  assert.ok(source.includes("function drawInsertMode()"), "the switch is drawn from the view state");
  assert.ok(source.includes("button.hidden = !busy"), "the switch only appears while the model works");
  assert.ok(source.includes('send(view.state && view.state.busy ? sendMode() : "steer")'), "the send button follows the choice");
  assert.ok(
    source.includes('send(mod ? "queue" : view.state && view.state.busy ? sendMode() : "steer")'),
    "Enter follows the choice and Ctrl/Cmd+Enter always queues",
  );
  assert.ok(source.includes('$("insert-mode").addEventListener("click"'), "the switch is clickable");
  assert.ok(source.includes('sendMode() === "queue"') && source.includes("Enter inserts after this turn · ${MOD}Enter queues"), "the hint follows the choice");

  const line = source.split("\n").find((text) => text.startsWith("const sendMode = "));
  assert.ok(line, "app.js must define sendMode");
  const sandbox = {};
  vm.runInNewContext('const view = { sendMode: "steer" }; ' + line + '; r0 = sendMode(); view.sendMode = "queue"; r1 = sendMode();', sandbox);
  assert.equal(sandbox.r0, "steer");
  assert.equal(sandbox.r1, "queue");

  assert.ok(i18n.includes('"Insert": "插入"'), "the insert label is localized");
  assert.ok(i18n.includes('"Queue": "排队"'), "the queue label is localized");
  assert.ok(
    i18n.includes('"Enter inserts after this turn · Ctrl+Enter queues · Esc stops": "Enter 当前回合后插入 · Ctrl+Enter 排队 · Esc 停止"'),
    "the steer hint is localized",
  );
  assert.ok(
    i18n.includes('"Enter queues after this session · Ctrl+Enter inserts · Esc stops": "Enter 当前会话完成后发送 · Ctrl+Enter 插入 · Esc 停止"'),
    "the queue hint is localized",
  );
});
