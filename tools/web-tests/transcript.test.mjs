// Transcript decisions (web-src/transcript.ts → web/transcript.js): the pure rules app.ts's show()/showEvent()/
// turn_end apply to the open conversation, executed in Node without a DOM. Kept apart from the page so an ordering
// change (duplicate live echo, unseen content, stale retry, live fold, turn receipt) fails here instead of in a
// browser-only regression.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = readFileSync(path.join(here, "..", "..", "crates", "freehand-server", "web", "transcript.js"), "utf8");

function load() {
  const window = {};
  vm.runInNewContext(source, { window, console, Set, Map, Number, String, Boolean, Math }, { filename: "transcript.js" });
  assert.ok(window.freehandApp && window.freehandApp.transcript, "transcript.js installs window.freehandApp.transcript");
  return window.freehandApp.transcript;
}

const transcript = load();

function seen(over = {}) {
  return { userMessages: new Set(), replaying: false, stuck: false, retry: null, state: null, ...over };
}

test("a person's message is keyed by its turn, else its stream position, and a duplicate is skipped", () => {
  assert.equal(transcript.userMessageKey({ type: "text", delta: "x" }), null);
  assert.equal(transcript.userMessageKey({ type: "user", n: 3, text: "hi" }), "turn:3");
  assert.equal(transcript.userMessageKey({ type: "user", queued: true, n: 3, seq: 9, text: "hi" }), "event:9");
  assert.equal(transcript.userMessageKey({ type: "user", seq: 9, text: "hi" }), "event:9");
  assert.equal(transcript.userMessageKey({ type: "user", text: "hi" }), null);

  const state = seen();
  const ev = { type: "user", n: 3, text: "hi" };
  const first = transcript.showStep(state, ev, true);
  assert.deepEqual({ ...first }, { skip: false, record: "turn:3", unseen: false, clearRetry: false });
  state.userMessages.add(first.record);
  const echo = transcript.showStep(state, ev, true);
  assert.equal(echo.skip, true, "the live echo of a message already drawn is dropped");
  // same text on another turn is another message
  assert.equal(transcript.showStep(state, { type: "user", n: 4, text: "hi" }, true).skip, false);
});

test("content arriving while the person is scrolled up is marked unseen, never while replaying", () => {
  const ev = { type: "text", delta: "a" };
  assert.equal(transcript.showStep(seen(), ev, false).unseen, true);
  assert.equal(transcript.showStep(seen(), ev, true).unseen, false);
  assert.equal(transcript.showStep(seen({ replaying: true }), ev, false).unseen, false);
  assert.equal(transcript.showStep(seen(), { type: "title", title: "x" }, false).unseen, false);
  assert.equal(transcript.showStep(seen(), { type: "user", text: "hi" }, false).unseen, true);
});

test("a data-bearing event clears a stale retry countdown", () => {
  const retry = { attempt: 1 };
  assert.equal(transcript.showStep(seen({ retry }), { type: "text", delta: "a" }, true).clearRetry, true);
  assert.equal(transcript.showStep(seen({ retry }), { type: "turn_end", status: "done" }, true).clearRetry, true);
  assert.equal(transcript.showStep(seen({ retry }), { type: "retry", attempt: 2 }, true).clearRetry, false);
  assert.equal(transcript.showStep(seen(), { type: "text", delta: "a" }, true).clearRetry, false);
});

test("the live turn box opens for a message or model call while the model works, and folds what follows", () => {
  assert.deepEqual({ ...transcript.afterEvent({ busy: false }, { type: "model_call" }) },
    { ensureLive: true, foldLive: false });
  assert.deepEqual({ ...transcript.afterEvent({ busy: false }, { type: "user" }) },
    { ensureLive: false, foldLive: false });
  assert.deepEqual({ ...transcript.afterEvent({ busy: true }, { type: "user" }) },
    { ensureLive: true, foldLive: false });
  assert.deepEqual({ ...transcript.afterEvent({ busy: true }, { type: "tool_start" }) },
    { ensureLive: false, foldLive: true });
  assert.deepEqual({ ...transcript.afterEvent({ busy: true }, { type: "text", delta: "a" }) },
    { ensureLive: false, foldLive: false });
  assert.equal(transcript.atWork({ elsewhere: true }), true);
  assert.equal(transcript.atWork(null), false);
});

test("turn_end outcome: receipt, rollback, cut reply and unsent message back to the input", () => {
  const ok = transcript.turnOutcome({ type: "turn_end", status: "replied" }, false, true);
  assert.equal(ok.good, true);
  assert.equal(ok.text, "");
  assert.equal(ok.rollback, false);
  assert.equal(ok.cut, false);
  assert.equal(ok.giveBack, false);

  const failed = transcript.turnOutcome({ type: "turn_end", status: "error" }, false, true);
  assert.equal(failed.good, false);
  assert.equal(failed.rollback, true);
  assert.equal(failed.text, "The turn failed.");
  assert.equal(transcript.turnOutcome({ type: "turn_end", status: "error", summary: "boom" }, false, true).text, "boom");
  assert.equal(transcript.turnOutcome({ type: "turn_end", status: "context_full" }, false, false).text,
    "The conversation no longer fits the model's context window.");

  const cut = transcript.turnOutcome({ type: "turn_end", status: "interrupted", kept: true }, false, true);
  assert.equal(cut.cut, true, "an interrupted live reply keeps its place, marked as cut");
  assert.equal(transcript.turnOutcome({ type: "turn_end", status: "interrupted" }, true, true).cut, false,
    "replayed history has no live reply to cut");
  assert.equal(transcript.turnOutcome({ type: "turn_end", status: "interrupted" }, false, false).cut, false);

  const back = transcript.turnOutcome({ type: "turn_end", status: "error", give_back: ["draft"] }, false, false);
  assert.equal(back.giveBack, true);
  assert.equal(transcript.turnOutcome({ type: "turn_end", status: "error", give_back: ["draft"] }, true, false).giveBack,
    false, "history replay never hands a message back");
  assert.equal(transcript.turnOutcome({ type: "turn_end", status: "error", give_back: [] }, false, false).giveBack, false);
});
