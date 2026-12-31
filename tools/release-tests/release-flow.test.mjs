// Local release-script tests (no external network, no real GitHub, no real code-signing certificate).
// Run: node --test tools/release-tests/release-flow.test.mjs
//
// Covers:
//   - tools/package-source.ps1 -Commit packs the committed tree (not dirty working-tree files)
//   - tools/release.ps1 against a local mock GitHub API:
//       draft first, upload + readback size/digest verification, publish only after all assets verify,
//       existing release refused, verification failure leaves the release as draft,
//       signed update manifest (FREEHAND_UPDATE_SIGN_KEY) and unsigned refusal without -AllowUnsigned,
//       -SkipBuild re-validates version consistency and source zip against HEAD,
//       normal flow: package-exe (with Authenticode params passed through) -> commit -> source zip from HEAD,
//       -DryRun accurately reports signing state without network.
//       R7-06 quality gate: formal releases refuse -SkipTests/-SkipBuild unless -AllowSkipGate -Reason is given;
//       the reason is recorded in the log, step summary, release body and dist/release-gate.json.
//   - desktop/scripts/package-exe.ps1 Authenticode configuration/calls (fake signtool + real makensis if present).
import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync, execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { startMockGitHub } from './mock-github-server.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..', '..');
const RELEASE_SCRIPT = path.join(REPO_ROOT, 'tools', 'release.ps1');
const PACKAGE_SOURCE_SCRIPT = path.join(REPO_ROOT, 'tools', 'package-source.ps1');
const PACKAGE_EXE_SCRIPT = path.join(REPO_ROOT, 'desktop', 'scripts', 'package-exe.ps1');
const VERSION = '0.2.1';
const REPO_SLUG = 'testowner/testrepo';
const execFileAsync = promisify(execFile);

function cleanEnv(extra = {}) {
  const env = { ...process.env };
  for (const k of [
    'FREEHAND_UPDATE_SIGN_KEY', 'GITHUB_TOKEN', 'SIGNTOOL', 'NSIS_PATH',
    'FREEHAND_SIGN_PFX_PASSWORD', 'GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE',
    'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy',
  ]) delete env[k];
  env.NO_PROXY = '127.0.0.1,localhost';
  env.no_proxy = '127.0.0.1,localhost';
  env.GITHUB_TOKEN = 'test-token';
  return { ...env, ...extra };
}

function runPwsh(scriptPath, args, { env = cleanEnv(), cwd = undefined, timeout = 120000 } = {}) {
  const r = spawnSync('pwsh', ['-NoProfile', '-File', scriptPath, ...args], {
    encoding: 'utf8',
    env,
    cwd,
    timeout,
    maxBuffer: 64 * 1024 * 1024,
  });
  const stdout = r.stdout || '';
  const stderr = r.stderr || '';
  return { status: r.status, stdout, stderr, output: stdout + stderr, error: r.error };
}

// Async variant: keeps the Node event loop free so the in-process mock HTTP server can answer curl while
// release.ps1 runs (spawnSync would deadlock it).
async function runPwshAsync(scriptPath, args, { env = cleanEnv(), cwd = undefined, timeout = 120000 } = {}) {
  try {
    const { stdout, stderr } = await execFileAsync('pwsh', ['-NoProfile', '-File', scriptPath, ...args], {
      encoding: 'utf8',
      env,
      cwd,
      timeout,
      maxBuffer: 64 * 1024 * 1024,
      windowsHide: true,
    });
    return { status: 0, stdout, stderr, output: stdout + stderr };
  } catch (err) {
    const stdout = err.stdout || '';
    const stderr = err.stderr || '';
    const status = typeof err.code === 'number' ? err.code : 1;
    return { status, stdout, stderr, output: stdout + stderr, error: err };
  }
}

function runPwshCommand(command, env = process.env) {
  const r = spawnSync('pwsh', ['-NoProfile', '-Command', command], {
    encoding: 'utf8',
    env,
    maxBuffer: 16 * 1024 * 1024,
  });
  if (r.status !== 0) throw new Error(`pwsh command failed (${r.status}): ${r.stderr}\n${r.stdout}`);
  return r.stdout || '';
}

function git(cwd, args) {
  const r = spawnSync('git', args, { cwd, encoding: 'utf8', env: cleanEnv() });
  if (r.status !== 0) throw new Error(`git ${args.join(' ')} failed (${r.status}): ${r.stderr}\n${r.stdout}`);
  return (r.stdout || '').trim();
}

function writeFiles(root, files) {
  for (const [rel, content] of Object.entries(files)) {
    const full = path.join(root, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content);
  }
}

function makeFixtureRepo(t, { extraFiles = {} } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-release-fixture-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  writeFiles(dir, {
    '.gitignore': 'dist/\n',
    'Cargo.toml': `[workspace]\nmembers = []\nversion = "${VERSION}"\n`,
    'crates/freehand-core/src/lib.rs': `pub const APP_VERSION: &str = "${VERSION}";\n`,
    'desktop/package.json': `${JSON.stringify({
      name: 'freehand-desktop',
      version: VERSION,
      freehandProductVersion: VERSION,
    }, null, 2)}\n`,
    'README.md': `# FreeHand-rs ${VERSION}\n`,
    ...extraFiles,
  });
  git(dir, ['init', '-q', '-b', 'main']);
  git(dir, ['config', 'user.email', 'release-tests@example.invalid']);
  git(dir, ['config', 'user.name', 'Release Tests']);
  git(dir, ['config', 'commit.gpgsign', 'false']);
  git(dir, ['add', '-A']);
  git(dir, ['commit', '-q', '-m', 'fixture']);
  return dir;
}

function sha256(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function fakeInstallerPath(repo) {
  return path.join(repo, 'dist', 'installer', `FreeHand_${VERSION}_x64-setup.exe`);
}

function writeFakeInstaller(repo, content = 'FAKE-INSTALLER-BYTES') {
  const p = fakeInstallerPath(repo);
  fs.mkdirSync(path.dirname(p), { recursive: true });
  fs.writeFileSync(p, content);
  return p;
}

function sourceZipPath(repo) {
  return path.join(repo, 'dist', `freehand-rs-src-${VERSION}.zip`);
}

function runPackageSource(repo, out, extraArgs = []) {
  return runPwsh(PACKAGE_SOURCE_SCRIPT, ['-RepoRoot', repo, '-Out', out, ...extraArgs], { env: cleanEnv() });
}

function buildCommittedSourceZip(repo) {
  const out = sourceZipPath(repo);
  const r = runPackageSource(repo, out, ['-Commit', 'HEAD']);
  assert.equal(r.status, 0, r.output);
  return out;
}

function listZipEntries(zipPath) {
  const script = 'Add-Type -AssemblyName System.IO.Compression.FileSystem; $z=[System.IO.Compression.ZipFile]::OpenRead($env:ZIP_PATH); try { $z.Entries | ForEach-Object { $_.FullName } } finally { $z.Dispose() }';
  const out = runPwshCommand(script, { ...process.env, ZIP_PATH: zipPath });
  return out.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
}

function extractZip(zipPath) {
  const dest = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-release-unzip-'));
  const script = "Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory($env:ZIP_PATH, $env:ZIP_DEST)";
  runPwshCommand(script, { ...process.env, ZIP_PATH: zipPath, ZIP_DEST: dest });
  return dest;
}

async function runRelease(repo, mockUrl, extraArgs = [], extraEnv = {}) {
  return runPwshAsync(RELEASE_SCRIPT, [
    '-Version', VERSION,
    '-RepoRoot', repo,
    '-ApiBase', mockUrl,
    '-Repo', REPO_SLUG,
    ...extraArgs,
  ], { env: cleanEnv(extraEnv) });
}

async function withMock(t, options = {}) {
  const mock = await startMockGitHub(options);
  t.after(async () => { await mock.close(); });
  return mock;
}

function uploadByName(mock, name) {
  return mock.state.uploads.find((u) => u.name === name);
}

// ---------------------------------------------------------------------------------------------------------
// package-source.ps1: -Commit mode packs the committed tree; default mode stays working-tree compatible.
// ---------------------------------------------------------------------------------------------------------
test('package-source -Commit packs committed tree and excludes dirty/untracked files', (t) => {
  const repo = makeFixtureRepo(t, { extraFiles: { 'docs/state.txt': 'committed\n' } });
  fs.writeFileSync(path.join(repo, 'docs', 'state.txt'), 'dirty-working-tree\n');
  fs.writeFileSync(path.join(repo, 'docs', 'untracked.txt'), 'untracked\n');

  const committedZip = path.join(repo, 'dist', 'committed.zip');
  let r = runPackageSource(repo, committedZip, ['-Commit', 'HEAD']);
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /commit [0-9a-f]{12}/);

  const extractCommitted = extractZip(committedZip);
  t.after(() => fs.rmSync(extractCommitted, { recursive: true, force: true }));
  const norm = (s) => s.replace(/\r\n/g, '\n');
  assert.equal(norm(fs.readFileSync(path.join(extractCommitted, 'freehand-rs', 'docs', 'state.txt'), 'utf8')), 'committed\n');
  assert.equal(fs.existsSync(path.join(extractCommitted, 'freehand-rs', 'docs', 'untracked.txt')), false);
  assert.equal(fs.existsSync(path.join(extractCommitted, 'freehand-rs', 'Cargo.toml')), true);

  // Default mode remains compatible with the old working-tree behavior.
  const worktreeZip = path.join(repo, 'dist', 'worktree.zip');
  r = runPackageSource(repo, worktreeZip);
  assert.equal(r.status, 0, r.output);
  const extractWorktree = extractZip(worktreeZip);
  t.after(() => fs.rmSync(extractWorktree, { recursive: true, force: true }));
  assert.equal(norm(fs.readFileSync(path.join(extractWorktree, 'freehand-rs', 'docs', 'state.txt'), 'utf8')), 'dirty-working-tree\n');
  assert.equal(fs.existsSync(path.join(extractWorktree, 'freehand-rs', 'docs', 'untracked.txt')), true);

  // Invalid ref fails loudly.
  r = runPackageSource(repo, path.join(repo, 'dist', 'bad.zip'), ['-Commit', 'no-such-ref']);
  assert.notEqual(r.status, 0);
  assert.match(r.output, /无法解析提交/);
});

// ---------------------------------------------------------------------------------------------------------
// release.ps1 against local mock GitHub API
// ---------------------------------------------------------------------------------------------------------
test('mock release: draft -> uploads -> readback size/digest -> publish after all assets', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  const zip = buildCommittedSourceZip(repo);
  const mock = await withMock(t);

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /version consistency ok/);
  assert.match(r.output, /uploaded FreeHand_0\.2\.1_x64-setup\.exe/);
  assert.match(r.output, /published v0\.2\.1/);

  assert.equal(mock.state.createPayloads.length, 1);
  assert.equal(mock.state.createPayloads[0].draft, true);
  assert.equal(mock.state.releases.length, 1);
  const rel = mock.state.releases[0];
  assert.equal(rel.draft, false, 'published only after all assets verified');
  assert.equal(rel.tag_name, `v${VERSION}`);

  const exe = fakeInstallerPath(repo);
  const expected = [
    { name: path.basename(exe), file: exe },
    { name: path.basename(zip), file: zip },
  ];
  assert.deepEqual(mock.state.uploads.map((u) => u.name), expected.map((e) => e.name));
  for (const e of expected) {
    const local = fs.readFileSync(e.file);
    const up = uploadByName(mock, e.name);
    assert.equal(up.size, local.length);
    assert.equal(up.sha256, sha256(local));
    const asset = mock.state.assets.find((a) => a.name === e.name);
    assert.equal(asset.size, local.length);
    assert.equal(asset.digest, `sha256:${sha256(local)}`);
    // Readback went through ApiBase.
    assert.ok(mock.state.requests.some((req) => req.method === 'GET' && req.path === `/repos/${REPO_SLUG}/releases/assets/${asset.id}`));
  }
  // Uploads used upload_url returned by the mock, and PATCH happened after both assets existed.
  assert.ok(mock.state.requests.some((req) => req.method === 'POST' && req.path.startsWith('/uploads/repos/')));
  assert.equal(mock.state.patches.length, 1);
  assert.equal(mock.state.patches[0].body.draft, false);
  assert.equal(mock.state.patches[0].assetCount, 2);
  const lastUploadIndex = mock.state.requests.map((q) => q.method).lastIndexOf('POST');
  const patchIndex = mock.state.requests.findIndex((q) => q.method === 'PATCH');
  assert.ok(lastUploadIndex >= 0 && patchIndex > lastUploadIndex, 'PATCH must come after the last upload');
});

test('mock release: existing release is refused before creating anything', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  const mock = await withMock(t, { existingRelease: true });

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.notEqual(r.status, 0);
  assert.match(r.output, /已存在/);
  assert.equal(mock.state.releases.length, 0);
  assert.equal(mock.state.createPayloads.length, 0);
  assert.equal(mock.state.uploads.length, 0);
  assert.equal(mock.state.patches.length, 0);
});

test('mock release: upload digest mismatch aborts and leaves the release as draft', async (t) => {
  const repo = makeFixtureRepo(t);
  const exe = writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  const mock = await withMock(t, { corruptAsset: path.basename(exe), corruptMode: 'digest' });

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.notEqual(r.status, 0);
  assert.match(r.output, /SHA256 不一致/);
  assert.equal(mock.state.releases.length, 1);
  assert.equal(mock.state.releases[0].draft, true, 'failed verification must not publish');
  assert.equal(mock.state.patches.length, 0);
  assert.equal(mock.state.uploads.length, 1, 'stops at the corrupted asset');
});

test('mock release: upload size mismatch aborts and leaves the release as draft', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  const zip = buildCommittedSourceZip(repo);
  const mock = await withMock(t, { corruptAsset: path.basename(zip), corruptMode: 'size' });

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.notEqual(r.status, 0);
  assert.match(r.output, /大小不一致/);
  assert.equal(mock.state.releases.length, 1);
  assert.equal(mock.state.releases[0].draft, true);
  assert.equal(mock.state.patches.length, 0);
  // The installer passed verification; the zip failed and must not be published.
  assert.equal(mock.state.uploads.length, 2);
});

test('mock release: FREEHAND_UPDATE_SIGN_KEY signs update manifest and uploads .sig', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  const mock = await withMock(t);

  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
  const keyDir = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-update-key-'));
  t.after(() => fs.rmSync(keyDir, { recursive: true, force: true }));
  const keyPath = path.join(keyDir, 'update-signing.pem');
  fs.writeFileSync(keyPath, privateKey.export({ type: 'pkcs8', format: 'pem' }));

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer'], {
    FREEHAND_UPDATE_SIGN_KEY: keyPath,
  });
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /update-manifest\.json signed \(ed25519, 128 hex/);
  assert.equal(mock.state.uploads.length, 4);
  const names = mock.state.uploads.map((u) => u.name);
  assert.ok(names.includes('update-manifest.json'));
  assert.ok(names.includes('update-manifest.json.sig'));

  const manifestUpload = uploadByName(mock, 'update-manifest.json');
  const sigUpload = uploadByName(mock, 'update-manifest.json.sig');
  const manifest = JSON.parse(manifestUpload.content.toString('utf8'));
  assert.equal(manifest.version, VERSION);
  assert.equal(manifest.assets.length, 1);
  assert.equal(manifest.assets[0].name, `FreeHand_${VERSION}_x64-setup.exe`);
  assert.equal(manifest.assets[0].sha256, sha256(fs.readFileSync(fakeInstallerPath(repo))));
  const sigHex = sigUpload.content.toString('utf8').trim();
  assert.match(sigHex, /^[0-9a-f]{128}$/);
  assert.equal(crypto.verify(null, manifestUpload.content, publicKey, Buffer.from(sigHex, 'hex')), true);

  assert.equal(mock.state.releases.length, 1);
  assert.equal(mock.state.releases[0].draft, false);
  assert.equal(mock.state.patches[0].assetCount, 4);
});

test('mock release: unsigned manifest without -AllowUnsigned is refused before any API call', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  const mock = await withMock(t);

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.notEqual(r.status, 0);
  assert.match(r.output, /未设置 FREEHAND_UPDATE_SIGN_KEY/);
  assert.equal(mock.state.requests.length, 0);
});

test('-SkipBuild validates reused source zip against HEAD before any API call', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  // HEAD advances after the zip was built -> the reused zip is stale.
  writeFiles(repo, { 'docs/added-later.md': 'later\n' });
  git(repo, ['add', '-A']);
  git(repo, ['commit', '-q', '-m', 'later change']);
  const mock = await withMock(t);

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.notEqual(r.status, 0, r.output);
  assert.match(r.output, /源码包与提交 .* 的文件清单不一致/);
  assert.match(r.output, /docs\/added-later\.md/);
  assert.equal(mock.state.requests.length, 0);
});

test('-SkipBuild still enforces Assert-VersionConsistency', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  // Working tree APP_VERSION no longer matches the requested release version.
  fs.writeFileSync(
    path.join(repo, 'crates', 'freehand-core', 'src', 'lib.rs'),
    'pub const APP_VERSION: &str = "0.2.0";\n',
  );
  const mock = await withMock(t);

  const r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', 'mock test fixture: prebuilt fake installer']);
  assert.notEqual(r.status, 0, r.output);
  assert.match(r.output, /APP_VERSION=0\.2\.0/);
  assert.equal(mock.state.requests.length, 0);
});

test('R7-06: formal release refuses -SkipTests / -SkipBuild without -AllowSkipGate', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  const mock = await withMock(t);

  let r = await runRelease(repo, mock.url, ['-SkipTests', '-NoPush', '-AllowUnsigned']);
  assert.notEqual(r.status, 0, r.output);
  assert.match(r.output, /禁止跳过质量闸门/);
  assert.match(r.output, /-SkipTests/);
  assert.equal(mock.state.requests.length, 0);
  assert.equal(fs.existsSync(path.join(repo, 'dist', 'release-gate.json')), false);

  r = await runRelease(repo, mock.url, ['-SkipBuild', '-NoPush', '-AllowUnsigned']);
  assert.notEqual(r.status, 0, r.output);
  assert.match(r.output, /禁止跳过质量闸门/);
  assert.match(r.output, /-SkipBuild/);
  assert.equal(mock.state.requests.length, 0);

  // -AllowSkipGate without a non-empty -Reason is also refused before anything runs.
  r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate']);
  assert.notEqual(r.status, 0, r.output);
  assert.match(r.output, /-AllowSkipGate 需要同时提供非空 -Reason/);
  r = await runRelease(repo, mock.url, ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', '   ']);
  assert.notEqual(r.status, 0, r.output);
  assert.match(r.output, /-AllowSkipGate 需要同时提供非空 -Reason/);
  assert.equal(mock.state.requests.length, 0);
});

test('R7-06: -AllowSkipGate -Reason records the skipped gate in log, release body and dist/release-gate.json', async (t) => {
  const repo = makeFixtureRepo(t);
  writeFakeInstaller(repo);
  buildCommittedSourceZip(repo);
  const mock = await withMock(t);
  const reason = 'hotfix: only packaging metadata changed';
  const summaryPath = path.join(repo, 'gate-summary.md');

  const r = await runRelease(
    repo,
    mock.url,
    ['-SkipBuild', '-SkipTests', '-NoPush', '-AllowUnsigned', '-AllowSkipGate', '-Reason', reason],
    { GITHUB_STEP_SUMMARY: summaryPath },
  );
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /质量闸门已按 -AllowSkipGate 跳过：-SkipTests, -SkipBuild/);
  assert.ok(r.output.includes(reason));

  assert.equal(mock.state.releases.length, 1);
  assert.equal(mock.state.releases[0].draft, false);
  const body = mock.state.createPayloads[0].body;
  assert.match(body, /已按 -AllowSkipGate 跳过：-SkipTests, -SkipBuild/);
  assert.ok(body.includes(reason));

  const recordPath = path.join(repo, 'dist', 'release-gate.json');
  assert.equal(fs.existsSync(recordPath), true, 'gate record must be written');
  const record = JSON.parse(fs.readFileSync(recordPath, 'utf8').replace(/^\uFEFF/, ''));
  assert.equal(record.version, VERSION);
  assert.deepEqual(record.skipped_flags, ['-SkipTests', '-SkipBuild']);
  assert.equal(record.allowed, true);
  assert.equal(record.reason, reason);
  assert.match(record.recorded_at, /^\d{4}-\d{2}-\d{2}T/);
  assert.match(record.commit, /^[0-9a-f]{7,}$/);

  assert.equal(fs.existsSync(summaryPath), true, 'step summary must be written');
  const summary = fs.readFileSync(summaryPath, 'utf8');
  assert.ok(summary.includes(reason));
  assert.ok(summary.includes('-SkipTests'));
});

test('-DryRun reports update-manifest and Authenticode signing state without network', async (t) => {
  const repo = makeFixtureRepo(t);
  const mock = await withMock(t);

  let r = await runRelease(repo, mock.url, ['-DryRun']);
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /DRY RUN/);
  assert.match(r.output, /更新清单签名：未设置 FREEHAND_UPDATE_SIGN_KEY；正式发布将拒绝/);
  assert.match(r.output, /Authenticode 签名：未提供证书/);
  assert.match(r.output, /质量闸门：正式发布将执行全部门禁/);
  assert.equal(mock.state.requests.length, 0);

  // DryRun stays non-destructive and explains that skip flags would be refused in a formal release.
  r = await runRelease(repo, mock.url, ['-DryRun', '-SkipTests']);
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /质量闸门：-SkipTests 在正式发布中将被拒绝/);
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /DRY RUN/);
  assert.match(r.output, /更新清单签名：未设置 FREEHAND_UPDATE_SIGN_KEY；正式发布将拒绝/);
  assert.match(r.output, /Authenticode 签名：未提供证书/);
  assert.equal(mock.state.requests.length, 0);

  const { privateKey } = crypto.generateKeyPairSync('ed25519');
  const keyDir = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-update-key-'));
  t.after(() => fs.rmSync(keyDir, { recursive: true, force: true }));
  const keyPath = path.join(keyDir, 'update-signing.pem');
  fs.writeFileSync(keyPath, privateKey.export({ type: 'pkcs8', format: 'pem' }));
  r = await runRelease(repo, mock.url, ['-DryRun'], { FREEHAND_UPDATE_SIGN_KEY: keyPath });
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /更新清单签名：已启用/);
  assert.ok(r.output.includes(keyPath));
  assert.match(r.output, /update-manifest\.json\.sig/);
  assert.equal(mock.state.requests.length, 0);
});

test('normal flow: package-exe signing args passed through, commit/push, source zip from HEAD, then upload', async (t) => {
  const PRODUCT_VER = '0.2.0.5';
  const fakePackageExe = [
    'param(',
    '    [string]$ProductVersion = "",',
    '    [string]$SignPfx = "",',
    '    [string]$SignPfxPassword = "",',
    '    [string]$SignCertThumbprint = "",',
    '    [string]$TimestampUrl = "",',
    '    [switch]$RequireSigning',
    ')',
    '$ErrorActionPreference = "Stop"',
    '$desktop = Split-Path -Parent $PSScriptRoot',
    '$root = Split-Path -Parent $desktop',
    '$dist = Join-Path $root "dist"',
    'New-Item -ItemType Directory -Force -Path (Join-Path $dist "installer") | Out-Null',
    '$out = Join-Path $dist "installer\\FreeHand_${ProductVersion}_x64-setup.exe"',
    '[System.IO.File]::WriteAllText($out, "fake-installer-$ProductVersion")',
    'New-Item -ItemType Directory -Force -Path (Join-Path $root "desktop") | Out-Null',
    '[System.IO.File]::WriteAllText((Join-Path $root "desktop\\build-stamp.txt"), "built-by-fake-package-exe-$ProductVersion`n")',
    '$capture = [ordered]@{',
    '    ProductVersion = $ProductVersion',
    '    SignPfx = $SignPfx',
    '    SignPfxPassword = $SignPfxPassword',
    '    SignCertThumbprint = $SignCertThumbprint',
    '    TimestampUrl = $TimestampUrl',
    '    RequireSigning = [bool]$RequireSigning',
    '}',
    '$capture | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $dist "package-capture.json") -Encoding utf8',
    'exit 0',
    '',
  ].join('\n');

  // Fixture uses a 4-part product version so the fake package-exe output name matches release expectations.
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-release-fixture-'));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  writeFiles(repo, {
    '.gitignore': 'dist/\n',
    'Cargo.toml': `[workspace]\nmembers = []\nversion = "${PRODUCT_VER.split('.').slice(0, 3).join('.')}"\n`,
    'crates/freehand-core/src/lib.rs': `pub const APP_VERSION: &str = "${PRODUCT_VER}";\n`,
    'desktop/package.json': `${JSON.stringify({
      name: 'freehand-desktop',
      version: '0.2.0',
      freehandProductVersion: PRODUCT_VER,
    }, null, 2)}\n`,
    'README.md': `# FreeHand-rs ${PRODUCT_VER}\n`,
    'desktop/scripts/package-exe.ps1': fakePackageExe,
  });
  git(repo, ['init', '-q', '-b', 'main']);
  git(repo, ['config', 'user.email', 'release-tests@example.invalid']);
  git(repo, ['config', 'user.name', 'Release Tests']);
  git(repo, ['config', 'commit.gpgsign', 'false']);
  git(repo, ['add', '-A']);
  git(repo, ['commit', '-q', '-m', 'fixture']);

  const bare = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-release-bare-'));
  t.after(() => fs.rmSync(bare, { recursive: true, force: true }));
  git(bare, ['init', '--bare', '-q']);
  git(repo, ['remote', 'add', 'origin', bare]);
  git(repo, ['push', '-q', '-u', 'origin', 'main']);

  const mock = await withMock(t);
  const dummyPfx = path.join(os.tmpdir(), 'nonexistent-for-release-passthrough.pfx');
  const r = await runPwshAsync(RELEASE_SCRIPT, [
    '-Version', PRODUCT_VER,
    '-RepoRoot', repo,
    '-ApiBase', mock.url,
    '-Repo', REPO_SLUG,
    '-SkipTests',
    '-AllowSkipGate',
    '-Reason',
    'normal flow fixture: package-exe.ps1 is a fake script',
    '-AllowUnsigned',
    '-CommitMessage', 'release: v0.2.0.5 test',
    '-SignPfx', dummyPfx,
    '-SignPfxPassword', 'secret',
    '-TimestampUrl', 'http://timestamp.example.test/ts',
    '-RequireSigning',
  ], { env: cleanEnv() });
  assert.equal(r.status, 0, r.output);

  const capture = JSON.parse(fs.readFileSync(path.join(repo, 'dist', 'package-capture.json'), 'utf8').replace(/^\uFEFF/, ''));
  assert.equal(capture.ProductVersion, PRODUCT_VER);
  assert.equal(capture.SignPfx, dummyPfx);
  assert.equal(capture.SignPfxPassword, 'secret');
  assert.equal(capture.TimestampUrl, 'http://timestamp.example.test/ts');
  assert.equal(capture.RequireSigning, true);

  const iPackage = r.output.indexOf(`package-exe ${PRODUCT_VER}`);
  const iSource = r.output.indexOf(`package-source ${PRODUCT_VER}`);
  const iUpload = r.output.indexOf('uploaded ');
  assert.ok(iPackage >= 0 && iSource > iPackage && iUpload > iSource,
    `expected package-exe -> package-source -> upload order\n${r.output}`);

  // Release commit contains the file created by package-exe and was pushed to the local bare remote.
  assert.equal(git(repo, ['log', '-1', '--pretty=%s']), 'release: v0.2.0.5 test');
  assert.equal(git(repo, ['show', 'HEAD:desktop/build-stamp.txt']).trim(), 'built-by-fake-package-exe-0.2.0.5');
  assert.equal(git(repo, ['rev-parse', 'HEAD']), git(bare, ['rev-parse', 'refs/heads/main']));

  // Uploaded source zip was built from that release commit.
  const zipName = `freehand-rs-src-${PRODUCT_VER}.zip`;
  const up = uploadByName(mock, zipName);
  assert.ok(up, `missing upload ${zipName}`);
  const uploadedZip = path.join(os.tmpdir(), `fh-uploaded-${Date.now()}-${Math.random().toString(16).slice(2)}.zip`);
  fs.writeFileSync(uploadedZip, up.content);
  t.after(() => fs.rmSync(uploadedZip, { force: true }));
  const extracted = extractZip(uploadedZip);
  t.after(() => fs.rmSync(extracted, { recursive: true, force: true }));
  assert.equal(
    fs.readFileSync(path.join(extracted, 'freehand-rs', 'desktop', 'build-stamp.txt'), 'utf8').trim(),
    'built-by-fake-package-exe-0.2.0.5',
  );
  assert.equal(mock.state.releases.length, 1);
  assert.equal(mock.state.releases[0].draft, false);
});

// ---------------------------------------------------------------------------------------------------------
// package-exe.ps1 Authenticode signing
// ---------------------------------------------------------------------------------------------------------
function makePackageExeFixture(t, extraFiles = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-pkg-exe-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, 'desktop', 'scripts'), { recursive: true });
  fs.copyFileSync(PACKAGE_EXE_SCRIPT, path.join(dir, 'desktop', 'scripts', 'package-exe.ps1'));
  writeFiles(dir, {
    'desktop/package.json': `${JSON.stringify({
      name: 'freehand-desktop',
      version: '0.2.1',
      freehandProductVersion: '0.2.1',
    }, null, 2)}\n`,
    'desktop/src/updates.ts': [
      `export const DEVELOPMENT_PUBKEY_HEX = "${'1'.repeat(64)}";`,
      `export const RELEASE_UPDATE_PUBKEY_HEX = "${'2'.repeat(64)}";`,
      '',
    ].join('\n'),
    ...extraFiles,
  });
  return {
    dir,
    script: path.join(dir, 'desktop', 'scripts', 'package-exe.ps1'),
  };
}

test('package-exe DryRun: unsigned warning, RequireSigning failure, cert validation and SIGNTOOL resolution', (t) => {
  const { dir, script } = makePackageExeFixture(t);
  const dummyPfx = path.join(dir, 'certs', 'release.pfx');
  fs.mkdirSync(path.dirname(dummyPfx), { recursive: true });
  fs.writeFileSync(dummyPfx, 'not-a-real-pfx');

  // 1) No certificate: keeps existing unsigned behavior with a clear warning.
  let r = runPwsh(script, ['-DryRun'], { env: cleanEnv() });
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /\[警告\] 未提供 Authenticode 代码签名证书/);

  // 2) -RequireSigning without a certificate must fail.
  r = runPwsh(script, ['-DryRun', '-RequireSigning'], { env: cleanEnv() });
  assert.notEqual(r.status, 0);
  assert.match(r.output, /-RequireSigning 需要提供 -SignPfx 或 -SignCertThumbprint/);

  // 3) Both -SignPfx and -SignCertThumbprint are rejected.
  r = runPwsh(script, ['-DryRun', '-SignPfx', dummyPfx, '-SignCertThumbprint', 'A'.repeat(40)], { env: cleanEnv() });
  assert.notEqual(r.status, 0);
  assert.match(r.output, /只能二选一/);

  // 4) Malformed thumbprint and missing PFX are rejected.
  r = runPwsh(script, ['-DryRun', '-SignCertThumbprint', 'not-a-thumbprint'], { env: cleanEnv() });
  assert.notEqual(r.status, 0);
  assert.match(r.output, /40 位十六进制/);
  r = runPwsh(script, ['-DryRun', '-SignPfx', path.join(dir, 'missing.pfx')], { env: cleanEnv() });
  assert.notEqual(r.status, 0);
  assert.match(r.output, /签名证书文件不存在/);

  // 5) SIGNTOOL override: valid path -> DryRun succeeds and reports the plan; invalid path -> fails.
  const fakeSignTool = path.join(dir, 'fake-signtool.exe');
  fs.writeFileSync(fakeSignTool, 'stub');
  r = runPwsh(script, ['-DryRun', '-SignPfx', dummyPfx, '-TimestampUrl', 'http://timestamp.example.test/ts'], {
    env: cleanEnv({ SIGNTOOL: fakeSignTool }),
  });
  assert.equal(r.status, 0, r.output);
  assert.match(r.output, /Authenticode 签名：启用/);
  assert.ok(r.output.includes(`PFX=${dummyPfx}`));
  assert.ok(r.output.includes('http://timestamp.example.test/ts'));
  assert.ok(r.output.includes(fakeSignTool));

  r = runPwsh(script, ['-DryRun', '-SignPfx', dummyPfx], {
    env: cleanEnv({ SIGNTOOL: path.join(dir, 'missing-dir') }),
  });
  assert.notEqual(r.status, 0);
  assert.match(r.output, /找不到 signtool\.exe/);
  assert.match(r.output, /SIGNTOOL=/);
});

function findMakensis() {
  const candidates = [
    process.env.NSIS_PATH && path.join(process.env.NSIS_PATH, 'makensis.exe'),
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'runtime-medium', 'nsis-3.13', 'makensis.exe'),
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'tauri', 'NSIS-3.13', 'makensis.exe'),
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'tauri', 'NSIS', 'makensis.exe'),
  ].filter(Boolean);
  return candidates.find((p) => fs.existsSync(p)) || null;
}

test('package-exe Authenticode: signs staged exes then installer before version.json SHA (fake signtool)', (t) => {
  const makensis = findMakensis();
  if (!makensis) {
    t.skip('makensis.exe not available on this machine');
    return;
  }
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-pkg-flow-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, 'desktop', 'scripts'), { recursive: true });
  fs.copyFileSync(PACKAGE_EXE_SCRIPT, path.join(dir, 'desktop', 'scripts', 'package-exe.ps1'));
  writeFiles(dir, {
    'desktop/package.json': `${JSON.stringify({
      name: 'freehand-desktop',
      version: '0.2.1',
      freehandProductVersion: '0.2.1',
    }, null, 2)}\n`,
    'desktop/src/updates.ts': [
      `export const DEVELOPMENT_PUBKEY_HEX = "${'1'.repeat(64)}";`,
      `export const RELEASE_UPDATE_PUBKEY_HEX = "${'2'.repeat(64)}";`,
      '',
    ].join('\n'),
    'desktop/installer.nsi': [
      'Unicode true',
      'OutFile "${outfile}"',
      'InstallDir "$TEMP\\FreeHandTest"',
      'Section "Install"',
      'SectionEnd',
      '',
    ].join('\n'),
    'desktop/dist-app/win-unpacked/freehand-desktop.exe': 'desktop-exe-bytes',
    'crates/freehand-server/web/index.html': '<!doctype html><title>fixture</title>',
    'cargo-target/release/freehand-rs.exe': 'runtime-exe-bytes',
    'cargo-target/release/freehand-copilot-bridge.exe': 'bridge-exe-bytes',
    'certs/release.pfx': 'not-a-real-pfx',
  });

  const fakeSignTool = path.join(dir, 'fake-signtool.cmd');
  const logPath = path.join(dir, 'signtool.log');
  fs.writeFileSync(fakeSignTool, [
    '@echo off',
    'setlocal',
    '>>"%FAKE_SIGNTOOL_LOG%" echo %*',
    'for %%A in (%*) do set "LAST=%%~A"',
    '>>"%LAST%" echo SIGNED-BY-FAKE-SIGNTOOL',
    'exit /b 0',
    '',
  ].join('\r\n'));

  const pfx = path.join(dir, 'certs', 'release.pfx');
  const outDir = path.join(dir, 'out');
  const script = path.join(dir, 'desktop', 'scripts', 'package-exe.ps1');
  const r = runPwsh(script, [
    '-ProductVersion', '0.2.1',
    '-SkipBackendBuild',
    '-SkipBuild',
    '-SkipGates',
    '-SkipNpmInstall',
    '-OutputDir', outDir,
    '-SignPfx', pfx,
    '-SignPfxPassword', 'secret',
    '-TimestampUrl', 'http://timestamp.example.test/ts',
    '-RequireSigning',
  ], {
    env: cleanEnv({
      CARGO_TARGET_DIR: path.join(dir, 'cargo-target'),
      NSIS_PATH: path.dirname(makensis),
      SIGNTOOL: fakeSignTool,
      FAKE_SIGNTOOL_LOG: logPath,
    }),
  });
  assert.equal(r.status, 0, r.output);

  const lines = fs.readFileSync(logPath, 'utf8').split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  assert.equal(lines.length, 4, `expected 4 signtool calls:\n${lines.join('\n')}`);
  const signedNames = lines.map((line) => line.split(/\s+/).at(-1).split(/[\\/]/).pop().toLowerCase());
  assert.deepEqual(signedNames, [
    'freehand-rs.exe',
    'freehand-copilot-bridge.exe',
    'freehand-desktop.exe',
    'freehand_0.2.1_x64-setup.exe',
  ]);
  for (const line of lines) {
    assert.match(line, /\/fd sha256/);
    assert.match(line, /\/tr http:\/\/timestamp\.example\.test\/ts/);
    assert.match(line, /\/td sha256/);
    assert.match(line, /\/f /);
    assert.match(line, /\/p secret/);
  }

  const stageDir = path.join(dir, 'desktop', 'dist-app', 'stage', 'electron');
  for (const name of ['freehand-rs.exe', 'freehand-copilot-bridge.exe', 'freehand-desktop.exe']) {
    const text = fs.readFileSync(path.join(stageDir, name), 'utf8');
    assert.match(text, /SIGNED-BY-FAKE-SIGNTOOL/, `${name} must be signed in the stage directory`);
  }

  const outFile = path.join(outDir, 'FreeHand_0.2.1_x64-setup.exe');
  const installerBytes = fs.readFileSync(outFile);
  assert.match(installerBytes.toString('latin1'), /SIGNED-BY-FAKE-SIGNTOOL/, 'installer must be signed after makensis');
  const record = JSON.parse(fs.readFileSync(path.join(outDir, 'version.json'), 'utf8').replace(/^\uFEFF/, ''));
  assert.equal(record.bytes, installerBytes.length, 'version.json bytes must be post-signing');
  assert.equal(record.sha256, sha256(installerBytes), 'version.json sha256 must be post-signing');
});
