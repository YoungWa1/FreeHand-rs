/* FreeHand desktop — drag-and-drop path bridge (page half).
 *
 * Tauri keeps `dragDropEnabled: true`, so the HTML5 `drop` never reaches the page: the shell receives
 * `DragDropEvent::Drop { paths, .. }` in Rust instead. A WebView has no way to turn a `File` back into a disk
 * path, and `app.js` asks `window.freehandDesktop.pathFor(file)` for it. This file closes that gap:
 *
 *   1. the shell calls `window.__freehandDrag.deliver({ id, x, y, files })`;
 *   2. each `file` entry is rebuilt into a real `File` (name/size/type/content) and the on-disk path is registered
 *      through the preload bridge (`freehandDesktop.__setPath`), which owns the WeakMap `pathFor` reads;
 *   3. a synthetic `drop` carrying those Files in a real `DataTransfer` is dispatched at the drop position, so
 *      `app.js`'s own document-level drop handler runs unmodified;
 *   4. if this engine cannot build a `DataTransfer`, the batch stays in a queue and the capture-phase `drop`
 *      interceptor maps it onto a real DOM drop by index (or by file name) — the degraded path;
 *   5. `#attach` / `<input type=file>` selections also produce path-less Files, so the click is intercepted and
 *      the native picker (which does return paths) feeds rebuilt Files back through the input's own `change`.
 *
 * Every step emits `freehand-drag:report`; `drag.rs` appends it to `drag-report.json`, which is the evidence for
 * P0-DR-01..05. This file is embedded into the shell with `include_str!`, so the shipped page and this source
 * cannot drift apart.
 */
(() => {
  "use strict";

  const VERSION = 3;
  const READ_EVENT = "freehand-drag:read";
  const REPORT_EVENT = "freehand-drag:report";
  const READ_TIMEOUT_MS = 10000;
  const QUEUE_LIMIT = 8;

  // The shell may evaluate this script more than once (startup retries, and before every drop). Keep the first copy.
  if (window.__freehandDrag && window.__freehandDrag.version >= VERSION) return;

  const registry = new WeakMap();       // File -> absolute path (mirror of the preload WeakMap, for evidence)
  const queue = [];                     // path batches delivered by the shell, oldest first
  const waiting = new Map();            // read-request id -> settle entries
  const deferred = [];                  // deliveries that arrived before there was a document to dispatch into
  const stats = { registered: 0, drops: 0, attaches: 0, failures: 0 };
  let sequence = 0;
  let picking = false;
  let suppressClick = 0;

  const bridge = () => window.freehandDesktop;
  const shell = () => window.__TAURI_INTERNALS__;
  const composer = () => (document && document.getElementById ? document.getElementById("composer") : null);
  const documentReady = () => !!(document && document.body);

  function basename(path) {
    const text = String(path == null ? "" : path);
    const cut = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\"));
    return cut >= 0 ? text.slice(cut + 1) : text;
  }

  function describe(entry) {
    return {
      name: entry && entry.name,
      path: entry && entry.path,
      size: entry && entry.size,
      type: entry && entry.type,
      dir: !!(entry && entry.dir),
      content: !!(entry && entry.content),
    };
  }

  function report(kind, extra) {
    const payload = Object.assign({
      kind: kind,
      version: VERSION,
      at: Date.now(),
      registered_total: stats.registered,
      drops: stats.drops,
      attaches: stats.attaches,
      failures: stats.failures,
      bridge: typeof (bridge() || {}).__setPath === "function",
    }, extra || {});
    try {
      const api = shell();
      if (api && typeof api.invoke === "function") {
        const sent = api.invoke("plugin:event|emit", { event: REPORT_EVENT, payload });
        if (sent && typeof sent.catch === "function") sent.catch(() => {});
      }
    } catch (_) { /* evidence must never break the drop */ }
    return payload;
  }

  /* ---- path registration ----------------------------------------------------------------------------------- */

  function register(file, path) {
    if (!file || !path) return false;
    const api = bridge();
    try {
      if (api && typeof api.__setPath === "function") api.__setPath(file, path);
    } catch (_) { /* fall through to the local mirror */ }
    try { registry.set(file, path); } catch (_) { return false; }
    try {
      Object.defineProperty(file, "__freehandPath", { value: path, configurable: true, enumerable: false });
    } catch (_) { /* a frozen File is still registered through the preload WeakMap */ }
    stats.registered += 1;
    return true;
  }

  /* ---- rebuilding Files from the shell payload ------------------------------------------------------------- */

  function decode(content) {
    const binary = atob(content);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
    return bytes;
  }

  function toFile(entry) {
    let file = null;
    const name = String((entry && entry.name) || basename(entry && entry.path) || "file");
    const type = String((entry && entry.type) || "");
    const modified = Number(entry && entry.mtime) || Date.now();
    try {
      const body = entry && entry.content ? [decode(entry.content)] : [];
      file = new File(body, name, { type: type, lastModified: modified });
    } catch (_) {
      try { file = new File([], name, { type: type }); } catch (__) { return null; }
    }
    register(file, entry && entry.path);
    return file;
  }

  /* ---- turning the path batch into the page's own drop ----------------------------------------------------- */

  function makeDataTransfer(files) {
    try {
      const transfer = new DataTransfer();
      for (const file of files) transfer.items.add(file);
      return transfer;
    } catch (_) {
      return null;
    }
  }

  function syntheticDrop(files, x, y) {
    const transfer = makeDataTransfer(files);
    if (!transfer) return { ok: false, reason: "no-datatransfer" };

    let target = document.body || document.documentElement;
    if (Number.isFinite(x) && Number.isFinite(y) && typeof document.elementFromPoint === "function") {
      const hit = document.elementFromPoint(x, y);
      if (hit) target = hit;
    }
    if (!target || typeof target.dispatchEvent !== "function") return { ok: false, reason: "no-target" };

    let event = null;
    try {
      event = new DragEvent("drop", {
        bubbles: true,
        cancelable: true,
        composed: true,
        clientX: Number.isFinite(x) ? x : 0,
        clientY: Number.isFinite(y) ? y : 0,
        dataTransfer: transfer,
      });
    } catch (_) { event = null; }
    if (!event) {
      try { event = new Event("drop", { bubbles: true, cancelable: true, composed: true }); } catch (_) {
        return { ok: false, reason: "no-event" };
      }
    }
    if (!event.dataTransfer) {
      try {
        Object.defineProperty(event, "dataTransfer", { value: transfer, configurable: true });
      } catch (_) { /* handled below */ }
    }
    if (!event.dataTransfer) return { ok: false, reason: "no-dataTransfer-slot" };
    try {
      Object.defineProperty(event, "__freehandPatched", { value: true, configurable: true });
    } catch (_) { /* the capture interceptor also checks for registered paths */ }
    target.dispatchEvent(event);
    return { ok: true, target: target.id || target.tagName || "document" };
  }

  function deliver(payload) {
    if (!payload || typeof payload !== "object") return;
    const entries = Array.isArray(payload.files) ? payload.files : [];

    // A picker read: hand the entries back to the waiting promise instead of dispatching anything.
    if (payload.id !== null && payload.id !== undefined) {
      const settle = waiting.get(payload.id);
      if (settle) {
        waiting.delete(payload.id);
        settle(entries);
      }
      return;
    }

    if (!documentReady()) {
      deferred.push(payload);
      return;
    }

    const files = entries.map((entry) => toFile(entry)).filter(Boolean);
    if (!files.length) {
      report("drop-empty", { entries: entries.length });
      return;
    }

    const outcome = syntheticDrop(files, Number(payload.x), Number(payload.y));
    stats.drops += 1;
    if (!outcome.ok) {
      // Keep the paths so the capture-phase `drop` interceptor can still answer `pathFor` if a real DOM drop
      // shows up (that is the documented fallback when `DataTransfer` is unavailable).
      queue.push({ paths: entries.map((entry) => entry.path), at: Date.now() });
      while (queue.length > QUEUE_LIMIT) queue.shift();
      stats.failures += 1;
    }
    report("drop", {
      ok: outcome.ok,
      reason: outcome.reason || null,
      target: outcome.target || null,
      files: entries.map(describe),
    });
  }

  /* ---- capture-phase interceptors -------------------------------------------------------------------------- */

  function onDropCapture(event) {
    if (!event || event.__freehandPatched) return;
    const transfer = event.dataTransfer;
    if (!transfer) return;
    let files = [];
    try { files = Array.from(transfer.files || []); } catch (_) { return; }
    if (!files.length) return;

    const batch = queue.shift();
    const paths = (batch && batch.paths) || [];
    let registered = 0;
    files.forEach((file, index) => {
      let path = paths[index];
      if (!path) path = paths.find((candidate) => basename(candidate) === file.name);
      if (path && register(file, path)) registered += 1;
    });
    report("dom-drop", {
      registered: registered,
      queued: !!(batch && batch.paths.length),
      files: files.map((file) => ({ name: file.name, size: file.size, path: registry.get(file) || "" })),
    });
  }

  function onChangeCapture(event) {
    const input = event && event.target;
    if (!input || input.tagName !== "INPUT" || input.type !== "file") return;
    if (event.__freehandPatched) return;
    let files = [];
    try { files = Array.from(input.files || []); } catch (_) { return; }
    if (!files.length) return;
    // A native picker that we did not route through the shell: the Files are real but path-less. Report it, so
    // `drag-report.json` shows the degraded case instead of the page silently falling into "Requires a local file
    // path".
    report("input-change", {
      registered: 0,
      files: files.map((file) => ({ name: file.name, size: file.size, path: registry.get(file) || "" })),
    });
  }

  /* ---- native picker for #attach / <input type=file> ------------------------------------------------------- */

  function readRequest(paths) {
    return new Promise((resolve) => {
      const api = shell();
      if (!api || !api.event || typeof api.event.emit !== "function") { resolve(null); return; }
      const id = "fh" + Date.now().toString(36) + (sequence += 1).toString(36);
      const timer = setTimeout(() => { waiting.delete(id); resolve(null); }, READ_TIMEOUT_MS);
      waiting.set(id, (entries) => { clearTimeout(timer); resolve(entries); });
      try {
        const sent = api.event.emit(READ_EVENT, { id: id, paths: paths });
        if (sent && typeof sent.catch === "function") sent.catch(() => {});
      } catch (_) {
        clearTimeout(timer);
        waiting.delete(id);
        resolve(null);
      }
    });
  }

  async function pickPaths() {
    const api = shell();
    if (!api || !api.core || typeof api.core.invoke !== "function") return { ok: false, paths: [] };
    try {
      const picked = await api.core.invoke("plugin:dialog|open", {
        options: { title: "Attach files", multiple: true, directory: false },
      });
      if (picked === null || picked === undefined) return { ok: true, paths: [] };   // cancelled
      const paths = Array.isArray(picked) ? picked.filter(Boolean) : [picked];
      return { ok: true, paths: paths };
    } catch (error) {
      report("picker-error", { error: String(error) });
      return { ok: false, paths: [] };
    }
  }

  function feedInput(entries) {
    const input = (document.getElementById && document.getElementById("file"))
      || (document.querySelector ? document.querySelector('input[type="file"]') : null);
    if (!input) return { ok: false, reason: "no-input" };
    const files = entries.map((entry) => toFile(entry)).filter(Boolean);
    if (!files.length) return { ok: false, reason: "no-files" };
    const transfer = makeDataTransfer(files);
    if (!transfer) return { ok: false, reason: "no-datatransfer" };
    try {
      input.files = transfer.files;
    } catch (_) {
      try {
        Object.defineProperty(input, "files", { value: transfer.files, configurable: true });
      } catch (__) {
        return { ok: false, reason: "files-readonly" };
      }
    }
    let event = null;
    try { event = new Event("change", { bubbles: true, composed: true }); } catch (_) {
      return { ok: false, reason: "no-event" };
    }
    try {
      Object.defineProperty(event, "__freehandPatched", { value: true, configurable: true });
    } catch (_) { /* onChangeCapture would only add a duplicate evidence line */ }
    input.dispatchEvent(event);
    stats.attaches += 1;
    return { ok: true, count: files.length };
  }

  function fallbackPicker() {
    const input = (document.getElementById && document.getElementById("file"))
      || (document.querySelector ? document.querySelector('input[type="file"]') : null);
    if (!input) return;
    // Let the page's own picker run: no paths, but nothing is worse than before this shim existed.
    suppressClick += 1;
    try { input.click(); } catch (_) { /* the input may be disabled */ }
    setTimeout(() => { suppressClick = Math.max(0, suppressClick - 1); }, 0);
  }

  async function attachFromPicker() {
    if (picking) return;
    picking = true;
    try {
      const picked = await pickPaths();
      if (!picked.ok) { fallbackPicker(); return; }
      if (!picked.paths.length) return;                       // the user cancelled the native dialog
      const entries = await readRequest(picked.paths);
      if (!entries || !entries.length) { fallbackPicker(); return; }
      const fed = feedInput(entries);
      report("attach", {
        ok: fed.ok,
        reason: fed.reason || null,
        files: entries.map(describe),
      });
      if (!fed.ok) fallbackPicker();
    } finally {
      picking = false;
    }
  }

  function onClickCapture(event) {
    if (suppressClick) return;
    const target = event && event.target;
    if (!target || typeof target.closest !== "function") return;
    const hit = target.closest("#attach, input[type=file]");
    if (!hit) return;
    const api = shell();
    if (!api || !api.core || typeof api.core.invoke !== "function") return;   // no shell: leave the page alone
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
    void attachFromPicker();
  }

  /* ---- drop highlight (Tauri swallows dragenter/dragleave as well) ------------------------------------------ */

  function enter() {
    const node = composer();
    if (node && node.classList) node.classList.add("drop");
  }

  function leave() {
    const node = composer();
    if (node && node.classList) node.classList.remove("drop");
  }

  /* ---- wiring ---------------------------------------------------------------------------------------------- */

  window.addEventListener("drop", onDropCapture, true);
  window.addEventListener("change", onChangeCapture, true);
  window.addEventListener("click", onClickCapture, true);

  try {
    if (!documentReady() && document && typeof document.addEventListener === "function") {
      document.addEventListener("DOMContentLoaded", () => {
        while (deferred.length) deliver(deferred.shift());
      }, { once: true });
    }
  } catch (_) { /* no document yet: the shell re-evaluates this script before the next drop */ }

  window.__freehandDrag = {
    version: VERSION,
    deliver: deliver,
    enter: enter,
    leave: leave,
    stats: stats,
    pathFor: (file) => {
      try { return registry.get(file) || ""; } catch (_) { return ""; }
    },
  };

  report("shim-ready", { stats: stats });
})();
