// K-1 regression guards for turn folding. The page moves the model's answer out of the live turn box when a turn
// ends; if that stops happening, a plain reply (or the answer after tool steps) disappears with the collapsed box.
// These tests execute the real `foldRun` / `foldTurn` functions from app.js against a minimal DOM stub.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = readFileSync(path.join(here, "..", "..", "crates", "freehand-server", "web", "app.js"), "utf8");
const lines = source.split(/\r?\n/);

function block(start, end) {
  const from = lines.findIndex((line) => line.startsWith(start));
  assert.ok(from >= 0, `app.js must define ${start}`);
  if (!end) return lines[from];
  const to = lines.indexOf(end, from + 1);
  assert.ok(to > from, `app.js block ${start} must end with ${end}`);
  return lines.slice(from, to + 1).join("\n");
}

function lineOf(text) {
  const found = lines.find((line) => line.startsWith(text));
  assert.ok(found, `app.js must define ${text}`);
  return found;
}

// Split a selector list on its top-level commas: those inside a functional pseudo-class (`:not(.live, .part)`)
// belong to it, not to the list.
function splitSelectors(selector) {
  const parts = [];
  let depth = 0, from = 0;
  for (let i = 0; i < selector.length; i++) {
    const c = selector[i];
    if (c === "(") depth++;
    else if (c === ")") depth--;
    else if (c === "," && depth === 0) { parts.push(selector.slice(from, i)); from = i + 1; }
  }
  parts.push(selector.slice(from));
  return parts;
}

class ClassList {
  constructor(node) { this.node = node; }
  set() { return new Set(this.node.className.split(/\s+/).filter(Boolean)); }
  save(set) { this.node.className = [...set].join(" "); }
  add(...names) { const s = this.set(); names.forEach((n) => s.add(n)); this.save(s); }
  remove(...names) { const s = this.set(); names.forEach((n) => s.delete(n)); this.save(s); }
  contains(name) { return this.set().has(name); }
  toggle(name, force) {
    const s = this.set();
    const on = force === undefined ? !s.has(name) : Boolean(force);
    if (on) s.add(name); else s.delete(name);
    this.save(s);
    return on;
  }
}

class Element {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.className = "";
    this.children = [];
    this.parentNode = null;
    this.dataset = {};
    this.attrs = {};
    this.open = false;
    this.textContent = "";
    this.scrollHeight = 0;
    this.scrollTop = 0;
    this.clientHeight = 0;
    this.classList = new ClassList(this);
  }
  get firstChild() { return this.children[0] || null; }
  get lastChild() { return this.children[this.children.length - 1] || null; }
  get lastElementChild() { return this.children[this.children.length - 1] || null; }
  get isConnected() { let n = this; while (n.parentNode) n = n.parentNode; return n.tagName === "BODY"; }
  get nextElementSibling() {
    if (!this.parentNode) return null;
    const list = this.parentNode.children;
    return list[list.indexOf(this) + 1] || null;
  }
  get previousElementSibling() {
    if (!this.parentNode) return null;
    const list = this.parentNode.children;
    return list[list.indexOf(this) - 1] || null;
  }
  setAttribute(name, value) { this.attrs[name] = String(value); }
  getAttribute(name) { return this.attrs[name] ?? null; }
  detach(node) {
    if (node.parentNode) {
      const list = node.parentNode.children;
      const at = list.indexOf(node);
      if (at >= 0) list.splice(at, 1);
      node.parentNode = null;
    }
  }
  append(...nodes) {
    for (const node of nodes) {
      this.detach(node);
      node.parentNode = this;
      this.children.push(node);
    }
  }
  before(node) {
    assert.ok(this.parentNode, "before() needs a parent");
    this.parentNode.detach(node);
    const list = this.parentNode.children;
    list.splice(list.indexOf(this), 0, node);
    node.parentNode = this.parentNode;
  }
  after(node) {
    assert.ok(this.parentNode, "after() needs a parent");
    this.parentNode.detach(node);
    const list = this.parentNode.children;
    list.splice(list.indexOf(this) + 1, 0, node);
    node.parentNode = this.parentNode;
  }
  remove() { this.detach(this); }
  replaceChildren(...nodes) {
    for (const child of [...this.children]) this.detach(child);
    this.append(...nodes);
  }
  matches(selector) {
    // Commas inside a functional pseudo-class (`:not(.live, .part)`, as foldRun and foldTurn write it) separate
    // alternatives inside it, not selectors of the list.
    return splitSelectors(selector).some((part) => {
      let sel = part.trim();
      const negations = [...sel.matchAll(/:not\(([^)]+)\)/g)].map((m) => m[1]);
      if (negations.some((neg) => this.matches(neg))) return false;
      sel = sel.replace(/:not\([^)]+\)/g, "");
      for (const attr of sel.matchAll(/\[([^\]]+)\]/g)) {
        const [name, raw] = attr[1].split("=");
        if (this.attrs[name] === undefined) return false;
        if (raw !== undefined && this.attrs[name] !== raw.replace(/^"|"$/g, "")) return false;
      }
      sel = sel.replace(/\[[^\]]+\]/g, "");
      const tag = sel.match(/^([a-zA-Z][a-zA-Z0-9-]*)/);
      if (tag && tag[1].toLowerCase() !== this.tagName.toLowerCase()) return false;
      const classes = [...sel.matchAll(/\.([a-zA-Z0-9_-]+)/g)].map((m) => m[1]);
      return classes.every((name) => this.classList.contains(name));
    });
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
  querySelectorAll(selector) {
    const out = [];
    const visit = (node) => {
      for (const child of node.children) {
        if (child.matches(selector)) out.push(child);
        visit(child);
      }
    };
    visit(this);
    return out;
  }
}

function loadFold() {
  const body = new Element("body");
  const log = new Element("div");
  log.className = "log";
  body.append(log);
  const view = { clock: 6_000, replayRoot: null, replaying: false, working: null, turnStart: 0 };
  const sandbox = {
    view,
    log,
    Date,
    Number,
    document: { createElement: (tag) => new Element(tag) },
    duration: (seconds) => `${seconds}s`,
    liveLabel: () => "Working",
    drawRetry: () => {},
    nearBottom: () => true,
    toBottom: () => {},
    answerFoot: (node) => { const foot = new Element("div"); foot.className = "foot"; node.append(foot); },
  };
  vm.createContext(sandbox);
  const prelude = [
    block("const el =", "};"),
    lineOf("const WORK = "),
    lineOf("const seqOf = "),
    block("function workBody(", "}"),
    block("function foldRun(", "}"),
    block("function foldTurn(", "}"),
  ].join("\n");
  vm.runInContext(`${prelude}\nglobalThis.Fold = { el, foldRun, foldTurn };`, sandbox);
  return { ...sandbox, body, log, view, ...sandbox.Fold };
}

function makeTurn(el, { live = true } = {}) {
  const box = el("details", live ? "turn live" : "turn");
  box.append(el("summary"), el("div", "body"));
  return box;
}

test("K-1: a plain reply inside the live turn box survives the end-of-turn fold", () => {
  const page = loadFold();
  const box = makeTurn(page.el);
  const answer = page.el("div", "say");
  answer.dataset.seq = "2";
  answer.textContent = "plain reply";
  box.lastChild.append(answer);
  page.log.append(box);

  const outside = page.foldRun([box], 1.2, false);

  assert.deepEqual([...outside], [answer], "the answer is reported as outside the fold");
  assert.equal(answer.textContent, "plain reply");
  assert.equal(answer.parentNode, page.log, "the answer is moved out to the log");
  assert.equal(box.parentNode, null, "the empty live box is removed");
  assert.deepEqual(page.log.children, [answer]);
});

test("K-1: the answer after tool steps stays after the collapsed turn, not inside its body", () => {
  const page = loadFold();
  const box = makeTurn(page.el);
  const step = page.el("div", "work cmds");
  step.dataset.seq = "1";
  const answer = page.el("div", "say");
  answer.dataset.seq = "2";
  answer.textContent = "answer after tools";
  box.lastChild.append(step, answer);
  page.log.append(box);

  page.foldRun([box], 4, false);

  assert.equal(box.parentNode, page.log, "the turn box stays as the Worked-for header");
  assert.equal(box.classList.contains("live"), false);
  assert.deepEqual(box.lastChild.children, [step], "only the work is folded into the body");
  assert.equal(answer.parentNode, page.log, "the answer lives in the log");
  assert.deepEqual(page.log.children, [box, answer], "and comes after the turn header");
  assert.equal(answer.textContent, "answer after tools");
});

test("K-1: foldTurn keeps a plain reply visible and attaches its footer", () => {
  const page = loadFold();
  const you = page.el("div", "you");
  you.dataset.at = "0";
  you.dataset.n = "1";
  page.log.append(you);
  const box = makeTurn(page.el);
  const answer = page.el("div", "say");
  answer.dataset.seq = "2";
  answer.textContent = "plain reply";
  box.lastChild.append(answer);
  page.log.append(box);

  page.foldTurn(6_000);

  assert.deepEqual(page.log.children, [you, answer], "the reply is the visible last node after the user message");
  assert.equal(answer.textContent, "plain reply");
  assert.ok(answer.querySelectorAll(".foot").length === 1, "the answer footer is attached");
  assert.equal(answer.querySelectorAll(".foot")[0].parentNode, answer);
});

test("K-1: foldTurn keeps an answer after tool steps visible below the folded turn", () => {
  const page = loadFold();
  const you = page.el("div", "you");
  you.dataset.at = "0";
  you.dataset.n = "1";
  page.log.append(you);
  const box = makeTurn(page.el);
  const step = page.el("div", "work cmds");
  step.dataset.seq = "1";
  const answer = page.el("div", "say");
  answer.dataset.seq = "2";
  answer.textContent = "answer after tools";
  box.lastChild.append(step, answer);
  page.log.append(box);

  page.foldTurn(6_000);

  assert.deepEqual(page.log.children, [you, box, answer]);
  assert.equal(box.classList.contains("live"), false);
  assert.deepEqual(box.lastChild.children, [step]);
  assert.equal(answer.textContent, "answer after tools");
  assert.equal(answer.querySelectorAll(".foot").length, 1);
});
