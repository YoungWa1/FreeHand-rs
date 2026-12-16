// The shared fixture both backends start from: a settings file, a model cache and one existing conversation.
//
// Every one of those files is written by the Python runtime itself (settings through the web API, the session
// through a real turn, the model cache through the web API) — the replay never hand-writes a fixture, so the
// baseline cannot encode a made-up environment.

import { cpSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { utimes } from "node:fs/promises";
import { setTimeout as sleep } from "node:timers/promises";

import { PYTHON_BIN, authCookie, httpJson, startBackend } from "./backend.mjs";

const FIXTURE_TIME = new Date("2026-01-01T00:00:00Z");
const QUESTION = "Fixture question: what does the page show?";

export const FAKE_KEY_ENV = "FREEHAND_REPLAY_API_KEY";

async function post(server, path, body) {
  const answer = await httpJson(server, "POST", path, body);
  if (answer.status >= 400) {
    throw new Error(`fixture: POST ${path} -> ${answer.status} ${answer.text}`);
  }
  return answer.json;
}

async function get(server, path) {
  const answer = await httpJson(server, "GET", path);
  if (answer.status >= 400) {
    throw new Error(`fixture: GET ${path} -> ${answer.status} ${answer.text}`);
  }
  return answer.json;
}

// Copy a tree and pin every write time: the page prints a relative "when" ("now", "3m"), so a fixture that moved
// with the clock would make two otherwise identical runs differ. A date far in the past renders the same always.
function copyPinned(source, target) {
  if (!statSync(source).isDirectory()) {
    cpSync(source, target);
    utimesSync(target, FIXTURE_TIME, FIXTURE_TIME);
    return;
  }
  cpSync(source, target, { recursive: true });
  const stack = [target];
  while (stack.length) {
    const path = stack.pop();
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      const child = `${path}\\${entry.name}`;
      if (entry.isDirectory()) stack.push(child);
      else utimesSync(child, FIXTURE_TIME, FIXTURE_TIME);
    }
    utimesSync(path, FIXTURE_TIME, FIXTURE_TIME);
  }
}

// models.json is a runtime product, not a hand-written file: ask the Python runtime to fetch and cache the list from
// the scripted service, exactly as it does against a real one.
async function refreshModelsCache(home, fakeUrl, env) {
  const { spawn } = await import("node:child_process");
  const script = "from freehand import session; " +
    `session.refresh_models('replay-key', ${JSON.stringify(fakeUrl)})`;
  const child = spawn(PYTHON_BIN, ["-c", script], {
    cwd: home,
    windowsHide: true,
    env: { ...process.env, HOME: home, USERPROFILE: home, FREEHAND_HOME: home, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.on("data", (chunk) => { stderr += chunk.toString("utf8"); });
  const code = await new Promise((resolve) => child.on("exit", resolve));
  if (code !== 0) throw new Error(`fixture: models.json refresh failed (${code}): ${stderr}`);
}

export async function buildFixture({ root, fake, env = {} }) {
  const base = `${root}\\fixture`;
  const home = `${base}\\home`;
  // The conversation lives in the replay's fixed work folder, so both backends (and both invocations) see the same
  // cwd in the fixture's own files, in /api/state and in the page.
  const work = `${root}\\work`;
  rmSync(base, { recursive: true, force: true });
  rmSync(work, { recursive: true, force: true });
  mkdirSync(home, { recursive: true });
  mkdirSync(work, { recursive: true });
  writeFileSync(`${work}\\README.md`, "# Replay work folder\n\nA folder for the fixture conversation.\n", "utf8");

  // The settings file itself has no web API (only the five interface switches do), so the replay writes it — the
  // same bytes for both backends. Everything below it is produced by the Python runtime.
  writeFileSync(`${home}\\config.json`, JSON.stringify({
    provider: "openai-responses",
    api_base: fake.url,
    api_key_env: FAKE_KEY_ENV,
    auth: "auto",
    model: "fake-model",
    reasoning_effort: "high",
    next_question: false,
    progress_updates: false,
    web_theme: "dark",
  }, null, 1) + "\n", "utf8");

  await refreshModelsCache(home, fake.url, env);
  const server = await startBackend("python", { home, work, env });
  try {
    await server.waitForPing();
    await authCookie(server);

    // A reply may not be written to a folder the person has not trusted; the fixture's work folder is.
    await post(server, "/api/trust", { cwd: work, trusted: true });

    const made = await post(server, "/api/sessions", { cwd: work });
    const id = made.id;
    await post(server, `/api/sessions/${id}/message`, { text: QUESTION, mode: "steer" });
    const deadline = Date.now() + 60000;
    let state = null;
    while (Date.now() < deadline) {
      const answer = await get(server, `/api/sessions/${id}`);
      state = answer.state;
      if (state && state.busy === false && (state.calls || 0) >= 1) break;
      await sleep(100);
    }
    if (!state || state.busy !== false) throw new Error("fixture: the seeded turn never finished");
    const history = (await get(server, `/api/sessions/${id}`)).history || [];
    if (history.length < 2) throw new Error("fixture: the seeded turn left no transcript");
  } finally {
    await server.stop();
  }

  const sessions = `${home}\\sessions`;
  const dirs = readdirSync(sessions, { withFileTypes: true }).filter((entry) => entry.isDirectory());
  if (dirs.length !== 1) throw new Error(`fixture: expected one session, found ${dirs.length}`);
  // A fixed, plausible session id keeps the fixture stable between runs; only the runtime may write session files,
  // and this is the one rename that gives both backends a byte-identical tree.
  const FIXED_ID = "20260101-000000-a1b2c3";
  const sessionDir = `${home}\\sessions\\${FIXED_ID}`;
  if (dirs[0].name !== FIXED_ID) {
    const old = `${sessions}\\${dirs[0].name}`;
    cpSync(old, sessionDir, { recursive: true });
    rmSync(old, { recursive: true, force: true });
    const infoPath = `${sessionDir}\\session.json`;
    const info = JSON.parse(readFileSync(infoPath, "utf8"));
    info.id = FIXED_ID;
    writeFileSync(infoPath, JSON.stringify(info, null, 1) + "\n", "utf8");
  }

  // The fixture tree was built in a throwaway home; hand the replay a pinned copy of just what both need.
  const shared = `${root}\\shared`;
  rmSync(shared, { recursive: true, force: true });
  mkdirSync(shared, { recursive: true });
  copyPinned(`${home}\\config.json`, `${shared}\\config.json`);
  copyPinned(`${home}\\models.json`, `${shared}\\models.json`);
  copyPinned(`${sessions}\\${FIXED_ID}`, `${shared}\\sessions\\${FIXED_ID}`);
  rmSync(`${home}\\config.lock`, { force: true });

  return {
    id: FIXED_ID,
    question: QUESTION,
    reply: "Fixture reply: the page drew this answer.",
    home: shared,
    work,
    sessionDir: `${shared}\\sessions\\${FIXED_ID}`,
  };
}

// Make one backend's private home from the shared fixture: same bytes (and pinned times), private copies so a run
// can write to them without touching the other backend's.
export function prepareHome(shared, target) {
  rmSync(target, { recursive: true, force: true });
  mkdirSync(target, { recursive: true });
  for (const entry of readdirSync(shared, { withFileTypes: true })) {
    copyPinned(`${shared}\\${entry.name}`, `${target}\\${entry.name}`);
  }
  return target;
}
