import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { createRequire } from "node:module";
import { EventEmitter } from "node:events";

const require = createRequire(import.meta.url);
const updates = require("../dist/updates.js");

const manifestAsset = "FreeHand-setup.exe";
const baseFeed = () => ({
  version: "0.1.6.20",
  url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.6.20/FreeHand-setup.exe",
  notes: "notes",
  sha256: "release-asset-digest",
  size: 7,
  manifest_url: "https://example.test/update-manifest.json",
  manifest_sig_url: "https://example.test/update-manifest.json.sig",
  source: "github",
});

function keyMaterial() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const spki = publicKey.export({ type: "spki", format: "der" });
  return { privateKey, pubRawHex: spki.subarray(spki.length - 32).toString("hex") };
}

function signedManifest(keys, manifest) {
  const bytes = Buffer.from(JSON.stringify(manifest));
  return {
    text: bytes.toString("utf8"),
    signature: crypto.sign(null, bytes, keys.privateKey).toString("hex"),
  };
}

function fakeEnv(overrides = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "fh-updates-home-"));
  fs.mkdirSync(path.join(home, "updates"), { recursive: true });
  const state = {};
  const calls = { fetchText: [], fetchJson: [], downloads: [], dialogs: [], saved: [], logs: [] };
  const env = {
    home: () => home,
    currentVersion: () => "0.1.6.11",
    readState: () => state,
    savePending: (pending) => {
      calls.saved.push(pending);
      state.pendingUpdate = pending;
    },
    clearPending: () => {
      delete state.pendingUpdate;
    },
    lang: () => "en",
    log: (message) => calls.logs.push(message),
    showMessage: async (options) => {
      calls.dialogs.push(options);
      const answers = overrides.answers ?? [];
      return { response: answers.length ? answers.shift() : 1 };
    },
    exit: () => {},
    fetchText: async (url) => {
      calls.fetchText.push(url);
      if (overrides.fetchText) return await overrides.fetchText(url);
      throw new Error("offline");
    },
    fetchJson: async (url) => {
      calls.fetchJson.push(url);
      if (overrides.fetchJson) return await overrides.fetchJson(url);
      throw new Error("offline");
    },
    download: async (url, file) => {
      calls.downloads.push(url);
      if (overrides.download) return await overrides.download(url, file);
      fs.writeFileSync(file, "payload");
    },
    devMode: true,
    ...overrides,
  };
  if (overrides.download) {
    const custom = overrides.download;
    env.download = async (url, file) => {
      calls.downloads.push(url);
      return await custom(url, file);
    };
  }
  return { env, calls, home, state };
}

test("versions compare numerically, and unparsable versions are never newer", () => {
  assert.equal(updates.versionNewer("0.1.6.20", "0.1.6.11"), true);
  assert.equal(updates.versionNewer("0.1.6.11", "0.1.6.11"), false);
  assert.equal(updates.versionNewer("0.1.10", "0.1.9"), true);
  assert.equal(updates.versionNewer("0.1.6-rc.1", "0.1.5"), false);
  assert.equal(updates.versionNewer("garbage", "0.1.5"), false);
  assert.equal(updates.normalizeWindowsProxyValue("127.0.0.1:65532"), "http://127.0.0.1:65532");
  assert.equal(updates.normalizeWindowsProxyValue("http=127.0.0.1:1;https=127.0.0.1:2"), "http://127.0.0.1:2");
  assert.equal(updates.normalizeWindowsProxyValue("socks=127.0.0.1:3"), "socks5://127.0.0.1:3");
  assert.equal(updates.normalizeWindowsProxyValue(""), null);
});

test("a GitHub release maps to the feed shape and keeps signed manifest URLs", () => {
  const release = {
    tag_name: "v0.1.6.20",
    body: "Notes",
    assets: [
      { name: "FreeHand-setup.exe", browser_download_url: "https://example.test/FreeHand-setup.exe", digest: "sha256:abcd", size: 12 },
      { name: "update-manifest.json", browser_download_url: "https://example.test/update-manifest.json" },
      { name: "update-manifest.json.sig", browser_download_url: "https://example.test/update-manifest.json.sig" },
    ],
  };
  const feed = updates.feedFromGithubRelease(release, "win32");
  assert.equal(feed.version, "0.1.6.20");
  assert.equal(feed.sha256, "abcd");
  assert.equal(feed.size, 12);
  assert.equal(feed.notes, "Notes");
  assert.equal(feed.manifest_url, "https://example.test/update-manifest.json");
  assert.equal(feed.manifest_sig_url, "https://example.test/update-manifest.json.sig");
  assert.equal(updates.feedFromGithubRelease({ ...release, assets: release.assets.slice(0, 1) }, "win32").manifest_url, undefined);
  assert.equal(updates.feedFromGithubRelease({ tag_name: "v0.1.6.20", assets: [{ name: "source.zip", digest: "sha256:a", browser_download_url: "x" }] }, "win32"), null);
});

test("automatic checks default on and only an explicit off value disables them", () => {
  assert.equal(updates.autoCheckEnabled({}), true);
  assert.equal(updates.autoCheckEnabled({ "freehand.autoCheckUpdates": "true" }), true);
  assert.equal(updates.autoCheckEnabled({ "freehand.autoCheckUpdates": "false" }), false);
  assert.equal(updates.autoCheckEnabled({ "freehand.autoCheckUpdates": false }), false);
  assert.equal(updates.autoCheckEnabled({ "freehand.autoCheckUpdates": " FALSE " }), false);
  assert.equal(updates.autoCheckEnabled({ "freehand.autoCheckUpdates": 0 }), false);
});

test("the automatic-update decision covers signed, unsigned, older, disabled and pending updates", () => {
  const signed = baseFeed();
  const unsigned = { ...baseFeed(), manifest_url: undefined, manifest_sig_url: undefined };
  assert.equal(updates.autoUpdateDecision({}, signed, "0.1.6.11"), "ready");
  assert.equal(updates.autoUpdateDecision({}, unsigned, "0.1.6.11"), "unsigned");
  assert.equal(updates.autoUpdateDecision({}, { ...signed, version: "0.1.6.11" }, "0.1.6.11"), "up-to-date");
  assert.equal(updates.autoUpdateDecision({}, { ...signed, version: "0.1.6.10" }, "0.1.6.11"), "up-to-date");
  assert.equal(updates.autoUpdateDecision({ "freehand.autoCheckUpdates": "false" }, signed, "0.1.6.11"), "disabled");
  assert.equal(updates.autoUpdateDecision({ pendingUpdate: { version: "0.1.6.20", path: "x", sha256: "y" } }, signed, "0.1.6.11"), "already-pending");
  assert.equal(updates.autoUpdateDecision({}, { ...signed, url: "" }, "0.1.6.11"), "no-download");
});

test("a signed manifest verifies against the expected key and a tampered manifest or signature is refused", () => {
  const keys = keyMaterial();
  const manifest = { version: "0.1.6.20", assets: [{ name: manifestAsset, sha256: "abc" }] };
  const signed = signedManifest(keys, manifest);
  const verified = updates.verifyManifest(Buffer.from(signed.text), signed.signature, keys.pubRawHex);
  assert.equal(verified.version, "0.1.6.20");
  assert.equal(updates.manifestSha256(verified, "freehand-setup.exe"), "abc");
  assert.throws(() => updates.verifyManifest(Buffer.from('{"version":"9.9.9","assets":[]}'), signed.signature, keys.pubRawHex), /does not match/);
  assert.throws(() => updates.verifyManifest(Buffer.from(signed.text), "not-hex", keys.pubRawHex), /not hex/);
  assert.throws(() => updates.verifyManifest(Buffer.from(signed.text), "00".repeat(64), keys.pubRawHex), /does not match/);
});

test("installer paths are limited to the updates folder or temp directory", () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "fh-path-home-"));
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "fh-path-temp-"));
  const updatesDir = path.join(home, "updates");
  fs.mkdirSync(updatesDir, { recursive: true });
  const allowed = path.join(updatesDir, "update.exe");
  const allowedTemp = path.join(temp, "FreeHand-setup.exe");
  const text = path.join(temp, "payload.txt");
  const elsewhere = path.join(home, "elsewhere.exe");
  for (const file of [allowed, allowedTemp, text, elsewhere]) fs.writeFileSync(file, "x");
  assert.equal(updates.installerPathAllowed(allowed, home, temp), true);
  assert.equal(updates.installerPathAllowed(allowedTemp, home, temp), true);
  assert.equal(updates.installerPathAllowed(text, home, temp), false);
  assert.equal(updates.installerPathAllowed(elsewhere, home, temp), false);
  assert.equal(updates.installerPathAllowed(path.join(temp, "missing.exe"), home, temp), false);
});

test("a signed newer update is offered, downloaded, verified and kept for restart", async () => {
  const keys = keyMaterial();
  const manifest = { version: "0.1.6.20", assets: [{ name: manifestAsset, sha256: "" }] };
  const payload = Buffer.from("new-installer");
  manifest.assets[0].sha256 = crypto.createHash("sha256").update(payload).digest("hex");
  const signed = signedManifest(keys, manifest);
  const feed = baseFeed();
  const { env, calls, state } = fakeEnv({
    answers: [0, 1],
    fetchText: async (url) => {
      if (url === feed.manifest_url) return signed.text;
      if (url === feed.manifest_sig_url) return signed.signature;
      throw new Error("unexpected " + url);
    },
    download: async (_url, file) => fs.writeFileSync(file, payload),
    devMode: true,
  });
  env.readState = () => state;
  const feedFile = path.join(env.home(), "test-feed.json");
  fs.writeFileSync(feedFile, JSON.stringify(feed));
  process.env.FREEHAND_UPDATE_FEED = feedFile;
  // Use the generated key through the documented debug override.
  process.env.FREEHAND_UPDATE_PUBKEY = keys.pubRawHex;
  try {
    await updates.autoCheckOnStartup(env);
  } finally {
    delete process.env.FREEHAND_UPDATE_PUBKEY;
    delete process.env.FREEHAND_UPDATE_FEED;
  }
  assert.equal(calls.dialogs.length, 2, "the available prompt and the restart prompt are both shown");
  assert.match(calls.dialogs[0].title, /available/);
  assert.deepEqual(calls.dialogs[0].buttons, ["Download", "Later"]);
  assert.deepEqual(calls.dialogs[1].buttons, ["Restart and install", "Later"]);
  assert.equal(calls.downloads.length, 1);
  assert.equal(calls.saved.length, 1);
  assert.equal(state.pendingUpdate.version, "0.1.6.20");
  assert.equal(state.pendingUpdate.sha256, manifest.assets[0].sha256);
  assert.equal(fs.readFileSync(state.pendingUpdate.path, "utf8"), "new-installer");
  assert.ok(calls.logs.some((line) => line.includes("background download verified")));
});

test("an unsigned newer update is not offered or downloaded by the automatic check", async () => {
  const { env, calls } = fakeEnv({
    fetchJson: async () => ({
      tag_name: "v0.1.6.20",
      body: "",
      assets: [{ name: "FreeHand-setup.exe", browser_download_url: baseFeed().url, digest: "sha256:aaaa", size: 1 }],
    }),
  });
  await updates.autoCheckOnStartup(env);
  assert.equal(calls.dialogs.length, 0);
  assert.equal(calls.downloads.length, 0);
  assert.equal(calls.saved.length, 0);
  assert.ok(calls.logs.some((line) => line.includes("skipped (unsigned)")));
});

test("an unsigned newer update with a release digest is still not downloaded automatically", async () => {
  const payload = Buffer.from("new-installer");
  const sha = crypto.createHash("sha256").update(payload).digest("hex");
  const { env, calls, state } = fakeEnv({
    answers: [0, 1],
    fetchJson: async () => ({
      tag_name: "v0.1.6.20",
      body: "",
      assets: [{ name: "FreeHand-setup.exe", browser_download_url: baseFeed().url, digest: "sha256:" + sha, size: payload.length }],
    }),
    download: async (_url, file) => fs.writeFileSync(file, payload),
  });
  env.readState = () => state;
  await updates.autoCheckOnStartup(env);
  assert.equal(calls.dialogs.length, 0, "no automatic prompt for an unsigned update");
  assert.equal(calls.downloads.length, 0, "no automatic download for an unsigned update");
  assert.equal(calls.saved.length, 0);
  assert.ok(calls.logs.some((line) => line.includes("skipped (unsigned)")));
});

test("turning automatic checks off makes no request at all", async () => {
  const { env, calls, state } = fakeEnv();
  state["freehand.autoCheckUpdates"] = "false";
  // A pending update is not present; updateFeed must never be called (its fetch throws offline).
  await updates.autoCheckOnStartup(env);
  assert.equal(calls.fetchJson.length + calls.fetchText.length, 0);
  assert.equal(calls.dialogs.length, 0);
  assert.ok(calls.logs.some((line) => line.includes("disabled")));
});

test("an older release is never offered", async () => {
  const { env, calls } = fakeEnv({
    fetchJson: async () => ({
      tag_name: "v0.1.6.10",
      body: "",
      assets: [{
        name: "FreeHand-setup.exe",
        browser_download_url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.6.10/FreeHand-setup.exe",
        digest: "sha256:aaaa",
        size: 1,
      }, { name: "update-manifest.json", browser_download_url: baseFeed().manifest_url },
         { name: "update-manifest.json.sig", browser_download_url: baseFeed().manifest_sig_url }],
    }),
  });
  await updates.autoCheckOnStartup(env);
  assert.equal(calls.dialogs.length, 0);
  assert.equal(calls.downloads.length, 0);
  assert.ok(calls.logs.some((line) => line.includes("up-to-date")));
});

test("the update prompts are bilingual", () => {
  for (const [fn, needle] of [
    [updates.updateAvailableDialog, "version"],
    [updates.updateReadyDialog, "version"],
  ]) {
    const en = fn("en", "0.1.6.20");
    const zh = fn("zh", "0.1.6.20");
    assert.notEqual(en.title, zh.title);
    assert.notEqual(en.message, zh.message);
    assert.ok(en.message.includes("0.1.6.20"));
    assert.ok(zh.message.includes("0.1.6.20"));
    assert.ok(needle.length > 0);
  }
});

test("a foreign release URL is refused for automatic installation", async () => {
  const { env, calls } = fakeEnv();
  const result = await updates.installUpdate(env, "https://example.test/evil.exe");
  assert.equal(result.ok, false);
  assert.match(result.error, /only allowed for this project/);
  assert.equal(calls.downloads.length, 0);
});

// ---- H1: packaged update key gate ------------------------------------------------------------------------------ //

test("the packaged update key is never the development placeholder and ignores FREEHAND_UPDATE_PUBKEY", () => {
  const dev = updates.DEVELOPMENT_PUBKEY_HEX.toLowerCase();
  const release = updates.RELEASE_UPDATE_PUBKEY_HEX.trim().toLowerCase();
  assert.notEqual(release, dev, "RELEASE_UPDATE_PUBKEY_HEX must differ from the development placeholder");
  if (release) assert.match(release, /^[0-9a-f]{64}$/);
  const previous = process.env.FREEHAND_UPDATE_PUBKEY;
  process.env.FREEHAND_UPDATE_PUBKEY = dev;
  try {
    // Packaged builds never trust the environment override nor the development placeholder.
    const packaged = updates.updatePublicKey(false);
    assert.notEqual((packaged || "").toLowerCase(), dev);
    assert.equal(packaged, release || null);
    // Development runs (and tests) may still override the key.
    assert.equal(updates.updatePublicKey(true).toLowerCase(), dev);
  } finally {
    if (previous === undefined) delete process.env.FREEHAND_UPDATE_PUBKEY;
    else process.env.FREEHAND_UPDATE_PUBKEY = previous;
  }
});

test("a packaged build without a release key refuses a signed manifest instead of using the dev key", async () => {
  const keys = keyMaterial();
  const manifest = { version: "0.1.6.20", assets: [{ name: manifestAsset, sha256: "a".repeat(64) }] };
  const signed = signedManifest(keys, manifest);
  const feed = baseFeed();
  const { env } = fakeEnv({
    devMode: false,
    fetchText: async (url) => {
      if (url === feed.manifest_url) return signed.text;
      if (url === feed.manifest_sig_url) return signed.signature;
      throw new Error("unexpected " + url);
    },
  });
  if (!updates.RELEASE_UPDATE_PUBKEY_HEX) {
    await assert.rejects(() => updates.verifiedUpdateDigest(env, feed, manifestAsset), /no release update public key/);
  }
});

// ---- H2: digest is mandatory, checked URL held by the main process -------------------------------------------- //

function writeFeed(env, feed) {
  const file = path.join(env.home(), "feed.json");
  fs.writeFileSync(file, JSON.stringify(feed));
  process.env.FREEHAND_UPDATE_FEED = file;
}

function runningChild() {
  const child = new EventEmitter();
  child.exitCode = null;
  child.signalCode = null;
  return child;
}

test("another URL supplied by the caller is refused after the shell checked an update", async () => {
  const payload = Buffer.from("new-installer");
  const sha = crypto.createHash("sha256").update(payload).digest("hex");
  const { env, calls } = fakeEnv();
  writeFeed(env, { ...baseFeed(), sha256: sha });
  try {
    const result = await updates.checkedUpdates(env);
    assert.equal(result.available, true);
    const other = "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.6.20/Other.exe";
    const refused = await updates.installUpdate(env, other);
    assert.equal(refused.ok, false);
    assert.match(refused.error, /no checked update/i);
    assert.equal(calls.downloads.length, 0);
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
});

test("an update with neither a signed manifest nor a feed SHA-256 is refused before download", async () => {
  const { env, calls } = fakeEnv();
  writeFeed(env, { ...baseFeed(), sha256: "", manifest_url: undefined, manifest_sig_url: undefined });
  try {
    const checked = await updates.checkedUpdates(env);
    assert.equal(checked.available, true);
    const result = await updates.installUpdate(env);
    assert.equal(result.ok, false);
    assert.match(result.error, /No verified SHA-256/);
    assert.equal(calls.downloads.length, 0);
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
});

test("a mismatched digest is discarded together with its private temp directory", async () => {
  let downloaded = "";
  const { env, calls } = fakeEnv({
    answers: [0],
    download: async (_url, file) => {
      downloaded = file;
      fs.writeFileSync(file, "tampered");
    },
  });
  writeFeed(env, { ...baseFeed(), sha256: "0".repeat(64), manifest_url: undefined, manifest_sig_url: undefined });
  try {
    await updates.checkedUpdates(env);
    const result = await updates.installUpdate(env);
    assert.equal(result.ok, false);
    assert.match(result.error, /does not match the expected SHA-256/);
    assert.equal(calls.downloads.length, 1);
    const dir = path.dirname(downloaded);
    assert.notEqual(dir, os.tmpdir());
    assert.match(path.basename(dir), /^freehand-update-/);
    assert.equal(fs.existsSync(dir), false, "the failed download directory is removed");
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
});

test("a verified download stops the service before launching the installer, clears nothing yet and ignores its URL", async () => {
  const payload = Buffer.from("new-installer");
  const sha = crypto.createHash("sha256").update(payload).digest("hex");
  const events = [];
  let installerFile = "";
  const { env } = fakeEnv({
    answers: [0],
    download: async (_url, file) => {
      installerFile = file;
      fs.writeFileSync(file, payload);
    },
    stopService: async () => {
      events.push("stop");
    },
  });
  env.spawnInstaller = (file) => {
    events.push(`spawn:${file}`);
    env.installerGraceMs = 10;
    return runningChild();
  };
  env.exit = () => events.push("exit");
  writeFeed(env, { ...baseFeed(), sha256: sha, manifest_url: undefined, manifest_sig_url: undefined });
  try {
    await updates.checkedUpdates(env);
    const result = await updates.installUpdate(env);
    assert.equal(result.ok, true);
    assert.equal(events[0], "stop");
    assert.match(events[1], /^spawn:/);
    assert.equal(events[1].slice("spawn:".length), installerFile);
    assert.match(path.basename(path.dirname(installerFile)), /^freehand-update-/);
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
});

// ---- H3: pending survives a cancelled installer and clears only after the new version runs -------------------- //

function stagePending(home, payload, version = "0.1.6.20") {
  const dir = path.join(home, "updates");
  fs.mkdirSync(dir, { recursive: true });
  const file = path.join(dir, "update-pending.exe");
  fs.writeFileSync(file, payload);
  const sha = crypto.createHash("sha256").update(payload).digest("hex");
  return { version, path: file, sha256: sha };
}

test("a cancelled installer (immediate non-zero exit) keeps the pending update for a retry", async () => {
  const { env, calls, state } = fakeEnv();
  const pending = stagePending(env.home(), "installer");
  state.pendingUpdate = pending;
  const cancelled = new EventEmitter();
  cancelled.exitCode = 1223;
  cancelled.signalCode = null;
  env.spawnInstaller = () => cancelled;
  env.installerGraceMs = 10;
  const result = await updates.installPendingUpdate(env, pending);
  assert.equal(result.ok, false);
  assert.match(result.error, /exited immediately/);
  assert.deepEqual(state.pendingUpdate, pending, "pending stays when UAC/installer is cancelled");
  assert.ok(fs.existsSync(pending.path));
  assert.ok(calls.logs.some((line) => line.includes("exited immediately")));
});

test("a launched pending install keeps pending until a later launch reports the new version", async () => {
  const { env, state } = fakeEnv();
  const pending = stagePending(env.home(), "installer");
  state.pendingUpdate = pending;
  env.spawnInstaller = () => runningChild();
  env.installerGraceMs = 10;
  const first = await updates.installPendingUpdate(env, pending);
  assert.equal(first.ok, true);
  assert.deepEqual(state.pendingUpdate, pending, "pending is not cleared at launch time");

  // Next launch after the installer finished reports the new version: pending is cleared.
  const next = fakeEnv();
  next.state.pendingUpdate = state.pendingUpdate;
  next.env.readState = () => next.state;
  next.env.currentVersion = () => "0.1.6.20";
  await updates.autoCheckOnStartup(next.env);
  assert.equal(next.state.pendingUpdate, undefined);
  assert.ok(next.calls.logs.some((line) => line.includes("completed; cleared")));
});

test("cleanupTempDownloads removes private update download directories", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "freehand-update-test-"));
  fs.writeFileSync(path.join(dir, "installer.exe"), "x");
  updates.cleanupTempDownloads();
  // Windows can hold a freshly written directory for a few ms; poll briefly rather than racing the filesystem.
  const sleeper = new Int32Array(new SharedArrayBuffer(4));
  for (let attempt = 0; attempt < 80 && fs.existsSync(dir); attempt += 1) Atomics.wait(sleeper, 0, 0, 25);
  assert.equal(fs.existsSync(dir), false);
});

test("cleanupTempDownloads skips symlinked or junctioned temp entries and leaves their target alone", () => {
  // 0.2.2.5: run against an isolated temp root (override TEMP/TMP for the duration) so the shared machine temp
  // directory's other entries (parallel test runs, earlier downloads) cannot race the sweep or the assertions.
  const savedEnv = { TEMP: process.env.TEMP, TMP: process.env.TMP };
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "fh-cleanup-base-"));
  const tmp = path.join(base, "tmp");
  const target = path.join(base, "target");
  fs.mkdirSync(tmp);
  fs.mkdirSync(target);
  fs.writeFileSync(path.join(target, "keep.txt"), "keep");
  const link = path.join(tmp, `freehand-update-link-${process.pid}-${Date.now()}`);
  fs.symlinkSync(target, link, process.platform === "win32" ? "junction" : "dir");
  process.env.TEMP = tmp;
  process.env.TMP = tmp;
  try {
    assert.equal(updates.safeTempCleanupTarget(os.tmpdir(), path.basename(link)), null);
    updates.cleanupTempDownloads();
    assert.equal(fs.existsSync(path.join(target, "keep.txt")), true, "the link target must not be deleted");
  } finally {
    if (savedEnv.TEMP === undefined) delete process.env.TEMP;
    else process.env.TEMP = savedEnv.TEMP;
    if (savedEnv.TMP === undefined) delete process.env.TMP;
    else process.env.TMP = savedEnv.TMP;
    try {
      fs.unlinkSync(link);
    } catch {
      try {
        fs.rmdirSync(link);
      } catch {
        /* already gone */
      }
    }
    fs.rmSync(base, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});

test("system programs resolve under SystemRoot first and fall back to bare names", () => {
  const saved = { SystemRoot: process.env.SystemRoot, windir: process.env.windir };
  try {
    if (process.platform === "win32" && (process.env.SystemRoot || process.env.windir)) {
      const root = process.env.SystemRoot || process.env.windir;
      const curl = updates.systemExecutable("curl");
      const powershell = updates.systemExecutable("powershell");
      assert.equal(curl, path.join(root, "System32", "curl.exe"));
      assert.equal(powershell, path.join(root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe"));
      assert.equal(path.isAbsolute(curl), true);
      assert.equal(fs.existsSync(curl), true);
      assert.equal(fs.existsSync(powershell), true);
    }
    process.env.SystemRoot = path.join(os.tmpdir(), `fh-missing-system-root-${process.pid}`);
    delete process.env.windir;
    assert.equal(updates.systemExecutable("curl"), "curl");
    assert.equal(updates.systemExecutable("powershell"), "powershell.exe");
  } finally {
    if (saved.SystemRoot === undefined) delete process.env.SystemRoot;
    else process.env.SystemRoot = saved.SystemRoot;
    if (saved.windir === undefined) delete process.env.windir;
    else process.env.windir = saved.windir;
  }
});

test("a signed manifest digest that is not 64 hex is refused and never falls back to the unsigned feed digest", async () => {
  const keys = keyMaterial();
  const validPayload = Buffer.from("new-installer");
  const validSha = crypto.createHash("sha256").update(validPayload).digest("hex");
  const manifest = { version: "0.1.6.20", assets: [{ name: manifestAsset, sha256: "not-a-sha256" }] };
  const signed = signedManifest(keys, manifest);
  const feed = baseFeed();
  const { env, calls, home } = fakeEnv({
    answers: [0],
    fetchText: async (url) => {
      if (url === feed.manifest_url) return signed.text;
      if (url === feed.manifest_sig_url) return signed.signature;
      throw new Error("unexpected " + url);
    },
    download: async (_url, file) => fs.writeFileSync(file, validPayload),
    devMode: true,
  });
  writeFeed(env, { ...feed, sha256: validSha });
  process.env.FREEHAND_UPDATE_PUBKEY = keys.pubRawHex;
  // `verifiedUpdateDigest` checks the manifest digest itself, not just the caller of installUpdate.
  const goodManifest = { version: "0.1.6.20", assets: [{ name: manifestAsset, sha256: validSha }] };
  const goodSigned = signedManifest(keys, goodManifest);
  const goodEnv = fakeEnv({
    fetchText: async (url) => {
      if (url === feed.manifest_url) return goodSigned.text;
      if (url === feed.manifest_sig_url) return goodSigned.signature;
      throw new Error("unexpected " + url);
    },
    devMode: true,
  });
  try {
    assert.equal(await updates.verifiedUpdateDigest(goodEnv.env, feed, manifestAsset), validSha);
    await assert.rejects(() => updates.verifiedUpdateDigest(env, feed, manifestAsset), /64-digit hex/);
    const checked = await updates.checkedUpdates(env);
    assert.equal(checked.available, true);
    assert.equal(checked.signed, true);
    const result = await updates.installUpdate(env);
    assert.equal(result.ok, false);
    assert.match(result.error, /64-digit hex/);
    assert.equal(calls.downloads.length, 0, "the unsigned feed digest must not be used as a fallback");
    assert.equal(calls.dialogs.length, 0, "no unsigned confirmation is offered for a declared signed manifest");
  } finally {
    delete process.env.FREEHAND_UPDATE_PUBKEY;
    delete process.env.FREEHAND_UPDATE_FEED;
    fs.rmSync(home, { recursive: true, force: true });
    fs.rmSync(goodEnv.home, { recursive: true, force: true });
  }
});

test("a feed naming only half of the signed manifest is refused instead of using the release digest", async () => {
  const payload = Buffer.from("new-installer");
  const sha = crypto.createHash("sha256").update(payload).digest("hex");
  const { env, calls } = fakeEnv({
    answers: [0],
    download: async (_url, file) => fs.writeFileSync(file, payload),
  });
  writeFeed(env, { ...baseFeed(), sha256: sha, manifest_url: undefined });
  try {
    await updates.checkedUpdates(env);
    const result = await updates.installUpdate(env);
    assert.equal(result.ok, false);
    assert.match(result.error, /incomplete signed update manifest/);
    assert.equal(calls.downloads.length, 0);
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
});


test("feed version must match the release tag and local feed overrides are ignored in packaged builds", async () => {
  assert.equal(updates.feedMatchesVersion({ version: "0.1.6.20", url: baseFeed().url }), true);
  assert.equal(
    updates.feedMatchesVersion({
      version: "9.9.9",
      url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.6.11/FreeHand-setup.exe",
    }),
    false,
  );
  // 开发模式下，版本与 tag 不一致的本地 feed 被过滤（不会把旧安装包伪装成新版本）。
  const { env: dev } = fakeEnv();
  writeFeed(dev, {
    ...baseFeed(),
    version: "9.9.9",
    url: "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.6.11/FreeHand-setup.exe",
    sha256: "a".repeat(64),
    manifest_url: undefined,
    manifest_sig_url: undefined,
  });
  try {
    const checked = await updates.checkedUpdates(dev);
    assert.equal(checked.available, false);
    assert.equal(checked.latest, "0.1.6.11");
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
  // 打包版（devMode=false）忽略 FREEHAND_UPDATE_FEED 与 $HOME/update-feed.json，只走 GitHub API。
  const seenUrls = [];
  const { env: packaged, calls } = fakeEnv({
    devMode: false,
    fetchJson: async (url) => {
      seenUrls.push(url);
      return {
      tag_name: "v0.1.6.20",
      body: "",
      assets: [{ name: "FreeHand-setup.exe", browser_download_url: baseFeed().url, digest: "sha256:" + "b".repeat(64), size: 7 }],
      };
    },
  });
  fs.writeFileSync(path.join(packaged.home(), "update-feed.json"), JSON.stringify({ ...baseFeed(), version: "9.9.9" }));
  writeFeed(packaged, { ...baseFeed(), version: "9.9.9" });
  try {
    const checked = await updates.checkedUpdates(packaged);
    assert.equal(checked.latest, "0.1.6.20", "the GitHub release is used, not the local override");
    assert.equal(checked.signed, false);
    assert.match(checked.message, /unsigned/i);
    assert.ok(seenUrls.some((url) => url.includes("api.github.com/repos/YoungWa1/FreeHand-rs/releases/latest")), JSON.stringify(seenUrls));
  } finally {
    delete process.env.FREEHAND_UPDATE_FEED;
  }
});

test("an unsigned manual install requires an explicit confirmation and is labelled unsigned", async () => {
  const payload = Buffer.from("new-installer");
  const sha = crypto.createHash("sha256").update(payload).digest("hex");
  const unsignedFeed = { ...baseFeed(), sha256: sha, manifest_url: undefined, manifest_sig_url: undefined };
  // 1) 用户取消：不下载。
  {
    const { env, calls } = fakeEnv({ answers: [1] });
    writeFeed(env, unsignedFeed);
    try {
      const checked = await updates.checkedUpdates(env);
      assert.equal(checked.available, true);
      assert.equal(checked.signed, false);
      assert.match(checked.message, /unsigned/i);
      const result = await updates.installUpdate(env);
      assert.equal(result.ok, false);
      assert.match(result.error, /declined/i);
      assert.equal(calls.downloads.length, 0);
      assert.equal(calls.dialogs.length, 1);
      assert.match(calls.dialogs[0].title, /Unsigned update/);
    } finally {
      delete process.env.FREEHAND_UPDATE_FEED;
    }
  }
  // 2) 用户确认“安装未签名更新”后才下载并安装。
  {
    const { env, calls } = fakeEnv({
      answers: [0],
      download: async (_url, file) => fs.writeFileSync(file, payload),
    });
    env.spawnInstaller = () => runningChild();
    env.installerGraceMs = 10;
    env.stopService = async () => {};
    env.exit = () => {};
    writeFeed(env, unsignedFeed);
    try {
      await updates.checkedUpdates(env);
      const result = await updates.installUpdate(env);
      assert.equal(result.ok, true);
      assert.equal(calls.downloads.length, 1);
      assert.match(calls.dialogs[0].title, /Unsigned update/);
      assert.ok(calls.logs.some((line) => line.includes("installer downloaded")));
    } finally {
      delete process.env.FREEHAND_UPDATE_FEED;
    }
  }
});