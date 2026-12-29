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

test("the composer queues by default while the model works, and a queued row offers insert before take back", () => {
  const web = path.join(here, "..", "..", "crates", "freehand-server", "web");
  const html = readFileSync(path.join(web, "index.html"), "utf8");
  assert.ok(!html.includes('id="insert-mode"'), "the composer bar has no queue/insert switch");
  assert.ok(!source.includes("sendMode") && !source.includes("drawInsertMode"), "the old mode switch is gone");
  assert.ok(source.includes('send(view.state && view.state.busy ? "queue" : "steer")'), "the send button and Enter queue while the model works");
  assert.ok(source.includes("Enter sends after this session · Esc stops"), "the busy hint names the queue default");
  assert.ok(source.includes('el("button", "link", "insert now")'), "a queued row has an insert action");
  assert.ok(source.includes("node.append(details, insert, back)"), "insert sits before take back");
  assert.ok(source.includes('mode: "steer"'), "insert sends the queued message as a steer into the running reply");
  assert.ok(source.includes("insert.disabled = true") && source.includes("back.disabled = true"), "clicking insert greys both insert and take back");
  assert.ok(source.includes("insertedText.set(entry.text") && source.includes("insertLocked(entry.text)"), "the grey state survives the server re-queueing the steer under a new id");
  assert.ok(i18n.includes('"insert now": "插入"'), "the insert action is localized");
});
