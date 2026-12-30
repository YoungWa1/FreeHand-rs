// DOM-level tests with jsdom: Markdown/HTML escaping (`md.js`), the i18n exclusion rules (`i18n.js`), and the
// sidebar's session rows (`sessions-panel.js`, split out of `app.js`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";

const here = path.dirname(fileURLToPath(import.meta.url));
const web = path.join(here, "..", "..", "crates", "freehand-server", "web");
const source = (name) => readFileSync(path.join(web, name), "utf8");

function windowWith(html = "<!doctype html><html lang=\"en\"><body></body></html>") {
  return new JSDOM(html, { url: "http://127.0.0.1:47861/", runScripts: "outside-only", pretendToBeVisual: true }).window;
}

test("markdown and code blocks escape model- and file-authored HTML", () => {
  const w = windowWith();
  w.eval(source("md.js") + "\nwindow.__md = { markdown, codeBlock, esc, inline };");
  const md = w.__md;
  const raw = md.markdown("hello <img src=x onerror=alert(1)> and <script>alert(2)</script>");
  assert.ok(!raw.includes("<img src=x"), `raw HTML tag leaked: ${raw}`);
  assert.ok(!raw.includes("<script>"), `raw script tag leaked: ${raw}`);
  assert.ok(raw.includes("&lt;img src=x"), `the tag should be shown as escaped text: ${raw}`);
  const js = md.markdown("[click](javascript:alert(1))");
  assert.ok(!/href\s*=\s*"javascript:/i.test(js), `javascript: link leaked: ${js}`);
  const block = md.codeBlock("</code><script>alert(3)</script>", "js");
  assert.ok(!block.includes("<script>alert(3)"), `code block did not escape a closing script: ${block}`);
  assert.equal(md.esc(`<a href="x">&'`), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
  // 0.2.2: table rows do not need outer pipes; a line without one ends the table.
  const table = md.markdown("| a | b |\n| --- | --- |\n1 | 2\nnot a row");
  assert.ok(table.includes("<td>1</td><td>2</td>"), `row without outer pipes should be a table row: ${table}`);
  assert.ok(!table.includes("<td>not a row</td>"), `a line without a pipe ends the table: ${table}`);
});

test("i18n translates chrome but never session titles, project names or messages", () => {
  const w = windowWith(`<!doctype html><html lang="en"><body>
    <aside id="side">
      <button id="chrome">Settings</button>
      <div id="sessions"><div class="row"><span class="name">Settings</span><span class="meta">2m</span></div></div>
      <div class="proj-head"><span class="name">Projects</span></div>
    </aside>
    <main>
      <header id="head"><h1 id="title">Settings</h1><span id="crumb">Files</span></header>
      <div id="log"><div class="turn"><div class="say">Settings</div></div></div>
      <div id="dock"><button id="send" title="Send (Enter)">Send</button><textarea id="input" placeholder="Settings"></textarea></div>
      <div id="findbar"><input id="find" placeholder="Search sessions"></div>
    </main>
  </body></html>`);
  w.eval(source("i18n.js"));
  w.freehandLanguage("zh");
  const q = (sel) => w.document.querySelector(sel);
  // The dictionary knows "Settings" → "设置", so untranslated chrome switches.
  assert.equal(q("#chrome").textContent, "设置");
  // User/model-authored strings are excluded even when they match a dictionary entry (F64).
  assert.equal(q("#sessions .row .name").textContent, "Settings", "session title must not be translated");
  assert.equal(q(".proj-head .name").textContent, "Projects", "project name must not be translated");
  assert.equal(q("#title").textContent, "Settings", "the open session's title must not be translated");
  assert.equal(q("#log .say").textContent, "Settings", "a message must not be translated");
  assert.equal(q("#crumb").textContent, "Files", "the workspace crumb stays as named");
  assert.equal(q("#send").getAttribute("title"), "发送（Enter）", "button tooltip is translated");
  assert.equal(q("#find").getAttribute("placeholder"), "搜索会话", "a chrome placeholder is translated");
  assert.equal(q("#input").getAttribute("placeholder"), "设置", "the composer placeholder is chrome and translates");
  w.freehandLanguage("en");
  assert.equal(q("#chrome").textContent, "Settings", "switching back restores the original text");
});

test("the sidebar row renders the title, keeps a fallback for an untitled session, and keeps CJK intact", () => {
  const w = windowWith();
  w.view = { session: null };
  w.drafts = {};
  w.draftImages = {};
  w.draftFiles = {};
  w.el = (tag, cls, text) => {
    const node = w.document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  w.icon = () => w.document.createElement("span");
  w.eval(source("sessions-panel.js"));
  const row = w.sessionRow({ id: "s1", title: "", updated: 1700000000 }, "2m");
  assert.equal(row.querySelector(".name").textContent, "(no title)");
  assert.equal(row.querySelector(".meta").textContent, "2m");
  const named = w.sessionRow({ id: "s2", title: "修复侧栏名称不显示", updated: 1700000000 }, "2m");
  assert.equal(named.querySelector(".name").textContent, "修复侧栏名称不显示");
  assert.equal(named.title, "修复侧栏名称不显示");
  // The open session marks its row.
  w.view = { session: "s2" };
  const current = w.sessionRow({ id: "s2", title: "修复侧栏名称不显示", updated: 1700000000 }, "2m");
  assert.ok(current.classList.contains("current"));
});
