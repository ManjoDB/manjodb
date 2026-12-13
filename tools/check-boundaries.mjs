import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { findConfigProblems, findViolations } from './boundaries.mjs';

const nx = createRequire(import.meta.url).resolve('nx/bin/nx.js');
const dir = mkdtempSync(join(tmpdir(), 'nx-graph-'));
try {
  const file = join(dir, 'graph.json');
  execFileSync(process.execPath, [nx, 'graph', `--file=${file}`], { stdio: ['ignore', 'ignore', 'inherit'] });
  const { graph } = JSON.parse(readFileSync(file, 'utf8'));
  const constraints = JSON.parse(readFileSync(new URL('./boundaries.json', import.meta.url), 'utf8'));
  const nxJson = JSON.parse(readFileSync(new URL('../nx.json', import.meta.url), 'utf8'));
  const violations = [...findConfigProblems(nxJson), ...findViolations(graph, constraints)];
  for (const violation of violations) console.error(`boundary: ${violation}`);
  if (violations.length > 0) process.exitCode = 1;
  else console.log(`boundaries: ${Object.keys(graph.nodes).length} projects ok`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
