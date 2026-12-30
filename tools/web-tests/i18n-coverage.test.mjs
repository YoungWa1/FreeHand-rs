// Guards against interface prompts that are English-only in Chinese mode (audit 2026-12-23). The dictionary is
// keyed by the English text the page renders; messages with a name or count are regex patterns. This test loads the
// real `i18n.js` translator, scans the page scripts for text that reaches a user-visible sink, and fails when a
// sentence is neither translated nor listed in ALLOWED below (fragments spliced at runtime, example values, tokens).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const web = path.join(here, "..", "..", "crates", "freehand-server", "web");
const BS = String.fromCharCode(92), NL = String.fromCharCode(10), DQ = String.fromCharCode(34), SQ = String.fromCharCode(39);
const CJK = /[\u3400-\u9fff]/;

function translator() {
  let src = readFileSync(path.join(web, "i18n.js"), "utf8");
  const end = src.lastIndexOf("})();");
  src = src.slice(0, end) + ";globalThis.__t = translate;})();" + src.slice(end + 5);
  const document = { documentElement: { lang: "en" }, body: {}, querySelectorAll: () => [],
    createTreeWalker: () => ({ nextNode: () => false, get currentNode() { return {}; } }) };
  class MutationObserver { observe() {} }
  const sandbox = { window: {}, document, MutationObserver, requestAnimationFrame: () => 0,
    NodeFilter: { SHOW_TEXT: 4 }, console };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(src, sandbox, { filename: "i18n.js" });
  // The merged i18n translates through the active locale pack; enable Chinese for this coverage check.
  sandbox.window.freehandLanguage("zh");
  return sandbox.__t;
}
const translate = translator();
const SAMPLES = ["1", "12", "x", "x y", "main", "1m 2s", "\u2318", "Ctrl+", "3m ago", "file", "files", "2", "2 files",
  "since your last message", "since \u201cx\u201d"];
const translated = (source) => translate(source) !== source
  || SAMPLES.some((sample) => translate(source.replace(/\$\{[^}]*\}/g, sample)) !== source.replace(/\$\{[^}]*\}/g, sample));

// Text that is not a translated prompt: parts of a message that a pattern covers after concatenation, example
// values, plural helper stems and HTML sandbox tokens.
const ALLOWED = new Set([
  "it was", "they were", "Back as ${} ${}. The other files keep",
  "npm run dev", "more project", "allow-scripts allow-forms allow-same-origin allow-modals allow-downloads",
  "Not sent:", "Either way, commands run with your permissions: FreeHand-rs has no sandbox.",
  "${}: only images and text files go with a message here. Put it in the project and mention",
  "it with @, or attach it as a local file in the desktop app",
  "Running agent tasks block restart. Local terminals", "will be closed. Conversations and saved drafts are kept.",
  "The terminal has the same conversations: freehand -c continues the latest one",
  "Git hooks and signing run as configured.", "Only the index is committed.",
  // The slash-command refusal is one sentence; its conditional "(did you mean …?)" suffix is spliced in at run time.
  "${} is not a command here${}. Type / to see them;", "start with a space to send it to the model as it is.",
]);

function skipQuoted(src, i, quote) {
  i++;
  while (i < src.length) { const c = src[i]; if (c === BS) { i += 2; continue; } if (c === quote) return i + 1; i++; }
  return i;
}
function scanRange(src, from, to, out) {
  let i = from;
  while (i < to) {
    const c = src[i];
    if (c === "/" && src[i + 1] === "/") { while (i < to && src[i] !== NL) i++; continue; }
    if (c === "/" && src[i + 1] === "*") { i += 2; while (i < to && !(src[i] === "*" && src[i + 1] === "/")) i++; i += 2; continue; }
    if (c === DQ || c === SQ) {
      const end = skipQuoted(src, i, c);
      out.push({ start: i, end, raw: src.slice(i + 1, end - 1), before: src.slice(Math.max(0, i - 170), i) });
      i = end; continue;
    }
    if (c === "`") {
      const start = i; i++; let raw = "";
      while (i < to) {
        const d = src[i];
        if (d === BS) { raw += src.slice(i, i + 2); i += 2; continue; }
        if (d === "`") break;
        if (d === "$" && src[i + 1] === "{") {
          let j = i + 2, depth = 1;
          while (j < to && depth > 0) {
            const e = src[j];
            if (e === BS) { j += 2; continue; }
            if (e === DQ || e === SQ) { j = skipQuoted(src, j, e); continue; }
            if (e === "`") { j++; while (j < to) { if (src[j] === BS) { j += 2; continue; } if (src[j] === "`") { j++; break; } j++; } continue; }
            if (e === "{") depth++; else if (e === "}") depth--; j++;
          }
          scanRange(src, i + 2, j - 1, out);
          raw += "${}"; i = j; continue;
        }
        raw += d; i++;
      }
      out.push({ start, end: i + 1, raw, before: src.slice(Math.max(0, start - 170), start) });
      i++; continue;
    }
    i++;
  }
}
// `tr(english, chinese)` in panels.js / workbench.js translates its first argument inline.
function trRanges(src) {
  const ranges = []; const re = /(^|[^A-Za-z0-9_$.])tr\(/g; let m;
  while ((m = re.exec(src))) {
    const open = m.index + m[0].length; let depth = 1, i = open, quote = null;
    while (i < src.length && depth > 0) {
      const c = src[i];
      if (quote) { if (c === BS) { i += 2; continue; } if (c === quote) quote = null; i++; continue; }
      if (c === DQ || c === SQ || c === "`") { quote = c; i++; continue; }
      if (c === "(") depth++; else if (c === ")") depth--; i++;
    }
    const content = src.slice(open, i - 1); const args = []; let start = 0, depth2 = 0, q2 = null;
    for (let k = 0; k < content.length; k++) {
      const c = content[k];
      if (q2) { if (c === BS) { k++; continue; } if (c === q2) q2 = null; continue; }
      if (c === DQ || c === SQ || c === "`") { q2 = c; continue; }
      if ("([{".includes(c)) depth2++; else if (")]}".includes(c)) depth2--;
      else if (c === "," && depth2 === 0) { args.push([start, k]); start = k + 1; }
    }
    args.push([start, content.length]);
    if (args.length >= 2 && CJK.test(content.slice(args[1][0], args[1][1]))) ranges.push([open + args[0][0], open + args[0][1]]);
  }
  return ranges;
}
function depthAt(seg) {
  let depth = 0, commas = 0, quote = null;
  for (let i = 0; i < seg.length; i++) {
    const c = seg[i];
    if (quote) { if (c === BS) { i++; continue; } if (c === quote) quote = null; continue; }
    if (c === DQ || c === SQ || c === "`") { quote = c; continue; }
    if ("([{".includes(c)) depth++; else if (")]}".includes(c)) depth--;
    else if (c === "," && depth === 1) commas++;
  }
  return { depth, commas };
}
const CALLS = ["toast", "notice", "confirmDialog", "feedback", "hint", "alert"];
const ASSIGNS = [".textContent =", ".innerText =", ".title =", ".placeholder =", ".ariaLabel =",
  'setAttribute("title",', "setAttribute('title',", 'setAttribute("aria-label",', "setAttribute('aria-label',",
  'setAttribute("placeholder",', "setAttribute('placeholder',"];
function sink(before) {
  const text = before.trimEnd();
  const at = text.lastIndexOf("el(");
  if (at >= 0 && !/[A-Za-z0-9_$.]/.test(text[at - 1] || "")) {
    const seg = depthAt(text.slice(at));
    if (seg.depth === 1 && seg.commas === 2 && text.endsWith(",")) return true;
  }
  if (ASSIGNS.some((a) => text.endsWith(a))) return true;
  for (const name of CALLS) {
    const token = name + "("; let p = text.lastIndexOf(token);
    while (p >= 0) {
      if (!/[A-Za-z0-9_$.]/.test(text[p - 1] || "")) { if (depthAt(text.slice(p)).depth === 1) return true; break; }
      p = text.lastIndexOf(token, p - 1);
    }
  }
  return false;
}
function untranslated() {
  const files = readdirSync(web).filter((f) => f.endsWith(".js") && !["i18n.js", "md.js", "file-icons.js"].includes(f));
  const found = [];
  for (const file of files) {
    const src = readFileSync(path.join(web, file), "utf8");
    const literals = []; scanRange(src, 0, src.length, literals);
    const inline = trRanges(src);
    const text = literals.map((lit) => lit.raw.split(BS + "n").join(NL).split(BS + "t").join(" ")
      .split(BS + DQ).join(DQ).split(BS + SQ).join(SQ).split(BS + BS).join(BS).trim());
    for (let i = 0; i < literals.length; i++) {
      const lit = literals[i], value = text[i];
      if (value.length < 2 || value.length > 200 || value.includes(NL) || CJK.test(value) || !/[A-Za-z]{2,}/.test(value)) continue;
      if (inline.some(([a, b]) => lit.start >= a && lit.start < b)) continue;
      if (translated(value)) continue;
      // A sentence split over adjacent literals (`"Local terminals " + "will be closed."`) is covered as a whole.
      let joined = false;
      for (const j of [i - 1, i + 1, i + 2]) {
        if (j < 0 || j >= text.length) continue;
        const between = j > i ? src.slice(lit.end, literals[j].start) : src.slice(literals[j].end, lit.start);
        for (const sep of ["", " ", ", "]) {
          const whole = j > i ? value + sep + text[j] : text[j] + sep + value;
          if (whole.length <= 420 && translated(whole)) { joined = true; break; }
        }
        if (joined) break;
      }
      if (joined || !sink(lit.before)) continue;
      if (/^[a-z0-9_.\/-]+$/.test(value) || /^[A-Z0-9_]+$/.test(value) || value.startsWith("/") || value.startsWith("#")) continue;
      if (/(=>|function |querySelector|setAttribute|classList|innerHTML|localStorage)/.test(value)) continue;
      if (!(/[A-Za-z]{2,} [A-Za-z]{2,}/.test(value) || /[.!?\u2026]$/.test(value) || /^[A-Z][a-z]+$/.test(value))) continue;
      if (!ALLOWED.has(value)) found.push(`${file}:${src.slice(0, lit.start).split(NL).length} ${JSON.stringify(value)}`);
    }
  }
  return found;
}

test("interface prompts in the page scripts are translated or explicitly allowed", () => {
  assert.deepEqual(untranslated(), [], "add a zh entry/pattern to web/i18n.js, or justify the fragment in ALLOWED");
});

test("previously missing prompts and dynamic messages translate into Chinese", () => {
  const prompts = [
    "Changes have not synced to the local service: the local service did not respond. Retrying automatically; keep this window open or export your draft.",
    "Changes have not synced to the local service: Draft storage unavailable. Retrying automatically; keep this window open or export your draft.",
    "Desktop recovery backup could not be saved. Check disk space.", "Draft storage unavailable",
    "Bash command", "Command output", "Work details", "(no output)", "No matches", "File actions",
    "Stopped mid-reply: the model has what it wrote so far.", "The turn failed.", "Usage limit reached.",
    "The model is editing its context", "You edited the context", "Not shared with the model",
    "The model sees this with your next message", "another FreeHand-rs window or terminal",
    "Running ls -la in your shell · Esc stops it", "The model looked at README.md",
    "model: gpt-5, for this new session", "model: gpt-5, from your next message",
    "model: gpt-5, for this new session · reasoning effort low → high (gpt-5 takes low, high)",
    "The reasoning effort of gpt-5 is set by the model", "Revert README.md?", "Revert 2 files?",
    "Back as it was since \u201c3m ago\u201d. The other files keep their changes; the model is told with your next message.",
    "Put every file back as it was since your last message", "Revert anyway", "rewound; your changes to 2 files were replaced",
    "2 files put back", "1 item, about 1.2K tokens of 200K. This is the transcript the model reads on every step and edits itself: when something is no longer needed, it cuts it out. Nothing here changes it.",
    "There is a server named docs already. Replace it?", "Unwrap lines", "1.2K of 200K tokens in context",
    "start a new session in this folder", "theme, notifications and the rest", "Keys and commands", "a new line",
    "pkg.json: only images and text files go with a message here. Put it in the project and mention it with @, or attach it as a local file in the desktop app",
    "Too large · limit 10 MB", "Remove the image shot.png", "pkg.json · 1,200 characters, sent with the message",
    "pkg.json (sent to the model)", "Not sent: hello · back in the input", "Not sent: hello",
    "/foo is not a command here. Type / to see them; start with a space to send it to the model as it is.",
    "/foo is not a command here (/food?). Type / to see them; start with a space to send it to the model as it is.",
    "The unsent message was kept in its original conversation's draft.",
    "Something went wrong.", "Menu of My session", "2 conversations working", "1 conversation finished since you last looked",
    "Only archived sessions", "Archived sessions (3)…", "Archived in Work", "Show 1 more project", "Show 5 more projects",
    "Running: 3", "Needs review: 2", "2 turns · 1–2 of 10", "Turn 1: hello",
    "Connection check timed out. Try again later.", "Copy or move working files?", "Commit staged files?", "Commit",
    "Git hooks and signing run as configured. Only the index is committed.", "Delete branch?", "Detached HEAD",
    "New branch name. The folder is managed under FreeHand-rs/worktrees.", "Override service_tier", "More for README.md",
    "“My session”\nIt is moved to the trash folder in FreeHand-rs's home, not erased. The files it changed stay as they are.",
    "Insert into the running reply",
  ];
  for (const prompt of prompts) {
    const zh = translate(prompt);
    assert.ok(zh && CJK.test(zh), `not translated: ${prompt}`);
  }
});
