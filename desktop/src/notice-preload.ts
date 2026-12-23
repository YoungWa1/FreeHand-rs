// The notice card's page hears new notices and says whether it has cards, whether the pointer is over one and
// what was clicked; nothing more.
import { contextBridge, ipcRenderer } from "electron";

export interface NoticePayload {
  title?: string;
  body?: string;
  id?: string;
  ok?: boolean;
  dark?: boolean;
  lang?: string;
  sound?: boolean;
}

export interface NoticeBridge {
  onNotice: (listener: (note: NoticePayload) => void) => void;
  onClear: (listener: () => void) => void;
  resize: (height: number) => void;
  open: (id: string) => void;
  pointer: (over: boolean) => void;
}

contextBridge.exposeInMainWorld("freehandNotice", {
  onNotice: (listener: (note: NoticePayload) => void) =>
    ipcRenderer.on("notice", (_event, note: NoticePayload) => listener(note)),
  onClear: (listener: () => void) => ipcRenderer.on("clear", () => listener()),
  resize: (height: number) => ipcRenderer.send("notice-resize", Number(height) || 0),
  open: (id: string) => ipcRenderer.send("notice-open", String(id || "")),
  pointer: (over: boolean) => ipcRenderer.send("notice-pointer", Boolean(over)),
} satisfies NoticeBridge);
