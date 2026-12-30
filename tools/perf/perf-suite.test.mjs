import assert from 'node:assert/strict';
import test from 'node:test';

import { compareRecords, parseArgs, percentile, summarize } from './perf-suite.mjs';

test('parseArgs applies defaults and validates numeric options', () => {
  const options = parseArgs(['--samples', '3', '--baseline', 'baseline.json', '--max-regression-pct', '20']);
  assert.equal(options.samples, 3);
  assert.equal(options.warmup, 2);
  assert.equal(options.baseline, 'baseline.json');
  assert.equal(options.maxRegressionPct, 20);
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

test('compareRecords flags a p50 regression above the threshold', () => {
  const baseline = { results: { cli_version: { unit: 'ms', p50: 10 } } };
  const slightlySlower = { results: { cli_version: { unit: 'ms', p50: 12 } } };
  const candidate = { results: { cli_version: { unit: 'ms', p50: 13 } } };
  const passed = compareRecords(baseline, slightlySlower, 25);
  assert.equal(passed.regressions.length, 0);
  const failed = compareRecords(baseline, candidate, 20);
  assert.equal(failed.regressions.length, 1);
  assert.equal(failed.regressions[0].name, 'cli_version');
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
