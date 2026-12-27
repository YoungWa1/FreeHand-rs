// SuperAgent 桌面界面：菜单项、独立面板窗口与启动/停止/状态对话框（依赖 Electron，不进入 Node 单元测试）。

import { BrowserWindow, dialog, shell } from "electron";
import type { MenuItemConstructorOptions, MessageBoxOptions, MessageBoxReturnValue } from "electron";
import * as superagent from "./superagent-core";

export interface SuperagentUiDeps {
  mainWindow: () => BrowserWindow | null;
  findBinary: () => string | null;
  serviceHome: () => string;
  t: (en: string, zh: string) => string;
}

export interface SuperagentUi {
  menuItem(): MenuItemConstructorOptions;
  openPanel(): Promise<void>;
  startDaemon(): Promise<void>;
  stopDaemon(): Promise<void>;
  showStatus(): Promise<void>;
}

export function createSuperagentUi(deps: SuperagentUiDeps): SuperagentUi {
  const t = deps.t;
  let panel: BrowserWindow | null = null;
  let panelOrigin: string | null = null;

  function messageBox(options: MessageBoxOptions): Promise<MessageBoxReturnValue> {
    const win = deps.mainWindow();
    return win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options);
  }

  function showError(message: string, detail?: string): void {
    const win = deps.mainWindow();
    if (win) {
      void dialog.showMessageBox(win, { type: "error", title: "SuperAgent", message, detail: detail || "" });
    } else {
      dialog.showErrorBox("SuperAgent", detail ? `${message}\n\n${detail}` : message);
    }
  }

  function directory(): string {
    return superagent.stateDir(process.env);
  }

  function openPanelWindow(state: superagent.PanelState): void {
    const url = superagent.panelUrl(state);
    const origin = new URL(url).origin;
    if (panel && !panel.isDestroyed()) {
      panelOrigin = origin;
      void panel.loadURL(url);
      panel.show();
      panel.focus();
      return;
    }
    panelOrigin = origin;
    const main = deps.mainWindow();
    panel = new BrowserWindow({
      width: 1320,
      height: 900,
      minWidth: 720,
      minHeight: 520,
      show: false,
      title: "SuperAgent 面板",
      autoHideMenuBar: true,
      ...(main ? { parent: main } : {}),
      webPreferences: { contextIsolation: true, nodeIntegration: false, sandbox: true },
    });
    const current = panel;
    current.webContents.setWindowOpenHandler(({ url: target }) => {
      if (/^https?:\/\//.test(target)) void shell.openExternal(target);
      return { action: "deny" };
    });
    current.webContents.on("will-navigate", (event, target) => {
      let targetOrigin = "";
      try {
        targetOrigin = new URL(target).origin;
      } catch {
        targetOrigin = "";
      }
      if (targetOrigin !== panelOrigin) {
        event.preventDefault();
        if (/^https?:\/\//.test(target)) void shell.openExternal(target);
      }
    });
    current.once("ready-to-show", () => {
      if (!current.isDestroyed()) current.show();
    });
    current.on("closed", () => {
      if (panel === current) panel = null;
    });
    void current.loadURL(url);
  }

  async function launch(binary: string, stateDir: string): Promise<void> {
    try {
      const state = await superagent.startSuperagent({
        binary,
        home: deps.serviceHome(),
        directory: stateDir,
      });
      openPanelWindow(state);
    } catch (error) {
      showError(
        t("SuperAgent could not be started.", "SuperAgent 启动失败。"),
        String((error as Error)?.message || error)
      );
    }
  }

  async function openPanel(): Promise<void> {
    const binary = deps.findBinary();
    if (!binary) {
      showError(
        t("The FreeHand-rs runtime was not found.", "找不到 freehand-rs 运行时。"),
        t("Reinstall FreeHand-rs or set FREEHAND_BIN.", "请重新安装 FreeHand-rs，或设置环境变量 FREEHAND_BIN。")
      );
      return;
    }
    const stateDir = directory();
    const existing = superagent.readPanelState(stateDir);
    if (existing && (await superagent.pingPanel(existing))) {
      openPanelWindow(existing);
      return;
    }
    const answer = await messageBox({
      type: "question",
      title: "SuperAgent",
      message: t("SuperAgent is not running.", "SuperAgent 守护没有在运行。"),
      detail: t(
        "Start it now? The daemon keeps running after this window closes.",
        "现在启动吗？守护进程在这扇窗口关闭后仍会继续运行。"
      ),
      buttons: [t("Start SuperAgent", "启动 SuperAgent"), t("Cancel", "取消")],
      defaultId: 0,
      cancelId: 1,
    });
    if (answer.response !== 0) return;
    await launch(binary, stateDir);
  }

  async function startDaemon(): Promise<void> {
    const binary = deps.findBinary();
    if (!binary) {
      showError(
        t("The FreeHand-rs runtime was not found.", "找不到 freehand-rs 运行时。"),
        t("Reinstall FreeHand-rs or set FREEHAND_BIN.", "请重新安装 FreeHand-rs，或设置环境变量 FREEHAND_BIN。")
      );
      return;
    }
    const stateDir = directory();
    const existing = superagent.readPanelState(stateDir);
    if (existing && (await superagent.pingPanel(existing))) {
      openPanelWindow(existing);
      return;
    }
    await launch(binary, stateDir);
  }

  async function stopDaemon(): Promise<void> {
    const binary = deps.findBinary();
    if (!binary) {
      showError(
        t("The FreeHand-rs runtime was not found.", "找不到 freehand-rs 运行时。"),
        t("Reinstall FreeHand-rs or set FREEHAND_BIN.", "请重新安装 FreeHand-rs，或设置环境变量 FREEHAND_BIN。")
      );
      return;
    }
    const stateDir = directory();
    const existing = superagent.readPanelState(stateDir);
    const running = existing ? await superagent.pingPanel(existing) : false;
    if (!running) {
      await messageBox({
        type: "info",
        title: "SuperAgent",
        message: t("SuperAgent is not running.", "SuperAgent 守护没有在运行。"),
      });
      return;
    }
    const answer = await messageBox({
      type: "question",
      title: "SuperAgent",
      message: t("Stop the SuperAgent daemon?", "停止 SuperAgent 守护？"),
      detail: t(
        "Running Workers finish their current turn; new triggers stop being scheduled.",
        "正在运行的 Worker 会完成当前回合；新的触发将不再被调度。"
      ),
      buttons: [t("Stop", "停止"), t("Cancel", "取消")],
      defaultId: 1,
      cancelId: 1,
    });
    if (answer.response !== 0) return;
    const result = await superagent.stopSuperagent(binary, deps.serviceHome(), stateDir);
    if (result.code !== 0) {
      showError(
        t("Stopping SuperAgent failed.", "停止 SuperAgent 失败。"),
        (result.error || result.stderr || result.stdout || "").trim()
      );
      return;
    }
    if (panel && !panel.isDestroyed()) panel.close();
  }

  async function showStatus(): Promise<void> {
    const binary = deps.findBinary();
    if (!binary) {
      showError(
        t("The FreeHand-rs runtime was not found.", "找不到 freehand-rs 运行时。"),
        t("Reinstall FreeHand-rs or set FREEHAND_BIN.", "请重新安装 FreeHand-rs，或设置环境变量 FREEHAND_BIN。")
      );
      return;
    }
    const result = await superagent.queryStatus(binary, deps.serviceHome(), directory());
    const status = result.status;
    let message: string;
    let detail: string;
    if (status && status.running) {
      message = t("SuperAgent is running.", "SuperAgent 正在运行。");
      detail = `${(status.url || "").replace(/[?&]token=[^&\s]+/g, "")}\nPID ${status.pid ?? "-"}`;
    } else {
      message = t("SuperAgent is not running.", "SuperAgent 没有在运行。");
      const hints: Record<number, string> = {
        3: t(
          "Configuration is not satisfied: run `freehand-rs superagent doctor` in the runtime directory (the Worker home needs auth.json and an effective approval gate).",
          "配置不满足：请在运行时目录运行 `freehand-rs superagent doctor` 查看问题（Worker 主目录需要 auth.json，且审批门要生效）。"
        ),
        2: t(
          "The daemon is running but degraded: open the panel or run doctor.",
          "守护在运行但已降级：打开面板或运行 doctor 查看。"
        ),
        1: t(
          "No daemon is answering: use SuperAgent > Start Daemon, or run `freehand-rs superagent run` in the runtime directory.",
          "没有守护应答：用「SuperAgent → 启动守护」，或在运行时目录运行 `freehand-rs superagent run`。"
        ),
      };
      detail = result.error || hints[result.code] || hints[1];
    }
    await messageBox({ type: "info", title: "SuperAgent", message, detail });
  }

  function menuItem(): MenuItemConstructorOptions {
    return {
      label: "SuperAgent",
      submenu: [
        { label: t("Open Panel", "打开 SuperAgent 面板"), click: () => void openPanel() },
        { label: t("Start Daemon", "启动 SuperAgent 守护"), click: () => void startDaemon() },
        { label: t("Stop Daemon", "停止 SuperAgent 守护"), click: () => void stopDaemon() },
        { type: "separator" },
        { label: t("Status", "SuperAgent 状态"), click: () => void showStatus() },
      ],
    };
  }

  return { menuItem, openPanel, startDaemon, stopDaemon, showStatus };
}
