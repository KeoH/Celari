#!/usr/bin/env node
// Prints a Markdown coverage table from the Rust workspace (`cargo llvm-cov report --json --summary-only`)
// summary. A missing file shows as "not available".
//
// Usage: node coverage-summary.mjs <rust summary.json>

import { readFileSync } from 'node:fs';

const [rustPath] = process.argv.slice(2);

function readJson(path) {
  try {
    return JSON.parse(readFileSync(path, 'utf8'));
  } catch {
    return null;
  }
}

function cell(metric) {
  if (!metric || !metric.count) return '–';
  const pct = (100 * metric.covered) / metric.count;
  return `${pct.toFixed(1)}% <sub>(${metric.covered}/${metric.count})</sub>`;
}

function rustMetrics(summary) {
  const t = summary?.data?.[0]?.totals;
  if (!t) return null;
  // llvm-cov only reports branches with `--branch` (nightly); regions are the closest equivalent.
  return [t.lines, t.functions, t.branches?.count ? t.branches : t.regions];
}

const suites = [
  ['Workspace (Rust)', rustMetrics(readJson(rustPath))],
];

const lines = [
  '## Coverage',
  '',
  '| Suite | Lines | Functions | Branches / regions |',
  '| --- | ---: | ---: | ---: |',
];
for (const [name, metrics] of suites) {
  lines.push(metrics ? `| ${name} | ${metrics.map(cell).join(' | ')} |` : `| ${name} | not available | | |`);
}
lines.push('', '<sub>Rust counts regions instead of branches. HTML reports are in the run artifacts.</sub>');

console.log(lines.join('\n'));
