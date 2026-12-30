// Front-end logic tests (R4 / docs/audit/Z 2026-12-18). `i18n.js` is a browser IIFE; this harness runs the real
// file in a Node `vm` with a minimal DOM stub, so the translation table and the regex patterns are tested as they
// ship. CI runs `node --test tools/web-tests/` (the `js` job).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const i18nSource = readFileSync(
  path.join(here, "..", "..", "crates", "freehand-server", "web", "i18n.js"),
  "utf8",
);

// A DOM stub just rich enough for `update()`: one text node under one root, one element with a title attribute.
function harness({ text = "Worked for 12.3s", excluded = false, attributes = {} } = {}) {
  const attrs = new Map(Object.entries(attributes));
  const textNode = {
    nodeValue: text,
    parentElement: excluded ? { closest: (sel) => (sel.includes(".code-tools") ? null : {}) } : null,
  };
  const attrNode = {
    closest: () => null,
    getAttribute: (key) => (attrs.has(key) ? attrs.get(key) : null),
    setAttribute: (key, value) => attrs.set(key, String(value)),
    hasAttribute: (key) => attrs.has(key),
    removeAttribute: (key) => attrs.delete(key),
    matches: () => false,
  };
  const root = { isConnected: true, querySelectorAll: () => [attrNode] };
  const document = {
    documentElement: { lang: "en" },
    body: {},
    querySelectorAll: (selector) => (selector.includes("#log .welcome") ? [root] : []),
    createTreeWalker: () => {
      let used = false;
      return {
        nextNode() {
          if (used) return false;
          used = true;
          return true;
        },
        get currentNode() {
          return textNode;
        },
      };
    },
  };
  const window = {};
  class MutationObserver {
    observe() {}
    // update() asks for the records its own writes queued, so the next pass only sees the page's changes.
    takeRecords() { return []; }
  }
  const context = {
    window,
    document,
    MutationObserver,
    requestAnimationFrame: () => 0,
    NodeFilter: { SHOW_TEXT: 4 },
    console,
  };
  vm.runInNewContext(i18nSource, context, { filename: "i18n.js" });
  return { window, document, attrs, textNode };
}

test("interface strings switch to Chinese and back", () => {
  const { window, document, attrs, textNode } = harness({ attributes: { title: "Pin to the top" } });
  assert.equal(typeof window.freehandLanguage, "function", "i18n.js installs window.freehandLanguage");
  window.freehandLanguage("zh");
  assert.equal(document.documentElement.lang, "zh-CN");
  assert.equal(textNode.nodeValue, "已工作 12.3 秒");
  assert.equal(attrs.get("title"), "置顶");
  window.freehandLanguage("en");
  assert.equal(document.documentElement.lang, "en");
  assert.equal(textNode.nodeValue, "Worked for 12.3s");
  assert.equal(attrs.get("title"), "Pin to the top");
});

test("pattern strings: clock, running step, exit code and step status", () => {
  for (const [english, chinese] of [
    ["running · 2.5s", "运行中 · 2.5 秒"],
    ["running · 1m 5s", "运行中 · 1 分 5 秒"],
    ["stopped", "已停止"],
    ["killed after 3.2s", "已终止 · 3.2 秒"],
    ["exit 1 · 0.2s", "退出码 1 · 0.2 秒"],
    ["Worked for 1h 2m", "已工作 1 小时 2 分"],
    ["3 commands", "3 条命令"],
    ["2 failed", "2 条失败"],
  ]) {
    const { window, textNode } = harness({ text: english });
    window.freehandLanguage("zh");
    assert.equal(textNode.nodeValue, chinese, english);
  }
});

test("conversation text and other excluded nodes are never translated", () => {
  const { window, textNode } = harness({ text: "Worked for 12.3s", excluded: true });
  window.freehandLanguage("zh");
  assert.equal(textNode.nodeValue, "Worked for 12.3s", "a node under an excluded selector stays English");
});

test("text without a translation stays as it is", () => {
  const { window, textNode } = harness({ text: "a model written sentence" });
  window.freehandLanguage("zh");
  assert.equal(textNode.nodeValue, "a model written sentence");
});

test("lowercase toast text and the newly added prompts translate in Chinese", () => {
  for (const [english, chinese] of [
    ["Writing", "正在回复"],
    ["Thinking (status)", "思考中"],
    ["Link copied", "链接已复制"],
    ["Copy link address", "复制链接地址"],
  ]) {
    const { window, textNode } = harness({ text: english });
    window.freehandLanguage("zh");
    assert.equal(textNode.nodeValue, chinese, english);
  }
  // The effort label keeps its own wording; a live row's "Thinking" reads as an action (0.2.2).
  {
    const { window, textNode } = harness({ text: "Thinking" });
    textNode.parentElement = { closest: () => null, classList: { contains: (name) => name === "shimmer" } };
    window.freehandLanguage("zh");
    assert.equal(textNode.nodeValue, "思考中");
    assert.equal(window.freehandI18n.tr("Thinking"), "思考强度");
  }
  for (const [english, chinese] of [
    ["moved to the trash", "已移到废纸篓"],
    ["Moved to the trash", "已移到废纸篓"],
    ["Undo these changes?", "撤销这些改动？"],
    ["Merge feature into main?", "把 feature 合并到 main？"],
    ["The files go back to how they were before “x”. The model is told with your next message.",
      "文件将还原到“x”之前的状态。模型会在你的下一条消息中得知。"],
    ["No file has changed 3m ago. What the model edits shows up here, to review before you keep it.",
      "自 3m ago 以来没有文件改动。模型编辑的内容会显示在这里，供你在保留前审阅。"],
  ]) {
    const { window, textNode } = harness({ text: english });
    window.freehandLanguage("zh");
    assert.equal(textNode.nodeValue, chinese, english);
  }
});
