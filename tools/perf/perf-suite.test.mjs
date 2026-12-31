import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  DEFAULT_MAX_REGRESSION_PCT,
  absLimitFor,
  compareEnvironment,
  compareRecords,
  loadBaseline,
  parseArgs,
  percentile,
  summarize,
} from './perf-suite.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));

test('parseArgs applies defaults (fail-closed, 15% threshold) and validates numeric options', () => {
  const options = parseArgs([]);
  assert.equal(options.maxRegressionPct, 15);
  assert.equal(options.maxRegressionPct, DEFAULT_MAX_REGRESSION_PCT);
  assert.equal(options.bootstrap, false);
  assert.equal(options.allowEnvMismatch, false);

  const parsed = parseArgs(['--samples', '3', '--baseline', 'baseline.json', '--max-regression-pct', '20']);
  assert.equal(parsed.samples, 3);
  assert.equal(parsed.warmup, 2);
  assert.equal(parsed.baseline, 'baseline.json');
  assert.equal(parsed.maxRegressionPct, 20);
  assert.equal(parseArgs(['--bootstrap']).bootstrap, true);
  assert.equal(parseArgs(['--allow-env-mismatch']).allowEnvMismatch, true);
  assert.throws(() => parseArgs(['--samples', '0']), /at least 1/);
  assert.throws(() => parseArgs(['--unknown']), /unknown argument/);
});

test('percentile uses nearest-rank p50 and p95 over sorted samples', () => {
  const values = [1, 2, 3, 4, 5, 100];
  assert.equal(percentile(values, 50), 3);
  assert.equal(percentile(values, 95), 100);
});

test('summarize preserves raw samples and reports p50/p95', () => {
  const row = summarize([30, 10, 20, 40], 'ms', { response_bytes: 123 });
  assert.deepEqual(row.samples, [10, 20, 30, 40]);
  assert.equal(row.p50, 20);
  assert.equal(row.p95, 40);
  assert.equal(row.response_bytes, 123);
});

test('compareRecords flags a p50 regression above the threshold (unknown case: relative only)', () => {
  const baseline = { results: { cli_version: { unit: 'ms', p50: 10 } } };
  const slightlySlower = { results: { cli_version: { unit: 'ms', p50: 12 } } };
  const candidate = { results: { cli_version: { unit: 'ms', p50: 13 } } };
  const passed = compareRecords(baseline, slightlySlower, 25);
  assert.equal(passed.regressions.length, 0);
  const failed = compareRecords(baseline, candidate, 20);
  assert.equal(failed.regressions.length, 1);
  assert.equal(failed.regressions[0].name, 'cli_version');

  // 0.2.2.5: a baseline workload missing from the candidate is a regression, not informational.
  const dropped = compareRecords(baseline, { results: {} }, 20);
  assert.equal(dropped.regressions.length, 1);
  assert.equal(dropped.regressions[0].status, 'REGRESSION');
});

test('compareRecords absolute allowance: relative overrun within the absolute allowance passes', () => {
  assert.equal(absLimitFor('cli_version_warm', 'ms'), 5);
  assert.equal(absLimitFor('web_daemon_peak_rss', 'bytes'), 8 * 1024 * 1024);
  assert.equal(absLimitFor('unknown_case', 'ms'), 0);

  const baseline = { results: { cli_version_warm: { unit: 'ms', p50: 20 } } };
  const noise = { results: { cli_version_warm: { unit: 'ms', p50: 24 } } }; // +20% but only +4 ms
  const ok = compareRecords(baseline, noise, 15);
  assert.equal(ok.regressions.length, 0);
  assert.equal(ok.rows[0].status, 'ok');
  assert.equal(ok.rows[0].abs_delta, 4);
  assert.equal(ok.rows[0].abs_limit, 5);

  const real = { results: { cli_version_warm: { unit: 'ms', p50: 26 } } }; // +30% and +6 ms > 5 ms
  const bad = compareRecords(baseline, real, 15);
  assert.equal(bad.regressions.length, 1);
  assert.equal(bad.regressions[0].name, 'cli_version_warm');
  assert.ok(bad.rows[0].abs_delta > bad.rows[0].abs_limit);

  // A regression that exceeds the absolute allowance but stays under the relative threshold is not flagged.
  const smallRel = compareRecords({ results: { cli_version_warm: { unit: 'ms', p50: 100 } } }, { results: { cli_version_warm: { unit: 'ms', p50: 110 } } }, 15);
  assert.equal(smallRel.regressions.length, 0);
});

test('compareRecords accepts legacy median and long-session median fields', () => {
  const baseline = {
    results: { version: { unit: 's', median: 0.01 } },
    cold_ms: 100,
    warm_median_ms: 12,
  };
  const candidate = {
    results: { version: { unit: 'ms', p50: 12 } },
    cold_ms: 110,
    warm_median_ms: 15,
  };
  const comparison = compareRecords(baseline, candidate, 25);
  assert.equal(comparison.overlap, true);
  assert.equal(comparison.regressions.length, 0);
  assert.equal(comparison.rows.find((row) => row.name === 'long_session_read_warm').delta_pct, 25);
});

test('loadBaseline is fail-closed and only tolerates a missing baseline with explicit bootstrap', (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fh-perf-baseline-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const missing = path.join(dir, 'missing.json');

  assert.throws(() => loadBaseline(missing, { bootstrap: false }), /baseline not found.*--bootstrap/);
  const boot = loadBaseline(missing, { bootstrap: true });
  assert.equal(boot.baseline, null);
  assert.equal(boot.bootstrap, true);
  assert.equal(boot.reason, 'baseline-missing');

  const corrupt = path.join(dir, 'corrupt.json');
  fs.writeFileSync(corrupt, '{ not json');
  assert.throws(() => loadBaseline(corrupt), /baseline unusable.*--bootstrap/);
  const corruptBoot = loadBaseline(corrupt, { bootstrap: true });
  assert.equal(corruptBoot.baseline, null);
  assert.equal(corruptBoot.bootstrap, true);
  assert.match(corruptBoot.reason, /^baseline-invalid-json/);

  const valid = path.join(dir, 'valid.json');
  fs.writeFileSync(valid, JSON.stringify({ schema_version: 1, results: {} }));
  const loaded = loadBaseline(valid);
  assert.equal(loaded.bootstrap, false);
  assert.deepEqual(loaded.baseline, { schema_version: 1, results: {} });

  // 0.2.2.5: a bootstrap record is never treated as a comparison anchor.
  const bootRecord = path.join(dir, 'bootstrap.json');
  fs.writeFileSync(bootRecord, JSON.stringify({ schema_version: 1, bootstrap: true, results: {} }));
  assert.throws(() => loadBaseline(bootRecord), /baseline-is-bootstrap/);
  const reseed = loadBaseline(bootRecord, { bootstrap: true });
  assert.equal(reseed.bootstrap, true);
  assert.equal(reseed.reason, 'baseline-is-bootstrap');
});

test('compareEnvironment blocks platform/capacity mismatches and warns on advisory fields; old baselines stay compatible', () => {
  const candidate = {
    platform: 'win32',
    arch: 'x64',
    os_type: 'Windows_NT',
    cpu_count: 16,
    total_memory_bytes: 68582359040,
    os_release: '10.0.19045',
    cpu_model: 'CPU B',
  };
  // Legacy baseline: only platform/arch recorded -> compatible.
  const legacy = compareEnvironment({ platform: 'win32', arch: 'x64' }, candidate);
  assert.equal(legacy.compatible, true);
  assert.equal(legacy.platform_ok, true);
  assert.deepEqual(legacy.mismatches, []);

  // Different arch blocks even if --allow-env-mismatch is considered by the caller.
  const arch = compareEnvironment({ ...candidate, arch: 'arm64' }, candidate);
  assert.equal(arch.platform_ok, false);
  assert.equal(arch.compatible, false);

  // Different CPU count / memory / OS type are hard mismatches.
  const capacity = compareEnvironment({ ...candidate, cpu_count: 4, total_memory_bytes: 8 * 1024 ** 3, os_type: 'Linux' }, candidate);
  assert.equal(capacity.platform_ok, true);
  assert.equal(capacity.compatible, false);
  assert.deepEqual(capacity.mismatches.map((m) => m.field).sort(), ['cpu_count', 'os_type', 'total_memory_bytes']);

  // CPU model / OS release differences are advisory warnings only.
  const advisory = compareEnvironment({ ...candidate, cpu_model: 'CPU A', os_release: '10.0.19044' }, candidate);
  assert.equal(advisory.compatible, true);
  assert.deepEqual(advisory.warnings.map((w) => w.field).sort(), ['cpu_model', 'os_release']);
});

test('perf suite annotates single-sample cold cases and records environment fields', () => {
  const source = fs.readFileSync(path.join(HERE, 'perf-suite.mjs'), 'utf8');
  assert.match(source, /single-first-invocation/);
  assert.match(source, /cold_annotation/);
  assert.match(source, /environment_schema_version/);
  assert.match(source, /os_type: os\.type\(\)/);
  assert.match(source, /total_memory_bytes: os\.totalmem\(\)/);
});
