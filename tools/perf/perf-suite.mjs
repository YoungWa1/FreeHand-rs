#!/usr/bin/env node
// Cross-platform, offline performance suite for FreeHand-rs.
//
// It starts the real CLI/runtime, never calls a model or the network, and writes a JSON record with raw samples,
// p50/p95, binary SHA256, OS/architecture/commit metadata, and timings for:
//   - CLI cold/warm --version and --help startup
//   - `web --background --json` through the first successful authenticated `/api/ping`
//   - a synthetic 2,000-message session read (cold + warm), Markdown export, `sessions list`, and `sessions export`
//
// Example:
//   node tools/perf/perf-suite.mjs --bin target/release/freehand-rs --samples 5 --warmup 2 \
//     --json benchmarks/results/perf.json --baseline benchmarks/perf-baseline-0.2.2-win-release.json --max-regression-pct 15
//
// R7-10 gate policy (fail-closed):
//   - a missing or unreadable --baseline fails (exit 2) unless --bootstrap is passed explicitly; a bootstrap run is
//     marked in the JSON record (`bootstrap: true`, `comparison.bootstrap: true`).
//   - a regression is a p50 that grows more than --max-regression-pct (default 15%) AND more than the case's
//     absolute allowance (--max-regression-pct alone on a 20ms baseline can be pure noise).
//   - environment compatibility is checked before comparing: platform/arch/OS type/CPU count/memory must match
//     (blocks comparing numbers from different machines); CPU model/OS release differences are reported as warnings.
//   - cold CLI cases are a single first invocation; that is annotated in the record instead of being implied noisy.
//
// Exit codes: 0 success, 2 usage/runtime error, 3 regression over the requested threshold.
import { execFileSync, spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { performance } from 'node:perf_hooks';
import { fileURLToPath, pathToFileURL } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const VERSION = 1;
export const ENVIRONMENT_SCHEMA_VERSION = 2;
export const DEFAULT_MAX_REGRESSION_PCT = 15;
const DEFAULT_OPTIONS = {
  bin: '',
  samples: 5,
  warmup: 2,
  messages: 2000,
  json: '',
  label: '',
  baseline: '',
  maxRegressionPct: DEFAULT_MAX_REGRESSION_PCT,
  bootstrap: false,
  recordOnly: false,
  allowEnvMismatch: false,
  tempDir: '',
  timeoutMs: 60_000,
};

// Absolute allowances (same unit as the case) that must ALSO be exceeded before a relative overrun is a regression.
// Without them a 15% threshold on a 20 ms CLI startup is 3 ms, indistinguishable from scheduler noise.
const ABS_LIMIT_MS_BY_CASE = [
  [/^cli_(version|help)_(cold|warm)$/, 5],
  [/^web_background_to_ping$/, 200],
  [/^web_daemon_peak_rss$/, 8 * 1024 * 1024],
  [/^long_session_read_cold$/, 30],
  [/^long_session_read_warm$/, 10],
  [/^long_session_export_md$/, 20],
  [/^sessions_list_long$/, 50],
  [/^sessions_export_cli_long$/, 50],
];

export function absLimitFor(name, unit) {
  for (const [pattern, limit] of ABS_LIMIT_MS_BY_CASE) {
    if (pattern.test(name)) return unit === 's' ? limit / 1000 : limit;
  }
  return 0;
}

export function percentile(sorted, p) {
  if (!sorted.length) return null;
  const rank = Math.max(1, Math.ceil((p / 100) * sorted.length));
  return sorted[Math.min(sorted.length - 1, rank - 1)];
}

export function summarize(samples, unit = 'ms', extra = {}) {
  if (!samples.length) throw new Error('cannot summarize an empty sample set');
  const sorted = [...samples].map(Number).sort((a, b) => a - b);
  const round = (value) => Math.round(value * 1000) / 1000;
  const mean = sorted.reduce((sum, value) => sum + value, 0) / sorted.length;
  return {
    n: sorted.length,
    unit,
    samples: sorted.map(round),
    p50: round(percentile(sorted, 50)),
    p95: round(percentile(sorted, 95)),
    min: round(sorted[0]),
    max: round(sorted.at(-1)),
    mean: round(mean),
    ...extra,
  };
}

function usage() {
  return `usage: node tools/perf/perf-suite.mjs [options]

options:
  --bin PATH                  freehand-rs/freehand executable (auto-detected release, then debug)
  --samples N                 measured samples per workload (default 5)
  --warmup N                  discarded warmup samples (default 2)
  --messages N                synthetic long-session message count (default 2000)
  --json FILE                 write the complete JSON record
  --label TEXT                human label stored in the record
  --baseline FILE             compare this result's p50 values with a baseline JSON (fail-closed if missing)
  --bootstrap                 explicitly allow a missing/unusable --baseline and mark this run as bootstrapping
  --max-regression-pct N      fail when a p50 grows more than N percent AND the absolute allowance (default 15)
  --allow-env-mismatch        downgrade incompatible OS/CPU/memory environment to a warning (platform/arch still fail)
  --temp-dir DIR              create isolated fixtures below DIR (default os.tmpdir())
  --timeout-ms MS             per-process timeout (default 60000)
  --help                      show this help`;
}

export function parseArgs(argv) {
  const options = { ...DEFAULT_OPTIONS };
  for (let i = 0; i < argv.length; i++) {
    const key = argv[i];
    const value = () => {
      if (i + 1 >= argv.length) throw new Error(`${key} needs a value`);
      return argv[++i];
    };
    if (key === '--help' || key === '-h') options.help = true;
    else if (key === '--bin') options.bin = value();
    else if (key === '--samples') options.samples = Number(value());
    else if (key === '--warmup') options.warmup = Number(value());
    else if (key === '--messages') options.messages = Number(value());
    else if (key === '--json') options.json = value();
    else if (key === '--label') options.label = value();
    else if (key === '--baseline') options.baseline = value();
    else if (key === '--max-regression-pct') options.maxRegressionPct = Number(value());
    else if (key === '--bootstrap') options.bootstrap = true;
    else if (key === '--record-only') options.recordOnly = true;
    else if (key === '--allow-env-mismatch') options.allowEnvMismatch = true;
    else if (key === '--temp-dir') options.tempDir = value();
    else if (key === '--timeout-ms') options.timeoutMs = Number(value());
    else throw new Error(`unknown argument: ${key}`);
  }
  for (const name of ['samples', 'warmup', 'messages', 'timeoutMs']) {
    if (!Number.isInteger(options[name]) || options[name] < 0) throw new Error(`${name} must be a non-negative integer`);
  }
  if (!Number.isFinite(options.maxRegressionPct) || options.maxRegressionPct < 0) {
    throw new Error('maxRegressionPct must be a non-negative number');
  }
  if (options.samples < 1) throw new Error('--samples must be at least 1');
  if (!Number.isInteger(options.messages) || options.messages < 2) throw new Error('--messages must be an integer >= 2');
  return options;
}

function findBinary(explicit) {
  if (explicit) {
    const resolved = path.resolve(explicit);
    if (!fs.existsSync(resolved)) throw new Error(`binary not found: ${resolved}`);
    return resolved;
  }
  const roots = [];
  if (process.env.CARGO_TARGET_DIR) roots.push(path.resolve(process.env.CARGO_TARGET_DIR));
  roots.push(path.join(REPO_ROOT, 'target'));
  const names = process.platform === 'win32' ? ['freehand-rs.exe', 'freehand.exe'] : ['freehand-rs', 'freehand'];
  for (const root of roots) {
    for (const profile of ['release', 'debug']) {
      for (const name of names) {
        const candidate = path.join(root, profile, name);
        if (fs.existsSync(candidate)) return candidate;
      }
    }
  }
  throw new Error('freehand binary not found; pass --bin PATH');
}

function sha256File(file) {
  const hash = crypto.createHash('sha256');
  const fd = fs.openSync(file, 'r');
  const buffer = Buffer.allocUnsafe(1024 * 1024);
  try {
    while (true) {
      const count = fs.readSync(fd, buffer, 0, buffer.length, null);
      if (!count) break;
      hash.update(buffer.subarray(0, count));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest('hex');
}

function commandOutput(file, args) {
  try {
    return execFileSync(file, args, { cwd: REPO_ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  } catch {
    return null;
  }
}

function metadata(binary) {
  const stat = fs.statSync(binary);
  return {
    generated_at: new Date().toISOString(),
    commit: commandOutput('git', ['rev-parse', 'HEAD']),
    binary: {
      path: binary,
      size_bytes: stat.size,
      sha256: sha256File(binary),
    },
    environment: {
      schema_version: ENVIRONMENT_SCHEMA_VERSION,
      platform: process.platform,
      os_type: os.type(),
      os_release: os.release(),
      arch: process.arch,
      os_version: os.version(),
      cpu_model: os.cpus()[0]?.model || '',
      cpu_count: os.cpus().length,
      cpu_speed_mhz: os.cpus()[0]?.speed || 0,
      total_memory_bytes: os.totalmem(),
      free_memory_bytes: os.freemem(),
      node: process.version,
    },
  };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function removeTree(dir) {
  for (let attempt = 0; attempt < 20; attempt++) {
    try {
      fs.rmSync(dir, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 });
      return;
    } catch (error) {
      if (attempt === 19) throw error;
      await sleep(100);
    }
  }
}

function cleanEnv(home, tempRoot) {
  const env = {
    ...process.env,
    FREEHAND_HOME: home,
    TMPDIR: tempRoot,
    TEMP: tempRoot,
    TMP: tempRoot,
    NO_COLOR: '1',
  };
  delete env.FREEHAND_BIN;
  return env;
}

function runProcess(bin, args, { env, cwd, timeoutMs = 60_000, capture = true } = {}) {
  return new Promise((resolve, reject) => {
    const started = performance.now();
    const child = spawn(bin, args, {
      cwd,
      env,
      stdio: ['ignore', capture ? 'pipe' : 'ignore', capture ? 'pipe' : 'ignore'],
      windowsHide: true,
    });
    let stdout = '';
    let stderr = '';
    if (capture) {
      child.stdout.on('data', (data) => (stdout += data.toString()));
      child.stderr.on('data', (data) => (stderr += data.toString()));
    }
    const timer = setTimeout(() => {
      child.kill();
      reject(new Error(`process timed out after ${timeoutMs} ms: ${bin} ${args.join(' ')}`));
    }, timeoutMs);
    child.on('error', (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on('close', (code, signal) => {
      clearTimeout(timer);
      resolve({
        duration_ms: performance.now() - started,
        code,
        signal,
        stdout,
        stderr,
        stdout_bytes: Buffer.byteLength(stdout),
      });
    });
  });
}

function httpRequest(port, method, urlPath, headers = {}, body = '', timeoutMs = 60_000) {
  return new Promise((resolve, reject) => {
    const request = http.request(
      { host: '127.0.0.1', port, method, path: urlPath, headers, timeout: timeoutMs, agent: false },
      (response) => {
        const chunks = [];
        response.on('data', (chunk) => chunks.push(chunk));
        response.on('end', () => {
          const data = Buffer.concat(chunks);
          resolve({ status: response.statusCode, bytes: data.length, body: data });
        });
      },
    );
    request.on('timeout', () => request.destroy(new Error('HTTP request timed out')));
    request.on('error', reject);
    if (body) request.write(body);
    request.end();
  });
}

function waitForWebUrl(child, timeoutMs) {
  return new Promise((resolve, reject) => {
    let stdout = '';
    let stderr = '';
    let settled = false;
    const finish = (error, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (error) reject(error);
      else resolve(value);
    };
    const inspect = () => {
      for (const line of stdout.split(/\r?\n/)) {
        const trimmed = line.trim();
        if (!trimmed.startsWith('{')) continue;
        try {
          const parsed = JSON.parse(trimmed);
          if (typeof parsed.url === 'string') {
            const url = new URL(parsed.url);
            finish(null, { url, port: Number(url.port), token: url.searchParams.get('token') || '' });
            return;
          }
        } catch {
          // A partial/non-JSON line is retried when more bytes arrive.
        }
      }
    };
    const timer = setTimeout(() => {
      child.kill();
      finish(new Error(`web did not print a URL within ${timeoutMs} ms; stdout=${JSON.stringify(stdout)} stderr=${JSON.stringify(stderr)}`));
    }, timeoutMs);
    child.stdout.on('data', (data) => {
      stdout += data.toString();
      inspect();
    });
    child.stderr.on('data', (data) => (stderr += data.toString()));
    child.on('error', (error) => finish(error));
    child.on('close', (code) => {
      inspect();
      if (!settled) {
        finish(new Error(`web exited before printing a URL (code ${code}); stdout=${JSON.stringify(stdout)} stderr=${JSON.stringify(stderr)}`));
      }
    });
  });
}

async function waitForPing(port, token, timeoutMs) {
  const headers = { Authorization: `Bearer ${token}` };
  const deadline = performance.now() + timeoutMs;
  let lastError = null;
  while (performance.now() < deadline) {
    try {
      const response = await httpRequest(port, 'GET', '/api/ping', headers, '', 5_000);
      if (response.status === 200) return response;
      lastError = new Error(`GET /api/ping answered HTTP ${response.status}`);
    } catch (error) {
      lastError = error;
    }
    await sleep(25);
  }
  throw new Error(`authenticated GET /api/ping did not answer 200: ${lastError?.message || 'timeout'}`);
}

async function launchWeb(bin, root, timeoutMs) {
  const home = path.join(root, 'home');
  const cwd = path.join(root, 'work');
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  const env = cleanEnv(home, root);
  const started = performance.now();
  const child = spawn(bin, ['web', '--background', '--json'], {
    cwd,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
    windowsHide: true,
  });
  const info = await waitForWebUrl(child, timeoutMs);
  const reply = await waitForPing(info.port, info.token, timeoutMs);
  return {
    child,
    home,
    cwd,
    port: info.port,
    token: info.token,
    headers: { Authorization: `Bearer ${info.token}` },
    launch_to_ping_ms: performance.now() - started,
    ping_response_bytes: reply.bytes,
  };
}

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch {
    return null;
  }
}

async function peakRss(pid, env) {
  if (!Number.isInteger(pid) || pid <= 0) return null;
  try {
    if (process.platform === 'win32') {
      const output = execFileSync(
        'powershell.exe',
        ['-NoProfile', '-Command', `(Get-Process -Id ${pid}).PeakWorkingSet64`],
        { encoding: 'utf8', env, stdio: ['ignore', 'pipe', 'ignore'] },
      ).trim();
      const value = Number(output);
      return Number.isFinite(value) ? value : null;
    }
    if (process.platform === 'linux') {
      const status = fs.readFileSync(`/proc/${pid}/status`, 'utf8');
      const match = status.match(/^VmHWM:\s+(\d+)\s+kB$/m);
      return match ? Number(match[1]) * 1024 : null;
    }
    const output = execFileSync('/bin/ps', ['-o', 'rss=', '-p', String(pid)], {
      encoding: 'utf8',
      env,
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    const value = Number(output);
    return Number.isFinite(value) ? value * 1024 : null;
  } catch {
    return null;
  }
}

async function stopWeb(server, timeoutMs) {
  const { port, headers, home } = server;
  try {
    await httpRequest(
      port,
      'POST',
      '/api/shutdown',
      { ...headers, Origin: `http://127.0.0.1:${port}`, 'Content-Type': 'application/json' },
      '{}',
      5_000,
    );
  } catch {
    // The daemon may already have stopped or the port may already be closed.
  }
  const deadline = performance.now() + Math.min(5_000, timeoutMs);
  while (performance.now() < deadline) {
    try {
      await httpRequest(port, 'GET', '/api/ping', headers, '', 1_000);
      await sleep(50);
    } catch {
      break;
    }
  }
  const state = readJson(path.join(home, 'web.json'));
  const pid = Number(state?.pid);
  if (Number.isInteger(pid) && pid > 0 && pid !== process.pid) {
    try {
      process.kill(pid, 'SIGTERM');
    } catch {
      // Already gone.
    }
  }
  if (!server.child.killed) {
    try {
      server.child.kill();
    } catch {
      // Already gone.
    }
  }
}

async function measureCliProcesses(bin, args, warmup, samples, env, timeoutMs, validate) {
  const first = await runProcess(bin, args, { env, timeoutMs });
  validate(first);
  const warm = [];
  for (let i = 0; i < warmup; i++) {
    const result = await runProcess(bin, args, { env, timeoutMs });
    validate(result);
  }
  for (let i = 0; i < samples; i++) {
    const result = await runProcess(bin, args, { env, timeoutMs });
    validate(result);
    warm.push(result.duration_ms);
  }
  return { cold: first.duration_ms, warm };
}

function requireSuccess(result, what) {
  if (result.code !== 0) {
    throw new Error(`${what} exited ${result.code}: ${result.stderr.trim() || result.stdout.trim()}`);
  }
}

function makeSessionFixture(home, cwd, sid, messages) {
  const dir = path.join(home, 'sessions', sid);
  fs.mkdirSync(path.join(dir, '.state'), { recursive: true });
  fs.mkdirSync(path.join(dir, 'log'), { recursive: true });
  const pad = 'x'.repeat(150);
  const items = [];
  const journal = [];
  for (let i = 0; i < messages; i++) {
    const user = i % 2 === 0;
    const text = `message ${i} ${pad}`;
    items.push(user ? { role: 'user', content: text } : { role: 'assistant', content: text });
    journal.push(JSON.stringify({ kind: user ? 'user' : 'assistant', text, at: 1_700_000_000 + i }));
  }
  const transcript = `${JSON.stringify({ items }, null, 1)}\n`;
  const journalText = `${journal.join('\n')}\n`;
  const created = '2026-01-01T00:00:00+0000';
  fs.writeFileSync(path.join(dir, 'transcript.json'), transcript);
  fs.writeFileSync(path.join(dir, 'log', 'journal.jsonl'), journalText);
  // Deliberately omit `preview`: `sessions list` then exercises the legacy transcript-title fallback.
  fs.writeFileSync(
    path.join(dir, 'session.json'),
    `${JSON.stringify({ id: sid, cwd, project: cwd, created, interactive: false }, null, 1)}\n`,
  );
  fs.writeFileSync(
    path.join(dir, 'config.json'),
    `${JSON.stringify({ model: 'bench-model', provider: 'openai-chat', api_base: 'http://127.0.0.1:9/v1' }, null, 1)}\n`,
  );
  fs.writeFileSync(path.join(dir, 'prompt.md'), 'bench\n');
  fs.writeFileSync(path.join(dir, 'task.md'), 'bench task\n');
  fs.writeFileSync(
    path.join(dir, '.state', 'meta.json'),
    `${JSON.stringify(
      {
        status: 'done',
        turn: messages,
        model_calls: Math.floor(messages / 2),
        tool_calls: 0,
        input_tokens: 0,
        cached_tokens: 0,
        cache_write_tokens: 0,
        output_tokens: 0,
        cost_usd: 0,
      },
      null,
      1,
    )}\n`,
  );
  return {
    id: sid,
    transcript_bytes: Buffer.byteLength(transcript),
    journal_bytes: Buffer.byteLength(journalText),
  };
}

async function timedHttp(port, urlPath, headers, timeoutMs) {
  const started = performance.now();
  const response = await httpRequest(port, 'GET', urlPath, headers, '', timeoutMs);
  return { duration_ms: performance.now() - started, response };
}

async function benchWebStartup(bin, tempBase, options) {
  const warm = [];
  const rssSamples = [];
  let responseBytes = null;
  for (let i = 0; i < options.warmup + options.samples; i++) {
    const root = fs.mkdtempSync(path.join(tempBase, 'fh-perf-web-'));
    let server = null;
    try {
      server = await launchWeb(bin, root, options.timeoutMs);
      const state = readJson(path.join(server.home, 'web.json'));
      const rss = await peakRss(Number(state?.pid), cleanEnv(server.home, root));
      if (i >= options.warmup) {
        warm.push(server.launch_to_ping_ms);
        responseBytes = server.ping_response_bytes;
        if (rss !== null) rssSamples.push(rss);
      }
    } finally {
      if (server) await stopWeb(server, options.timeoutMs);
      await removeTree(root);
    }
  }
  return {
    startup: summarize(warm, 'ms', { response_bytes: responseBytes }),
    peak_rss: rssSamples.length ? summarize(rssSamples, 'bytes') : null,
  };
}

async function benchLongSession(bin, tempBase, options) {
  const root = fs.mkdtempSync(path.join(tempBase, 'fh-perf-long-'));
  const home = path.join(root, 'home');
  const cwd = path.join(root, 'work');
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  const fixtureCount = options.samples + 2;
  const fixtures = [];
  for (let i = 0; i < fixtureCount; i++) {
    fixtures.push(makeSessionFixture(home, cwd, `bench-long-${process.pid}-${i}`, options.messages));
  }
  let server = null;
  try {
    server = await launchWeb(bin, root, options.timeoutMs);
    const httpSamples = { cold: [], warm: [], export_md: [] };
    let responseBytes = 0;
    let exportBytes = 0;

    // Consume a dedicated fixture for server warmup, leaving `fixtures[0..samples-1]` cold for the measured reads.
    const warmupFixture = fixtures.at(-1);
    await httpRequest(server.port, 'GET', `/api/sessions/${warmupFixture.id}`, server.headers, '', options.timeoutMs);
    await httpRequest(
      server.port,
      'GET',
      `/api/sessions/${warmupFixture.id}/export?format=md`,
      server.headers,
      '',
      options.timeoutMs,
    );

    for (let i = 0; i < options.samples; i++) {
      const fixture = fixtures[i];
      const cold = await timedHttp(server.port, `/api/sessions/${fixture.id}`, server.headers, options.timeoutMs);
      if (cold.response.status !== 200) throw new Error(`cold session read answered HTTP ${cold.response.status}`);
      httpSamples.cold.push(cold.duration_ms);
      responseBytes = cold.response.bytes;
    }

    const warmFixture = fixtures[0];
    for (let i = 0; i < options.warmup; i++) {
      const response = await httpRequest(
        server.port,
        'GET',
        `/api/sessions/${warmFixture.id}`,
        server.headers,
        '',
        options.timeoutMs,
      );
      if (response.status !== 200) throw new Error(`warmup session read answered HTTP ${response.status}`);
    }
    for (let i = 0; i < options.samples; i++) {
      const warm = await timedHttp(
        server.port,
        `/api/sessions/${warmFixture.id}`,
        server.headers,
        options.timeoutMs,
      );
      if (warm.response.status !== 200) throw new Error(`warm session read answered HTTP ${warm.response.status}`);
      httpSamples.warm.push(warm.duration_ms);
      responseBytes = warm.response.bytes;
    }

    const exportFixture = fixtures.at(-2);
    for (let i = 0; i < options.warmup; i++) {
      const response = await httpRequest(
        server.port,
        'GET',
        `/api/sessions/${exportFixture.id}/export?format=md`,
        server.headers,
        '',
        options.timeoutMs,
      );
      if (response.status !== 200) throw new Error(`warmup export answered HTTP ${response.status}`);
    }
    for (let i = 0; i < options.samples; i++) {
      const exported = await timedHttp(
        server.port,
        `/api/sessions/${exportFixture.id}/export?format=md`,
        server.headers,
        options.timeoutMs,
      );
      if (exported.response.status !== 200) {
        throw new Error(`session export answered HTTP ${exported.response.status}`);
      }
      httpSamples.export_md.push(exported.duration_ms);
      exportBytes = exported.response.bytes;
    }

    const env = cleanEnv(home, root);
    const listArgs = ['sessions', 'list', '--all', '--limit', String(fixtures.length)];
    const listSamples = [];
    let listOutputBytes = 0;
    for (let i = 0; i < options.warmup + options.samples; i++) {
      const result = await runProcess(bin, listArgs, { env, cwd, timeoutMs: options.timeoutMs });
      requireSuccess(result, 'sessions list');
      if (!result.stdout.includes(fixtures[0].id)) throw new Error('sessions list omitted the synthetic session');
      if (i >= options.warmup) listSamples.push(result.duration_ms);
      listOutputBytes = result.stdout_bytes;
    }

    const cliExportArgs = ['sessions', 'export', warmFixture.id];
    const cliExportSamples = [];
    let cliExportBytes = 0;
    for (let i = 0; i < options.warmup + options.samples; i++) {
      const result = await runProcess(bin, cliExportArgs, { env, cwd, timeoutMs: options.timeoutMs });
      requireSuccess(result, 'sessions export');
      if (result.stdout_bytes < options.messages) throw new Error('sessions export output was unexpectedly short');
      if (i >= options.warmup) cliExportSamples.push(result.duration_ms);
      cliExportBytes = result.stdout_bytes;
    }

    const state = readJson(path.join(server.home, 'web.json'));
    const peak = await peakRss(Number(state?.pid), env);
    return {
      cases: {
        long_session_read_cold: summarize(httpSamples.cold, 'ms', { response_bytes: responseBytes }),
        long_session_read_warm: summarize(httpSamples.warm, 'ms', { response_bytes: responseBytes }),
        long_session_export_md: summarize(httpSamples.export_md, 'ms', { response_bytes: exportBytes }),
        sessions_list_long: summarize(listSamples, 'ms', { output_bytes: listOutputBytes }),
        sessions_export_cli_long: summarize(cliExportSamples, 'ms', { output_bytes: cliExportBytes }),
      },
      details: {
        messages: options.messages,
        sessions: fixtures.length,
        transcript_bytes: fixtures[0].transcript_bytes,
        journal_bytes: fixtures[0].journal_bytes,
        daemon_peak_rss_bytes: peak,
      },
    };
  } finally {
    if (server) await stopWeb(server, options.timeoutMs);
    await removeTree(root);
  }
}

function legacyCases(record) {
  const cases = new Map();
  if (!record || typeof record !== 'object') return cases;
  if (record.results && typeof record.results === 'object') {
    for (const [name, row] of Object.entries(record.results)) {
      if (!row || typeof row !== 'object') continue;
      const value = typeof row.p50 === 'number' ? row.p50 : typeof row.median === 'number' ? row.median : null;
      if (value !== null) cases.set(name, { value, unit: row.unit || 'ms' });
    }
  }
  if (typeof record.cold_ms === 'number') cases.set('long_session_read_cold', { value: record.cold_ms, unit: 'ms' });
  if (typeof record.warm_median_ms === 'number') {
    cases.set('long_session_read_warm', { value: record.warm_median_ms, unit: 'ms' });
  }
  return cases;
}

export function compareRecords(baseline, candidate, maxRegressionPct, options = {}) {
  const before = legacyCases(baseline);
  const after = legacyCases(candidate);
  const names = [...new Set([...before.keys(), ...after.keys()])].sort();
  const rows = [];
  const regressions = [];
  for (const name of names) {
    const left = before.get(name);
    const right = after.get(name);
    if (!left || !right) {
      // 0.2.2.5: a baseline workload that disappeared from the candidate is a regression (renaming/deleting a
      // workload must not silently escape the comparison); a genuinely new candidate case is informational.
      const row = {
        name,
        baseline: left?.value ?? null,
        candidate: right?.value ?? null,
        unit: left?.unit || right?.unit || '',
        delta_pct: null,
        status: left ? 'REGRESSION' : 'new',
      };
      rows.push(row);
      if (left) regressions.push(row);
      continue;
    }
    const leftValue = left.unit === 's' ? left.value * 1000 : left.value;
    const rightValue = right.unit === 's' ? right.value * 1000 : right.value;
    const delta = leftValue === 0 ? 0 : ((rightValue - leftValue) / leftValue) * 100;
    const absDelta = rightValue - leftValue;
    const absLimit = options.absLimits?.[name] ?? absLimitFor(name, left.unit);
    // Both the relative threshold AND the absolute allowance must be exceeded; this keeps a 15% gate meaningful
    // on noisy millisecond workloads while still catching a real multi-millisecond/megabyte growth.
    const failed = delta > maxRegressionPct && absDelta > absLimit;
    const row = {
      name,
      baseline: left.value,
      candidate: right.value,
      unit: left.unit,
      delta_pct: Math.round(delta * 100) / 100,
      abs_delta: Math.round(absDelta * 1000) / 1000,
      abs_limit: absLimit,
      status: failed ? 'REGRESSION' : 'ok',
    };
    rows.push(row);
    if (failed) regressions.push(row);
  }
  const overlap = rows.some((row) => row.delta_pct !== null);
  return { rows, regressions, overlap };
}

// Environment compatibility. platform/arch always block; the "hard" fields describe machine capacity and
// must match as well; the "advisory" fields are reported but do not block (GitHub hosted runners vary in CPU model
// and patch level without changing performance class). Older baselines lacking a field are compatible on that field.
const HARD_ENV_FIELDS = ['platform', 'arch', 'os_type', 'cpu_count', 'total_memory_bytes'];
const ADVISORY_ENV_FIELDS = ['os_release', 'os_version', 'cpu_model', 'cpu_speed_mhz'];
export function compareEnvironment(baselineEnv, candidateEnv) {
  const base = baselineEnv || {};
  const cand = candidateEnv || {};
  const mismatches = [];
  const warnings = [];
  for (const key of HARD_ENV_FIELDS) {
    if (base[key] === undefined || cand[key] === undefined) continue;
    if (base[key] !== cand[key]) {
      mismatches.push({ field: key, baseline: base[key], candidate: cand[key] });
    }
  }
  for (const key of ADVISORY_ENV_FIELDS) {
    if (base[key] === undefined || cand[key] === undefined) continue;
    if (base[key] !== cand[key]) {
      warnings.push({ field: key, baseline: base[key], candidate: cand[key] });
    }
  }
  const platformOk = !mismatches.some((m) => m.field === 'platform' || m.field === 'arch');
  return { compatible: mismatches.length === 0, platform_ok: platformOk, mismatches, warnings };
}

// Fail-closed baseline loading (R7-10). Missing or unreadable baseline is an error unless --bootstrap was passed
// explicitly; a bootstrap run is always marked in the record so it can never be mistaken for a gated run.
export function loadBaseline(baselinePath, { bootstrap = false } = {}) {
  const resolved = path.resolve(baselinePath);
  if (!fs.existsSync(resolved)) {
    if (bootstrap) return { baseline: null, bootstrap: true, reason: 'baseline-missing', resolved };
    throw new Error(`baseline not found: ${resolved} (fail-closed; pass --bootstrap to record a new baseline explicitly)`);
  }
  let baseline = null;
  let reason = '';
  try {
    baseline = JSON.parse(fs.readFileSync(resolved, 'utf8'));
    if (!baseline || typeof baseline !== 'object' || Array.isArray(baseline)) {
      baseline = null;
      reason = 'baseline-not-object';
    }
  } catch (error) {
    reason = `baseline-invalid-json: ${error.message}`;
  }
  if (!baseline) {
    if (bootstrap) return { baseline: null, bootstrap: true, reason, resolved };
    throw new Error(`baseline unusable ${resolved}: ${reason} (fail-closed; pass --bootstrap to record a new baseline explicitly)`);
  }
  // 0.2.2.5: a bootstrap record is never a comparison anchor; it may only be replaced by another bootstrap run.
  if (baseline.bootstrap === true) {
    if (bootstrap) return { baseline: null, bootstrap: true, reason: 'baseline-is-bootstrap', resolved };
    throw new Error(`baseline unusable ${resolved}: baseline-is-bootstrap (fail-closed; record a real compared baseline first)`);
  }
  return { baseline, bootstrap: false, reason: '', resolved };
}

function printComparison(comparison, baseline, candidate, maxPct) {
  const labelA = baseline.label || baseline.metadata?.binary?.sha256?.slice(0, 12) || baseline.binary?.sha256?.slice(0, 12) || 'baseline';
  const labelB = candidate.label || candidate.metadata?.binary?.sha256?.slice(0, 12) || candidate.binary?.sha256?.slice(0, 12) || 'candidate';
  console.log(`comparison (${labelA} -> ${labelB}, max regression ${maxPct}% + absolute allowance):`);
  const width = Math.max(24, ...comparison.rows.map((row) => row.name.length)) + 2;
  console.log(`${'case'.padEnd(width)}${'baseline'.padStart(14)}${'candidate'.padStart(14)}${'delta'.padStart(10)}${'abs+'.padStart(12)}  status`);
  for (const row of comparison.rows) {
    const base = row.baseline === null ? '-' : row.baseline.toFixed(2);
    const candidateValue = row.candidate === null ? '-' : row.candidate.toFixed(2);
    const delta = row.delta_pct === null ? '-' : `${row.delta_pct >= 0 ? '+' : ''}${row.delta_pct.toFixed(1)}%`;
    const absDelta = row.abs_delta === undefined ? '-' : row.abs_delta.toFixed(2);
    console.log(`${row.name.padEnd(width)}${base.padStart(14)}${candidateValue.padStart(14)}${delta.padStart(10)}${absDelta.padStart(12)}  ${row.status} ${row.unit}`);
  }
}


export async function runSuite(options) {
  const bin = findBinary(options.bin);
  const tempBase = options.tempDir ? path.resolve(options.tempDir) : os.tmpdir();
  fs.mkdirSync(tempBase, { recursive: true });
  const tempRoot = fs.mkdtempSync(path.join(tempBase, 'fh-perf-root-'));
  fs.mkdirSync(path.join(tempRoot, 'home'), { recursive: true });
  fs.mkdirSync(path.join(tempRoot, 'work'), { recursive: true });
  const env = cleanEnv(path.join(tempRoot, 'home'), tempRoot);
  try {
    console.log(`perf suite: ${bin}`);
    console.log(`metadata: commit=${commandOutput('git', ['rev-parse', '--short', 'HEAD']) || 'unknown'} platform=${process.platform}/${process.arch} node=${process.version}`);

    const versionCheck = (result) => {
      requireSuccess(result, '--version');
      if (!/freehand/i.test(result.stdout)) throw new Error(`--version output looked wrong: ${result.stdout}`);
    };
    const helpCheck = (result) => {
      requireSuccess(result, '--help');
      if (!/(usage:|用法)/i.test(result.stdout)) throw new Error(`--help output looked wrong: ${result.stdout.slice(0, 120)}`);
    };
    console.log('measuring CLI cold/warm startup...');
    const version = await measureCliProcesses(bin, ['--version'], options.warmup, options.samples, env, options.timeoutMs, versionCheck);
    const help = await measureCliProcesses(bin, ['--help'], options.warmup, options.samples, env, options.timeoutMs, helpCheck);

    console.log('measuring web --background -> /api/ping...');
    const web = await benchWebStartup(bin, tempRoot, options);
    console.log(`measuring ${options.messages}-message session read/list/export...`);
    const long = await benchLongSession(bin, tempRoot, options);

    const COLD_NOTE = 'cold case is a single first invocation (OS file cache cannot be reset in-process); warm cases are multi-sampled';
    const results = {
      cli_version_cold: summarize([version.cold], 'ms', { sampling: 'single-first-invocation', annotation: COLD_NOTE }),
      cli_version_warm: summarize(version.warm, 'ms'),
      cli_help_cold: summarize([help.cold], 'ms', { sampling: 'single-first-invocation', annotation: COLD_NOTE }),
      cli_help_warm: summarize(help.warm, 'ms'),
      web_background_to_ping: web.startup,
    };
    if (web.peak_rss) results.web_daemon_peak_rss = web.peak_rss;
    Object.assign(results, long.cases);

    const base = metadata(bin);
    const record = {
      schema_version: VERSION,
      environment_schema_version: ENVIRONMENT_SCHEMA_VERSION,
      label: options.label || `${process.platform}/${process.arch} ${path.basename(bin)}`,
      generated_at: base.generated_at,
      commit: base.commit,
      binary: base.binary,
      environment: base.environment,
      parameters: {
        samples: options.samples,
        warmup: options.warmup,
        messages: options.messages,
        max_regression_pct: options.maxRegressionPct,
        cold_definition: 'first invocation of each CLI shape before warmup; warm cases use N discarded warmups then N samples',
        cold_annotation: COLD_NOTE,
      },
      results,
      details: {
        web: { response_bytes: web.startup.response_bytes },
        long_session: long.details,
      },
    };

    for (const [name, row] of Object.entries(results)) {
      console.log(`  ${name.padEnd(30)} p50=${row.p50.toFixed(2)} p95=${row.p95.toFixed(2)} ${row.unit}`);
    }

    let exitCode = 0;
    if (options.baseline) {
      const loaded = loadBaseline(options.baseline, { bootstrap: options.bootstrap });
      const baselinePath = loaded.resolved;
      if (loaded.bootstrap) {
        record.bootstrap = true;
        record.comparison = {
          baseline: baselinePath,
          bootstrap: true,
          bootstrap_reason: loaded.reason,
          max_regression_pct: options.maxRegressionPct,
          rows: [],
        };
        console.warn(`perf-suite: --bootstrap set; no usable baseline at ${baselinePath} (${loaded.reason}); recording a bootstrap run`);
      } else {
        const baseline = loaded.baseline;
        const baselineEnv = baseline.environment || baseline.metadata?.environment;
        if (baselineEnv) {
          const envCheck = compareEnvironment(baselineEnv, record.environment);
          record.comparison = { ...(record.comparison || {}), environment: envCheck };
          if (!envCheck.platform_ok) {
            throw new Error(
              `baseline platform/arch mismatch: baseline=${baselineEnv.platform}/${baselineEnv.arch}, ` +
                `candidate=${record.environment.platform}/${record.environment.arch}`,
            );
          }
          if (envCheck.mismatches.length) {
            const detail = envCheck.mismatches.map((m) => `${m.field} ${m.baseline} != ${m.candidate}`).join('; ');
            if (!options.allowEnvMismatch) {
              throw new Error(`baseline environment mismatch (fail-closed; pass --allow-env-mismatch to override): ${detail}`);
            }
            console.warn(`perf-suite: environment mismatch allowed by --allow-env-mismatch: ${detail}`);
          }
          for (const warning of envCheck.warnings) {
            console.warn(`perf-suite: environment differs (advisory): ${warning.field} ${warning.baseline} != ${warning.candidate}`);
          }
          if (envCheck.warnings.length) record.environment_warnings = envCheck.warnings;
        }
        const comparison = compareRecords(baseline, record, options.maxRegressionPct);
        if (!comparison.overlap) throw new Error(`baseline ${baselinePath} has no comparable performance cases`);
        printComparison(comparison, baseline, record, options.maxRegressionPct);
        record.comparison = {
          ...(record.comparison || {}),
          baseline: baselinePath,
          bootstrap: false,
          max_regression_pct: options.maxRegressionPct,
          rows: comparison.rows,
        };
        if (comparison.regressions.length) {
          exitCode = 3;
          console.error(`performance regression: ${comparison.regressions.map((row) => row.name).join(', ')}`);
        }
      }
    } else if (!options.recordOnly) {
      throw new Error('no --baseline supplied (fail-closed; pass --baseline FILE, or --record-only for an uncompared run)');
    }

    if (options.json) {
      const output = path.resolve(options.json);
      fs.mkdirSync(path.dirname(output), { recursive: true });
      fs.writeFileSync(output, `${JSON.stringify(record, null, 2)}\n`);
      console.log(`wrote ${output}`);
    }
    return { record, exitCode };
  } finally {
    await removeTree(tempRoot);
  }
}

async function main(argv = process.argv.slice(2)) {
  let options;
  try {
    options = parseArgs(argv);
  } catch (error) {
    console.error(`perf-suite: ${error.message}\n${usage()}`);
    return 2;
  }
  if (options.help) {
    console.log(usage());
    return 0;
  }
  try {
    const { exitCode } = await runSuite(options);
    return exitCode;
  } catch (error) {
    console.error(`perf-suite: ${error.stack || error.message}`);
    return 2;
  }
}

const invokedPath = process.argv[1] ? pathToFileURL(path.resolve(process.argv[1])).href : '';
if (import.meta.url === invokedPath) {
  process.exitCode = await main();
}
