// FreeHand-rs desktop app (Electron): a window around the local `freehand-rs web --background` runtime.
// The shell has no agent logic; the Rust `freehand-rs` runtime (core CLI + productization layer) outlives it.
import { app, BrowserWindow, Menu, dialog, ipcMain, shell, nativeImage, nativeTheme, screen } from "electron";
import type { MenuItemConstructorOptions, MessageBoxOptions, WebContents } from "electron";
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as recovery from "./recovery";
import { install as installDevelopmentProtocol } from "./development";
import { ensureExtrasConfig } from "./extras-config";
import { createSuperagentUi } from "./superagent-ui";
import { createNotices, type NoticeNote } from "./notice";
import {
  AUTO_CHECK_KEY,
  PENDING_UPDATE_KEY,
  autoCheckOnStartup,
  checkedUpdates,
  cleanupTempDownloads,
  installUpdate,
  type MessageBoxRequest,
  type PendingUpdate,
  type UpdateEnv,
} from "./updates";

const APP_NAME = "FreeHand-rs";
const ICON = path.join(__dirname, "..", "build", "icon.png");
const DOCK_ICON = path.join(__dirname, "..", "build", "icon-mac.png");
const SMOKE = process.env.FREEHAND_DESKTOP_SMOKE === "1";
const SMOKE_HOME = SMOKE ? fs.mkdtempSync(path.join(os.tmpdir(), "freehand-smoke-")) : null;
const SHELL_LOG_MAX_BYTES = 1024 * 1024;

function packageMetadata(): Record<string, unknown> {
  try {
    return JSON.parse(fs.readFileSync(path.join(__dirname, "..", "package.json"), "utf8")) as Record<string, unknown>;
  } catch {
    return {};
  }
}
const DEVELOPMENT = !app.isPackaged || Boolean(packageMetadata().freehandDevelopment);

// ---- paths & data ---------------------------------------------------------------------------------------------- //

function isDirectory(dir: string): boolean {
  try {
    return fs.statSync(dir).isDirectory();
  } catch {
    return false;
  }
}

function copyTree(from: string, to: string, skipEphemeral: boolean): void {
  fs.mkdirSync(to, { recursive: true });
  for (const entry of fs.readdirSync(from)) {
    const ephemeral =
      skipEphemeral &&
      (entry === ".webview-data" || entry === ".electron" || entry === "shell.log" || entry === "shell.log.1" ||
        entry === "shell-report.txt" || entry === "web.log" || entry === "web.log.1" || entry.startsWith("web-fallback"));
    if (ephemeral) continue;
    const source = path.join(from, entry);
    const target = path.join(to, entry);
    if (isDirectory(source)) copyTree(source, target, skipEphemeral);
    else fs.copyFileSync(source, target);
  }
}

/// Adopt the previous brand's data directory (`%LOCALAPPDATA%\FreeHand\.freehand-home`) once; the old one stays.
function adoptLegacyHome(target: string, legacy: string): void {
  if (fs.existsSync(target) || !isDirectory(legacy) || legacy === target) return;
  try {
    copyTree(legacy, target, true);
    shellLog("migrated the previous FreeHand data directory into FreeHand-rs");
  } catch {
    /* leave the old directory in place */
  }
}

function serviceHome(): string {
  if (SMOKE_HOME) return SMOKE_HOME;
  if (process.env.FREEHAND_HOME) return process.env.FREEHAND_HOME;
  if (app.isPackaged) {
    if (process.platform === "win32") {
      const base = process.env.LOCALAPPDATA || path.join(os.homedir(), "AppData", "Local");
      const home = path.join(base, APP_NAME, ".freehand-home");
      adoptLegacyHome(home, path.join(base, "FreeHand", ".freehand-home"));
      return home;
    }
    return path.join(app.getPath("appData"), APP_NAME, ".freehand-home");
  }
  return path.join(__dirname, "..", "..", ".freehand-home");
}

function statePath(): string {
  return path.join(serviceHome(), "desktop-state.json");
}
function recoveryPath(): string {
  return path.join(serviceHome(), "draft-recovery.json");
}

function readState(): Record<string, unknown> {
  try {
    const state: unknown = JSON.parse(fs.readFileSync(statePath(), "utf8"));
    return state && typeof state === "object" && !Array.isArray(state) ? (state as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function writeState(state: Record<string, unknown>): void {
  fs.mkdirSync(path.dirname(statePath()), { recursive: true });
  const temp = `${statePath()}.tmp-${process.pid}`;
  fs.writeFileSync(temp, JSON.stringify(state, null, 2) + "\n");
  fs.renameSync(temp, statePath());
}

function remember(changes: Record<string, unknown>): void {
  try {
    writeState({ ...readState(), ...changes });
  } catch {
    /* not worth stopping for */
  }
}

function forget(keys: string[]): void {
  try {
    const state = readState();
    for (const key of keys) delete state[key];
    writeState(state);
  } catch {
    /* not worth stopping for */
  }
}

const isFolder = (folder: unknown): folder is string => typeof folder === "string" && isDirectory(folder);
function selectedFolder(): string | null {
  const folder = readState().folder;
  return isFolder(folder) ? folder : null;
}
function lastFolder(): string {
  return selectedFolder() || os.homedir();
}
function rememberFolder(folder: unknown): void {
  if (folder === null || isFolder(folder)) remember({ folder });
}

function redactTokens(message: string): string {
  return message.replace(/([?&](?:token|ticket)=)[^&\s"']+/g, "$1***");
}

function shellLog(message: string): void {
  try {
    const home = serviceHome();
    fs.mkdirSync(home, { recursive: true });
    const logPath = path.join(home, "shell.log");
    try {
      if (fs.statSync(logPath).size > SHELL_LOG_MAX_BYTES) fs.renameSync(logPath, `${logPath}.1`);
    } catch {
      /* no log yet */
    }
    const stamp = (Date.now() / 1000).toFixed(3);
    fs.appendFileSync(logPath, `${stamp} ${redactTokens(message)}\n`);
  } catch {
    /* logging must never take the shell down */
  }
}

// ---- runtime & service ----------------------------------------------------------------------------------------- //

function executableNames(): string[] {
  return process.platform === "win32" ? ["freehand-rs.exe", "freehand.exe"] : ["freehand-rs", "freehand"];
}

function isExecutableFile(file: string): boolean {
  try {
    if (!fs.statSync(file).isFile()) return false;
    fs.accessSync(file, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/// Find the Rust runtime: `FREEHAND_BIN`, a remembered choice, then beside the shell/resources in a package, then
/// this checkout's cargo target directories (release before debug). The fallbacks also make an unpacked Electron
/// build (`desktop/dist-app/win-unpacked`, or its Medium copy) runnable from source without copying the runtime
/// beside the shell first — `build-desktop.ps1`/`package-exe.ps1` also copy it beside the shell now.
function findFreehand(): string | null {
  if (process.env.FREEHAND_BIN) return process.env.FREEHAND_BIN;
  // A runtime the user picked in the recovery dialog and we remembered.
  const remembered = readState().cli;
  if (typeof remembered === "string" && remembered) {
    if (isExecutableFile(remembered)) return remembered;
    forget(["cli"]);
  }
  const names = executableNames();
  const candidates: string[] = [];
  const exeDir = path.dirname(process.execPath);
  const beside = (dir: string): void => {
    for (const name of names) candidates.push(path.join(dir, name));
  };
  beside(exeDir);
  if (app.isPackaged) {
    const resources = process.resourcesPath || path.join(__dirname, "..");
    beside(resources);
    beside(path.join(resources, "freehand-rs"));
  }
  // Walk up from the executable: an unpacked build lives under desktop/dist-app/win-unpacked, the Medium copy
  // under fh-target/electron-app/win-unpacked, and the runtime under target/{release,debug} or the package stage.
  let ancestor = exeDir;
  for (let depth = 0; depth < 6; depth++) {
    for (const name of names) {
      candidates.push(
        path.join(ancestor, "release", name),
        path.join(ancestor, "debug", name),
        path.join(ancestor, "target", "release", name),
        path.join(ancestor, "target", "debug", name),
        path.join(ancestor, "desktop", "dist-app", "stage", "electron", name),
        path.join(ancestor, "dist-app", "stage", "electron", name),
        path.join(ancestor, "stage", "electron", name),
      );
    }
    const parent = path.dirname(ancestor);
    if (parent === ancestor) break;
    ancestor = parent;
  }
  const roots = [
    process.env.CARGO_TARGET_DIR,
    process.env.LOCALAPPDATA ? path.join(process.env.LOCALAPPDATA, "fh-target") : undefined,
    process.platform === "win32" ? "E:\\fh-target" : undefined,
  ].filter((root): root is string => Boolean(root));
  for (const root of roots) {
    for (const profile of ["release", "debug"]) {
      for (const name of names) candidates.push(path.join(root, profile, name));
    }
  }
  for (const candidate of candidates) if (isExecutableFile(candidate)) return candidate;
  return null;
}

interface ServerInfo {
  url: string;
  stale: boolean;
}

function startServer(bin: string): Promise<ServerInfo> {
  return new Promise((resolve, reject) => {
    let out = "";
    let err = "";
    const child = spawn(bin, ["web", "--background"], {
      cwd: lastFolder(),
      env: { ...process.env, FREEHAND_HOME: serviceHome(), FREEHAND_ENCRYPT_AUTH: process.env.FREEHAND_ENCRYPT_AUTH ?? "1" },
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    const timer = setTimeout(() => {
      child.kill();
      reject(new Error("Local service startup timed out (45 seconds)."));
    }, 45_000);
    child.on("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.stdout?.on("data", (chunk: Buffer) => {
      out += chunk.toString();
    });
    child.stderr?.on("data", (chunk: Buffer) => {
      err = (err + chunk.toString()).slice(-4000);
    });
    child.on("exit", (code) => {
      clearTimeout(timer);
      try {
        const first = out.split("\n")[0];
        const server = JSON.parse(first) as { url?: string; stale?: boolean };
        const url = new URL(String(server.url || ""));
        if (url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.searchParams.get("token")) {
          throw new Error("The runtime returned an invalid local service address.");
        }
        resolve({ url: url.href, stale: server.stale === true });
      } catch {
        reject(new Error(err.trim() || `freehand-rs web --background exited with status ${code}`));
      }
    });
  });
}

let win: BrowserWindow | null = null;
let unseenTurns = 0;
let serviceBin: string | null = null;
let restarting: Promise<void> | null = null;
let serviceStale = false;
let address: string | null = null;
let allowedOrigin: string | null = null;
const superagentUi = createSuperagentUi({ mainWindow: () => win, findBinary: () => serviceBin ?? findFreehand(), serviceHome, t });

// While the app is open it keeps the server alive and recovers it if it stops answering.
function keepServer(bin: string): void {
  let misses = 0;
  let checking = false;
  setInterval(async () => {
    if (!address || !win || restarting || checking) return;
    checking = true;
    try {
      let replace = false;
      const url = new URL(address);
      try {
        const reply = await fetch(`${url.origin}/api/ping`, {
          headers: { Authorization: `Bearer ${url.searchParams.get("token")}` },
          signal: AbortSignal.timeout(5000),
        });
        misses = reply.ok ? 0 : misses + 1;
        if (reply.ok && serviceStale) replace = (await reply.json() as { busy?: boolean }).busy === false;
      } catch {
        misses += 1;
      }
      if (replace || misses >= 2) {
        misses = 0;
        try {
          await restartService(false, bin);
        } catch {
          /* tried again in a minute */
        }
      }
    } finally {
      checking = false;
    }
  }, 60_000);
}

function showServiceUpdate(): void {
  if (!win || !serviceStale) return;
  void win.webContents
    .executeJavaScript(
      "notice(document.documentElement.lang === 'zh-CN' ? " +
        "'应用已更新，本地服务将在当前任务结束后自动切换到新版。' : " +
        "'The app was updated. The local service will switch to the new version when running tasks finish.');",
    )
    .catch(() => {});
}

function tell(name: string, value: unknown): void {
  if (win) win.webContents.send("command", name, value);
}

async function pickFolder(): Promise<string | null> {
  const picked = await dialog.showOpenDialog(win ?? undefined!, {
    properties: ["openDirectory", "createDirectory"],
  });
  if (picked.canceled || !picked.filePaths.length) return null;
  rememberFolder(picked.filePaths[0]);
  return picked.filePaths[0];
}

// ---- localization & menu --------------------------------------------------------------------------------------- //

function pageLang(): "zh" | "en" {
  const lang = readState().lang;
  return typeof lang === "string" && lang.toLowerCase().startsWith("zh") ? "zh" : "en";
}
function t(en: string, zh: string): string {
  return pageLang() === "zh" ? zh : en;
}

function readShortcuts(): Record<string, string> {
  const shortcuts = readState().shortcuts;
  return shortcuts && typeof shortcuts === "object" && !Array.isArray(shortcuts)
    ? (shortcuts as Record<string, string>)
    : {};
}

function accelerator(shortcuts: Record<string, string>, name: string, fallback: string): string {
  return (shortcuts[name] || fallback).replace(/Mod/g, "CmdOrCtrl");
}

async function checkUpdatesFromMenu(): Promise<void> {
  const result = await checkedUpdates(updateEnv());
  const title = t("Check for Updates", "检查更新");
  if (!result.available || !result.url) {
    await dialog.showMessageBox(win ?? undefined!, { type: "info", title, message: result.message });
    return;
  }
  const lang = pageLang();
  const answer = await dialog.showMessageBox(win ?? undefined!, {
    type: "info",
    title,
    message:
      result.message +
      "\n\n" +
      (result.signed
        ? ""
        : lang === "zh"
          ? "⚠ 未签名更新：没有签名清单，只按发布资产 SHA-256 校验。\n\n"
          : "⚠ Unsigned update: no signed manifest; verified only by the release asset SHA-256.\n\n") +
      (lang === "zh"
        ? `现在安装 ${result.latest} 吗？下载后会先按发布页的 SHA-256 校验，再运行安装器。`
        : `Install ${result.latest} now? The download is verified against the release's SHA-256 before it runs.`),
    buttons: [
      lang === "zh" ? (result.signed ? "安装更新" : "安装未签名更新") : result.signed ? "Install update" : "Install unsigned update",
      lang === "zh" ? "稍后" : "Later",
    ],
    defaultId: 0,
    cancelId: 1,
  });
  if (answer.response !== 0) return;
  const outcome = await installUpdate(updateEnv());
  if (!outcome.ok) {
    await dialog.showMessageBox(win ?? undefined!, {
      type: "error",
      title,
      message: outcome.error || t("The update could not be installed.", "无法安装更新。"),
    });
  }
}

function buildMenu(): void {
  const mac = process.platform === "darwin";
  const shortcuts = readShortcuts();
  const accel = (name: string, fallback: string): string => accelerator(shortcuts, name, fallback);
  const settings: MenuItemConstructorOptions = {
    label: t("Settings…", "设置…"),
    accelerator: accel("settings", "Mod+,"),
    click: () => tell("settings", null),
  };
  const template: MenuItemConstructorOptions[] = [
    ...(mac
      ? [
          {
            label: APP_NAME,
            submenu: [
              { role: "about" },
              { type: "separator" },
              settings,
              { type: "separator" },
              { role: "hide" },
              { role: "hideOthers" },
              { role: "unhide" },
              { type: "separator" },
              { role: "quit" },
            ] as MenuItemConstructorOptions[],
          } as MenuItemConstructorOptions,
        ]
      : []),
    {
      label: t("File", "文件"),
      submenu: [
        { label: t("New Session", "新建会话"), accelerator: accel("new", "Mod+N"), click: () => tell("new", null) },
        {
          label: t("Open Folder…", "打开文件夹…"),
          accelerator: "CmdOrCtrl+O",
          click: async () => {
            const folder = await pickFolder();
            if (folder) tell("folder", folder);
          },
        },
        { label: t("Go Anywhere…", "快速跳转…"), accelerator: accel("switcher", "Mod+K"), click: () => tell("find", null) },
        ...(!mac
          ? ([{ type: "separator" }, settings, { type: "separator" }, { role: "quit" }] as MenuItemConstructorOptions[])
          : []),
      ],
    },
    {
      label: t("Edit", "编辑"),
      submenu: [
        { role: "undo" },
        { role: "redo" },
        { type: "separator" },
        { role: "cut" },
        { role: "copy" },
        { role: "paste" },
        { role: "selectAll" },
        { type: "separator" },
        { label: t("Find…", "查找…"), accelerator: "CmdOrCtrl+F", click: () => tell("findtext", null) },
        { label: t("Find Next", "查找下一个"), accelerator: "CmdOrCtrl+G", click: () => tell("findnext", null) },
        { label: t("Find Previous", "查找上一个"), accelerator: "CmdOrCtrl+Shift+G", click: () => tell("findprev", null) },
      ],
    },
    {
      label: t("View", "视图"),
      submenu: [
        ...(
          [
            ["files", "Files", "文件", "Alt+1"],
            ["git", "Git", "Git", "Alt+2"],
            ["terminal", "Terminal", "终端", "Alt+3"],
            ["tasks", "Inbox", "收件箱", "Alt+4"],
            ["health", "Service Health", "服务健康", "Alt+5"],
          ] as [string, string, string, string][]
        ).map(([key, en, zh, fallback]) => ({
          label: t(en, zh),
          accelerator: accel(key, fallback),
          click: () => tell("workbench", key),
        })),
        { type: "separator" },
        {
          label: t("Toggle Sidebar", "显示或隐藏侧边栏"),
          accelerator: accel("sidebar", "Mod+B"),
          click: () => tell("sidebar", null),
        },
        ...(DEVELOPMENT
          ? ([{ type: "separator" }, { role: "reload" }, { role: "toggleDevTools" }] as MenuItemConstructorOptions[])
          : []),
        { type: "separator" },
        { role: "resetZoom" },
        { role: "zoomIn" },
        { role: "zoomOut" },
        { type: "separator" },
        { role: "togglefullscreen" },
      ],
    },
    superagentUi.menuItem(),
    { role: "windowMenu" },
    {
      label: t("Help", "帮助"),
      submenu: [
        { label: t("Service Health & Recovery", "服务健康与恢复"), click: () => tell("workbench", "health") },
        { label: t("Check for Updates…", "检查更新…"), click: () => void checkUpdatesFromMenu() },
      ],
    },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

// ---- window ---------------------------------------------------------------------------------------------------- //

function savedBounds(): { width: number; height: number; x?: number; y?: number } {
  const state = readState();
  const bounds = state.bounds as Record<string, unknown> | undefined;
  const windowState = state.window as Record<string, unknown> | undefined;
  const source = bounds ?? windowState ?? {};
  const number = (key: string): number | undefined =>
    typeof source[key] === "number" && Number.isFinite(source[key] as number) ? (source[key] as number) : undefined;
  return {
    width: number("width") ?? 1280,
    height: number("height") ?? 860,
    x: number("x"),
    y: number("y"),
  };
}

function createWindow(url: string): void {
  allowedOrigin = new URL(url).origin;
  const bounds = savedBounds();
  win = new BrowserWindow({
    width: bounds.width,
    height: bounds.height,
    ...(bounds.x !== undefined && bounds.y !== undefined ? { x: bounds.x, y: bounds.y } : {}),
    minWidth: 420,
    minHeight: 480,
    show: false,
    title: APP_NAME,
    icon: ICON,
    backgroundColor: nativeTheme?.shouldUseDarkColors ? "#0f0f11" : "#ffffff",
    ...(process.platform === "darwin" ? { titleBarStyle: "hiddenInset" as const } : {}),
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  });
  if (!app.isPackaged) {
    installDevelopmentProtocol(
      win.webContents.session,
      path.join(__dirname, "..", "..", "crates", "freehand-server", "web"),
      () => allowedOrigin ?? "",
    );
  }
  win.on("close", () => {
    if (win && !SMOKE && !win.isFullScreen()) remember({ bounds: win.getNormalBounds() });
  });
  win.on("focus", () => {
    notices.clear();
    unseenTurns = 0;
    if (app.dock) app.dock.setBadge("");
    win?.flashFrame(false);
  });
  // The window shows FreeHand-rs's own page and nothing else: links the model writes open in the browser.
  win.webContents.setWindowOpenHandler(({ url: target }) => {
    if (/^https?:\/\//.test(target)) void shell.openExternal(target);
    return { action: "deny" };
  });
  win.webContents.on("will-navigate", (event, target) => {
    let targetOrigin = "";
    try {
      targetOrigin = new URL(target).origin;
    } catch {
      targetOrigin = "";
    }
    if (targetOrigin !== allowedOrigin) {
      event.preventDefault();
      if (/^https?:\/\//.test(target)) void shell.openExternal(target);
    }
  });
  if (SMOKE) {
    win.webContents.once("did-finish-load", async () => {
      await win?.webContents.executeJavaScript(
        "new Promise(resolve => {const started = Date.now(); const check = () => typeof view !== 'undefined' && " +
          "view.overview || Date.now() - started > 10000 ? resolve(true) : setTimeout(check, 100); check();})",
      );
      const report = await win?.webContents.executeJavaScript(
        "({title: document.title, page: Boolean(document.getElementById('app')), " +
          "bridge: typeof window.freehandDesktop?.pickFolder, about: document.getElementById('about')?.textContent, " +
          "workspaceOverview: Boolean(document.querySelector('.workspace-menu.icon')), " +
          "ready: typeof view !== 'undefined' && Boolean(view.overview), " +
          "signedIn: !location.search.includes('token=')})",
      );
      console.log(JSON.stringify(report));
      app.exit(report && report.page && report.ready && report.bridge === "function" ? 0 : 1);
    });
  } else {
    let shown = false;
    const reveal = (): void => {
      if (shown || !win || win.isDestroyed()) return;
      shown = true;
      win.show();
    };
    win.once("ready-to-show", reveal);
    win.webContents.once("did-finish-load", reveal);
    win.webContents.once("did-fail-load", reveal);
  }
  win.webContents.on("did-finish-load", showServiceUpdate);
  void win.loadURL(url);
  win.webContents.on("did-navigate-in-page", (_event, target, isMainFrame) => {
    if (isMainFrame) {
      try {
        const targetUrl = new URL(target);
        if (targetUrl.origin === allowedOrigin) remember({ session: targetUrl.hash });
      } catch {
        /* ignore malformed URLs */
      }
    }
  });
  win.on("closed", () => {
    win = null;
    notices.close();
  });
}

// ---- IPC ------------------------------------------------------------------------------------------------------- //

function trusted(event: Electron.IpcMainInvokeEvent | Electron.IpcMainEvent): boolean {
  const source = event.senderFrame?.url || "";
  try {
    const contents = win?.webContents;
    return Boolean(contents) && event.sender === contents && event.senderFrame === contents!.mainFrame && new URL(source).origin === allowedOrigin;
  } catch {
    return false;
  }
}

function assertTrusted(event: Electron.IpcMainInvokeEvent | Electron.IpcMainEvent): void {
  if (!trusted(event)) throw new Error("Untrusted window");
}

/// Stop the local service and wait until it stops answering, so an installer can replace `freehand-rs.exe` and the
/// shell binaries without running against a live daemon.
async function stopLocalService(): Promise<void> {
  if (!address) return;
  const base = new URL(address);
  try {
    await callService("/api/shutdown", {});
  } catch {
    /* already shutting down */
  }
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    try {
      await fetch(`${base.origin}/api/ping`, {
        headers: { Authorization: `Bearer ${base.searchParams.get("token")}` },
        signal: AbortSignal.timeout(1000),
      });
    } catch {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error("the local service did not exit within 10 seconds");
}

function productVersion(): string {
  const version = packageMetadata().freehandProductVersion;
  return typeof version === "string" && version ? version : app.getVersion();
}

function updateEnv(): UpdateEnv {
  return {
    home: serviceHome,
    currentVersion: productVersion,
    readState,
    savePending: (pending: PendingUpdate) => remember({ [PENDING_UPDATE_KEY]: pending }),
    clearPending: () => forget([PENDING_UPDATE_KEY]),
    lang: pageLang,
    log: shellLog,
    showMessage: async (options: MessageBoxRequest) => {
      const box: MessageBoxOptions = {
        type: options.type ?? "info",
        ...(options.title ? { title: options.title } : {}),
        message: options.message,
        ...(options.detail ? { detail: options.detail } : {}),
        ...(options.buttons ? { buttons: options.buttons } : {}),
        ...(options.defaultId !== undefined ? { defaultId: options.defaultId } : {}),
        ...(options.cancelId !== undefined ? { cancelId: options.cancelId } : {}),
      };
      return win ? dialog.showMessageBox(win, box) : dialog.showMessageBox(box);
    },
    exit: (code: number) => app.exit(code),
    stopService: stopLocalService,
    devMode: !app.isPackaged,
  };
}

function autoUpdateDelayMs(): number {
  const seconds = Number(process.env.FREEHAND_AUTO_UPDATE_DELAY_SECS);
  return Number.isFinite(seconds) && seconds >= 0 ? seconds * 1000 : 15_000;
}

function scheduleAutoUpdate(): void {
  if (SMOKE || (DEVELOPMENT && process.env.FREEHAND_AUTO_UPDATE_DEV !== "1")) return;
  setTimeout(() => {
    void autoCheckOnStartup(updateEnv()).catch((error: unknown) => {
      shellLog(`update: automatic check failed: ${error instanceof Error ? error.message : String(error)}`);
    });
  }, autoUpdateDelayMs());
}

const notices = createNotices({
  BrowserWindow,
  screen,
  onOpen(id) {
    if (!win) return;
    if (win.isMinimized()) win.restore();
    win.show();
    win.focus();
    if (id) tell("session", id);
  },
});

ipcMain.handle("pick-folder", async (event) => {
  assertTrusted(event);
  return await pickFolder();
});
ipcMain.handle("last-folder", (event) => {
  assertTrusted(event);
  return selectedFolder();
});
ipcMain.on("folder", (event, folder) => {
  if (trusted(event)) rememberFolder(folder);
});
ipcMain.on("focus", (event) => {
  if (!trusted(event) || !win) return;
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
});
ipcMain.on("notify", (event, title, body, id, look) => {
  if (!trusted(event) || !win || win.isFocused()) return;
  const payload = look && typeof look === "object" ? (look as Record<string, unknown>) : {};
  const note: NoticeNote = {
    title: String(title || APP_NAME).slice(0, 200),
    body: String(body || "").slice(0, 500),
    id: String(id || ""),
    ok: Boolean(payload.ok),
    dark: Boolean(payload.dark),
    lang: String(payload.lang || "en").slice(0, 16),
  };
  void notices.show(note);
});
ipcMain.on("notice-resize", (event, height) => notices.resized(event.sender, height));
ipcMain.on("notice-open", (event, id) => notices.clicked(event.sender, id));
ipcMain.on("notice-pointer", (event, over) => notices.pointer(event.sender, over));
ipcMain.on("attention", (event) => {
  if (!trusted(event) || !win || win.isFocused()) return;
  unseenTurns += 1;
  if (app.dock) app.dock.setBadge(String(unseenTurns));
  else win.flashFrame(true);
});
ipcMain.on("language", (event, lang) => {
  if (!trusted(event)) return;
  const next = String(lang || "").toLowerCase().startsWith("zh") ? "zh" : "en";
  const current = readState().lang;
  if (current === next) return;
  remember({ lang: next });
  buildMenu();
});

ipcMain.handle("file-thumbnail", async (event, file) => {
  assertTrusted(event);
  if (!["darwin", "win32"].includes(process.platform) || typeof file !== "string" || file.includes("\0")) return "";
  if (!path.isAbsolute(file) || /^(?:\\\\|\/\/)/.test(file)) return "";
  if (!/\.(pdf|xlsx?|ods|docx?|odt|pptx?|odp|pages|numbers|key)$/i.test(file)) return "";
  try {
    const stat = await fs.promises.stat(file);
    if (!stat.isFile() || stat.size > 64_000_000) return "";
    const image = await nativeImage.createThumbnailFromPath(file, { width: 320, height: 180 });
    return image.isEmpty() ? "" : image.toDataURL();
  } catch {
    return "";
  }
});
ipcMain.handle("save-as", async (event, name) => {
  assertTrusted(event);
  const result = await dialog.showSaveDialog(win ?? undefined!, {
    defaultPath: path.basename(String(name || "artifact")),
  });
  return result.canceled ? null : result.filePath;
});
ipcMain.handle("restart-service", async (event) => {
  assertTrusted(event);
  await restartService(true);
  return { ok: true };
});
ipcMain.handle("save-ui-state", async (event, changes) => {
  assertTrusted(event);
  await recovery.save(recoveryPath(), changes);
  // The automatic update toggle is read by the shell before the page loads; mirror it into the shell state.
  if (changes && typeof changes === "object" && !Array.isArray(changes) && AUTO_CHECK_KEY in changes) {
    remember({ [AUTO_CHECK_KEY]: (changes as Record<string, unknown>)[AUTO_CHECK_KEY] });
  }
});
ipcMain.handle("ack-ui-state", async (event, changes) => {
  assertTrusted(event);
  await recovery.ack(recoveryPath(), changes);
});
ipcMain.handle("check-updates", async (event) => {
  assertTrusted(event);
  return await checkedUpdates(updateEnv());
});
ipcMain.handle("install-update", async (event) => {
  assertTrusted(event);
  // The URL and SHA-256 are held by the main process (`checkedUpdates`); an argument from the renderer is ignored.
  return await installUpdate(updateEnv());
});
ipcMain.handle("set-shortcuts", (event, keys) => {
  if (!trusted(event) || !keys || typeof keys !== "object" || Array.isArray(keys)) {
    throw new Error("Untrusted shortcut request");
  }
  const allowed = new Set([
    "new", "switcher", "settings", "sidebar", "files", "git", "terminal", "tasks", "health", "panel",
  ]);
  const values = Object.values(keys);
  if (
    new Set(values).size !== values.length ||
    Object.entries(keys).some(
      ([key, value]) =>
        !allowed.has(key) ||
        typeof value !== "string" ||
        !/^(?:Mod\+)?(?:Alt\+)?(?:Shift\+)?[A-Z0-9,./;`=-]$/.test(value) ||
        !value.includes("+") ||
        ["Mod+Q", "Mod+W", "Mod+R", "Mod+L", "Mod+T", "Mod+C", "Mod+V", "Mod+X", "Mod+Z", "Mod+A"].includes(value),
    )
  ) {
    throw new Error("Invalid or conflicting shortcut");
  }
  remember({ shortcuts: keys });
  buildMenu();
});

// ---- service lifecycle ----------------------------------------------------------------------------------------- //

function callService(route: string, body?: unknown, url = address ?? ""): Promise<unknown> {
  const base = new URL(url);
  return fetch(base.origin + route, {
    method: body === undefined ? "GET" : "POST",
    headers: {
      Authorization: `Bearer ${base.searchParams.get("token")}`,
      "Content-Type": "application/json",
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    signal: AbortSignal.timeout(10_000),
  }).then(async (result) => {
    const data = (await result.json()) as Record<string, unknown>;
    if (!result.ok) throw new Error(String(data.error || "The local service refused this operation."));
    return data;
  });
}

async function replayRecovery(): Promise<void> {
  const file = recoveryPath();
  const changes = recovery.read(file);
  if (!Object.keys(changes).length) return;
  try {
    await callService("/api/workbench/state", { changes });
    await recovery.ack(file, changes);
  } catch (error) {
    const backup = `${file}.rejected-${Date.now()}`;
    try { fs.renameSync(file, backup); } catch { /* keep the original */ }
    shellLog(`recovery: draft replay failed (${error instanceof Error ? error.message : String(error)}); skipped and backed up to ${backup}`);
  }
}

async function restartService(stop = true, bin: string | null = serviceBin): Promise<void> {
  if (restarting) return restarting;
  restarting = (async () => {
    const hash = win ? new URL(win.webContents.getURL()).hash : String(readState().session || "");
    if (win) {
      await win.webContents.executeJavaScript("keepDraft(); saveDrafts(); window.freehandStorage?.flush()");
    }
    if (stop && address) {
      await callService("/api/shutdown", {});
      await new Promise((resolve) => setTimeout(resolve, 750));
    }
    if (!bin) throw new Error("The runtime is not available.");
    const server = await startServer(bin);
    serviceStale = server.stale;
    if (server.url === address) {
      // Same build still serving the same address (for example `web --background` reusing a running service after
      // two missed pings): nothing changed, so keep the page instead of reloading and losing the user's place.
      if (server.stale) showServiceUpdate();
      return;
    }
    address = server.url;
    allowedOrigin = new URL(address).origin;
    if (win) {
      await win.webContents
        .executeJavaScript("document.body.inert = true; notice('Reconnecting to the local service…')")
        .catch(() => {});
    }
    await replayRecovery();
    if (win) await win.loadURL(address + hash);
  })();
  try {
    await restarting;
  } finally {
    restarting = null;
    if (win) void win.webContents.executeJavaScript("document.body.inert = false").catch(() => {});
  }
}

async function launchWithRecovery(): Promise<void> {
  let error = "";
  for (;;) {
    serviceBin = findFreehand();
    if (serviceBin) {
      try {
        const server = await startServer(serviceBin);
        address = server.url;
        serviceStale = server.stale;
        await replayRecovery();
        createWindow(address + String(readState().session || ""));
        keepServer(serviceBin);
        scheduleAutoUpdate();
        return;
      } catch (failure) {
        error = failure instanceof Error ? failure.message : String(failure);
      }
    } else {
      error = "The bundled freehand-rs runtime is missing. Reinstall FreeHand-rs, or set FREEHAND_BIN.";
    }
    const lang = pageLang();
    const answer = await dialog.showMessageBox({
      type: "error",
      title: t("FreeHand-rs recovery", "FreeHand-rs 恢复"),
      message: t("The local service could not start", "本地服务无法启动"),
      detail: `${error}\n\n${t("Conversations and credentials were not removed.", "会话与凭据未被删除。")}`,
      buttons:
        lang === "zh"
          ? ["重试", "选择运行时…", "打开数据目录", "退出"]
          : ["Retry", "Choose runtime…", "Open data folder", "Quit"],
      defaultId: 0,
      cancelId: 3,
    });
    if (answer.response === 3) {
      app.quit();
      return;
    }
    if (answer.response === 1) {
      const chosen = await dialog.showOpenDialog({ title: t("Choose the freehand-rs executable", "选择 freehand-rs 可执行文件"), properties: ["openFile"] });
      if (!chosen.canceled && chosen.filePaths[0]) remember({ cli: chosen.filePaths[0] });
      if (!chosen.canceled && chosen.filePaths[0]) process.env.FREEHAND_BIN = chosen.filePaths[0];
    }
    if (answer.response === 2) await shell.openPath(serviceHome());
  }
}

// ---- app lifecycle --------------------------------------------------------------------------------------------- //

// Keep Electron's own cache/cookies away from the runtime's data files, under the same home the previous shell used.
try {
  const electronData = path.join(serviceHome(), ".electron");
  fs.mkdirSync(electronData, { recursive: true });
  app.setPath("userData", electronData);
} catch {
  /* fall back to Electron's default userData */
}

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (win) {
      if (win.isMinimized()) win.restore();
      win.show();
      win.focus();
    }
  });
  app.on("before-quit", () => {
    (app as unknown as { isQuitting?: boolean }).isQuitting = true;
  });
  app.on("window-all-closed", () => app.quit());
  void app.whenReady().then(async () => {
    if (!SMOKE) cleanupTempDownloads();
    if (app.isPackaged) {
      const extrasState = ensureExtrasConfig(serviceHome());
      if (extrasState === "created") shellLog("approval gate: created default extras.json (mode deny)");
    }
    if (app.dock && !app.isPackaged) app.dock.setIcon(DOCK_ICON);
    buildMenu();
    await launchWithRecovery();
  });
}
