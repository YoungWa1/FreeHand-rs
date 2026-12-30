// The bridge the page talks to. The names and shapes match what the web UI expects from `window.freehandDesktop`.
import { contextBridge, ipcRenderer, webUtils } from "electron";

interface DesktopLook {
  ok?: boolean;
  dark?: boolean;
  lang?: string;
}

// Match the Dock proportions at 2x: the badge overlaps the rounded corner and leaves the logo visible.
if (process.platform === "win32") {
  ipcRenderer.on("taskbar-badge", (_event, count: number, artwork: string) => {
    const icon = new Image();
    icon.onload = () => {
      const size = 128;
      const margin = 16;
      const radius = 30;
      const x = size - 18;
      const y = margin + 16;
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = size + margin;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      ctx.drawImage(icon, 0, margin, size, size);
      ctx.save();
      ctx.shadowColor = "rgba(0, 0, 0, .24)";
      ctx.shadowBlur = 7;
      ctx.shadowOffsetY = 3;
      ctx.fillStyle = "#f63c33";
      ctx.arc(x, y, radius, 0, 2 * Math.PI);
      ctx.fill();
      ctx.restore();
      ctx.fillStyle = "white";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.font = '500 30px "Segoe UI", system-ui, sans-serif';
      ctx.fillText(count > 99 ? "99+" : String(count), x, y, 48);
      ipcRenderer.send("taskbar-badge", count, canvas.toDataURL());
    };
    icon.src = artwork;
  });
}

contextBridge.exposeInMainWorld("freehandDesktop", {
  platform: process.platform,
  ...(process.platform === "win32" ? { quitFreehand: () => ipcRenderer.invoke("quit-freehand") } : {}),
  pickFolder: () => ipcRenderer.invoke("pick-folder"),
  setShortcuts: (keys: unknown) => ipcRenderer.invoke("set-shortcuts", keys),
  saveAs: (name: unknown) => ipcRenderer.invoke("save-as", String(name)),
  restartService: () => ipcRenderer.invoke("restart-service"),
  automaticUpdates: (value?: boolean) => ipcRenderer.invoke("automatic-updates", value),
  checkUpdates: () => ipcRenderer.invoke("check-updates"),
  // The main process installs the URL its own `checkUpdates` returned; the page's argument is not forwarded.
  installUpdate: () => ipcRenderer.invoke("install-update"),
  saveUIState: (changes: unknown) => ipcRenderer.invoke("save-ui-state", changes),
  ackUIState: (changes: unknown) => ipcRenderer.invoke("ack-ui-state", changes),
  lastFolder: () => ipcRenderer.invoke("last-folder"),
  rememberFolder: (folder: unknown) => ipcRenderer.send("folder", folder === null ? null : String(folder)),
  attention: () => ipcRenderer.send("attention"),
  // Windows: the window's buttons are drawn over the page, in the colour of the page's text
  setTitleBar: (symbolColor: unknown) => ipcRenderer.send("title-bar", String(symbolColor || "")),
  focus: () => ipcRenderer.send("focus"),
  notify: (title: unknown, body: unknown, id: unknown, look: DesktopLook) =>
    ipcRenderer.send(
      "notify",
      String(title || ""),
      String(body || ""),
      String(id || ""),
      { ok: Boolean(look?.ok), dark: Boolean(look?.dark), lang: String(look?.lang || "") },
    ),
  // a file dropped on the page or picked: its path on disk ("" for one that has none, such as pasted data)
  pathFor: (file: File): string => {
    try {
      return webUtils.getPathForFile(file) || "";
    } catch {
      return "";
    }
  },
  thumbnailFor: async (file: File): Promise<string> => {
    try {
      const filePath = webUtils.getPathForFile(file);
      return filePath ? await ipcRenderer.invoke("file-thumbnail", filePath) : "";
    } catch {
      return "";
    }
  },
  onCommand: (listener: (name: string, value: unknown) => void) =>
    ipcRenderer.on("command", (_event, name: string, value: unknown) => listener(name, value)),
});

// The page owns the interface language (`document.documentElement.lang`, set by web/i18n.js). A native menu cannot
// read the DOM, so the shell is told the value and every change.
function reportLanguage(): void {
  try {
    const raw = document.documentElement?.lang || navigator.language || "en";
    ipcRenderer.send("language", String(raw));
  } catch {
    /* reported again on the next mutation */
  }
}
if (typeof document !== "undefined") {
  if (document.documentElement) {
    new MutationObserver(reportLanguage).observe(document.documentElement, { attributes: true, attributeFilter: ["lang"] });
    reportLanguage();
  } else {
    document.addEventListener("DOMContentLoaded", reportLanguage, { once: true });
  }
}
