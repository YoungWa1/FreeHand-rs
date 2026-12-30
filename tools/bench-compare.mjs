#!/usr/bin/env node
// Paired benchmark comparison for records produced by tools/perf/perf-suite.mjs, tools/bench-long-session.mjs, or the
// archived tools/bench.py. It prefers p50, falls back to the legacy median, converts seconds for display, and can turn
// an upper-bound regression into exit code 3.
//
//   node tools/bench-compare.mjs A.json B.json [--label-a A] [--label-b B]
//   node tools/bench-compare.mjs baseline.json candidate.json --max-regression-pct 25
//   node tools/bench-compare.mjs --baseline baseline.json candidate.json --max-regression-pct 25
import fs from 'node:fs';

const argv = process.argv.slice(2);
const files = [];
const labels = [];
let baselineOption = '';
let maxRegressionPct = null;
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === '--label-a') labels[0] = argv[++i];
  else if (argv[i] === '--label-b') labels[1] = argv[++i];
  else if (argv[i] === '--baseline') baselineOption = argv[++i];
  else if (argv[i] === '--max-regression-pct') maxRegressionPct = Number(argv[++i]);
  else files.push(argv[i]);
}
if (baselineOption && files.length === 1) files.unshift(baselineOption);
if (files.length !== 2 || (maxRegressionPct !== null && (!Number.isFinite(maxRegressionPct) || maxRegressionPct < 0))) {
  console.error('usage: bench-compare.mjs A.json B.json [--label-a A] [--label-b B] [--max-regression-pct N]');
  process.exit(2);
}

function load(file) {
  const record = JSON.parse(fs.readFileSync(file, 'utf8'));
  const cases = new Map();
  if (record.results && typeof record.results === 'object') {
    for (const [name, row] of Object.entries(record.results)) {
      if (!row || typeof row !== 'object') continue;
      const value = typeof row.p50 === 'number' ? row.p50 : typeof row.median === 'number' ? row.median : null;
      if (value !== null) cases.set(name, { value, unit: row.unit || '' });
    }
  }
  if (typeof record.cold_ms === 'number') cases.set('long_session_cold', { value: record.cold_ms, unit: 'ms' });
  if (typeof record.warm_median_ms === 'number') cases.set('long_session_warm', { value: record.warm_median_ms, unit: 'ms' });
  return { record, cases };
}
function display(value, unit) {
  if (unit === 's') return `${(value * 1000).toFixed(1)} ms`;
  if (unit === 'bytes') return `${(value / 1048576).toFixed(1)} MiB`;
  return `${value.toFixed(2)} ${unit || ''}`.trim();
}
function comparable(value, unit) {
  return unit === 's' ? value * 1000 : value;
}

const [a, b] = files.map(load);
const labelA = labels[0] || a.record.label || a.record.binary?.path || a.record.binary || 'A';
const labelB = labels[1] || b.record.label || b.record.binary?.path || b.record.binary || 'B';
const names = [...new Set([...a.cases.keys(), ...b.cases.keys()])].sort();
const width = Math.max(18, ...names.map((name) => name.length)) + 2;
console.log(`case`.padEnd(width) + `A (${labelA})`.padEnd(24) + `B (${labelB})`.padEnd(24) + 'B vs A');
const regressions = [];
for (const name of names) {
  const left = a.cases.get(name);
  const right = b.cases.get(name);
  if (!left || !right) {
    console.log(name.padEnd(width) + (left ? display(left.value, left.unit) : '-').padEnd(24) + (right ? display(right.value, right.unit) : '-').padEnd(24) + (left ? 'only A' : 'only B'));
    continue;
  }
  const leftValue = comparable(left.value, left.unit);
  const rightValue = comparable(right.value, right.unit);
  const delta = leftValue === 0 ? 0 : ((rightValue - leftValue) / leftValue) * 100;
  const arrow = delta < 0 ? 'faster' : delta > 0 ? 'slower' : 'same';
  const failed = maxRegressionPct !== null && delta > maxRegressionPct;
  if (failed) regressions.push(name);
  console.log(
    name.padEnd(width) +
      display(left.value, left.unit).padEnd(24) +
      display(right.value, right.unit).padEnd(24) +
      `${delta >= 0 ? '+' : ''}${delta.toFixed(1)}% (${arrow})${failed ? ' REGRESSION' : ''}`,
  );
}
if (maxRegressionPct !== null) {
  console.log(`max regression threshold: ${maxRegressionPct}%`);
  if (regressions.length) {
    console.error(`performance regression: ${regressions.join(', ')}`);
    process.exit(3);
  }
}
