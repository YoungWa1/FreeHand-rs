// FreeHand-rs's own notice for a reply that finished out of sight: a small card in the top right corner, in the
// app's look, that opens its session when clicked. macOS gives an app without an Apple team signature no
// notifications, and the system's grey banner is the system's look; this needs neither.
import * as path from "node:path";
import type { BrowserWindow as ElectronBrowserWindow, Screen, WebContents } from "electron";

const WIDTH = 384; // the card is 344 wide; the rest is room for its shadow
const HEIGHT = 320; // three cards, with room for their shadow
const GAP = 6; // from the work area's corner

export type NoticeNote = {
  title?: string;
  body?: string;
  id?: string;
  ok?: boolean;
  dark?: boolean;
  lang?: string;
  sound?: boolean;
};

export interface Notices {
  show(note: NoticeNote): Promise<void>;
  resized(sender: WebContents, value: unknown): void;
  pointer(sender: WebContents, over: unknown): void;
  clicked(sender: WebContents, id: unknown): void;
  clear(): void;
  close(): void;
  readonly window: ElectronBrowserWindow | null;
}

export interface NoticeDeps {
  BrowserWindow: typeof ElectronBrowserWindow;
  screen: Screen;
  platform?: NodeJS.Platform;
  onOpen?: (id: string) => void;
}

export function createNotices({ BrowserWindow, screen, platform = process.platform, onOpen = () => {} }: NoticeDeps): Notices {
  let win: ElectronBrowserWindow | null = null;
  let ready: Promise<void> | null = null;

  function place(): void {
    if (!win || win.isDestroyed()) return;
    const point = screen.getCursorScreenPoint();
    const area = screen.getDisplayNearestPoint(point).workArea;
    win.setBounds({
      x: Math.round(area.x + area.width - WIDTH - GAP),
      y: Math.round(area.y + GAP),
      width: WIDTH,
      height: HEIGHT,
    });
  }

  function open(): Promise<void> {
    if (win && !win.isDestroyed() && ready) return ready;
    const options = {
      width: WIDTH,
      height: HEIGHT,
      show: false,
      frame: false,
      transparent: true,
      backgroundColor: "#00000000",
      hasShadow: false,
      resizable: false,
      movable: false,
      minimizable: false,
      maximizable: false,
      fullscreenable: false,
      skipTaskbar: true,
      focusable: false,
      alwaysOnTop: true,
      acceptFirstMouse: true,
      title: "FreeHand-rs notice",
      ...(platform === "darwin" ? { type: "panel" } : {}),
      webPreferences: {
        preload: path.join(__dirname, "notice-preload.js"),
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        autoplayPolicy: "no-user-gesture-required",
        backgroundThrottling: false,
      },
    };
    win = new BrowserWindow(options as Electron.BrowserWindowConstructorOptions);
    win.on("closed", () => {
      win = null;
      ready = null;
    });
    ready = new Promise<void>((resolve) => win?.webContents.once("did-finish-load", () => resolve()));
    void win.loadFile(path.join(__dirname, "..", "notice.html"));
    return ready;
  }

  return {
    async show(note) {
      await open();
      if (!win || win.isDestroyed()) return;
      win.webContents.send("notice", note);
    },
    resized(sender, value) {
      if (!win || win.isDestroyed() || sender !== win.webContents) return;
      if (!Number(value)) {
        win.hide();
        return;
      }
      if (win.isVisible()) return;
      place();
      win.showInactive();
    },
    pointer(sender, over) {
      if (!win || win.isDestroyed() || sender !== win.webContents) return;
      win.setIgnoreMouseEvents(!over, { forward: true });
    },
    clicked(sender, id) {
      if (!win || win.isDestroyed() || sender !== win.webContents) return;
      onOpen(String(id || ""));
    },
    clear() {
      if (win && !win.isDestroyed()) win.webContents.send("clear");
    },
    close() {
      if (win && !win.isDestroyed()) win.destroy();
    },
    get window() {
      return win;
    },
  };
}
