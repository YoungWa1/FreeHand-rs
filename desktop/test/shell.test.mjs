// Contract checks for the Electron shell: the preload bridge exposes exactly what the web UI calls, every channel is
// handled by the main process, the runtime is found by its FreeHand-rs name, and no Tauri files remain.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktop = path.join(here, "..");
const read = (...parts) => fs.readFileSync(path.join(desktop, ...parts), "utf8");

test("the page's bridge calls are all exposed by the preload script and handled by main", () => {
  const preload = read("dist", "preload.js");
  const main = read("dist", "main.js");
  const exposed = [
    "platform", "pickFolder", "setShortcuts", "saveAs", "restartService", "automaticUpdates", "quitFreehand",
    "setTitleBar", "checkUpdates", "installUpdate", "saveUIState", "ackUIState", "lastFolder", "rememberFolder",
    "attention", "focus", "notify", "pathFor", "thumbnailFor", "onCommand",
  ];
  for (const member of exposed) {
    assert.ok(preload.includes(`${member}:`), `preload must expose freehandDesktop.${member}`);
  }
  const invokeChannels = new Set([...preload.matchAll(/ipcRenderer\.(?:invoke|send)\("([^"]+)"/g)].map((m) => m[1]));
  for (const channel of invokeChannels) {
    assert.ok(
      main.includes(`"${channel}"`),
      `main must register the IPC channel "${channel}" used by the preload`,
    );
  }
  const eventChannels = [...preload.matchAll(/ipcRenderer\.on\("([^"]+)"/g)].map((m) => m[1]);
  for (const channel of eventChannels) assert.ok(main.includes(`"${channel}"`), `main must send "${channel}"`);
});

test("every menu command the page listens for is sent by the Electron menu", () => {
  const app = read("..", "crates", "freehand-server", "web-src", "app.ts");
  const source = read("dist", "main.js");
  const commands = ["new", "settings", "find", "findtext", "findnext", "findprev", "folder", "sidebar", "workbench", "session"];
  for (const name of commands) {
    assert.ok(app.includes(`name === "${name}"`), `the page handles command "${name}"`);
    assert.ok(source.includes(`"${name}"`), `the shell sends command "${name}"`);
  }
});

test("runtime discovery prefers FREEHAND_BIN and the unified freehand-rs binary", () => {
  const source = read("dist", "main.js");
  assert.ok(source.includes("FREEHAND_BIN"));
  assert.ok(source.includes("freehand-rs.exe"));
  assert.ok(source.includes("FREEHAND_HOME"));
  assert.ok(source.includes("FREEHAND_ENCRYPT_AUTH"), "the packaged shell enables the DPAPI envelope by default");
  assert.ok(source.includes("LOCALAPPDATA"));
  assert.ok(source.includes(".freehand-home"));
});

test("the shell is Electron + TypeScript only; no Tauri sources or dependencies remain", () => {
  assert.equal(fs.existsSync(path.join(desktop, "src-tauri")), false);
  assert.equal(fs.existsSync(path.join(desktop, "ui-shell")), false);
  const manifest = JSON.parse(read("package.json"));
  assert.ok(manifest.devDependencies?.electron, "electron is a dev dependency");
  assert.ok(manifest.devDependencies?.typescript, "typescript is a dev dependency");
  assert.equal(manifest.scripts.build.startsWith("tsc"), true, "the build compiles TypeScript");
  const sources = fs.readdirSync(path.join(desktop, "src")).filter((name) => name.endsWith(".ts"));
  assert.ok(sources.length >= 8, "the shell modules are TypeScript sources");
  for (const name of sources) {
    assert.equal(/require\(["']@tauri/.test(read("src", name)), false, `${name} has no Tauri import`);
  }
});

test("the notice page loads the compiled TypeScript scripts, not inline JS", () => {
  const html = read("notice.html");
  assert.ok(html.includes('src="dist/notice-sound.js"'));
  assert.ok(html.includes('src="dist/notice-page.js"'));
  assert.equal(/<script>\s*["']use strict/.test(html), false, "no inline script remains");
});

test("packaging config names the FreeHand-rs product and the unified runtime is the packaged app", () => {
  const manifest = JSON.parse(read("package.json"));
  assert.equal(manifest.productName, "FreeHand-rs");
  assert.equal(manifest.main, "dist/main.js");
  assert.equal(manifest.build.appId, "com.freehand.rs");
  assert.equal(manifest.build.win.executableName, "freehand-desktop");
  assert.ok(manifest.build.files.includes("notice.html"));
  assert.ok(manifest.build.files.includes("build/icon.png"));
});

test("packaged builds enable Electron fuses and only declare the Windows target the shell can bundle", () => {
  const manifest = JSON.parse(read("package.json"));
  const fuses = manifest.build.electronFuses;
  assert.ok(fuses, "electron-builder enables Electron fuses");
  assert.equal(fuses.runAsNode, false);
  assert.equal(fuses.enableNodeOptionsEnvironmentVariable, false);
  assert.equal(fuses.enableNodeCliInspectArguments, false);
  assert.equal(fuses.onlyLoadAppFromAsar, true);
  assert.equal(fuses.enableEmbeddedAsarIntegrityValidation, true);
  assert.deepEqual(manifest.build.electronLanguages, ["zh-CN", "en-US"], "only the shipped locales are bundled");
  // No mac/linux builder targets: the stage only packages the Windows runtime and NSIS installer.
  assert.equal(manifest.build.mac, undefined);
  assert.equal(manifest.build.linux, undefined);
});

test("desktop IPC checks the main frame and isolates draft recovery rejects", () => {
  const source = read("dist", "main.js");
  assert.ok(source.includes(".mainFrame"));
  assert.ok(source.includes(".rejected-"));
});


test("the Windows updater runs the installer silently under UAC, and a silent upgrade relaunches the shell", () => {
  const source = read("src", "updates.ts");
  assert.ok(
    source.includes("Start-Process -FilePath '${quoted}' -Verb RunAs -ArgumentList '/S'"),
    "the updater must pass /S: without it the installer opens the interactive wizard and waits for clicks",
  );
  const nsi = read("installer.nsi");
  assert.ok(nsi.includes("IfSilent relaunch done"), "a silent upgrade has no finish page, so .onInstSuccess must relaunch");
  assert.ok(nsi.includes("Function .onInstSuccess"), "the silent relaunch hook must exist");
  assert.ok(nsi.includes("IfSilent silent_upgrade"), "the quiet path skips the old-version question and overwrites in place");
});

test("0.2.1 shell: background updates, tray, title bar, context menu, zoom keys and taskbar count are wired", () => {
  const preload = read("dist", "preload.js");
  const main = read("dist", "main.js");
  const notice = read("dist", "notice-page.js");
  for (const needle of [
    "automaticUpdates:",
    "quitFreehand:",
    "setTitleBar:",
    "taskbar-badge",
    'ipcRenderer.invoke("automatic-updates"',
    'ipcRenderer.invoke("quit-freehand")',
    'ipcRenderer.send("title-bar"',
  ]) {
    assert.ok(preload.includes(needle), `preload must provide ${needle}`);
  }
  for (const needle of [
    "background-updates",
    "createBackground",
    "automatic-updates",
    "quit-freehand",
    "taskbar-badge",
    "title-bar",
    "titleBarStyle",
    "titleBarOverlay",
    "setTitleBarOverlay",
    "createWindowsTray",
    "displayBalloon",
    "context-menu",
    "Ctrl+Q",
    "CmdOrCtrl+=",
    "CmdOrCtrl+numadd",
    "CmdOrCtrl+numsub",
    "saveWindowDrafts",
    "quitFreehand",
    "showWindow",
    "Open the downloaded disk image to install.",
  ]) {
    assert.ok(main.includes(needle), `main must include ${needle}`);
  }
  assert.ok(main.includes("keepDraft(); saveDrafts(); window.freehandStorage.flush()"), "drafts are flushed before quitting");
  assert.ok(main.includes("applyingUpdate || quittingFully"), "the service watchdog pauses while quitting or installing");
  assert.ok(notice.includes('"zh-CN"') && notice.includes("Antwort ist fertig"), "notice cards localize like upstream 0.2.1");
  assert.ok(notice.includes('note.body !== "Stopped"'), "a non-English stopped notice keeps the localized word");
});

test("0.2.1 shell: background-updates module is compiled into dist and packaged", () => {
  assert.equal(fs.existsSync(path.join(desktop, "dist", "background-updates.js")), true);
  const source = read("src", "background-updates.ts");
  assert.ok(source.includes('["/S", "--updated"]'), "Windows installs silently on idle quit");
  assert.ok(source.includes('"/api/shutdown"'), "installation stops the local service first");
  assert.ok(source.includes("sha256:"), "downloads are verified by SHA-256 and byte count");
});
