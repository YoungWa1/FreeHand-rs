// The bridge the page talks to. The names and shapes match what the web UI expects from `window.freehandDesktop`.
import { contextBridge, ipcRenderer, webUtils } from "electron";

interface DesktopLook {
  ok?: boolean;
  dark?: boolean;
  lang?: string;
}

contextBridge.exposeInMainWorld("freehandDesktop", {
  platform: process.platform,
  pickFolder: () => ipcRenderer.invoke("pick-folder"),
  setShortcuts: (keys: unknown) => ipcRenderer.invoke("set-shortcuts", keys),
  saveAs: (name: unknown) => ipcRenderer.invoke("save-as", String(name)),
  restartService: () => ipcRenderer.invoke("restart-service"),
  checkUpdates: () => ipcRenderer.invoke("check-updates"),
  // The main process installs the URL its own `checkUpdates` returned; the page's argument is not forwarded.
  installUpdate: () => ipcRenderer.invoke("install-update"),
  saveUIState: (changes: unknown) => ipcRenderer.invoke("save-ui-state", changes),
  ackUIState: (changes: unknown) => ipcRenderer.invoke("ack-ui-state", changes),
  lastFolder: () => ipcRenderer.invoke("last-folder"),
  rememberFolder: (folder: unknown) => ipcRenderer.send("folder", folder === null ? null : String(folder)),
  attention: () => ipcRenderer.send("attention"),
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
