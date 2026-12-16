#!/usr/bin/env node
// Paired benchmark comparison: reads two JSON records produced by tools/bench.py or tools/bench-long-session.mjs and
// prints case | A | B | B vs A %. A negative delta means B is faster (or smaller) than A. No Python needed.
//
//   node tools/bench-compare.mjs baseline.json candidate.json [--label-a A] [--label-b B]
import fs from 'node:fs';
const argv = process.argv.slice(2);
const files = [], labels = [];
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === '--label-a') labels[0] = argv[++i];
  else if (argv[i] === '--label-b') labels[1] = argv[++i];
  else files.push(argv[i]);
}
if (files.length !== 2) { console.error('usage: bench-compare.mjs A.json B.json [--label-a A] [--label-b B]'); process.exit(2); }

function load(file) {
  const record = JSON.parse(fs.readFileSync(file, 'utf8'));
  const cases = new Map();
  if (record.results && typeof record.results === 'object') {
    for (const [name, row] of Object.entries(record.results)) {
      if (row && typeof row === 'object' && typeof row.median === 'number') {
        cases.set(name, { value: row.median, unit: row.unit || '' });
      }
    }
  }
  if (typeof record.cold_ms === 'number') {
    cases.set('long_session_cold', { value: record.cold_ms, unit: 'ms' });
    if (typeof record.warm_median_ms === 'number') cases.set('long_session_warm', { value: record.warm_median_ms, unit: 'ms' });
  }
  return { record, cases };
}
function display(value, unit) {
  if (unit === 's') return `${(value * 1000).toFixed(1)} ms`;
  if (unit === 'bytes') return `${(value / 1048576).toFixed(1)} MiB`;
  return `${value.toFixed(2)} ${unit || ''}`.trim();
}
function millis(value, unit) { return unit === 's' ? value * 1000 : value; }

const [a, b] = files.map(load);
const labelA = labels[0] || a.record.label || a.record.binary || 'A';
const labelB = labels[1] || b.record.label || b.record.binary || 'B';
const names = [...new Set([...a.cases.keys(), ...b.cases.keys()])].sort();
const width = Math.max(18, ...names.map((n) => n.length)) + 2;
console.log(`case`.padEnd(width) + `A (${labelA})`.padEnd(22) + `B (${labelB})`.padEnd(22) + 'B vs A');
for (const name of names) {
  const ra = a.cases.get(name), rb = b.cases.get(name);
  if (!ra || !rb) { console.log(name.padEnd(width) + (ra ? display(ra.value, ra.unit) : '—').padEnd(22) + (rb ? display(rb.value, rb.unit) : '—').padEnd(22) + (ra ? 'only A' : 'only B')); continue; }
  const da = millis(ra.value, ra.unit), db = millis(rb.value, rb.unit);
  const delta = da === 0 ? 0 : ((db - da) / da) * 100;
  const arrow = delta < 0 ? 'faster' : delta > 0 ? 'slower' : 'same';
  console.log(name.padEnd(width) + display(ra.value, ra.unit).padEnd(22) + display(rb.value, rb.unit).padEnd(22) + `${delta >= 0 ? '+' : ''}${delta.toFixed(1)}% (${arrow})`);
}
