// Upstream 0.2.1 desktop parity: background update staging downloads and verifies a newer release's installer
// (signed manifest when present, otherwise the 64-hex release asset digest), keeps it in a private cache, and
// installs it only on an idle quit.
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const background = require("../dist/background-updates.js");

const payload = Buffer.from("freehand-rs-installer-bytes");
const payloadSha = crypto.createHash("sha256").update(payload).digest("hex");
const feedUrl = (version = "0.2.1") =>
  `https://github.com/YoungWa1/FreeHand-rs/releases/download/v${version}/FreeHand-rs-${version}-x64-setup.exe`;
const baseFeed = (overrides = {}) => ({
  version: "0.2.1",
  url: feedUrl(),
  notes: "",
  sha256: payloadSha,
  size: payload.length,
  source: "github",
  ...overrides,
});

function fakeChild() {
  const child = new EventEmitter();
  child.unref = () => {
    child.unrefed = true;
  };
  queueMicrotask(() => child.emit("spawn"));
  return child;
}

function setup(overrides = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "fh-bg-updates-"));
  const calls = { ping: 0, shutdown: [], drafts: 0, downloads: [], launches: [], installs: [], logs: [], feeds: 0 };
  const feed = overrides.feed === undefined ? baseFeed(overrides.feedOverrides ?? {}) : overrides.feed;
  const options = {
    directory,
    platform: "win32",
    arch: "x64",
    packageType: "",
    currentVersion: "0.2.0.8",
    enabled: () => true,
    callService: async (route, body) => {
      if (route === "/api/ping") {
        calls.ping += 1;
        return { busy: false };
      }
      calls.shutdown.push(body);
      return { ok: true };
    },
    saveDrafts: async () => {
      calls.drafts += 1;
    },
    feed: async () => {
      calls.feeds += 1;
      return typeof feed === "function" ? await feed() : feed;
    },
    download: async (url, file, size) => {
      calls.downloads.push({ url, file, size });
      fs.writeFileSync(file, payload);
    },
    launch: (file, args, options) => {
      calls.launches.push({ file, args, options });
      return fakeChild();
    },
    install: async (file, type, asset) => {
      calls.installs.push({ file, type, asset });
    },
    reveal: (file) => {
      calls.revealed = file;
    },
    log: (line) => calls.logs.push(line),
    ...overrides.options,
  };
  const bg = background.createBackground(options);
  return { bg, calls, directory };
}

test("background: verifiedFile checks exact size and SHA-256", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fh-bg-verify-"));
  const file = path.join(dir, "installer.exe");
  fs.writeFileSync(file, payload);
  const asset = { digest: `sha256:${payloadSha}`, size: payload.length };
  assert.equal(await background.verifiedFile(file, asset), true);
  assert.equal(await background.verifiedFile(file, { ...asset, size: payload.length + 1 }), false);
  assert.equal(await background.verifiedFile(file, { ...asset, digest: `sha256:${"0".repeat(64)}` }), false);
  assert.equal(await background.verifiedFile(path.join(dir, "missing.exe"), asset), false);
  fs.rmSync(dir, { recursive: true, force: true });
});

test("background: a newer release is downloaded into the private cache and becomes ready on Windows", async () => {
  const { bg, calls, directory } = setup();
  // Leftovers from a crashed download and an older cached installer.
  fs.mkdirSync(path.join(directory, "download-abc123"), { recursive: true });
  fs.writeFileSync(path.join(directory, "download-abc123", "partial.exe"), "partial");
  fs.writeFileSync(path.join(directory, "FreeHand-rs-0.2.0.8-setup.exe"), "old");
  await bg.check();
  assert.equal(bg.ready(), true);
  assert.equal(calls.downloads.length, 1);
  assert.equal(calls.downloads[0].size, payload.length);
  const setupFile = path.join(directory, background.WINDOWS_SETUP_NAME);
  assert.equal(fs.readFileSync(setupFile, "utf8"), payload.toString());
  assert.equal(fs.existsSync(path.join(directory, "download-abc123")), false, "stale download dirs are removed");
  assert.equal(fs.existsSync(path.join(directory, "FreeHand-rs-0.2.0.8-setup.exe")), false, "older installers are removed");
  // A second check reuses the verified file without downloading again.
  await bg.check();
  assert.equal(calls.downloads.length, 1);
});

test("background: a cached file that fails verification is downloaded again; a bad download is never queued", async () => {
  const first = setup();
  const setupFile = path.join(first.directory, background.WINDOWS_SETUP_NAME);
  fs.writeFileSync(setupFile, "tampered");
  await first.bg.check();
  assert.equal(first.calls.downloads.length, 1, "tampered cache is replaced");
  assert.equal(first.bg.ready(), true);

  const bad = setup({
    options: {
      download: async (_url, file) => fs.writeFileSync(file, "wrong bytes"),
    },
  });
  await bad.bg.check();
  assert.equal(bad.bg.ready(), false);
  assert.equal(fs.existsSync(path.join(bad.directory, background.WINDOWS_SETUP_NAME)), false);
  const leftovers = fs.readdirSync(bad.directory);
  assert.deepEqual(leftovers, [], "partial download directories are removed");
});

test("background: unusable feeds are skipped without downloading", async () => {
  const cases = [
    { version: "0.2.0.8" }, // same version
    { version: "0.2.0.7" }, // older
    { version: "0.2.2", url: feedUrl("0.2.1") }, // feed version does not match release tag
    { sha256: "not-a-digest" },
    { sha256: "" },
    { size: 0 },
    { size: 2 ** 40 },
    { url: "https://example.test/FreeHand-rs-0.2.1-x64-setup.exe" },
  ];
  for (const feedOverrides of cases) {
    const { bg, calls } = setup({ feedOverrides });
    await bg.check();
    assert.equal(calls.downloads.length, 0, `no download for ${JSON.stringify(feedOverrides)}`);
    assert.equal(bg.ready(), false);
  }
  const mac = setup({ options: { platform: "darwin", arch: "ia32" } });
  await mac.bg.check();
  assert.equal(mac.calls.downloads.length, 0, "unsupported arch is skipped");

  const linux = setup({ options: { platform: "linux", arch: "x64", packageType: "" } });
  await linux.bg.check();
  assert.equal(linux.calls.downloads.length, 0, "unpacked Linux builds use manual downloads");

  const offline = setup({ feed: null });
  await offline.bg.check();
  assert.equal(offline.calls.downloads.length, 0);
  assert.equal(offline.bg.ready(), false);
});

test("background: a signed manifest digest is verified and preferred over the release digest", async () => {
  const signedPayload = Buffer.from("signed-installer-bytes");
  const signedSha = crypto.createHash("sha256").update(signedPayload).digest("hex");
  const { bg, calls } = setup({
    feedOverrides: {
      manifest_url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.2.1/update-manifest.json",
      manifest_sig_url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.2.1/update-manifest.json.sig",
      sha256: "a".repeat(64),
      size: signedPayload.length,
    },
    options: {
      verifySigned: async (_feed, assetName) => {
        assert.match(assetName, /^FreeHand-rs-0\.2\.1-x64-setup\.exe$/);
        return signedSha;
      },
      download: async (_url, file) => fs.writeFileSync(file, signedPayload),
    },
  });
  await bg.check();
  assert.equal(bg.ready(), true);

  const refused = setup({
    feedOverrides: { manifest_url: "https://example.test/m", manifest_sig_url: "https://example.test/s" },
    options: {
      verifySigned: async () => {
        throw new Error("signature mismatch");
      },
    },
  });
  await refused.bg.check();
  assert.equal(refused.calls.downloads.length, 0, "an invalid manifest stops the download");
  assert.equal(refused.bg.ready(), false);
});

test("background: a declared signed manifest that is malformed or half-named never falls back to the release digest", async () => {
  const malformed = setup({
    feedOverrides: { manifest_url: "https://example.test/m", manifest_sig_url: "https://example.test/s" },
    options: { verifySigned: async () => "not-a-digest" },
  });
  await malformed.bg.check();
  assert.equal(malformed.calls.downloads.length, 0, "a malformed signed digest refuses the update");
  assert.equal(malformed.bg.ready(), false);

  const half = setup({ feedOverrides: { manifest_url: "https://example.test/m" } });
  await half.bg.check();
  assert.equal(half.calls.downloads.length, 0, "a feed naming only half of the signed manifest is refused");
  assert.equal(half.bg.ready(), false);
});

test("background: apply waits for an idle service, saves drafts, stops it and installs silently", async () => {
  const { bg, calls, directory } = setup();
  await bg.check();
  assert.equal(bg.ready(), true);
  await bg.apply();
  assert.equal(bg.ready(), false, "the queued installer is consumed");
  assert.equal(calls.ping, 2);
  assert.equal(calls.drafts, 1);
  assert.deepEqual(calls.shutdown, [{}]);
  assert.equal(calls.launches.length, 1);
  assert.equal(calls.launches[0].file, path.join(directory, background.WINDOWS_SETUP_NAME));
  assert.deepEqual(calls.launches[0].args, ["/S", "--updated"]);
  assert.equal(calls.launches[0].options.detached, true);
  assert.equal(calls.launches[0].options.stdio, "ignore");
});

test("background: a busy service, failed draft save, second busy ping or tampered file defers installation", async () => {
  const busy = setup({
    options: {
      callService: async (route, body) => (route === "/api/ping" ? { busy: true } : { ok: true, body }),
    },
  });
  await busy.bg.check();
  await busy.bg.apply();
  assert.equal(busy.calls.drafts, 0);
  assert.equal(busy.calls.shutdown.length, 0);
  assert.equal(busy.calls.launches.length, 0);
  assert.equal(fs.existsSync(path.join(busy.directory, background.WINDOWS_SETUP_NAME)), true, "cache kept");

  const draftFail = setup({
    options: {
      saveDrafts: async () => {
        throw new Error("Draft save failed");
      },
    },
  });
  await draftFail.bg.check();
  await draftFail.bg.apply();
  assert.equal(draftFail.calls.shutdown.length, 0);
  assert.equal(draftFail.calls.launches.length, 0);
  assert.equal(draftFail.calls.logs.some((line) => line.includes("Draft save failed")), true);

  let ping = 0;
  const busyAgain = setup({
    options: {
      callService: async (route) => {
        if (route === "/api/ping") return { busy: ++ping > 1 };
        return { ok: true };
      },
    },
  });
  await busyAgain.bg.check();
  await busyAgain.bg.apply();
  assert.equal(busyAgain.calls.drafts, 1);
  assert.equal(busyAgain.calls.shutdown.length, 0);
  assert.equal(busyAgain.calls.launches.length, 0);

  const tampered = setup();
  await tampered.bg.check();
  fs.writeFileSync(path.join(tampered.directory, background.WINDOWS_SETUP_NAME), "tampered");
  await tampered.bg.apply();
  assert.equal(tampered.calls.ping, 0, "a tampered file is rejected before touching the service");
  assert.equal(tampered.calls.launches.length, 0);
});

test("background: a full quit that already stopped the service installs without stopping it twice", async () => {
  const { bg, calls } = setup();
  await bg.check();
  await bg.apply({ serviceStopped: true });
  assert.equal(calls.ping, 0);
  assert.equal(calls.drafts, 0);
  assert.equal(calls.shutdown.length, 0);
  assert.equal(calls.launches.length, 1);
});

test("background: macOS reveals the verified disk image and Linux installs its package format", async () => {
  const mac = setup({
    feedOverrides: { url: feedUrl().replace("x64-setup.exe", "arm64.dmg") },
    options: { platform: "darwin", arch: "arm64" },
  });
  let shownVersion = "";
  const macBg = background.createBackground({
    directory: mac.directory,
    platform: "darwin",
    arch: "arm64",
    currentVersion: "0.2.0.8",
    enabled: () => true,
    callService: async () => ({ busy: false }),
    saveDrafts: async () => {},
    feed: async () => baseFeed({ url: feedUrl().replace("x64-setup.exe", "arm64.dmg") }),
    download: async (_url, file) => fs.writeFileSync(file, payload),
    showMac: async (version) => {
      shownVersion = version;
      return true;
    },
    reveal: (file) => {
      mac.calls.revealed = file;
    },
  });
  await macBg.check();
  const diskImage = path.join(mac.directory, "FreeHand-rs-0.2.1-arm64.dmg");
  assert.equal(shownVersion, "0.2.1");
  assert.equal(mac.calls.revealed, diskImage);
  assert.equal(macBg.ready(), false, "macOS installs manually, never on quit");
  assert.equal(await macBg.showDownloaded(), true);
  fs.writeFileSync(diskImage, "tampered");
  assert.equal(await macBg.showDownloaded(), false);

  const linux = setup({ options: { platform: "linux", arch: "x64", packageType: "rpm" } });
  await linux.bg.check();
  assert.equal(linux.bg.ready(), true);
  await linux.bg.apply();
  assert.equal(linux.calls.installs.length, 1);
  assert.equal(linux.calls.installs[0].type, "rpm");
  assert.equal(linux.calls.launches.length, 0);

  await assert.rejects(() => background.installPackage("missing.rpm", "AppImage", { digest: "sha256:0", size: 1 }, ""), /No installed AppImage/);
});

test("background: clear drops a queued installer and disables readiness", async () => {
  let enabled = true;
  const { bg } = setup({ options: { enabled: () => enabled } });
  await bg.check();
  assert.equal(bg.ready(), true);
  enabled = false;
  assert.equal(bg.ready(), false);
  enabled = true;
  assert.equal(bg.ready(), true);
  bg.clear();
  assert.equal(bg.ready(), false);
});
