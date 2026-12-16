// A small Chrome DevTools Protocol client over the browser's own WebSocket (Node 24 has a global WebSocket).
// Only the handful of commands the replay needs are wrapped; everything else goes through send().

import { spawn } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";

export const EDGE = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";

export class Cdp {
  constructor(ws, wsUrl) {
    this.ws = ws;
    this.wsUrl = wsUrl;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    this.closed = false;
    ws.addEventListener("message", (event) => this.onMessage(event.data));
    ws.addEventListener("close", () => {
      this.closed = true;
      for (const { reject } of this.pending.values()) reject(new Error("CDP connection closed"));
      this.pending.clear();
    });
  }

  static async connect(wsUrl, timeoutMs = 20000) {
    const deadline = Date.now() + timeoutMs;
    let lastError;
    while (Date.now() < deadline) {
      try {
        const ws = new WebSocket(wsUrl);
        await new Promise((resolve, reject) => {
          ws.addEventListener("open", resolve, { once: true });
          ws.addEventListener("error", () => reject(new Error(`cannot open ${wsUrl}`)), { once: true });
        });
        return new Cdp(ws, wsUrl);
      } catch (error) {
        lastError = error;
        await sleep(100);
      }
    }
    throw lastError || new Error(`cannot open ${wsUrl}`);
  }

  onMessage(raw) {
    let message;
    try {
      message = JSON.parse(typeof raw === "string" ? raw : Buffer.from(raw).toString("utf8"));
    } catch {
      return;
    }
    if (message.id !== undefined) {
      const entry = this.pending.get(message.id);
      if (!entry) return;
      this.pending.delete(message.id);
      if (message.error) entry.reject(new Error(`${entry.method}: ${message.error.message}`));
      else entry.resolve(message.result);
      return;
    }
    const handlers = this.listeners.get(message.method);
    if (handlers) for (const handler of [...handlers]) handler(message.params);
  }

  send(method, params = {}, timeoutMs = 30000) {
    if (this.closed) return Promise.reject(new Error("CDP connection closed"));
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP ${method} timed out`));
      }, timeoutMs);
      this.pending.set(id, {
        method,
        resolve: (value) => { clearTimeout(timer); resolve(value); },
        reject: (error) => { clearTimeout(timer); reject(error); },
      });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  on(method, handler) {
    if (!this.listeners.has(method)) this.listeners.set(method, new Set());
    this.listeners.get(method).add(handler);
    return () => this.listeners.get(method)?.delete(handler);
  }

  waitFor(method, predicate = () => true, timeoutMs = 15000) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { off(); reject(new Error(`timed out waiting for ${method}`)); }, timeoutMs);
      const off = this.on(method, (params) => {
        if (!predicate(params)) return;
        clearTimeout(timer);
        off();
        resolve(params);
      });
    });
  }

  async evaluate(expression) {
    const result = await this.send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture: true,
    }, 60000);
    if (result.exceptionDetails) {
      const text = result.exceptionDetails.exception?.description || result.exceptionDetails.text;
      throw new Error(`page script failed: ${text}`);
    }
    return result.result?.value;
  }

  close() {
    try { this.ws.close(); } catch { /* already gone */ }
  }
}

// Launch Edge headless on about:blank and return the page target's connection plus how to kill the process tree.
export async function launchEdge({ userDataDir, width = 1280, height = 900 }) {
  mkdirSync(userDataDir, { recursive: true });
  const args = [
    "--headless=new",
    "--disable-gpu",
    "--disable-extensions",
    "--disable-dev-shm-usage",
    "--no-first-run",
    "--no-default-browser-check",
    "--mute-audio",
    "--hide-scrollbars",
    "--force-device-scale-factor=1",
    "--disable-features=Translate,MediaRouter",
    `--user-data-dir=${userDataDir}`,
    `--window-size=${width},${height}`,
    "--remote-debugging-port=0",
    "about:blank",
  ];
  const child = spawn(EDGE, args, { stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  child.stdout.resume();
  child.stderr.resume();
  let exited = false;
  child.on("exit", () => { exited = true; });

  const portFile = `${userDataDir}\\DevToolsActivePort`;
  const deadline = Date.now() + 30000;
  let browserPort = 0;
  while (Date.now() < deadline) {
    if (exited) throw new Error("Edge exited before it could be driven");
    try {
      const text = readFileSync(portFile, "utf8");
      const port = Number(text.split(/\r?\n/)[0]);
      if (port > 0) { browserPort = port; break; }
    } catch { /* not written yet */ }
    await sleep(50);
  }
  if (!browserPort) throw new Error("Edge did not publish a DevTools port");

  let target = null;
  while (Date.now() < deadline) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${browserPort}/json/list`)).json();
      target = list.find((item) => item.type === "page");
      if (target?.webSocketDebuggerUrl) break;
    } catch { /* devtools http not up yet */ }
    await sleep(50);
  }
  if (!target) throw new Error("no page target on the Edge DevTools endpoint");

  const cdp = await Cdp.connect(target.webSocketDebuggerUrl);
  await cdp.send("Page.enable");
  await cdp.send("Runtime.enable");
  await cdp.send("Network.enable", { maxTotalBufferSize: 100 * 1024 * 1024, maxResourceBufferSize: 40 * 1024 * 1024 });

  return {
    cdp,
    browserPort,
    child,
    async kill() {
      cdp.close();
      try { child.kill(); } catch { /* gone */ }
      await sleep(150);
      // Edge leaves children behind on Windows; the tree goes with taskkill.
      try {
        const { spawnSync } = await import("node:child_process");
        spawnSync("taskkill", ["/F", "/T", "/PID", String(child.pid)], { windowsHide: true, stdio: "ignore" });
      } catch { /* gone */ }
    },
  };
}
