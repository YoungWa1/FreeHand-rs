#!/usr/bin/env node
// Long-session restore benchmark: a synthetic session of N messages is stored under a temporary FREEHAND_HOME, the
// real `freehand web --background` serves it, and `GET /api/sessions/<sid>` is timed (cold first read + repeated
// reads). Borrows the scenario from hubbyhh6523/freehand-rs RESULTS.md (docs/28 §1.2); Node is used because the
// old tools/bench.py is archived (docs/18 L-87).
//
//   node tools/bench-long-session.mjs --bin target/release/freehand --messages 2000 --samples 3 \
//        --json benchmarks/long-session-2026-12-16.json
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const args = { messages: 2000, samples: 3, json: '', label: '', bin: '' };
for (let i = 2; i < process.argv.length; i++) {
  const key = process.argv[i];
  if (key === '--bin') args.bin = process.argv[++i];
  else if (key === '--messages') args.messages = Number(process.argv[++i]);
  else if (key === '--samples') args.samples = Number(process.argv[++i]);
  else if (key === '--json') args.json = process.argv[++i];
  else if (key === '--label') args.label = process.argv[++i];
  else if (key === '--help' || key === '-h') { console.log('usage: bench-long-session.mjs [--bin PATH] [--messages N] [--samples N] [--json FILE] [--label TEXT]'); process.exit(0); }
  else { console.error(`unknown argument ${key}`); process.exit(2); }
}
function findBin() {
  if (args.bin) return args.bin;
  const roots = [];
  if (process.env.CARGO_TARGET_DIR) roots.push(process.env.CARGO_TARGET_DIR);
  roots.push(path.join(import.meta.dirname, '..', 'target'));
  for (const root of roots) for (const profile of ['release', 'debug'])
    for (const name of process.platform === 'win32' ? ['freehand-rs.exe', 'freehand.exe'] : ['freehand-rs', 'freehand']) {
      const candidate = path.join(root, profile, name);
      if (fs.existsSync(candidate)) return candidate;
    }
  throw new Error('freehand binary not found; pass --bin');
}
const bin = findBin();
if (!args.messages || args.messages < 2) throw new Error('--messages must be >= 2');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-long-session-'));
const home = path.join(root, 'home');
const cwd = path.join(root, 'work');
const sid = `bench-long-${process.pid}`;
const dir = path.join(home, 'sessions', sid);
fs.mkdirSync(path.join(dir, '.state'), { recursive: true });
fs.mkdirSync(path.join(dir, 'log'), { recursive: true });
fs.mkdirSync(cwd, { recursive: true });
const pad = 'x'.repeat(150);
const items = [];
const journal = [];
for (let i = 0; i < args.messages; i++) {
  const user = i % 2 === 0;
  const text = `message ${i} ${pad}`;
  items.push(user ? { role: 'user', content: text } : { role: 'assistant', content: text });
  journal.push(JSON.stringify({ kind: user ? 'user' : 'assistant', text, at: 1700000000 + i }));
}
const transcript = JSON.stringify({ items }, null, 1) + '\n';
const journalText = journal.join('\n') + '\n';
const created = new Date().toISOString().slice(0, 19).replace('T', ' ') + '+0000';
fs.writeFileSync(path.join(dir, 'transcript.json'), transcript);
fs.writeFileSync(path.join(dir, 'log', 'journal.jsonl'), journalText);
fs.writeFileSync(path.join(dir, 'session.json'), JSON.stringify({ id: sid, cwd, project: cwd, created, interactive: false }, null, 1) + '\n');
fs.writeFileSync(path.join(dir, 'config.json'), JSON.stringify({ model: 'bench-model', provider: 'openai-chat', api_base: 'http://127.0.0.1:9/v1' }, null, 1) + '\n');
fs.writeFileSync(path.join(dir, 'prompt.md'), 'bench\n');
fs.writeFileSync(path.join(dir, 'task.md'), 'bench task\n');
fs.writeFileSync(path.join(dir, '.state', 'meta.json'), JSON.stringify({ status: 'done', model_calls: Math.floor(args.messages / 2), tool_calls: 0, input_tokens: 0, cached_tokens: 0, cache_write_tokens: 0, output_tokens: 0, cost_usd: 0 }, null, 1) + '\n');

function request(port, method, urlPath, headers, body) {
  return new Promise((resolve, reject) => {
    const req = http.request({ host: '127.0.0.1', port, method, path: urlPath, headers, timeout: 60000 }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve({ status: res.statusCode, bytes: Buffer.concat(chunks).length }));
    });
    req.on('timeout', () => req.destroy(new Error('request timeout')));
    req.on('error', reject);
    if (body) req.write(body);
    req.end();
  });
}
function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }

const child = spawn(bin, ['web', '--background', '--json'], { cwd, env: { ...process.env, FREEHAND_HOME: home }, stdio: ['ignore', 'pipe', 'pipe'] });
let stdout = '', stderr = '';
child.stderr.on('data', (d) => (stderr += d.toString()));
child.stdout.on('data', (d) => (stdout += d.toString()));
const started = Date.now();
while (Date.now() - started < 20000 && !stdout.includes('\n')) await sleep(50);
const line = stdout.split(/\r?\n/).find((l) => l.trim().startsWith('{'));
if (!line) { child.kill(); console.error('web did not print its address:', stdout, stderr); process.exit(1); }
const parsed = JSON.parse(line);
const url = new URL(parsed.url);
const port = Number(url.port), token = url.searchParams.get('token');
const headers = { Authorization: `Bearer ${token}` };
const timings = [];
let responseBytes = 0, status = 0;
try {
  for (let i = 0; i < args.samples + 1; i++) {
    const t0 = performance.now();
    const reply = await request(port, 'GET', `/api/sessions/${sid}`, headers);
    const ms = performance.now() - t0;
    status = reply.status; responseBytes = reply.bytes;
    if (reply.status !== 200) throw new Error(`GET session answered HTTP ${reply.status}`);
    timings.push(ms);
  }
} finally {
  try {
    await request(port, 'POST', '/api/shutdown', { ...headers, Origin: `http://127.0.0.1:${port}`, 'Content-Type': 'application/json' }, '{}');
  } catch {}
  for (let i = 0; i < 50; i++) {
    try { await request(port, 'GET', '/api/ping', headers); await sleep(50); } catch { break; }
  }
  try { const state = JSON.parse(fs.readFileSync(path.join(home, 'web.json'), 'utf8')); if (state.pid) process.kill(state.pid, 'SIGTERM'); } catch {}
  fs.rmSync(root, { recursive: true, force: true });
}
const cold = timings[0];
const warm = timings.slice(1).sort((a, b) => a - b);
const median = warm.length ? warm[Math.floor(warm.length / 2)] : cold;
const result = {
  label: args.label, generated_at: new Date().toISOString(), binary: bin, messages: args.messages,
  transcript_bytes: Buffer.byteLength(transcript), journal_bytes: Buffer.byteLength(journalText),
  response_bytes: responseBytes, status, cold_ms: +cold.toFixed(2), warm_median_ms: +median.toFixed(2),
  speedup_cold_to_warm: +(cold / Math.max(median, 0.001)).toFixed(2),
  samples_ms: timings.map((x) => +x.toFixed(2)),
};
console.log(`long-session restore  messages=${result.messages} transcript=${(result.transcript_bytes / 1048576).toFixed(1)}MiB journal=${(result.journal_bytes / 1048576).toFixed(1)}MiB response=${(result.response_bytes / 1048576).toFixed(1)}MiB`);
console.log(`  cold ${result.cold_ms} ms | warm median ${result.warm_median_ms} ms (${result.speedup_cold_to_warm}x) | samples ${result.samples_ms.join(', ')} ms`);
if (args.json) { fs.mkdirSync(path.dirname(path.resolve(args.json)), { recursive: true }); fs.writeFileSync(args.json, JSON.stringify(result, null, 2) + '\n'); console.log(`  wrote ${args.json}`); }
