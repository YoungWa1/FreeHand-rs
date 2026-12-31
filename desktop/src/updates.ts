// Update discovery, signed-manifest verification, background download and the restart prompt.
//
// The contract is the same one the previous shell (and `docs/29` IT-1) used:
//   * GitHub's latest-release API (or `FREEHAND_UPDATE_FEED` / `$FREEHAND_HOME/update-feed.json`) is the feed;
//   * a manual check reports `{available, version, latest, url, notes, sha256, signed, message}`;
//   * an automatic startup check offers a newer release whose feed carries a signed manifest or a release-asset SHA-256;
//   * an available update is downloaded sequentially (curl with resume + stall watchdog), verified against the
//     signed manifest when present (otherwise the release asset's SHA-256), then installed or remembered for restart.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export const REPO = "YoungWa1/FreeHand-rs";
export const RELEASES_URL = `https://github.com/${REPO}/releases`;
export const AUTO_CHECK_KEY = "freehand.autoCheckUpdates";
export const PENDING_UPDATE_KEY = "pendingUpdate";
export const MANIFEST_ASSET = "update-manifest.json";
export const MANIFEST_SIG_ASSET = "update-manifest.json.sig";

/// The development placeholder key (ed25519, 32 bytes hex). It is public: packaged builds must never trust it.
/// `FREEHAND_UPDATE_PUBKEY` is honoured only when `devMode` is true (unpacked development runs and tests).
export const DEVELOPMENT_PUBKEY_HEX = "f1c47e5cdca70f1a4e4caa6b36ff53b8ca9b1576e991d9c6e1e04e0b0c6cb06a";
/// The release update public key (ed25519, 32 bytes hex), the only key a packaged build trusts for signed update
/// manifests. Set it at release time with `package-exe.ps1 -UpdatePubkey <hex>` (or edit this constant); an empty
/// value means packaged builds refuse every manifest rather than falling back to `DEVELOPMENT_PUBKEY_HEX`.
/// `npm test` and `package-exe.ps1` both refuse a release key equal to the development placeholder.
export const RELEASE_UPDATE_PUBKEY_HEX = "1f0c72e4eef3043f3f5e06ad983ab0fcdd25c7149ecb0d28a6e4e4ffac11b160";
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");
const INSTALLER_EXTENSIONS = new Set(["exe", "msi", "dmg", "pkg", "deb", "appimage"]);

// Normalize Windows' ProxyServer value (host:port or http=...;https=...;socks=...) for curl.
export function normalizeWindowsProxyValue(raw: string): string | null {
  const value = raw.trim();
  if (!value) return null;
  const hasScheme = (input: string): boolean => /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(input);
  if (value.includes("=")) {
    const entries = new Map<string, string>();
    for (const part of value.split(";")) {
      const index = part.indexOf("=");
      if (index < 0) continue;
      entries.set(part.slice(0, index).trim().toLowerCase(), part.slice(index + 1).trim());
    }
    const https = entries.get("https");
    const http = entries.get("http");
    const socks = entries.get("socks");
    const picked = https || http || socks;
    if (!picked) return null;
    if (!https && !http && socks) return hasScheme(socks) ? socks : "socks5://" + socks;
    return hasScheme(picked) ? picked : "http://" + picked;
  }
  return hasScheme(value) ? value : "http://" + value;
}

// The proxy curl should use: explicit proxy environment first (curl reads those too), then Windows' system proxy
// (the WinINET ProxyEnable/ProxyServer values the browser and Electron network stack already honour).
export function downloadProxy(): string | null {
  const env =
    process.env.HTTPS_PROXY || process.env.https_proxy || process.env.HTTP_PROXY || process.env.http_proxy ||
    process.env.ALL_PROXY || process.env.all_proxy;
  if (env && env.trim()) return env.trim();
  if (process.platform !== "win32") return null;
  try {
    const key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
    const enable = execFileSync("reg", ["query", key, "/v", "ProxyEnable"], { encoding: "utf8", windowsHide: true });
    if (!/ProxyEnable\s+REG_DWORD\s+0x1\b/i.test(enable)) return null;
    const server = execFileSync("reg", ["query", key, "/v", "ProxyServer"], { encoding: "utf8", windowsHide: true });
    const match = server.match(/ProxyServer\s+REG_SZ\s+([^\r\n]+)/i);
    return match ? normalizeWindowsProxyValue(match[1]) : null;
  } catch {
    return null;
  }
}

export interface Feed {
  version: string;
  url: string;
  notes: string;
  sha256: string;
  size: number;
  manifest_url?: string;
  manifest_sig_url?: string;
  source?: string;
}

export interface PendingUpdate {
  version: string;
  path: string;
  sha256: string;
}

export type AutoUpdateDecision = "already-pending" | "disabled" | "up-to-date" | "unsigned" | "no-download" | "ready";

export interface MessageBoxRequest {
  type?: "info" | "error" | "warning";
  title?: string;
  message: string;
  detail?: string;
  buttons?: string[];
  defaultId?: number;
  cancelId?: number;
}

export interface UpdateEnv {
  home: () => string;
  currentVersion: () => string;
  readState: () => Record<string, unknown>;
  savePending: (pending: PendingUpdate) => void;
  clearPending: () => void;
  lang: () => "zh" | "en";
  log: (message: string) => void;
  showMessage: (options: MessageBoxRequest) => Promise<{ response: number }>;
  exit?: (code: number) => void;
  /// Stop the local service (and wait for it to exit) before the installer replaces the binaries.
  stopService?: () => Promise<void>;
  fetchText?: (url: string) => Promise<string>;
  fetchJson?: (url: string) => Promise<unknown>;
  download?: (url: string, file: string, expectedSize: number | null) => Promise<void>;
  spawnInstaller?: (file: string) => ChildProcess;
  devMode?: boolean;
  /// How long to watch a freshly started installer before asking the shell to exit (default 2500 ms; tests shorten it).
  installerGraceMs?: number;
}

export interface CheckResult {
  available: boolean;
  version: string;
  latest: string;
  url: string;
  notes: string;
  sha256: string;
  signed: boolean;
  message: string;
}

export interface InstallResult {
  ok: boolean;
  error?: string;
}

// ---- pure feed/version/decision logic --------------------------------------------------------------------------- //

export function versionNewer(candidate: string, current: string): boolean {
  const parse = (text: string): number[] | null => {
    if (!/^\d+(?:\.\d+)*$/.test(text)) return null;
    return text.split(".").map((part) => Number(part));
  };
  const left = parse(candidate);
  const right = parse(current);
  if (!left || !right || left.some((n) => !Number.isSafeInteger(n)) || right.some((n) => !Number.isSafeInteger(n))) {
    return false;
  }
  const width = Math.max(left.length, right.length);
  for (let i = 0; i < width; i++) {
    const a = left[i] ?? 0;
    const b = right[i] ?? 0;
    if (a !== b) return a > b;
  }
  return false;
}

function decodeHex(text: string): Buffer | null {
  const trimmed = text.trim();
  if (!/^[0-9a-fA-F]*$/.test(trimmed) || trimmed.length % 2 !== 0) return null;
  return Buffer.from(trimmed, "hex");
}

export function verifyManifest(manifestBytes: Buffer, signatureHex: string, pubkeyHex: string): Record<string, unknown> {
  const signature = decodeHex(signatureHex);
  if (!signature) throw new Error("the update manifest signature is not hex");
  if (signature.length !== 64) throw new Error(`the update manifest signature has ${signature.length} bytes, expected 64`);
  const rawKey = decodeHex(pubkeyHex);
  if (!rawKey || rawKey.length !== 32) throw new Error("the update public key is not 32 bytes");
  const publicKey = crypto.createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, rawKey]),
    format: "der",
    type: "spki",
  });
  if (!crypto.verify(null, manifestBytes, publicKey, signature)) {
    throw new Error("the update manifest signature does not match: refusing to install this update");
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(manifestBytes.toString("utf8"));
  } catch (error) {
    throw new Error(`the update manifest is not JSON: ${error instanceof Error ? error.message : String(error)}`);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("the update manifest is not a JSON object");
  }
  return parsed as Record<string, unknown>;
}

export function manifestSha256(manifest: Record<string, unknown>, assetName: string): string | null {
  const assets = manifest.assets;
  if (!Array.isArray(assets)) return null;
  for (const item of assets) {
    if (!item || typeof item !== "object") continue;
    const entry = item as Record<string, unknown>;
    if (typeof entry.name !== "string" || typeof entry.sha256 !== "string") continue;
    if (entry.name.toLowerCase() === assetName.toLowerCase() && entry.sha256) return entry.sha256;
  }
  return null;
}

export function updatePublicKey(devMode = false): string | null {
  if (devMode) {
    const override = process.env.FREEHAND_UPDATE_PUBKEY?.trim();
    if (override && decodeHex(override)?.length === 32) return override.toLowerCase();
    return DEVELOPMENT_PUBKEY_HEX;
  }
  // Packaged builds: only the release key, never the environment override and never the development placeholder.
  const release = RELEASE_UPDATE_PUBKEY_HEX.trim();
  if (!release) return null;
  const raw = decodeHex(release);
  if (!raw || raw.length !== 32) return null;
  if (release.toLowerCase() === DEVELOPMENT_PUBKEY_HEX.toLowerCase()) return null;
  return release.toLowerCase();
}

function decodeUriSegment(segment: string): string | null {
  try {
    return decodeURIComponent(segment);
  } catch {
    return null;
  }
}

export function isReleaseAssetUrl(url: string): boolean {
  const prefix = `https://github.com/${REPO}/releases/download/`;
  if (!url.startsWith(prefix)) return false;
  const rest = url.slice(prefix.length);
  if (!rest) return false;
  return rest.split("/").every((segment) => {
    if (!segment || segment.includes("\\")) return false;
    const decoded = decodeUriSegment(segment);
    return Boolean(decoded && decoded !== "." && decoded !== ".." && !decoded.includes("/") && !decoded.includes("\\"));
  });
}

/// feed.version 必须与下载 URL 的 release tag 一致（`v0.1.6.20` ↔ `0.1.6.20`），防止本地 feed 把
/// “新版本号”配到旧 tag 的（摘要真实的）安装包上。
export function feedMatchesVersion(feed: Pick<Feed, "version" | "url">): boolean {
  const prefix = `https://github.com/${REPO}/releases/download/`;
  if (!feed.url.startsWith(prefix)) return false;
  const segments = feed.url.slice(prefix.length).split("/");
  if (segments.length < 2) return false;
  const tag = decodeUriSegment(segments[0]);
  if (!tag) return false;
  return tag.replace(/^v/, "") === feed.version;
}


export function safeAssetFileName(url: string): string {
  const name = url
    .split("?")[0]
    .split("/")
    .pop()!
    .split("")
    .map((ch) => (/[A-Za-z0-9._-]/.test(ch) ? ch : "_"))
    .join("");
  return name || "FreeHand-setup.exe";
}

function isProcessPlatform(platform: string): string[] {
  if (platform === "win32") return [".exe"];
  if (platform === "darwin") return [".dmg", ".pkg"];
  return [".appimage", ".deb"];
}

export function feedFromGithubRelease(release: unknown, platform = process.platform): Feed | null {
  if (!release || typeof release !== "object") return null;
  const object = release as Record<string, unknown>;
  if (typeof object.tag_name !== "string") return null;
  const version = object.tag_name.replace(/^v/, "");
  if (!version) return null;
  const assets = Array.isArray(object.assets) ? object.assets.filter((a): a is Record<string, unknown> => Boolean(a) && typeof a === "object") : [];
  const lowerName = (asset: Record<string, unknown>): string => (typeof asset.name === "string" ? asset.name : "").toLowerCase();
  const wanted = isProcessPlatform(platform);
  const matchesPlatform = (asset: Record<string, unknown>): boolean => wanted.some((suffix) => lowerName(asset).endsWith(suffix));
  const asset =
    assets.find((item) => matchesPlatform(item) && lowerName(item).includes("setup")) ?? assets.find(matchesPlatform);
  if (!asset) return null;
  const url = typeof asset.browser_download_url === "string" ? asset.browser_download_url : "";
  const digest =
    typeof asset.digest === "string" && asset.digest.startsWith("sha256:") ? asset.digest.slice("sha256:".length) : "";
  if (!url || !digest) return null;
  const findAssetUrl = (wantedName: string): string | undefined =>
    assets.find((item) => lowerName(item) === wantedName.toLowerCase() && typeof item.browser_download_url === "string")?.browser_download_url as
      | string
      | undefined;
  const feed: Feed = {
    version,
    url,
    notes: typeof object.body === "string" ? object.body : "",
    sha256: digest,
    size: typeof asset.size === "number" ? asset.size : 0,
    source: "github",
  };
  const manifest = findAssetUrl(MANIFEST_ASSET);
  const signature = findAssetUrl(MANIFEST_SIG_ASSET);
  if (manifest && signature) {
    feed.manifest_url = manifest;
    feed.manifest_sig_url = signature;
  }
  return feed;
}

export function expectedUpdateDigest(feed: Feed | null, signed: string | null): string | null {
  if (signed) return signed;
  const sha = feed?.sha256;
  return sha ? sha : null;
}

export function autoCheckEnabled(state: Record<string, unknown>): boolean {
  const value = state[AUTO_CHECK_KEY];
  if (value === undefined || value === null) return true;
  if (value === false || value === 0) return false;
  if (typeof value === "string") {
    return !["false", "0", "off", "no"].includes(value.trim().toLowerCase());
  }
  return true;
}

export function pendingFromState(state: Record<string, unknown>): PendingUpdate | null {
  const raw = state[PENDING_UPDATE_KEY];
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const object = raw as Record<string, unknown>;
  const field = (key: string): string | null => {
    const value = object[key];
    return typeof value === "string" && value ? value : null;
  };
  const version = field("version");
  const file = field("path");
  const sha256 = field("sha256");
  return version && file && sha256 ? { version, path: file, sha256 } : null;
}

export function autoUpdateDecision(
  state: Record<string, unknown>,
  feed: Feed | null,
  current: string,
): AutoUpdateDecision {
  if (state[PENDING_UPDATE_KEY] && typeof state[PENDING_UPDATE_KEY] === "object" && !Array.isArray(state[PENDING_UPDATE_KEY])) {
    return "already-pending";
  }
  if (!autoCheckEnabled(state)) return "disabled";
  if (!feed) return "up-to-date";
  if (!feed.version || !versionNewer(feed.version, current)) return "up-to-date";
  if (!feed.url) return "no-download";
  if (!feedMatchesVersion(feed)) return "up-to-date";
  if (feed.manifest_url && feed.manifest_sig_url) return "ready";
  // 无签名清单不自动下载/自动安装：只在用户手动检查更新并显式确认后安装（IT-2）。
  return "unsigned";
}

export function installerPathAllowed(file: string, home: string, tempDir: string): boolean {
  let resolved: string;
  try {
    resolved = fs.realpathSync(file);
  } catch {
    return false;
  }
  try {
    if (!fs.statSync(resolved).isFile()) return false;
  } catch {
    return false;
  }
  const extension = path.extname(resolved).replace(/^\./, "").toLowerCase();
  if (!INSTALLER_EXTENSIONS.has(extension)) return false;
  const inside = (root: string): boolean => {
    try {
      const realRoot = fs.realpathSync(root);
      const relative = path.relative(realRoot, resolved);
      return Boolean(relative) && !relative.startsWith("..") && !path.isAbsolute(relative);
    } catch {
      return false;
    }
  };
  return inside(tempDir) || inside(path.join(home, "updates"));
}

export async function sha256FileHex(file: string): Promise<string> {
  const hash = crypto.createHash("sha256");
  const data = await fs.promises.readFile(file);
  hash.update(data);
  return hash.digest("hex");
}

export async function verifiedUpdateDigest(
  env: UpdateEnv,
  feed: Feed,
  assetName: string,
): Promise<string | null> {
  const manifestUrl = feed.manifest_url;
  const signatureUrl = feed.manifest_sig_url;
  if (!manifestUrl || !signatureUrl) return null;
  const pubkey = updatePublicKey(env.devMode);
  if (!pubkey) {
    throw new Error("this build has no release update public key configured; refusing the update manifest");
  }
  const fetchText = env.fetchText ?? defaultFetchText;
  let manifestText: string;
  try {
    manifestText = await fetchText(manifestUrl);
  } catch {
    throw new Error("the update manifest could not be downloaded");
  }
  let signature: string;
  try {
    signature = (await fetchText(signatureUrl)).trim();
  } catch {
    throw new Error("the update manifest signature could not be downloaded");
  }
  const manifest = verifyManifest(Buffer.from(manifestText, "utf8"), signature, pubkey);
  if (typeof manifest.version === "string" && manifest.version && !versionNewer(manifest.version, env.currentVersion())) {
    throw new Error(
      `the signed update manifest is for version ${manifest.version}, which is not newer than ${env.currentVersion()}.`,
    );
  }
  const digest = manifestSha256(manifest, assetName);
  if (!digest) throw new Error(`the signed update manifest has no SHA-256 for ${assetName}`);
  if (!isSha256Hex(digest)) {
    throw new Error(`the signed update manifest's SHA-256 for ${assetName} is not a 64-digit hex digest`);
  }
  return digest.trim();
}

// ---- network & download ---------------------------------------------------------------------------------------- //

export async function defaultFetchText(url: string): Promise<string> {
  const response = await fetch(url, {
    headers: { Accept: "application/vnd.github+json", "User-Agent": "FreeHand-rs-Desktop" },
    signal: AbortSignal.timeout(20_000),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return await response.text();
}

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

function removeFile(file: string): void {
  try {
    fs.unlinkSync(file);
  } catch {
    /* already gone */
  }
}

function normalizeFeed(raw: unknown): Feed | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const object = raw as Record<string, unknown>;
  return {
    version: typeof object.version === "string" ? object.version : "",
    url: typeof object.url === "string" ? object.url : "",
    notes: typeof object.notes === "string" ? object.notes : "",
    sha256: typeof object.sha256 === "string" ? object.sha256 : "",
    size: typeof object.size === "number" ? object.size : 0,
    ...(typeof object.manifest_url === "string" && object.manifest_url ? { manifest_url: object.manifest_url } : {}),
    ...(typeof object.manifest_sig_url === "string" && object.manifest_sig_url
      ? { manifest_sig_url: object.manifest_sig_url }
      : {}),
  };
}

let lastFeed: Feed | null = null;
/// The update the main process itself last reported as available (`checkedUpdates`). `installUpdate` only installs
/// this URL; a caller-supplied URL (IPC, renderer script) is never trusted on its own.
export interface CheckedUpdate {
  url: string;
  sha256: string;
  version: string;
}
let checkedUpdate: CheckedUpdate | null = null;

export function lastCheckedUpdate(): CheckedUpdate | null {
  return checkedUpdate;
}

/// 本地 feed 覆盖（`FREEHAND_UPDATE_FEED` / `$FREEHAND_HOME/update-feed.json`）只在开发模式生效；
/// 打包版（devMode=false）一律走 GitHub 最新 release，防止本机低权限进程把更新指向旧安装包（IT-2）。
export async function updateFeed(
  env: Pick<UpdateEnv, "home" | "fetchText" | "fetchJson" | "devMode">,
): Promise<Feed | null> {
  const fetchText = env.fetchText ?? defaultFetchText;
  const fetchJson = env.fetchJson ?? (async (url: string) => JSON.parse(await fetchText(url)));
  const allowLocal = env.devMode === true;
  const override = allowLocal ? process.env.FREEHAND_UPDATE_FEED?.trim() : undefined;
  let raw: string | null = null;
  if (override) {
    if (/^https?:\/\//.test(override)) {
      try {
        raw = await fetchText(override);
      } catch {
        return null;
      }
    } else {
      try {
        raw = fs.readFileSync(override, "utf8");
      } catch {
        return null;
      }
    }
  } else {
    const local = path.join(env.home(), "update-feed.json");
    if (allowLocal && fs.existsSync(local)) {
      try {
        raw = fs.readFileSync(local, "utf8");
      } catch {
        return null;
      }
    } else {
      try {
        const feed = feedFromGithubRelease(await fetchJson(`https://api.github.com/repos/${REPO}/releases/latest`));
        return feed && feedMatchesVersion(feed) ? feed : null;
      } catch {
        return null;
      }
    }
  }
  try {
    const feed = normalizeFeed(JSON.parse(raw));
    return feed && feedMatchesVersion(feed) ? feed : null;
  } catch {
    return null;
  }
}


export async function checkedUpdates(env: UpdateEnv): Promise<CheckResult> {
  const current = env.currentVersion();
  const feed = await updateFeed(env);
  if (feed) lastFeed = feed;
  const latest = feed?.version || current;
  const available = versionNewer(latest, current);
  const signed = Boolean(feed?.manifest_url && feed?.manifest_sig_url);
  checkedUpdate =
    available && feed && feed.url && isReleaseAssetUrl(feed.url)
      ? { url: feed.url, sha256: feed.sha256 || "", version: latest }
      : null;
  return {
    available,
    version: current,
    latest,
    url: feed?.url ?? "",
    notes: feed?.notes ?? "",
    sha256: feed?.sha256 ?? "",
    signed,
    message: available
      ? `FreeHand-rs ${latest} is available.${signed ? "" : " This update is unsigned (no signed manifest); it will be installed only after your confirmation."}`
      : "You are on the latest version.",
  };
}

/// Absolute path to a Windows system program under `%SystemRoot%\System32`, falling back to the bare name when the
/// environment does not name a real file (or off Windows). Spawning by absolute path keeps a directory earlier on
/// `PATH` from choosing which `curl` / `powershell.exe` the updater runs.
export function systemExecutable(kind: "curl" | "powershell"): string {
  const relative =
    kind === "curl" ? ["System32", "curl.exe"] : ["System32", "WindowsPowerShell", "v1.0", "powershell.exe"];
  const fallback = kind === "curl" ? "curl" : "powershell.exe";
  const root = process.env.SystemRoot || process.env.windir;
  if (!root) return fallback;
  const candidate = path.join(root, ...relative);
  try {
    if (fs.statSync(candidate).isFile()) return candidate;
  } catch {
    /* fall back to the bare name */
  }
  return fallback;
}

/// Download `url` into `file`, resuming and retrying until it finishes. curl resumes from a partial file and the
/// child is watched here: 20 seconds without growth kills it and the next attempt resumes.
export async function downloadInstaller(
  url: string,
  file: string,
  expectedSize: number | null,
  stallMs = 20_000,
): Promise<void> {
  const size = (): number => {
    try {
      return fs.statSync(file).size;
    } catch {
      return 0;
    }
  };
  let lastError = "";
  for (let attempt = 1; attempt <= 40; attempt++) {
    if (expectedSize && expectedSize > 0 && size() >= expectedSize) return;
    const proxy = downloadProxy();
    const child = spawn(
      systemExecutable("curl"),
      [
        "-L", "--fail", "--silent", "--show-error", "--connect-timeout", "10", "--max-time", "300", "--speed-limit",
        "4096", "--speed-time", "20", "-C", "-", "-w", "%{http_code}", "-o", file, url,
      ],
      {
        stdio: ["ignore", "pipe", "pipe"],
        windowsHide: true,
        env: proxy
          ? { ...process.env, HTTPS_PROXY: proxy, https_proxy: proxy, HTTP_PROXY: proxy, http_proxy: proxy, ALL_PROXY: proxy, all_proxy: proxy }
          : process.env,
      },
    );
    let stdout = "";
    let stderr = "";
    child.stdout?.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    child.stderr?.on("data", (chunk: Buffer) => {
      stderr = (stderr + chunk.toString()).slice(-4000);
    });
    let exitCode: number | null | undefined;
    const finished = new Promise<void>((resolve) => {
      const done = (code: number | null): void => {
        if (exitCode === undefined) exitCode = code;
        resolve();
      };
      child.once("exit", done);
      child.once("error", (error) => {
        lastError = error.message;
        done(-1);
      });
    });
    let seen = size();
    let grewAt = Date.now();
    let stalled = false;
    while (exitCode === undefined) {
      await sleep(250);
      const now = size();
      if (now > seen) {
        seen = now;
        grewAt = Date.now();
      }
      if (expectedSize && expectedSize > 0 && now >= expectedSize) {
        try {
          child.kill();
        } catch {
          /* already gone */
        }
        await finished;
        return;
      }
      if (Date.now() - grewAt >= stallMs) {
        if (exitCode === undefined) {
          stalled = true;
          try {
            child.kill();
          } catch {
            /* already gone */
          }
        }
        break;
      }
    }
    await finished;
    const now = size();
    if (expectedSize && expectedSize > 0 && now >= expectedSize) return;
    const http = stdout.trim();
    const refused = http === "416" || exitCode === 33 || /416|byte ranges/i.test(stderr);
    if (refused) {
      removeFile(file);
      lastError = "the server refused to resume the download; restarting from the beginning";
      if (attempt < 40) await sleep(500);
      continue;
    }
    if (exitCode === 0) return;
    if (exitCode === 6 || exitCode === 7 || (exitCode === 28 && size() === 0)) { lastError = `curl exited with ${exitCode}: ${stderr.trim()}`; if (attempt >= 3) break; }
    if (stalled) {
      lastError = `download made no progress for 20s${stderr.trim() ? `: ${stderr.trim()}` : ""}`;
    } else if (exitCode !== undefined && exitCode !== -1) {
      lastError = `curl exited with ${exitCode}${stderr.trim() ? `: ${stderr.trim()}` : ""}`;
    } else {
      lastError = stderr.trim() || lastError || "curl could not start";
    }
    if (attempt < 40) await sleep(2000);
  }
  throw new Error(`the installer could not be downloaded (${lastError})`);
}

export function cleanupStaleUpdates(dir: string, keep: string | null): void {
  let entries: fs.Dirent[];
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    const file = path.join(dir, entry.name);
    if (entry.isFile() && file !== keep) removeFile(file);
  }
}

function spawnDefaultInstaller(file: string): ChildProcess {
  if (process.platform === "win32") {
    // The all-users NSIS installer requests administrator elevation. CreateProcess (`spawn(file)`) fails with
    // ERROR_ELEVATION_REQUIRED (740) instead of showing UAC, so start it through ShellExecute (`Start-Process -Verb
    // RunAs`). `/S` makes it a silent upgrade: no wizard and no "卸载旧版/覆盖安装" dialog; the installer relaunches
    // the shell when it finishes (`.onInstSuccess`). Cancelling UAC makes PowerShell exit with 1223 within the
    // grace window, which keeps the pending update.
    const quoted = file.replace(/'/g, "''");
    return spawn(
      systemExecutable("powershell"),
      [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `try { Start-Process -FilePath '${quoted}' -Verb RunAs -ArgumentList '/S' -ErrorAction Stop } catch { exit 1223 }`,
      ],
      { stdio: "ignore", windowsHide: true },
    );
  }
  return spawn(file, [], { stdio: "ignore", windowsHide: true });
}

function removeDir(dir: string): void {
  try {
    // 0.2.2.5: on Windows a directory just written (or briefly held by AV/indexing) can refuse removal for a few
    // milliseconds; retry inside Node's own rm instead of leaving the stale download behind (and failing cleanup).
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  } catch {
    /* already gone */
  }
}

/// Private per-download directory (unpredictable name, created by mkdtemp). Downloads never go to a guessable file
/// name under the shared temp directory; kept until the installer takes over, swept on the next launch.
export function createUpdateTempDir(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), "freehand-update-"));
}

/// Classify a directory entry in the shared temp directory for [`cleanupTempDownloads`]: only real (non-symlink,
/// non-junction) `freehand-update-*` directories and old-layout regular files are removed. Junctions and symlinks
/// are skipped so a local process cannot plant a link to someone else's directory tree and have cleanup delete it.
export function safeTempCleanupTarget(tmpDir: string, name: string): "dir" | "file" | null {
  if (!name.startsWith("freehand-update-")) return null;
  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(path.join(tmpDir, name));
  } catch {
    return null;
  }
  if (stat.isSymbolicLink()) return null;
  if (stat.isDirectory()) {
    // 0.2.2.5: some Windows environments report a junction as a plain directory from lstat. Resolve both sides
    // and refuse anything that resolves outside its own expected path (that is a link/junction, never swept).
    try {
      const realParent = fs.realpathSync.native(tmpDir);
      const realChild = fs.realpathSync.native(path.join(tmpDir, name));
      if (realChild.toLowerCase() !== path.join(realParent, name).toLowerCase()) return null;
    } catch {
      return null;
    }
    return "dir";
  }
  if (stat.isFile() && /^freehand-update-\d+-.+/.test(name)) return "file";
  return null;
}

/// Remove private update download directories left by a previous launch (successful or cancelled installs).
export function cleanupTempDownloads(): void {
  const tmp = os.tmpdir();
  let names: string[];
  try {
    names = fs.readdirSync(tmp);
  } catch {
    return;
  }
  for (const name of names) {
    const kind = safeTempCleanupTarget(tmp, name);
    if (kind === "dir") removeDir(path.join(tmp, name));
    else if (kind === "file") removeFile(path.join(tmp, name)); // earlier layout: guessable file directly in tmp
  }
}

const INSTALLER_GRACE_MS = 2500;

async function stopLocalService(env: UpdateEnv): Promise<void> {
  if (!env.stopService) return;
  try {
    await env.stopService();
    env.log("update: local service stopped before installation");
  } catch (error) {
    env.log(`update: local service stop reported: ${error instanceof Error ? error.message : String(error)}`);
  }
}

/// Launch the installer (UAC prompt / GUI) and exit the shell so it can replace the binaries. The pending update is
/// **not** cleared here: only a later launch reporting the new version clears it, so cancelling UAC or the installer
/// keeps the verified download for a retry.
async function launchInstaller(
  env: UpdateEnv,
  installer: string,
  cleanupOnFailure?: () => void,
): Promise<InstallResult> {
  await stopLocalService(env);
  let child: ChildProcess;
  try {
    child = (env.spawnInstaller ?? spawnDefaultInstaller)(installer);
  } catch (error) {
    cleanupOnFailure?.();
    env.log(`update: installer could not start: ${error instanceof Error ? error.message : String(error)}`);
    return { ok: false, error: `the installer could not start: ${error instanceof Error ? error.message : String(error)}` };
  }
  let spawnError: Error | null = null;
  child.once("error", (error) => {
    spawnError = error;
  });
  const deadline = Date.now() + (env.installerGraceMs ?? INSTALLER_GRACE_MS);
  while (Date.now() < deadline && !spawnError && child.exitCode === null && child.signalCode === null) {
    await sleep(100);
  }
  if (spawnError) {
    cleanupOnFailure?.();
    const message = (spawnError as Error).message;
    env.log(`update: installer could not start: ${message}`);
    return { ok: false, error: `the installer could not start: ${message}` };
  }
  if (child.exitCode !== null && child.exitCode !== 0) {
    cleanupOnFailure?.();
    env.log(`update: installer exited immediately with ${child.exitCode}`);
    return {
      ok: false,
      error: `the installer exited immediately with ${child.exitCode} (UAC cancelled or installer refused)`,
    };
  }
  env.log("update: installer launched; exiting so it can replace the binaries");
  const exit = env.exit ?? ((code: number) => process.exit(code));
  setTimeout(() => exit(0), 300);
  return { ok: true };
}

function isSha256Hex(value: string | null | undefined): value is string {
  return typeof value === "string" && /^[0-9a-fA-F]{64}$/.test(value.trim());
}

/// Install the update `checkedUpdates` reported (the URL is held by the main process; IPC cannot supply its own).
/// A remote installer is only run when a SHA-256 is available from the signed manifest or the release feed.
export async function installUpdate(env: UpdateEnv, url?: string | null): Promise<InstallResult> {
  const requested = typeof url === "string" && url ? url : checkedUpdate?.url ?? "";
  env.log(`update: install requested for ${requested}`);
  if (!requested) {
    return { ok: false, error: "Check for updates first; the shell installs only an update it has already found." };
  }
  const explicit = process.env.FREEHAND_ALLOW_UNSIGNED_UPDATE === "1" && env.devMode === true;
  const remote = /^https?:\/\//.test(requested);
  if (!explicit && remote && !isReleaseAssetUrl(requested)) {
    return {
      ok: false,
      error:
        "Automatic installation is only allowed for this project's GitHub release assets. Download the installer from the release page and run it yourself.",
    };
  }
  if (remote && (!checkedUpdate || checkedUpdate.url !== requested)) {
    return { ok: false, error: "The shell has no checked update for that URL; check for updates first." };
  }
  let installer: string;
  let cleanupOnFailure: (() => void) | undefined;
  if (remote) {
    let feed: Feed | null = lastFeed && lastFeed.url === requested ? lastFeed : null;
    if (!feed) {
      const current = await updateFeed(env);
      feed = current && current.url === requested ? current : null;
    }
    const assetName = safeAssetFileName(requested);
    let signed: string | null = null;
    // A feed that names either half of the signed manifest is trusted only through that manifest: when the
    // manifest digest is missing or malformed the install is refused, never downgraded to the unsigned feed digest.
    const declaresSigned = Boolean(feed?.manifest_url || feed?.manifest_sig_url);
    if (declaresSigned) {
      if (!feed?.manifest_url || !feed?.manifest_sig_url) {
        env.log("update: the feed names an incomplete signed manifest; refusing to install");
        return {
          ok: false,
          error: "The update feed names an incomplete signed update manifest; it was not downloaded or installed.",
        };
      }
      try {
        signed = await verifiedUpdateDigest(env, feed, assetName);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        env.log(`update: ${message}`);
        return { ok: false, error: message };
      }
      if (!isSha256Hex(signed)) {
        env.log("update: the signed manifest digest is not a 64-digit hex SHA-256; refusing to install");
        return {
          ok: false,
          error:
            "The signed update manifest did not provide a valid SHA-256 for this installer; it was not downloaded or installed.",
        };
      }
    }
    const expected = declaresSigned
      ? isSha256Hex(signed)
        ? signed.trim()
        : null
      : [feed?.sha256, checkedUpdate?.sha256].find(isSha256Hex)?.trim() ?? null;
    if (!expected) {
      env.log("update: no SHA-256 from the signed manifest or release feed; refusing to install");
      return {
        ok: false,
        error:
          "No verified SHA-256 is available for this update (neither a signed manifest nor the release feed digest); it was not downloaded or installed.",
      };
    }
    if (feed && !feedMatchesVersion(feed)) {
      env.log("update: feed version does not match its release tag; refusing to install");
      return { ok: false, error: "The update feed version does not match its release tag; refusing to install." };
    }
    if (feed && !versionNewer(feed.version, env.currentVersion())) {
      env.log("update: feed version is not newer than the installed version; refusing to install");
      return { ok: false, error: "The update feed is not newer than the installed version; refusing to install." };
    }
    if (!signed) {
      const lang = env.lang();
      const version = feed?.version || checkedUpdate?.version || "";
      const answer = await env.showMessage({
        type: "warning",
        title: lang === "zh" ? "未签名更新" : "Unsigned update",
        message:
          lang === "zh"
            ? `FreeHand-rs ${version} 没有签名清单，只按发布资产 SHA-256 校验。\n\n仍要下载并安装这个未签名更新吗？`
            : `FreeHand-rs ${version} has no signed manifest and is verified only by the release asset's SHA-256.\n\nDownload and install this unsigned update anyway?`,
        buttons: [lang === "zh" ? "安装未签名更新" : "Install unsigned update", lang === "zh" ? "取消" : "Cancel"],
        defaultId: 1,
        cancelId: 1,
      });
      if (answer.response !== 0) {
        env.log("update: unsigned update declined");
        return { ok: false, error: "Unsigned update declined; the installer was not downloaded." };
      }
    }
    const dir = createUpdateTempDir();
    const file = path.join(dir, assetName);
    try {
      await (env.download ?? downloadInstaller)(requested, file, feed?.size || null);
    } catch (error) {
      removeDir(dir);
      const message = error instanceof Error ? error.message : String(error);
      env.log(`update: download failed: ${message}`);
      return { ok: false, error: message };
    }
    env.log("update: installer downloaded");
    let actual = "";
    try {
      actual = await sha256FileHex(file);
    } catch {
      actual = "";
    }
    if (actual.toLowerCase() !== expected.toLowerCase()) {
      removeDir(dir);
      env.log("update: downloaded installer failed the SHA-256 check; discarded");
      return {
        ok: false,
        error: "The downloaded installer does not match the expected SHA-256; it was discarded and not run.",
      };
    }
    installer = file;
    cleanupOnFailure = () => removeDir(dir);
  } else {
    if (!explicit) {
      env.log("update: local installer refused without FREEHAND_ALLOW_UNSIGNED_UPDATE=1 in development mode");
      return {
        ok: false,
        error:
          "A local installer is unsigned; set FREEHAND_ALLOW_UNSIGNED_UPDATE=1 in a development build to install it anyway.",
      };
    }
    if (!installerPathAllowed(requested, env.home(), os.tmpdir())) {
      return {
        ok: false,
        error:
          "A local installer must be a .exe/.msi/.dmg/.pkg/.deb/.AppImage file inside the FreeHand-rs home or the temporary directory.",
      };
    }
    installer = requested;
  }
  return await launchInstaller(env, installer, cleanupOnFailure);
}

// ---- background update (IT-1) ---------------------------------------------------------------------------------- //

async function pendingUsable(env: UpdateEnv, pending: PendingUpdate): Promise<boolean> {
  if (!installerPathAllowed(pending.path, env.home(), os.tmpdir())) return false;
  try {
    return (await sha256FileHex(pending.path)).toLowerCase() === pending.sha256.toLowerCase();
  } catch {
    return false;
  }
}

export function updateAvailableDialog(lang: "zh" | "en", version: string): { title: string; message: string } {
  return lang === "zh"
    ? {
        title: "FreeHand-rs 更新可用",
        message: `发现新版本 FreeHand-rs ${version}。\n\n是否现在后台下载？下载完成后会提示重启安装。`,
      }
    : {
        title: "FreeHand-rs update available",
        message: `FreeHand-rs ${version} is available.\n\nDownload it in the background now? You will be asked before restarting to install.`,
      };
}

export function updateReadyDialog(lang: "zh" | "en", version: string): { title: string; message: string } {
  return lang === "zh"
    ? {
        title: "FreeHand-rs 更新已就绪",
        message: `FreeHand-rs ${version} 已下载并通过校验。\n\n现在重启并安装吗？`,
      }
    : {
        title: "FreeHand-rs update ready",
        message: `FreeHand-rs ${version} has been downloaded and verified.\n\nRestart and install it now?`,
      };
}

export async function backgroundDownload(env: UpdateEnv, feed: Feed): Promise<PendingUpdate> {
  if (!(feed.manifest_url && feed.manifest_sig_url)) {
    throw new Error("unsigned updates are never downloaded automatically; install them manually after confirmation");
  }
  const assetName = safeAssetFileName(feed.url);
  // A signed manifest is preferred; without one, fall back to the GitHub release asset digest (docs/18 L-102).
  const signed = feed.manifest_url && feed.manifest_sig_url ? await verifiedUpdateDigest(env, feed, assetName) : null;
  const digest = signed ?? (isSha256Hex(feed.sha256) ? feed.sha256.trim() : null);
  if (!digest) throw new Error("the feed carries neither a signed update manifest nor a release SHA-256");
  const dir = path.join(env.home(), "updates");
  fs.mkdirSync(dir, { recursive: true });
  cleanupStaleUpdates(dir, null);
  const file = path.join(dir, `update-${feed.version.replace(/\./g, "_")}-${assetName}`);
  try {
    await (env.download ?? downloadInstaller)(feed.url, file, feed.size || null);
  } catch (error) {
    removeFile(file);
    throw new Error(`background download failed: ${error instanceof Error ? error.message : String(error)}`);
  }
  const actual = await sha256FileHex(file);
  if (actual.toLowerCase() !== digest.toLowerCase()) {
    removeFile(file);
    throw new Error("background download failed the SHA-256 check; discarded");
  }
  return { version: feed.version, path: file, sha256: digest };
}

export async function installPendingUpdate(env: UpdateEnv, pending: PendingUpdate): Promise<InstallResult> {
  if (!(await pendingUsable(env, pending))) {
    env.clearPending();
    removeFile(pending.path);
    env.log("update: pending installer failed its path or SHA-256 check; discarded");
    return { ok: false, error: "The downloaded update failed verification and was discarded." };
  }
  // Log the install request as well, and run a verified copy from a private temporary directory so the installer can
  // clear the `updates` folder (and the original download) while replacing the app.
  env.log(`update: installing pending update ${pending.version}`);
  const dir = createUpdateTempDir();
  const copy = path.join(dir, path.basename(pending.path));
  try {
    fs.copyFileSync(pending.path, copy);
    const copied = await sha256FileHex(copy);
    if (copied.toLowerCase() !== pending.sha256.toLowerCase()) {
      throw new Error("the staged installer failed its SHA-256 check");
    }
  } catch (error) {
    removeDir(dir);
    env.log(`update: staging the pending installer failed: ${error instanceof Error ? error.message : String(error)}`);
    return { ok: false, error: "The downloaded update could not be staged for installation." };
  }
  // Do not clear pending here: only a later launch that reports the new version clears it, so cancelling UAC or the
  // installer keeps the verified download for a retry.
  return await launchInstaller(env, copy, () => removeDir(dir));
}

export async function promptRestartForPending(env: UpdateEnv, pending: PendingUpdate): Promise<void> {
  const lang = env.lang();
  const dialog = updateReadyDialog(lang, pending.version);
  const answer = await env.showMessage({
    type: "info",
    title: dialog.title,
    message: dialog.message,
    buttons: [lang === "zh" ? "重启并安装" : "Restart and install", lang === "zh" ? "稍后" : "Later"],
    defaultId: 0,
    cancelId: 1,
  });
  if (answer.response !== 0) {
    env.log("update: restart postponed");
    return;
  }
  const result = await installPendingUpdate(env, pending);
  if (!result.ok) {
    await env.showMessage({
      type: "error",
      title: lang === "zh" ? "FreeHand-rs 更新" : "FreeHand-rs update",
      message: result.error || "The update could not be installed.",
    });
  }
}

/// The silent startup check. Offers a restart for an already verified pending installer, otherwise checks once when
/// automatic checks are enabled and the feed has a newer signed release.
export async function autoCheckOnStartup(env: UpdateEnv): Promise<void> {
  const state = env.readState();
  const pending = pendingFromState(state);
  if (pending) {
    if (!versionNewer(pending.version, env.currentVersion())) {
      // The installer finished: this launch already reports the pending version (or newer). Clear it now.
      env.clearPending();
      removeFile(pending.path);
      env.log(`update: pending install of ${pending.version} completed; cleared`);
    } else if (await pendingUsable(env, pending)) {
      await promptRestartForPending(env, pending);
      return;
    } else {
      env.clearPending();
      removeFile(pending.path);
      env.log("update: discarded an unusable pending installer");
    }
  }
  if (!autoCheckEnabled(state)) {
    env.log("update: automatic checks are disabled; no request made");
    return;
  }
  const feed = await updateFeed(env);
  if (!feed) {
    env.log("update: automatic check found no feed (offline or no release asset)");
    return;
  }
  lastFeed = feed;
  const decision = autoUpdateDecision(state, feed, env.currentVersion());
  if (decision !== "ready") {
    env.log(`update: automatic check skipped (${decision})`);
    return;
  }
  const lang = env.lang();
  const dialog = updateAvailableDialog(lang, feed.version);
  const answer = await env.showMessage({
    type: "info",
    title: dialog.title,
    message: dialog.message,
    buttons: [lang === "zh" ? "下载" : "Download", lang === "zh" ? "稍后" : "Later"],
    defaultId: 0,
    cancelId: 1,
  });
  if (answer.response !== 0) {
    env.log("update: background download postponed");
    return;
  }
  try {
    const next = await backgroundDownload(env, feed);
    env.savePending(next);
    env.log("update: background download verified; offering restart");
    await promptRestartForPending(env, next);
  } catch (error) {
    env.log(`update: ${error instanceof Error ? error.message : String(error)}`);
  }
}
