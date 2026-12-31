// Electron mock tests for the desktop shell's main-process IPC handlers and preload bridge (R7-09 / P0-IPC-*）。
// The shell's TypeScript (desktop/dist) is loaded against an in-process fake `electron` module instead of a real
// Electron binary, so the real main.js handler bodies and preload.js bridge logic run in Node with no window.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const require = createRequire(import.meta.url);
const Module = require("node:module");
const realChildProcess = require("node:child_process");
const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.join(here, "..");
const distDir = path.join(desktopDir, "dist");
const mainPath = path.join(distDir, "main.js");
const preloadPath = path.join(distDir, "preload.js");

const FAKE_URL = "http://127.0.0.1:43210/?token=test-token";
const FAKE_ORIGIN = new URL(FAKE_URL).origin;

function clearDistCache() {
  for (const key of Object.keys(require.cache)) {
    if (key.toLowerCase().startsWith(distDir.toLowerCase() + path.sep)) delete require.cache[key];
  }
}

function waitFor(predicate, timeoutMs = 3000) {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const tick = () => {
      if (predicate()) return resolve();
      if (Date.now() - started > timeoutMs) return reject(new Error("timed out waiting for condition"));
      setTimeout(tick, 5);
    };
    tick();
  });
}

function makeWebContents(origin) {
  const wc = new EventEmitter();
  wc.mainFrame = { url: `${origin}/` };
  wc.session = { protocol: { handle: async () => {} }, fetch: async () => new Response("", { status: 200 }) };
  wc.setWindowOpenHandler = () => {};
  wc.executeJavaScript = async () => true;
  wc.getURL = () => `${origin}/`;
  wc.sent = [];
  wc.send = (...args) => wc.sent.push(args);
  return wc;
}

// Load dist/main.js with a fake electron module. app.requestSingleInstanceLock() returns true and the mocked
// child_process.spawn immediately reports a local service URL, so the real launchWithRecovery()/createWindow()
// path runs and the IPC handlers see a trusted window.
async function loadMain(t, { packageJson = {} } = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "fh-ipc-main-"));
  t.after(() => {
    try {
      fs.rmSync(home, { recursive: true, force: true });
    } catch {
      /* best effort on Windows */
    }
  });
  const state = {
    handlers: new Map(),
    listeners: new Map(),
    windows: [],
    intervals: [],
    menus: [],
    appMenu: null,
    dialogs: [],
    openFolder: { canceled: false, filePaths: [] },
    spawnCalls: [],
    thumbnails: [],
    quit: false,
  };
  const ipcMain = {
    handle(channel, fn) {
      state.handlers.set(channel, fn);
    },
    on(channel, fn) {
      state.listeners.set(channel, fn);
    },
  };
  class FakeBrowserWindow extends EventEmitter {
    constructor(options) {
      super();
      this.options = options;
      this.webContents = makeWebContents(FAKE_ORIGIN);
      state.windows.push(this);
    }
    loadURL(url) {
      this.loadedUrl = url;
      return Promise.resolve();
    }
    show() {}
    focus() {}
    hide() {}
    restore() {}
    isMinimized() {
      return false;
    }
    isDestroyed() {
      return false;
    }
    isFullScreen() {
      return false;
    }
    setEnabled() {}
    setBounds() {}
    setTitleBarOverlay() {}
    setIcon() {}
    getNormalBounds() {
      return { x: 0, y: 0, width: 1280, height: 860 };
    }
  }
  class FakeTray extends EventEmitter {
    setToolTip() {}
    setContextMenu() {}
    destroy() {}
    displayBalloon() {}
  }
  const Menu = {
    buildFromTemplate(template) {
      return { template, popup() {} };
    },
    setApplicationMenu(menu) {
      state.appMenu = menu;
      state.menus.push(menu);
    },
  };
  const dialog = {
    async showOpenDialog(_win, options) {
      state.dialogs.push({ kind: "open", options });
      return state.openFolder;
    },
    async showSaveDialog(_win, options) {
      state.dialogs.push({ kind: "save", options });
      return { canceled: false, filePath: path.join(home, "saved.bin") };
    },
    async showMessageBox() {
      return { response: 0 };
    },
  };
  const app = {
    isPackaged: false,
    requestSingleInstanceLock: () => true,
    whenReady: () => Promise.resolve(),
    on() {},
    quit() {
      state.quit = true;
    },
    exit() {},
    getLocale: () => "en-US",
    getPath: () => home,
    setPath() {},
    getVersion: () => "0.2.2",
    dock: null,
    runningUnderARM64Translation: false,
  };
  const electron = {
    app,
    BrowserWindow: FakeBrowserWindow,
    Tray: FakeTray,
    Menu,
    dialog,
    ipcMain,
    shell: { openExternal() {}, openPath: async () => "", showItemInFolder() {} },
    nativeImage: {
      createFromPath: () => ({ resize: () => ({ toDataURL: () => "data:image/png;base64,AAAA" }), isEmpty: () => true }),
      createFromDataURL: () => ({ isEmpty: () => false, toDataURL: () => "data:image/png;base64,AAAA" }),
      createThumbnailFromPath: async (file) => {
        state.thumbnails.push(file);
        return { isEmpty: () => false, toDataURL: () => "data:image/png;base64,AAAA" };
      },
    },
    nativeTheme: { shouldUseDarkColors: false },
    screen: {
      getCursorScreenPoint: () => ({ x: 0, y: 0 }),
      getDisplayNearestPoint: () => ({ workArea: { x: 0, y: 0, width: 1920, height: 1080 } }),
    },
  };
  const fakeSpawn = (bin, args, options) => {
    state.spawnCalls.push({ bin, args, options });
    const child = new EventEmitter();
    child.stdout = new EventEmitter();
    child.stderr = new EventEmitter();
    child.killed = false;
    child.kill = () => {
      child.killed = true;
    };
    setImmediate(() => {
      child.stdout.emit("data", Buffer.from(`${JSON.stringify({ url: FAKE_URL, stale: false })}\n`));
      child.emit("exit", 0);
    });
    return child;
  };

  const originalLoad = Module._load;
  const originalSetInterval = globalThis.setInterval;
  const envBackup = {
    FREEHAND_HOME: process.env.FREEHAND_HOME,
    FREEHAND_BIN: process.env.FREEHAND_BIN,
    FREEHAND_AUTO_UPDATE_DEV: process.env.FREEHAND_AUTO_UPDATE_DEV,
    FREEHAND_UPDATE_FEED: process.env.FREEHAND_UPDATE_FEED,
    FREEHAND_DESKTOP_SMOKE: process.env.FREEHAND_DESKTOP_SMOKE,
  };
  process.env.FREEHAND_HOME = home;
  process.env.FREEHAND_BIN = path.join(home, "fake-freehand-rs.exe");
  delete process.env.FREEHAND_AUTO_UPDATE_DEV;
  delete process.env.FREEHAND_UPDATE_FEED;
  delete process.env.FREEHAND_DESKTOP_SMOKE;
  Module._load = function (request, parent, isMain) {
    if (request === "electron") return electron;
    if (request === "node:child_process" || request === "child_process") {
      if (request === "child_process") return originalLoad.call(this, request, parent, isMain);
      return { ...realChildProcess, spawn: fakeSpawn };
    }
    return originalLoad.call(this, request, parent, isMain);
  };
  globalThis.setInterval = (...args) => {
    const timer = originalSetInterval(...args);
    if (typeof timer.unref === "function") timer.unref();
    state.intervals.push(timer);
    return timer;
  };
  clearDistCache();
  t.after(() => {
    Module._load = originalLoad;
    globalThis.setInterval = originalSetInterval;
    for (const timer of state.intervals) clearInterval(timer);
    clearDistCache();
    for (const [key, value] of Object.entries(envBackup)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  try {
    require(mainPath);
  } catch (error) {
    Module._load = originalLoad;
    throw error;
  }
  await waitFor(() => state.windows.length > 0);
  const win = state.windows[0];
  const frame = win.webContents.mainFrame;
  const trustedEvent = { sender: win.webContents, senderFrame: frame, preventDefault() {} };
  const untrustedEvent = {
    sender: new EventEmitter(),
    senderFrame: { url: "https://evil.example/" },
    preventDefault() {},
  };
  return {
    home,
    state,
    win,
    ipcMain,
    dialog,
    Menu,
    app,
    trustedEvent,
    untrustedEvent,
    invoke: (channel, ...args) => {
      const handler = state.handlers.get(channel);
      assert.ok(handler, `main.js must register ipcMain.handle("${channel}")`);
      return handler(trustedEvent, ...args);
    },
    send: (channel, ...args) => {
      const listener = state.listeners.get(channel);
      assert.ok(listener, `main.js must register ipcMain.on("${channel}")`);
      listener(trustedEvent, ...args);
    },
    readState: () => JSON.parse(fs.readFileSync(path.join(home, "desktop-state.json"), "utf8")),
    stateFile: path.join(home, "desktop-state.json"),
    recoveryFile: path.join(home, "draft-recovery.json"),
    writeUpdateFeed: (feed) => fs.writeFileSync(path.join(home, "update-feed.json"), JSON.stringify(feed)),
    packageJson,
  };
}

// Run dist/preload.js inside a vm context with a fake electron module and a minimal DOM, for a chosen platform.
function loadPreload(platform, { lang = "en-US", getPath = (file) => file.path } = {}) {
  const source = fs.readFileSync(preloadPath, "utf8");
  const exposed = {};
  const invoked = [];
  const sent = [];
  const onHandlers = {};
  const observers = [];
  const dom = { lang, listeners: [] };
  const document = {
    documentElement: {
      get lang() {
        return dom.lang;
      },
      set lang(value) {
        dom.lang = value;
      },
    },
    addEventListener(type, cb) {
      dom.listeners.push({ type, cb });
    },
  };
  class FakeMutationObserver {
    constructor(callback) {
      this.callback = callback;
      observers.push(this);
    }
    observe() {}
    disconnect() {}
  }
  const electron = {
    contextBridge: { exposeInMainWorld: (name, api) => (exposed[name] = api) },
    ipcRenderer: {
      invoke: (channel, ...args) => {
        invoked.push([channel, ...args]);
        return Promise.resolve("");
      },
      send: (channel, ...args) => sent.push([channel, ...args]),
      on: (channel, handler) => {
        onHandlers[channel] = handler;
      },
    },
    webUtils: { getPathForFile: getPath },
  };
  const context = {
    exports: {},
    module: { exports: {} },
    require: (id) => {
      if (id === "electron") return electron;
      throw new Error(`unexpected require in preload: ${id}`);
    },
    process: { platform },
    console,
    document,
    navigator: { language: "en-US" },
    MutationObserver: FakeMutationObserver,
    Image: class {},
    setTimeout,
    clearTimeout,
  };
  vm.runInNewContext(source, context, { filename: preloadPath });
  return {
    api: exposed.freehandDesktop,
    exposedNames: Object.keys(exposed),
    invoked,
    sent,
    onHandlers,
    observers,
    dom,
  };
}

// ---------------------------------------------------------------------------------------------------------
// preload bridge (platform + channel normalization)
// ---------------------------------------------------------------------------------------------------------
test('P0-IPC-01: preload exposes platform per OS and quitFreehand only on Windows', () => {
  for (const platform of ["win32", "darwin", "linux"]) {
    const p = loadPreload(platform);
    assert.equal(p.exposedNames.includes("freehandDesktop"), true);
    assert.equal(p.api.platform, platform);
    assert.equal("quitFreehand" in p.api, platform === "win32", `quitFreehand only on win32 (${platform})`);
  }
  const win = loadPreload("win32");
  assert.equal("taskbar-badge" in win.onHandlers, true, "Windows registers the taskbar-badge renderer round trip");
  const linux = loadPreload("linux");
  assert.equal("taskbar-badge" in linux.onHandlers, false);
});

test("preload normalizes arguments and forwards each call to its IPC channel", async () => {
  const p = loadPreload("win32", { getPath: (file) => file.path });
  const api = p.api;
  p.sent.length = 0; // drop the initial language report
  await api.quitFreehand();
  await api.pickFolder();
  await api.setShortcuts({ new: "Mod+N" });
  await api.saveAs(42);
  await api.restartService();
  await api.automaticUpdates();
  await api.automaticUpdates(false);
  await api.checkUpdates();
  await api.installUpdate("https://evil.example/setup.exe");
  await api.saveUIState({ "freehand.drafts": { a: 1 } });
  await api.ackUIState({ "freehand.drafts": { a: 1 } });
  await api.lastFolder();
  api.rememberFolder(null);
  api.rememberFolder("/tmp/folder");
  api.rememberFolder(7);
  api.attention();
  api.setTitleBar("#123456");
  api.setTitleBar(null);
  api.focus();
  api.notify("Title", "Body", "id-1", { ok: 1, dark: 0, lang: "zh-CN" });
  api.notify(undefined, undefined, undefined, undefined);
  api.onCommand(() => {});

  assert.deepEqual(p.invoked, [
    ["quit-freehand"],
    ["pick-folder"],
    ["set-shortcuts", { new: "Mod+N" }],
    ["save-as", "42"],
    ["restart-service"],
    ["automatic-updates", undefined],
    ["automatic-updates", false],
    ["check-updates"],
    ["install-update"], // the page's URL argument is never forwarded
    ["save-ui-state", { "freehand.drafts": { a: 1 } }],
    ["ack-ui-state", { "freehand.drafts": { a: 1 } }],
    ["last-folder"],
  ]);
  // Objects built inside the vm context have a different Object.prototype; compare their JSON form.
  assert.deepEqual(JSON.parse(JSON.stringify(p.sent)), [
    ["folder", null],
    ["folder", "/tmp/folder"],
    ["folder", "7"],
    ["attention"],
    ["title-bar", "#123456"],
    ["title-bar", ""],
    ["focus"],
    ["notify", "Title", "Body", "id-1", { ok: true, dark: false, lang: "zh-CN" }],
    ["notify", "", "", "", { ok: false, dark: false, lang: "" }],
  ]);
  // onCommand receives (name, value) from the main process's "command" event.
  let received = null;
  api.onCommand((name, value) => (received = [name, value]));
  p.onHandlers.command({}, "workbench", "git");
  assert.deepEqual(received, ["workbench", "git"]);
});

test("preload pathFor/thumbnailFor handle paths and failures, and language changes are reported", async () => {
  const p = loadPreload("linux", { getPath: (file) => file.path });
  assert.equal(p.api.pathFor({ path: "C:/a/b.txt" }), "C:/a/b.txt");
  assert.equal(p.api.pathFor({}), "");
  assert.equal(await p.api.thumbnailFor({ path: "C:/a/b.pdf" }), "");
  assert.deepEqual(p.invoked.at(-1), ["file-thumbnail", "C:/a/b.pdf"]);
  assert.equal(await p.api.thumbnailFor({}), "");
  assert.equal(p.invoked.length, 1, "a file without a path never invokes file-thumbnail");

  const throwing = loadPreload("linux", {
    getPath: () => {
      throw new Error("no File");
    },
  });
  assert.equal(throwing.api.pathFor({}), "");
  assert.equal(await throwing.api.thumbnailFor({}), "");

  // reportLanguage runs once at load and again on every MutationObserver callback.
  assert.deepEqual(p.sent.filter(([channel]) => channel === "language").at(-1), ["language", "en-US"]);
  assert.equal(p.observers.length, 1, "the documentElement lang attribute is observed");
  p.dom.lang = "zh-CN";
  p.observers[0].callback();
  assert.deepEqual(p.sent.filter(([channel]) => channel === "language").at(-1), ["language", "zh-CN"]);
});

// ---------------------------------------------------------------------------------------------------------
// main process IPC handlers
// ---------------------------------------------------------------------------------------------------------
test("P0-IPC-01/platform: main registers every preload channel and only Windows registers quit-freehand", async (t) => {
  const ctx = await loadMain(t);
  const preload = loadPreload(process.platform);
  const channels = [...preload.invoked.map((x) => x[0]), ...preload.sent.map((x) => x[0])];
  for (const channel of new Set(channels)) {
    if (channel === "taskbar-badge") continue; // renderer -> main badge reply, not a page API
    assert.equal(
      ctx.state.handlers.has(channel) || ctx.state.listeners.has(channel),
      true,
      `main must handle ${channel}`,
    );
  }
  assert.equal(ctx.state.handlers.has("quit-freehand"), process.platform === "win32");
  assert.equal(ctx.state.handlers.has("pick-folder"), true);
  assert.equal(ctx.state.listeners.has("folder"), true);
  assert.equal(ctx.state.handlers.has("check-updates"), true);
  assert.equal(ctx.state.listeners.has("language"), true);
  assert.equal(ctx.state.listeners.has("taskbar-badge"), process.platform === "win32");
});

test("untrusted IPC senders are rejected or ignored by main handlers", async (t) => {
  const ctx = await loadMain(t);
  const handler = ctx.state.handlers.get("last-folder");
  assert.throws(() => handler(ctx.untrustedEvent), /Untrusted window/);
  await assert.rejects(() => ctx.state.handlers.get("check-updates")(ctx.untrustedEvent), /Untrusted window/);
  await assert.rejects(() => ctx.state.handlers.get("save-ui-state")(ctx.untrustedEvent, { folded: true }), /Untrusted window/);
  const folder = ctx.state.listeners.get("folder");
  folder(ctx.untrustedEvent, ctx.home);
  const language = ctx.state.listeners.get("language");
  language(ctx.untrustedEvent, "zh-CN");
  assert.equal(fs.existsSync(ctx.stateFile), false, "untrusted senders must not change shell state");
});

test("P0-IPC-06: checkUpdates returns the upstream-shaped status and installUpdate ignores page-supplied URLs", async (t) => {
  const ctx = await loadMain(t);
  const productVersion = JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).freehandProductVersion;
  // Before any check, install refuses.
  const before = await ctx.invoke("install-update", "https://github.com/YoungWa1/FreeHand-rs/releases/download/v9.9.9/x.exe");
  assert.equal(before.ok, false);
  assert.match(before.error, /Check for updates first/);

  ctx.writeUpdateFeed({
    version: "9.9.9",
    url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v9.9.9/FreeHand-rs-9.9.9-x64-setup.exe",
    notes: "release notes",
    sha256: "a".repeat(64),
    size: 1234,
  });
  const update = await ctx.invoke("check-updates");
  assert.equal(update.available, true);
  assert.equal(update.version, productVersion);
  assert.equal(update.latest, "9.9.9");
  assert.equal(update.notes, "release notes");
  assert.equal(update.sha256, "a".repeat(64));
  assert.equal(update.signed, false);
  assert.match(update.message, /9\.9\.9 is available/);
  assert.match(update.message, /unsigned/);
  assert.equal(update.url, "https://github.com/YoungWa1/FreeHand-rs/releases/download/v9.9.9/FreeHand-rs-9.9.9-x64-setup.exe");

  ctx.writeUpdateFeed({
    version: "0.2.2",
    url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.2.2/FreeHand-rs-0.2.2-x64-setup.exe",
    notes: "",
    sha256: "b".repeat(64),
    size: 10,
  });
  const latest = await ctx.invoke("check-updates");
  assert.equal(latest.available, false);
  assert.equal(latest.latest, "0.2.2");
  assert.equal(latest.message, "You are on the latest version.");
});

test("P0-IPC-07/08: saveUIState writes draft recovery (+ mirrors auto-check) and ackUIState acknowledges it", async (t) => {
  const ctx = await loadMain(t);
  await ctx.invoke("save-ui-state", { "freehand.drafts": { draft: "hello" }, "freehand.autoCheckUpdates": false });
  const saved = JSON.parse(fs.readFileSync(ctx.recoveryFile, "utf8"));
  assert.deepEqual(saved["freehand.drafts"], { draft: "hello" });
  assert.equal(saved["freehand.autoCheckUpdates"], false);
  assert.equal(ctx.readState()["freehand.autoCheckUpdates"], false);
  // automaticUpdates() reads the mirrored value.
  assert.equal(await ctx.invoke("automatic-updates"), false);

  // A second save merges object values instead of replacing them.
  await ctx.invoke("save-ui-state", { "freehand.drafts": { second: "world" } });
  assert.deepEqual(JSON.parse(fs.readFileSync(ctx.recoveryFile, "utf8"))["freehand.drafts"], {
    draft: "hello",
    second: "world",
  });

  // Acknowledging the exact value removes the key; the recovery file is then empty.
  await ctx.invoke("ack-ui-state", { "freehand.drafts": { draft: "hello", second: "world" }, "freehand.autoCheckUpdates": false });
  assert.deepEqual(JSON.parse(fs.readFileSync(ctx.recoveryFile, "utf8")), {});

  // Untrusted callers cannot write recovery state.
  await assert.rejects(() => ctx.state.handlers.get("ack-ui-state")(ctx.untrustedEvent, { folded: true }), /Untrusted window/);
});

test("P0-IPC-09/10: rememberFolder/lastFolder persist only existing directories and null clears the choice", async (t) => {
  const ctx = await loadMain(t);
  assert.equal(await ctx.invoke("last-folder"), null, "no folder remembered yet");

  const folder = fs.mkdtempSync(path.join(ctx.home, "work-"));
  const file = path.join(folder, "file.txt");
  fs.writeFileSync(file, "x");
  ctx.send("folder", folder);
  assert.equal(await ctx.invoke("last-folder"), folder);

  ctx.send("folder", file);
  assert.equal(await ctx.invoke("last-folder"), folder, "a file path is not accepted as a folder");
  ctx.send("folder", 123);
  assert.equal(await ctx.invoke("last-folder"), folder, "a non-string is ignored");

  ctx.send("folder", null);
  assert.equal(await ctx.invoke("last-folder"), null, "null clears the remembered folder");
});

test("P0-IPC-14: language messages persist zh/en and rebuild the menu labels", async (t) => {
  const ctx = await loadMain(t);
  const labelOfFirstTopMenu = () => ctx.state.appMenu?.template?.[0]?.label;
  const menusBefore = ctx.state.menus.length;

  ctx.send("language", "zh-CN");
  assert.equal(ctx.readState().lang, "zh", "zh-* is normalized to zh");
  assert.equal(ctx.state.menus.length, menusBefore + 1, "menu is rebuilt on language change");
  assert.equal(labelOfFirstTopMenu(), "文件");

  ctx.send("language", "en-US");
  assert.equal(ctx.readState().lang, "en", "anything else is normalized to en");
  assert.equal(labelOfFirstTopMenu(), "File");

  const menusAfter = ctx.state.menus.length;
  ctx.send("language", "en-US");
  assert.equal(ctx.state.menus.length, menusAfter, "unchanged language does not rebuild the menu");
});

test("automatic-updates preference and set-shortcuts validate input and persist to shell state", async (t) => {
  const ctx = await loadMain(t);
  assert.equal(await ctx.invoke("automatic-updates"), true, "automatic updates default to on");
  assert.equal(await ctx.invoke("automatic-updates", false), false);
  assert.equal(ctx.readState().automaticUpdates, false);
  await assert.rejects(async () => ctx.invoke("automatic-updates", "yes"), /Invalid update preference/);

  await ctx.invoke("set-shortcuts", { new: "Mod+N", settings: "Mod+," });
  assert.deepEqual(ctx.readState().shortcuts, { new: "Mod+N", settings: "Mod+," });
  await assert.rejects(async () => ctx.invoke("set-shortcuts", { new: "Mod+N", settings: "Mod+N" }), /Invalid or conflicting shortcut/);
  await assert.rejects(async () => ctx.invoke("set-shortcuts", { bogus: "Mod+N" }), /Invalid or conflicting shortcut/);
  await assert.rejects(async () => ctx.invoke("set-shortcuts", { new: "Mod+Q" }), /Invalid or conflicting shortcut/);
  await assert.rejects(async () => ctx.invoke("set-shortcuts", ["Mod+N"]), /Untrusted shortcut request/);
});

test("file-thumbnail only reads documents inside the selected session folder, not arbitrary absolute paths", async (t) => {
  const ctx = await loadMain(t);
  if (!["darwin", "win32"].includes(process.platform)) return; // the handler is desktop-only
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "fh-thumb-workspace-"));
  const outside = fs.mkdtempSync(path.join(os.tmpdir(), "fh-thumb-outside-"));
  t.after(() => {
    fs.rmSync(workspace, { recursive: true, force: true });
    fs.rmSync(outside, { recursive: true, force: true });
  });
  const allowed = path.join(workspace, "report.pdf");
  const denied = path.join(outside, "secret.pdf");
  fs.writeFileSync(allowed, "pdf");
  fs.writeFileSync(denied, "pdf");
  // No remembered folder yet: the allowed root is the user's home directory (pointed at the workspace here).
  const savedHome = { USERPROFILE: process.env.USERPROFILE, HOME: process.env.HOME };
  process.env.USERPROFILE = workspace;
  process.env.HOME = workspace;
  try {
    assert.equal(await ctx.invoke("file-thumbnail", allowed), "data:image/png;base64,AAAA");
    assert.equal(ctx.state.thumbnails.at(-1), fs.realpathSync(allowed));
    assert.equal(await ctx.invoke("file-thumbnail", denied), "");
    assert.equal(ctx.state.thumbnails.length, 1, "only the document under the home directory reached the thumbnailer");
  } finally {
    for (const [key, value] of Object.entries(savedHome)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
  // With the session folder remembered, documents inside it are allowed and outside files are not.
  fs.writeFileSync(ctx.stateFile, JSON.stringify({ folder: workspace }));
  assert.equal(await ctx.invoke("file-thumbnail", allowed), "data:image/png;base64,AAAA");
  assert.equal(ctx.state.thumbnails.length, 2);
  assert.equal(await ctx.invoke("file-thumbnail", denied), "");
  assert.equal(ctx.state.thumbnails.length, 2, "the outside document never reached the thumbnailer");
});
