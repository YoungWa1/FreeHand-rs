// Background update staging (upstream 0.2.1 `background-updates.js`): installed previews look for a newer release
// shortly after launch, download the matching installer into a private cache, verify its byte count and SHA-256
// against the release feed (a signed manifest when present, otherwise the GitHub release asset digest), and install
// it on an idle quit. A running task, open terminal, failed draft save or refused shutdown defers installation; the
// verified file stays in the cache and is checked again on the next launch.
import { spawn, type ChildProcess } from "node:child_process";
import crypto from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as path from "node:path";
import {
  downloadInstaller,
  feedMatchesVersion,
  isReleaseAssetUrl,
  systemExecutable,
  versionNewer,
  type Feed,
} from "./updates";

export const WINDOWS_SETUP_NAME = "FreeHand-rs-Setup.exe";
export const windowsSetup = (directory: string): string => path.join(directory, WINDOWS_SETUP_NAME);

export interface BackgroundAsset {
  name: string;
  url: string;
  /// `sha256:<64 hex>`: the exact GitHub release asset digest or the signed manifest's digest.
  digest: string;
  size: number;
}

export interface BackgroundOptions {
  /// Private cache directory (the app's userData/updates).
  directory: string;
  platform: NodeJS.Platform;
  arch: string;
  packageType?: string;
  currentVersion: string;
  enabled: () => boolean;
  callService: (route: string, body?: unknown) => Promise<unknown>;
  saveDrafts: () => Promise<void>;
  /// macOS: ask whether to reveal the downloaded disk image; resolves true for "Show in Finder".
  showMac?: (version: string) => Promise<boolean>;
  reveal?: (file: string) => void;
  /// Latest release feed (desktop/src/updates.ts `updateFeed`).
  feed: () => Promise<Feed | null>;
  /// Verify a signed update manifest and return its SHA-256 for the asset (updates.ts `verifiedUpdateDigest`).
  verifySigned?: (feed: Feed, assetName: string) => Promise<string | null>;
  download?: (url: string, file: string, expectedSize: number | null) => Promise<void>;
  /// Linux: install a deb/rpm/AppImage (defaults to `installPackage`).
  install?: (file: string, packageType: string, asset: BackgroundAsset) => Promise<void>;
  /// Windows: start the installer; defaults to an elevated silent `/S --updated` launch.
  launch?: (file: string, args: string[], options: { detached: boolean; stdio: "ignore" }) => ChildProcess;
  log?: (message: string) => void;
}

export interface Background {
  check(): Promise<void>;
  ready(): boolean;
  apply(options?: { serviceStopped?: boolean }): Promise<void>;
  showDownloaded(): Promise<boolean>;
  clear(): void;
}

export async function verifiedFile(file: string, asset: Pick<BackgroundAsset, "digest" | "size">): Promise<boolean> {
  try {
    const stat = await fsp.lstat(file);
    if (!stat.isFile() || stat.size !== asset.size) return false;
    const hash = crypto.createHash("sha256");
    for await (const chunk of fs.createReadStream(file)) hash.update(chunk);
    return `sha256:${hash.digest("hex")}` === asset.digest;
  } catch {
    return false;
  }
}

/// The Windows installer requires elevation (`RequestExecutionLevel admin`). Spawn through ShellExecute so UAC is
/// shown, silently (`/S`, `--updated` is accepted and ignored by this project's NSIS script which relaunches the shell
/// on success). A cancelled UAC prompt exits 1223 and leaves the cached installer for the next launch.
function defaultWindowsLaunch(
  file: string,
  args: string[],
  _options: { detached: boolean; stdio: "ignore" },
): ChildProcess {
  const quoted = file.replace(/'/g, "''");
  const list = args.map((arg) => `'${arg.replace(/'/g, "''")}'`).join(",");
  return spawn(
    systemExecutable("powershell"),
    [
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-Command",
      `try { Start-Process -FilePath '${quoted}' -Verb RunAs -ArgumentList ${list} -ErrorAction Stop } catch { exit 1223 }`,
    ],
    { stdio: "ignore", windowsHide: true },
  );
}

async function installWindows(
  directory: string,
  asset: BackgroundAsset,
  launch: BackgroundOptions["launch"],
): Promise<void> {
  const file = windowsSetup(directory);
  if (!(await verifiedFile(file, asset))) return;
  const run = launch ?? defaultWindowsLaunch;
  const setup = run(file, ["/S", "--updated"], { detached: true, stdio: "ignore" });
  await once(setup, "spawn");
  setup.unref();
}

/// Linux: AppImage is replaced at its current path atomically; deb/rpm install through the system package manager
/// and authorization prompt. Never disables signature checks.
export async function installPackage(
  file: string,
  packageType: string | undefined,
  asset: BackgroundAsset,
  appImage: string | undefined = process.env.APPIMAGE,
): Promise<void> {
  if (packageType === "AppImage") {
    if (!appImage || !path.isAbsolute(appImage) || !(await fsp.lstat(appImage)).isFile()) {
      throw new Error("No installed AppImage");
    }
    // A cache on another filesystem must not turn replacement into an unlink followed by a partial copy.
    const temp = await fsp.mkdtemp(path.join(path.dirname(appImage), ".freehand-"));
    try {
      const copy = path.join(temp, "new.AppImage");
      await fsp.copyFile(file, copy);
      if (!(await verifiedFile(copy, asset))) throw new Error("AppImage copy failed verification");
      await fsp.chmod(copy, 0o755);
      await fsp.rename(copy, appImage);
    } finally {
      await fsp.rm(temp, { recursive: true, force: true });
    }
  } else {
    // Use system authorization, with normal package signature policy. Do not disable GPG checks for RPMs.
    const args =
      packageType === "deb"
        ? ["/usr/bin/apt-get", "-y", "--no-remove", "install", file]
        : ["/usr/bin/dnf", "-y", "upgrade", file];
    // Never kill a package manager mid-transaction because of an output limit or a timer.
    const manager = spawn("/usr/bin/pkexec", args, { stdio: "ignore" });
    const [code] = (await once(manager, "exit")) as [number | null];
    if (code !== 0) throw new Error("Package installation refused");
  }
}

export function createBackground(options: BackgroundOptions): Background {
  const {
    directory,
    platform,
    arch,
    packageType,
    currentVersion,
    enabled,
    callService,
    saveDrafts,
    showMac,
    reveal,
    feed: readFeed,
    verifySigned,
    download = downloadInstaller,
    install = (file, type, asset) => installPackage(file, type, asset),
    launch,
    log,
  } = options;
  let pending: Promise<void> | null = null;
  let queued: { file: string; asset: BackgroundAsset } | null = null;
  let diskImage: { file: string; asset: BackgroundAsset } | null = null;

  async function stage(): Promise<void> {
    if (!enabled() || (platform === "linux" && !["AppImage", "deb", "rpm"].includes(packageType ?? ""))) return;
    if (platform === "win32" && arch !== "x64") return;
    if (platform === "linux" && arch !== "x64") return;
    if (platform === "darwin" && !["arm64", "x64"].includes(arch)) return;
    const release = await readFeed();
    if (!release || !enabled()) return;
    if (!release.version || !versionNewer(release.version, currentVersion)) return;
    if (!feedMatchesVersion(release) || !isReleaseAssetUrl(release.url)) return;
    let assetName = "";
    try {
      assetName = decodeURIComponent(release.url.split("/").at(-1) ?? "");
    } catch {
      return;
    }
    if (!assetName || assetName === "." || assetName === ".." || assetName !== path.basename(assetName)) return;
    let expected = release.sha256?.trim() ?? "";
    // A feed that names either half of the signed manifest is trusted only through that manifest; a missing or
    // malformed signed digest refuses the update instead of falling back to the unsigned release digest.
    if (release.manifest_url || release.manifest_sig_url) {
      if (!release.manifest_url || !release.manifest_sig_url || !verifySigned) return;
      try {
        const signed = await verifySigned(release, assetName);
        if (!signed || !/^[0-9a-fA-F]{64}$/.test(signed.trim())) return;
        expected = signed.trim();
      } catch (error) {
        log?.(`background update: signed manifest refused: ${error instanceof Error ? error.message : String(error)}`);
        return;
      }
    }
    if (!/^[0-9a-fA-F]{64}$/.test(expected)) return;
    const size = release.size;
    if (!Number.isSafeInteger(size) || size < 1 || size > 1024 ** 3) return;
    const asset: BackgroundAsset = { name: assetName, url: release.url, digest: `sha256:${expected.toLowerCase()}`, size };
    await fsp.mkdir(directory, { recursive: true, mode: 0o700 });
    const file = platform === "win32" ? windowsSetup(directory) : path.join(directory, assetName);
    // A quit during download can leave a partial file behind. This directory belongs to the single app instance.
    for (const old of await fsp.readdir(directory, { withFileTypes: true })) {
      if (old.isDirectory() && /^download-[a-zA-Z0-9]{6}$/.test(old.name)) {
        await fsp.rm(path.join(directory, old.name), { recursive: true, force: true });
      }
    }
    if (!(await verifiedFile(file, asset))) {
      const temp = await fsp.mkdtemp(path.join(directory, "download-"));
      try {
        const partial = path.join(temp, path.basename(file));
        await download(asset.url, partial, asset.size);
        if (!enabled() || !(await verifiedFile(partial, asset))) return;
        await fsp.rename(partial, file);
      } finally {
        await fsp.rm(temp, { recursive: true, force: true });
      }
    }
    if (!enabled()) return;
    // Keep only the latest verified installer in this private cache, never files in the user's Downloads folder.
    for (const old of await fsp.readdir(directory, { withFileTypes: true })) {
      if (
        old.isFile() &&
        old.name !== path.basename(file) &&
        /^(Freehand-|FreeHand-rs[-_]|freehand-rs[-_]|freehand-desktop[-_])/.test(old.name)
      ) {
        await fsp.unlink(path.join(directory, old.name)).catch(() => {});
      }
    }
    if (!enabled()) return;
    if (platform === "darwin") {
      diskImage = { file, asset };
      if (showMac && (await showMac(release.version))) await showDownloaded();
    } else {
      queued = { file, asset };
    }
  }

  async function showDownloaded(): Promise<boolean> {
    const image = diskImage;
    if (!image || !(await verifiedFile(image.file, image.asset))) return false;
    reveal?.(image.file);
    return true;
  }

  function check(): Promise<void> {
    if (!pending) {
      pending = stage()
        .catch(() => {})
        .finally(() => {
          pending = null;
        });
    }
    return pending;
  }

  function ready(): boolean {
    return Boolean(queued && enabled());
  }

  async function apply({ serviceStopped = false }: { serviceStopped?: boolean } = {}): Promise<void> {
    if (!ready() || !queued) return;
    const { file, asset } = queued;
    queued = null;
    try {
      if (!(await verifiedFile(file, asset))) return;
      if (!serviceStopped) {
        const health = (await callService("/api/ping")) as { busy?: boolean } | null;
        if (health?.busy !== false) return;
        await saveDrafts();
        const again = (await callService("/api/ping")) as { busy?: boolean } | null;
        if (!enabled() || again?.busy !== false) return;
        await callService("/api/shutdown", {});
      }
      if (platform === "win32") await installWindows(directory, asset, launch);
      else await install(file, packageType ?? "", asset);
    } catch (error) {
      // Ordinary quit still succeeds. The next launch rechecks the release and verifies the cache.
      log?.(`background update: ${error instanceof Error ? error.message : String(error)}`);
    }
  }

  return {
    check,
    ready,
    apply,
    showDownloaded,
    clear: () => {
      queued = null;
      diskImage = null;
    },
  };
}
