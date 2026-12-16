// Starting and stopping the two backends the replay drives, and the tiny authenticated HTTP client used to seed the
// fixture home (so every fixture file is written by the Python runtime, never by hand).

import { spawn } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";

export const RUST_BIN = "E:\\Agent\\fh-target\\debug\\freehand.exe";
export const PYTHON_BIN = "E:\\Agent\\upstream-ref\\FreeHand\\.venv\\Scripts\\python.exe";

function waitForExit(child, timeoutMs) {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve("timeout"), timeoutMs);
    child.on("exit", (code) => { clearTimeout(timer); resolve(code); });
  });
}

// The backend prints exactly one JSON line on stdout and leaves a daemon behind; its address carries the token.
export async function startBackend(kind, { home, work, env = {} }) {
  const bin = kind === "rust" ? RUST_BIN : PYTHON_BIN;
  const args = kind === "rust" ? ["web", "--background"] : ["-m", "freehand", "web", "--background"];
  if (kind === "rust" && !existsSync(bin)) {
    throw new Error(`the Rust binary is missing: ${bin} (build it with fh-cargo.ps1)`);
  }
  const child = spawn(bin, args, {
    cwd: work,
    windowsHide: true,
    env: { ...process.env, HOME: home, USERPROFILE: home, FREEHAND_HOME: home, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let out = "";
  let err = "";
  child.stdout.on("data", (chunk) => { out += chunk.toString("utf8"); });
  child.stderr.on("data", (chunk) => { err += chunk.toString("utf8"); });
  const code = await waitForExit(child, 30000);
  if (code === "timeout") {
    child.kill();
    throw new Error(`${kind} web --background did not return an address`);
  }
  const line = out.split(/\r?\n/).find((text) => text.trim().startsWith("{"));
  if (!line) {
    throw new Error(`${kind} web --background printed no JSON line (exit ${code}): ${err || out}`);
  }
  const printed = JSON.parse(line);
  const url = printed.url;
  const port = Number(new URL(url).port);
  const token = new URL(url).searchParams.get("token") || printed.token;
  const state = readState(home);
  const server = {
    kind,
    url,
    port,
    token,
    printed,
    home,
    state,
    pid: state?.pid ?? printed.pid,
    cookie: `freehand_token_${port}=${token}`,
    async waitForPing(timeoutMs = 30000) {
      const deadline = Date.now() + timeoutMs;
      while (Date.now() < deadline) {
        const answer = await httpJson(server, "GET", "/api/ping").catch(() => null);
        if (answer?.status === 200) return answer;
        await sleep(50);
      }
      throw new Error(`${kind} server never answered /api/ping at ${url}`);
    },
    async stop() {
      const pid = readState(home)?.pid ?? server.pid;
      if (pid) {
        const { spawnSync } = await import("node:child_process");
        spawnSync("taskkill", ["/F", "/T", "/PID", String(pid)], { windowsHide: true, stdio: "ignore" });
      }
      await sleep(200);
      try { rmSync(`${home}\\web.json`, { force: true }); } catch { /* already gone */ }
    },
  };
  return server;
}

function readState(home) {
  try {
    return JSON.parse(readFileSync(`${home}\\web.json`, "utf8"));
  } catch {
    return null;
  }
}

// Same-origin JSON request with the token as a bearer, as docs/03-interfaces-server.md allows.
export async function httpJson(server, method, path, body) {
  const headers = { Authorization: `Bearer ${server.token}`, Accept: "application/json" };
  const init = { method, headers, redirect: "manual" };
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  const response = await fetch(`http://127.0.0.1:${server.port}${path}`, init);
  const text = await response.text();
  let json = null;
  try { json = JSON.parse(text); } catch { /* not JSON */ }
  return { status: response.status, text, json, headers: response.headers, setCookie: response.headers.get("set-cookie") };
}

// The page's own path in: GET /?token= answers 303 and sets the port-named cookie.
export async function authCookie(server) {
  const response = await fetch(`http://127.0.0.1:${server.port}/?token=${server.token}`, { redirect: "manual" });
  await response.text();
  const setCookie = response.headers.get("set-cookie") || "";
  const cookie = setCookie.split(";")[0];
  if (!cookie) throw new Error("the server did not set its token cookie");
  return cookie;
}
